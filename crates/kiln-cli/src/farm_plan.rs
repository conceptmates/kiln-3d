//! Which machine renders which frames of `kiln render --hosts`.
//!
//! Two GPUs differ in the last digits of a colour, so the machine changes where the film cuts whenever there is a cut
//! in reach. How fast a machine is comes from `mini=2` or `speed=2` at first, then from the ranges it has done.
use kiln_ir::Scene;
use std::collections::{HashMap, VecDeque};
use std::path::Path;

/// The first frames of the shots: where `scene` changes its camera.
pub fn scene_cuts(s: &Scene, all: &[i32]) -> Vec<i32> {
    all.iter().copied().skip(1).filter(|f| s.active_camera(f - 1) != s.active_camera(*f)).collect()
}

/// The frames of an edit where no scene strip goes on with the shot it was in.
pub fn edit_cuts(q: &kiln_ir::seq::Sequence, own: Option<&Scene>, dir: &Path, all: &[i32]) -> Vec<i32> {
    let mut scenes: HashMap<usize, Option<Scene>> = HashMap::new();
    let mut shots = |f: i32| -> Vec<(usize, Option<kiln_ir::Id>)> {
        let l = kiln_seq::timeline::layers(q, f);
        l.iter()
            .filter_map(|l| {
                let s = scenes
                    .entry(l.strip)
                    .or_insert_with(|| kiln_seq::sources::strip_scene(&q.strips[l.strip], own, dir).ok().map(|s| s.0));
                s.as_ref().map(|s| (l.strip, s.active_camera(s.timeline.start + l.src.floor() as i32)))
            })
            .collect()
    };
    let (mut cuts, mut before) = (vec![], vec![]);
    for (i, f) in all.iter().enumerate() {
        let now = shots(*f);
        if i > 0 && !now.iter().any(|s| before.contains(s)) {
            cuts.push(*f);
        }
        before = now;
    }
    cuts
}

/// The frames still to do: one queue per host, and frames nobody owns any more.
#[derive(Debug, Default)]
pub struct Plan {
    queue: Vec<VecDeque<i32>>,
    orphans: VecDeque<i32>,
    running: usize,
    chunk: usize,
    /// First frames of shots, in order.
    cuts: Vec<i32>,
    /// A rest of one shot shorter than this stays with its host, though another one is idle.
    whole: usize,
    speed: Vec<f64>,
    /// Frames per second, of the last range.
    measured: Vec<Option<f64>>,
    /// Who renders or rendered a frame.
    by: HashMap<i32, usize>,
}

/// Up to `n` frames from the front without a gap.
fn run_of(v: &mut VecDeque<i32>, n: usize) -> Vec<i32> {
    let mut out: Vec<i32> = vec![];
    while out.len() < n && v.front().is_some_and(|f| out.last().is_none_or(|l| l + 1 == *f)) {
        out.extend(v.pop_front());
    }
    out
}

impl Plan {
    /// `missing` (in order) cut into one stretch per host, as long as its speed says, give or take half a share to end
    /// on one of `cuts`.
    pub fn new(missing: &[i32], speeds: &[f64], cuts: &[i32]) -> Plan {
        let (n, all) = (missing.len(), speeds.iter().sum::<f64>());
        let mut p = Plan {
            chunk: n.div_ceil(speeds.len().max(1) * 4).clamp(8, 240),
            cuts: cuts.to_vec(),
            whole: if cuts.is_empty() { 0 } else { n / (2 * speeds.len().max(1)) },
            speed: speeds.to_vec(),
            measured: vec![None; speeds.len()],
            ..Default::default()
        };
        let (mut sum, mut at) = (0.0, 0);
        for (i, s) in speeds.iter().enumerate() {
            sum += s;
            let want = ((n as f64 * sum / all).round() as usize).clamp(at, n);
            let reach = speeds.get(i + 1).map_or(0.0, |next| n as f64 * s.min(*next) / all / 2.0) as usize;
            let near = (at.max(want.saturating_sub(reach))..=(want + reach).min(n))
                .filter(|j| *j > 0 && *j < n && p.starts(missing[*j - 1], missing[*j]))
                .min_by_key(|j| j.abs_diff(want));
            let end = near.unwrap_or(want);
            p.queue.push(missing[at..end].iter().copied().collect());
            at = end;
        }
        p
    }

    /// Does `f`, which comes after `before`, start a shot, or a stretch after frames that were there already?
    fn starts(&self, before: i32, f: i32) -> bool {
        (before + 1 != f && !self.by.contains_key(&(f - 1))) || self.cuts.binary_search(&f).is_ok()
    }

    /// The next frames of host `h`: its own, then a shot a failed host left, then a part of the queue that takes longest.
    pub fn take(&mut self, h: usize) -> Vec<i32> {
        if self.queue[h].is_empty() {
            let o = &self.orphans;
            let end = (1..o.len()).find(|j| self.starts(o[*j - 1], o[*j])).unwrap_or(o.len());
            self.queue[h] = self.orphans.drain(..end).collect();
        }
        if self.queue[h].is_empty() {
            self.take_over(h);
        }
        let v = run_of(&mut self.queue[h], self.chunk);
        self.running += usize::from(!v.is_empty());
        self.by.extend(v.iter().map(|f| (*f, h)));
        v
    }

    fn take_over(&mut self, h: usize) {
        let rates = |o: usize| match (self.measured[h], self.measured[o]) {
            (Some(a), Some(b)) => (a, b),
            _ => (self.speed[h], self.speed[o]),
        };
        let time = |o: usize| self.queue[o].len() as f64 / rates(o).1;
        let Some(o) = (0..self.queue.len()).filter(|o| *o != h).max_by(|a, b| time(a.to_owned()).total_cmp(&time(*b))) else {
            return;
        };
        let (mine, its) = rates(o);
        let (q, len, n) = (&self.queue[o], self.queue[o].len(), self.chunk);
        // its host is still busy with the frames before
        let busy = n as f64 / 2.0;
        let ends = |j: usize| ((j as f64 + busy) / its).max((len - j) as f64 / mine);
        let better = |j: &usize| ends(*j) < (len as f64 + busy) / its;
        let cut = (0..len)
            .filter(|j| self.starts(if *j == 0 { q[0] - 1 } else { q[*j - 1] }, q[*j]))
            .filter(better)
            .min_by(|a, b| ends(*a).total_cmp(&ends(*b)));
        let share = (len as f64 * its / (mine + its)).round() as usize;
        let at = cut.or_else(|| match () {
            () if len <= self.whole => None,
            // a short rest is taken whole: every start of a renderer costs seconds
            () if len <= n => Some(0).filter(better),
            // where the film has cuts, a change of machine inside a shot must save a third of the time
            () => Some(share).filter(|j| *j < len && (self.cuts.is_empty() || ends(*j) < 0.67 * (len as f64 + busy) / its)),
        });
        if let Some(at) = at {
            self.queue[h] = self.queue[o].split_off(at);
        }
    }

    /// Host `h` is done with the range `fr` after `secs`; `missing` = the frames of it that are not there.
    pub fn done(&mut self, h: usize, fr: &[i32], missing: &[i32], secs: f64) {
        self.running -= 1;
        for f in missing.iter().rev() {
            self.queue[h].push_front(*f);
            self.by.remove(f);
        }
        let got = fr.len() - missing.len();
        if got > 0 && secs > 0.0 {
            self.measured[h] = Some(got as f64 / secs);
            self.share();
        }
    }

    /// Whole shots at the end of the longest queue go to the shortest one while the film is done sooner that way.
    fn share(&mut self) {
        let Some(rate) = self.measured.iter().copied().collect::<Option<Vec<f64>>>() else { return };
        for _ in 0..self.cuts.len() {
            let time = |h: usize, n: usize| n as f64 / rate[h];
            let now = |h: &usize| time(*h, self.queue[*h].len());
            let by_time = |a: &usize, b: &usize| now(a).total_cmp(&now(b));
            let hosts = 0..self.queue.len();
            let (Some(from), Some(to)) = (hosts.clone().max_by(by_time), hosts.min_by(by_time)) else { return };
            let (q, has) = (&self.queue[from], self.queue[to].len());
            let ends = |j: &usize| time(from, *j).max(time(to, has + q.len() - j));
            let cut = (1..q.len()).filter(|j| self.starts(q[*j - 1], q[*j])).min_by(|a, b| ends(a).total_cmp(&ends(b)));
            let Some(j) = cut.filter(|j| from != to && ends(j) < now(&from)) else { return };
            let more = self.queue[from].split_off(j);
            let to = &mut self.queue[to];
            to.extend(more);
            to.make_contiguous().sort_unstable();
        }
    }

    /// Host `h` is out: others get its frames.
    pub fn drop_host(&mut self, h: usize) {
        let mut v: Vec<i32> = self.queue[h].drain(..).chain(self.orphans.drain(..)).collect();
        v.sort_unstable();
        self.orphans = v.into();
    }

    /// Nothing left to hand out and nobody at work.
    pub fn over(&self) -> bool {
        self.running == 0 && self.orphans.is_empty() && self.queue.iter().all(VecDeque::is_empty)
    }

    /// The frames inside a shot where another host goes on.
    pub fn seams(&self) -> Vec<i32> {
        let other = |f: &i32| self.by.get(&(f - 1)).is_some_and(|b| *b != self.by[f]);
        let mut v: Vec<i32> = self.by.keys().copied().filter(|f| other(f) && !self.starts(f - 1, *f)).collect();
        v.sort_unstable();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(n: i32) -> Vec<i32> {
        (1..=n).collect()
    }

    /// Play a film on hosts of these real speeds (frames per second); who did which frame, and the seams.
    fn play(p: &mut Plan, real: &[f64]) -> (HashMap<i32, usize>, Vec<i32>, f64) {
        let mut at: Vec<(f64, Vec<i32>)> = vec![(0.0, vec![]); real.len()];
        let mut now = 0.0;
        while !p.over() {
            for (h, a) in at.iter_mut().enumerate() {
                if a.1.is_empty() {
                    let fr = p.take(h);
                    assert!(fr.windows(2).all(|w| w[1] == w[0] + 1), "{fr:?}");
                    *a = (now + fr.len() as f64 / real[h], fr);
                }
            }
            let h = (0..real.len()).filter(|h| !at[*h].1.is_empty()).min_by(|a, b| at[*a].0.total_cmp(&at[*b].0)).unwrap();
            now = at[h].0;
            let fr = std::mem::take(&mut at[h].1);
            p.done(h, &fr, &[], fr.len() as f64 / real[h]);
        }
        (p.by.clone(), p.seams(), now)
    }

    #[test]
    fn the_machine_changes_where_the_film_cuts() {
        // shots of 40, 70, 30 and 60 frames
        let cuts = [41, 111, 141];
        let p = Plan::new(&frames(200), &[1.0, 1.0], &cuts);
        assert_eq!((p.queue[0].len(), p.queue[1].len()), (110, 90));
        for real in [[1.0, 1.0], [3.0, 1.0], [1.0, 2.0], [1.0, 5.0]] {
            let mut p = Plan::new(&frames(200), &[1.0, 1.0], &cuts);
            let (by, seams, secs) = play(&mut p, &real);
            assert_eq!(by.len(), 200);
            assert!(seams.is_empty(), "{real:?}: {seams:?}");
            // never slower than the fast one alone
            assert!(secs <= 200.0 / real[0].max(real[1]), "{real:?}: {secs}");
        }
        // one long shot is shared all the same, and the place is known
        let mut p = Plan::new(&frames(200), &[3.0, 1.0], &[]);
        assert_eq!(p.queue[1][0], 151);
        assert_eq!(play(&mut p, &[3.0, 1.0]).1, [151]);
    }

    #[test]
    fn hosts_get_whole_ranges_and_every_frame_once() {
        let all = frames(100);
        let mut p = Plan::new(&all, &[1.0, 3.0], &[]);
        let a = p.take(0);
        let b = p.take(1);
        assert_eq!((a[0], b[0]), (1, 26));
        assert!(a.windows(2).all(|w| w[1] == w[0] + 1));
        // host 1 loses three frames, then dies; host 0 finishes the film
        p.done(1, &b, &b[b.len() - 3..], 1.0);
        p.drop_host(1);
        p.done(0, &a, &[], 1.0);
        while !p.over() {
            let c = p.take(0);
            assert!(c.windows(2).all(|w| w[1] == w[0] + 1), "{c:?}");
            p.done(0, &c, &[], 1.0);
        }
        let mut got: Vec<i32> = p.by.keys().copied().collect();
        got.sort_unstable();
        assert_eq!(got, all);
    }

    #[test]
    fn a_fast_host_takes_over() {
        let mut p = Plan::new(&frames(80), &[1.0, 1.0], &[]);
        let slow = p.take(0);
        let mut n = 0;
        while p.running == 1 {
            let c = p.take(1);
            if c.is_empty() {
                break;
            }
            n += c.len();
            p.done(1, &c, &[], 1.0);
        }
        assert_eq!(slow.len() + n, 80);
    }

    #[test]
    fn cuts_of_scenes_and_edits() {
        let t = "kiln 1\nscene s\ntimeline fps=24 frames=1..20\ncam A pos=0,-5,1\ncam B pos=1,-5,1\nshot a frames=1..8 cam=A\nshot b frames=9..14 cam=B\nshot c frames=15..20 cam=B\nstrip one scene=s frames=1..12 ch=1\nstrip name color=1,0,0 frames=5..7 ch=2\nstrip two scene=s cam=A frames=11..30 ch=2\n";
        let d = kiln_lang::seq::parse_doc(t).unwrap();
        assert_eq!(scene_cuts(d.scene.as_ref().unwrap(), &frames(20)), [9]);
        // strip `two` lies over `one` for two frames: the shot of `one` goes on until 12
        assert_eq!(edit_cuts(&d.seq, d.scene.as_ref(), Path::new("."), &frames(30)), [9]);
        let d = kiln_lang::seq::parse_doc(&t.replace("frames=11..30", "frames=13..30")).unwrap();
        assert_eq!(edit_cuts(&d.seq, d.scene.as_ref(), Path::new("."), &frames(30)), [9, 13]);
    }
}

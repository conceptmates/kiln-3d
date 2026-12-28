//! Which frames behave alike. Reads one [`Row`] per frame, so that a short turn or a lamp that flashes is never missed.

/// What is known of a frame without drawing it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Row {
    pub frame: i32,
    /// The longest way of anything in the picture to the next frame, and in the open shutter, px.
    pub way: f32,
    pub open: f32,
    /// Poses that this way would take.
    pub poses: u32,
    pub camera_moves: bool,
    pub things_move: bool,
    pub lamps_change: bool,
    /// How far the camera goes to the next frame: metres, degrees.
    pub goes: [f32; 2],
}

/// Frames with one setting.
#[derive(Clone, Debug, PartialEq)]
pub struct Stretch {
    /// First and last.
    pub frames: [i32; 2],
    /// Which run between two cuts it belongs to.
    pub take: usize,
    pub camera_moves: bool,
    pub lamps_change: bool,
    /// Median way to the next frame, px.
    pub way: f32,
}

impl Stretch {
    pub fn len(&self) -> i32 {
        self.frames[1] - self.frames[0] + 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() <= 0
    }

    pub fn has(&self, frame: i32) -> bool {
        (self.frames[0]..=self.frames[1]).contains(&frame)
    }
}

/// Frames that begin a new shot although the camera is the same: its keys make it jump, more than three times as far in one
/// frame as in those on both sides. `known` are the cuts the scene names itself.
pub fn cuts(rows: &[Row], known: &[i32]) -> Vec<i32> {
    // less than this is a shake, not a jump: 5 cm, 1 degree
    const LEAST: [f32; 2] = [0.05, 1.0];
    let jumps = |i: usize| (0..2).any(|k| {
        let side = |j: Option<usize>| j.and_then(|j| rows.get(j)).map_or(0.0, |r| r.goes[k]);
        let (before, after) = (side(i.checked_sub(1)), side(Some(i + 1)));
        rows[i].goes[k] > LEAST[k] && rows[i].goes[k] > 3.0 * before.max(after)
    });
    let mut out: Vec<i32> = known.iter().copied().filter(|f| rows.iter().skip(1).any(|r| r.frame == *f)).collect();
    out.extend((0..rows.len().saturating_sub(1)).filter(|i| jumps(*i)).map(|i| rows[i + 1].frame));
    out.sort_unstable();
    out.dedup();
    out
}

/// Kind of motion: doublings of the way over 1 px; camera and lamps.
fn kind(r: &Row) -> (i32, bool, bool) {
    (if r.way < 2.0 { 0 } else { r.way.log2().floor() as i32 }, r.camera_moves, r.lamps_change)
}

/// Cut the film into stretches. `rows` stand in the order of the film (an edit may leave out some), `cuts` begin a new shot.
pub fn stretches(rows: &[Row], fps: f64, cuts: &[i32]) -> Vec<Stretch> {
    let (second, least) = (fps.ceil().max(1.0) as usize, (2.0 * fps).ceil().max(1.0) as usize);
    let mut out = Vec::new();
    let mut from = 0;
    for take in 0.. {
        if from >= rows.len() {
            break;
        }
        let to = (from + 1..rows.len()).find(|i| cuts.contains(&rows[*i].frame)).unwrap_or(rows.len());
        let part = &rows[from..to];
        // a border lies where the kind changes and stays so for a second
        let mut runs: Vec<std::ops::Range<usize>> = Vec::new();
        let (mut start, mut now) = (0, kind(&part[0]));
        for i in 1..part.len() {
            let k = kind(&part[i]);
            if k != now && i + second <= part.len() && part[i..i + second].iter().all(|r| kind(r) == k) {
                runs.push(start..i);
                (start, now) = (i, k);
            }
        }
        runs.push(start..part.len());
        // what is too short joins the neighbour with more motion
        let way = |r: &std::ops::Range<usize>| median(part[r.clone()].iter().map(|r| r.way).collect());
        while runs.len() > 1 {
            let Some(i) = runs.iter().position(|r| r.len() < least) else { break };
            let before = i > 0 && (i + 1 == runs.len() || way(&runs[i - 1]) >= way(&runs[i + 1]));
            let j = if before { i - 1 } else { i };
            runs[j].end = runs[j + 1].end;
            runs.remove(j + 1);
        }
        out.extend(runs.iter().map(|r| {
            let rows = &part[r.clone()];
            let most = |f: fn(&Row) -> bool| 2 * rows.iter().filter(|r| f(r)).count() > rows.len();
            Stretch { frames: [rows[0].frame, rows[rows.len() - 1].frame], take, camera_moves: most(|r| r.camera_moves), lamps_change: rows.iter().any(|r| r.lamps_change), way: way(r) }
        }));
        from = to;
    }
    out
}

fn median(mut v: Vec<f32>) -> f32 {
    v.sort_by(f32::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

/// Frames to look at in small: of each stretch those with the most and the least motion, and the middles of its first and
/// last third. At most four each and 24 in a film; the longest stretches keep theirs.
pub fn scouts(rows: &[Row], stretches: &[Stretch]) -> Vec<Vec<i32>> {
    let each = (24 / stretches.len().max(1)).clamp(1, 4);
    let mut left = 24usize;
    let mut order: Vec<usize> = (0..stretches.len()).collect();
    order.sort_by_key(|i| (-stretches[*i].len(), *i));
    let mut out = vec![Vec::new(); stretches.len()];
    for i in order {
        let (s, n) = (&stretches[i], stretches[i].len());
        let mine: Vec<&Row> = rows.iter().filter(|r| s.has(r.frame)).collect();
        let by = |a: &&&Row, b: &&&Row| a.open.max(a.way).total_cmp(&b.open.max(b.way));
        let (most, least) = (mine.iter().max_by(by), mine.iter().min_by(by));
        let mut f: Vec<i32> = [most.map(|r| r.frame), Some(s.frames[0] + n / 6), least.map(|r| r.frame), Some(s.frames[1] - n / 6)].into_iter().flatten().collect();
        let mut seen = Vec::new();
        f.retain(|f| !seen.contains(f) && { seen.push(*f); true });
        f.truncate(each.min(left));
        left -= f.len();
        out[i] = f;
    }
    out
}

/// Stretches that are alike: same flags, way less than a factor 2 apart, noise of the worst scout less than 20 %. Each group
/// lists its stretches, the noisiest first, and the noisiest group comes first. `None` = no scout could be used.
pub fn groups(stretches: &[Stretch], noise: &[Option<f32>]) -> Vec<Vec<usize>> {
    let mut order: Vec<usize> = (0..stretches.len()).filter(|i| noise[*i].is_some()).collect();
    order.sort_by(|a, b| noise[*b].unwrap_or(0.0).total_cmp(&noise[*a].unwrap_or(0.0)).then(a.cmp(b)));
    let mut out: Vec<Vec<usize>> = Vec::new();
    for i in order {
        let (s, n) = (&stretches[i], noise[i].unwrap_or(0.0));
        let alike = |g: &&mut Vec<usize>| {
            let (o, m) = (&stretches[g[0]], noise[g[0]].unwrap_or(0.0));
            let (a, b) = (s.way.max(1.0), o.way.max(1.0));
            (s.camera_moves, s.lamps_change) == (o.camera_moves, o.lamps_change) && a.max(b) < 2.0 * a.min(b) && n > 0.8 * m
        };
        match out.iter_mut().find(alike) {
            Some(g) => g.push(i),
            None => out.push(vec![i]),
        }
    }
    out
}

/// How many groups a film of so many frames may test. None below 240: one check alone pays better there.
pub fn tests(frames: usize) -> usize {
    if frames < 240 { 0 } else { (1 + frames / 600).min(6) }
}

/// Of no film more frames than this are checked, those that must be looked at again after a fault aside.
pub const MOST_CHECKS: usize = 10;

/// How many frames of the film are checked at most.
pub fn checks(frames: usize) -> usize {
    frames.div_ceil(200).min(MOST_CHECKS)
}

/// Two frames further apart than this are no picture that moves: an edit leaves out what is between them.
pub fn far(frames: &[i32], fps: f64) -> i32 {
    let mut steps: Vec<i32> = frames.windows(2).map(|f| f[1] - f[0]).collect();
    steps.sort_unstable();
    // played in large steps it is still one picture that moves
    steps.get(steps.len() / 2).map_or(0, |s| 4 * s).max(fps.ceil() as i32)
}

/// A, B, ... Z, AA, AB, without the names in `taken`.
pub fn names(n: usize, taken: &[String]) -> Vec<String> {
    let name = |mut i: usize| {
        let mut s = String::new();
        loop {
            s.insert(0, char::from(b'A' + (i % 26) as u8));
            if i < 26 {
                return s;
            }
            i = i / 26 - 1;
        }
    };
    (0..).map(name).filter(|n| !taken.contains(n)).take(n).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn row(frame: i32, way: f32) -> Row {
        let poses = (way * 0.5).clamp(1.0, 64.0) as u32;
        Row { frame, way, open: way * 0.5, poses, camera_moves: way > 0.0, things_move: true, lamps_change: false, goes: [0.1, way * 0.02] }
    }

    fn ends(s: &[Stretch]) -> Vec<[i32; 2]> {
        s.iter().map(|s| s.frames).collect()
    }

    #[test]
    fn borders_lie_where_the_motion_changes() {
        // 3 s at 10 px, 4 s at 40 px, 3 s of a standing camera; in between a turn of 5 frames and a flash of one
        let mut rows: Vec<Row> = (1..=300).map(|f| row(f, if f <= 90 { 10.0 } else if f <= 210 { 40.0 } else { 0.0 })).collect();
        rows[49..54].iter_mut().for_each(|r| (r.way, r.open) = (900.0, 450.0));
        rows[249].lamps_change = true;
        let s = stretches(&rows, 30.0, &[]);
        assert_eq!(ends(&s), [[1, 90], [91, 210], [211, 300]]);
        assert_eq!(s.iter().map(|s| (s.camera_moves, s.lamps_change)).collect::<Vec<_>>(), [(true, false), (true, false), (false, true)]);
        // the turn is seen all the same
        assert!((50..=54).contains(&scouts(&rows, &s)[0][0]));
        assert_eq!(names(3, &["B".into()]), ["A", "C", "D"]);
        assert_eq!(names(28, &[])[26..], ["AA", "AB"]);
    }

    #[test]
    fn short_ones_join_and_cuts_stay() {
        // 1.5 s of fast motion between slow parts joins; behind a cut it stays, however short
        let rows: Vec<Row> = (0..200).map(|f| row(f, if (100..145).contains(&f) { 50.0 } else { 5.0 })).collect();
        let s = stretches(&rows, 30.0, &[]);
        assert!(s.iter().all(|s| s.len() >= 60), "{s:?}");
        assert_eq!((s[0].frames[0], s[s.len() - 1].frames[1]), (0, 199));
        assert!(s.windows(2).all(|s| s[0].frames[1] + 1 == s[1].frames[0]));
        let s = stretches(&rows, 30.0, &[100, 145]);
        assert_eq!(ends(&s), [[0, 99], [100, 144], [145, 199]]);
        assert_eq!(s.iter().map(|s| s.take).collect::<Vec<_>>(), [0, 1, 2]);
        assert_eq!(ends(&stretches(&rows[..20], 30.0, &[])), [[0, 19]]);
        assert!(stretches(&[], 30.0, &[]).is_empty());
    }

    #[test]
    fn a_camera_that_jumps_by_its_keys_is_a_cut() {
        let mut rows: Vec<Row> = (0..100).map(|f| row(f, 10.0)).collect();
        rows[39].goes = [12.0, 80.0];
        assert_eq!(cuts(&rows, &[70, 500]), [40, 70]);
        // a whip turn takes several frames, a small shake is no cut
        rows[39].goes = [0.1, 0.2];
        rows[60..66].iter_mut().for_each(|r| r.goes[1] = 20.0);
        rows[80].goes = [0.02, 0.9];
        assert!(cuts(&rows, &[]).is_empty());
    }

    #[test]
    fn alike_stretches_are_tested_once() {
        let s = |way, camera_moves| Stretch { frames: [0, 99], take: 0, camera_moves, lamps_change: false, way };
        let all = [s(10.0, true), s(12.0, true), s(50.0, true), s(11.0, true), s(0.0, false), s(9.0, true)];
        let noise = [Some(1.0), Some(1.1), Some(0.5), Some(0.6), Some(0.9), None];
        assert_eq!(groups(&all, &noise), [vec![1, 0], vec![4], vec![3], vec![2]]);
        assert_eq!([100, 239, 240, 599, 600, 1740, 9000].map(tests), [0, 0, 1, 1, 2, 3, 6]);
        assert_eq!([30, 900, 1740, 9000].map(checks), [1, 5, 9, 10]);
        let many: Vec<Stretch> = (0..40).map(|i| Stretch { frames: [i * 60, i * 60 + 59], ..s(5.0, true) }).collect();
        let rows: Vec<Row> = (0..2400).map(|f| row(f, 5.0)).collect();
        assert_eq!(scouts(&rows, &many).iter().map(Vec::len).sum::<usize>(), 24);
    }
}

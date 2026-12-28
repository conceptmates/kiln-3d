//! From a film to its settings. All tests come before the first frame of a stretch, never after the film: a fault found then
//! has cost the hours already.
//!
//! Which frames, seeds and tests follows from the film and its key alone, so the same film gives the same answer again.
use crate::bench::{odd, Ask, Bench, Film, Got, Secs, Shot};
use crate::knobs::{counts, poses, Facts, Set, KNOBS};
use crate::notebook::{Block, Check, Line, Seen as Noted};
use crate::places::{choose, shares, Rect};
use crate::see::{Harm, Numbers, Seen, View};
use crate::steps::{self, Run, Want};
use crate::stretch::{checks, cuts, far, groups, names, scouts, stretches, tests, Row, Stretch, MOST_CHECKS};
use crate::time::Model;

/// Fewer frames than this are no film.
pub const LEAST: usize = 12;
/// A film without tests starts at this many samples.
const SHORT: f32 = 24.0;
/// A check may show this much at most: passed, passed with a third side, not passed.
const PASS: f64 = 1.0;
const THIRD: f64 = 1.1;
const FAIL: f64 = 1.2;
/// An old setting that shows less than this is too dear by now.
const DEAR: f64 = 0.6;

/// A `tune` line that a hand wrote into the scene.
#[derive(Clone, Debug, PartialEq)]
pub struct ByHand {
    pub name: String,
    pub frames: [i32; 2],
    /// It names the samples: there is nothing to find out for its frames.
    pub spp: bool,
}

/// Why nothing can be tuned, or nothing.
pub fn why_not(facts: &Facts, frames: usize) -> Option<&'static str> {
    (KNOBS[0].never)(facts).or((frames < LEAST).then_some("fewer than 12 frames"))
}

/// Was it compared with plain on this kind of card, and passed? The last check counts: what a failed one made dearer must have passed
/// since.
pub fn passed(checks: &[Check], on: &str) -> bool {
    checks.iter().rfind(|c| c.on == on).is_some_and(|c| c.seen <= PASS)
}

/// A stretch, what it is drawn with and how that was found.
#[derive(Clone, Debug)]
pub struct Part {
    pub stretch: Stretch,
    pub name: String,
    pub set: Set,
    pub seen: Option<Noted>,
    pub not: Option<(u32, f64, String)>,
    pub like: Option<String>,
    pub checks: Vec<Check>,
    /// Mean brightness against plain, L.
    pub light: f64,
    /// Frames still to be checked before the stretch is drawn.
    due: usize,
    /// Its setting comes from an older film that was a little different.
    old: bool,
    fails: u32,
    /// The frame it was tested at.
    moment: Option<i32>,
    /// What a frame of it takes, measured at one of them.
    model: Option<Model>,
}

/// What a check found.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub frame: i32,
    pub seen: f64,
    pub by: Harm,
    /// The setting that was looked at, and what the stretch is drawn with now.
    pub was: Set,
    pub now: Set,
}

#[derive(Clone, Debug)]
pub struct Plan {
    pub film: Film,
    pub parts: Vec<Part>,
    pub model: Model,
    /// The tests took far longer than thought and were cut short.
    pub early: bool,
    /// A stretch is plain only because its check could not be made: that is no result to keep.
    pub guessed: bool,
    /// Seconds of all tests and checks.
    pub spent: f64,
    pub kind: String,
    key: u64,
    rows: Vec<Row>,
    black: Vec<i32>,
    /// Frames that show too little to be compared; what they do show would show a step.
    blank: Vec<i32>,
    /// First frame that is not drawn yet.
    drawn: i32,
    /// Runs that stay as they are: of the frames that are drawn, and all of a known result until a check changes it.
    had: Vec<Run>,
    /// Frames whose samples a hand names.
    hand: Vec<[i32; 2]>,
    allowed: f64,
}

/// Where the settings start.
#[derive(Clone, Copy, Debug)]
pub enum From<'a> {
    Nothing,
    /// The result for exactly these files; only another program or card draws now.
    Same(&'a Block),
    /// The result for an older version of the film.
    Old(&'a Block),
}

/// A test of one moment.
struct Tested {
    set: Set,
    seen: Seen,
    not: Option<(u32, f64, String)>,
    light: f64,
}

impl Plan {
    /// Read the film and test it. `key` stands for the scene and all its files, `known` are the cuts it names, `hand` its own `tune`
    /// lines. Ask [`why_not`] first.
    pub fn make(b: &mut dyn Bench, key: u64, known: &[i32], hand: &[ByHand], from: From) -> Result<Plan, String> {
        let film = b.film();
        let taken: Vec<String> = hand.iter().map(|h| h.name.clone()).collect();
        let hand = hand.iter().filter(|h| h.spp).map(|h| h.frames).collect();
        let rows = match b.ask(&Ask::Rows)? {
            Got::Rows(r) if !r.is_empty() && r.windows(2).all(|r| r[0].frame < r[1].frame) => r,
            o => return Err(odd(&o)),
        };
        let mut p = Plan {
            film, key, black: Vec::new(), blank: Vec::new(), drawn: rows[0].frame, had: Vec::new(), rows, parts: Vec::new(), model: Model::default(),
            early: false, guessed: false, spent: 0.0, kind: b.kind(), hand, allowed: f64::MAX,
        };
        let part = |stretch: Stretch, name: String, set: Set| Part {
            stretch, name, set, seen: None, not: None, like: None, checks: Vec::new(), light: 0.0, due: 0, old: false, fails: 0, moment: None, model: None,
        };
        let cuts = cuts(&p.rows, known);
        let found = stretches(&p.rows, film.fps, &cuts);
        // a stretch that needed all samples is never checked: whether it still does, only the tests can tell. And of very many
        // stretches not each one could be checked
        let all = [p.rows[0].frame, p.rows[p.rows.len() - 1].frame];
        let plain = |l: &Line| l.set == Set::plain() && l.frames[0] <= all[1] && all[0] <= l.frames[1];
        let from = match from {
            From::Old(o) if found.len() > MOST_CHECKS || o.lines.iter().any(plain) => From::Nothing,
            f => f,
        };
        match from {
            From::Same(block) => {
                // its lines are what the film is drawn with, their borders are good already; the steps belong to their stretch
                let (first, last) = (p.rows[0].frame, p.rows[p.rows.len() - 1].frame);
                let inside = block.lines.iter().map(|l| (l, [l.frames[0].max(first), l.frames[1].min(last)]));
                let lines: Vec<(&Line, [i32; 2])> = inside.filter(|l| l.1[0] <= l.1[1]).collect();
                for (l, _) in lines.iter().filter(|l| !lines.iter().any(|o| l.0.step_of(o.0))) {
                    let of = p.parts.len();
                    let mine = lines.iter().filter(|o| o.0.name == l.name || o.0.step_of(l));
                    let runs: Vec<Run> = mine.map(|o| Run { frames: o.1, set: o.0.set, of }).collect();
                    let frames = [runs[0].frames[0], runs[runs.len() - 1].frames[1]];
                    let row = p.rows[p.rows.partition_point(|r| r.frame < frames[0])];
                    let take = cuts.iter().filter(|c| **c <= frames[0]).count();
                    let stretch = Stretch { frames, take, camera_moves: row.camera_moves, lamps_change: false, way: row.way };
                    p.parts.push(Part { seen: l.seen.clone(), not: l.not.clone(), like: l.like.clone(), checks: l.checks.clone(), moment: l.seen.as_ref().map(|s| s.frame), ..part(stretch, l.name.clone(), l.set) });
                    p.had.extend(runs);
                }
                let done: Vec<bool> = p.parts.iter().map(|a| passed(&a.checks, &p.kind) || a.set == Set::plain() || !p.free(&a.stretch)).collect();
                if done.iter().filter(|d| !**d).count() <= MOST_CHECKS {
                    // another program or card: a frame of every stretch
                    p.parts.iter_mut().zip(&done).for_each(|(a, d)| a.due = usize::from(!d));
                } else {
                    p.share_checks(&done);
                    p.parts.iter_mut().for_each(|a| a.due = a.due.min(1));
                }
            }
            From::Old(block) => {
                let names = names(found.len(), &taken);
                p.parts = found.into_iter().zip(names).map(|(s, n)| {
                    // the old line that holds most of its frames
                    let share = |l: &&Line| (l.frames[1].min(s.frames[1]) - l.frames[0].max(s.frames[0]) + 1).max(0);
                    let set = block.lines.iter().filter(|l| share(l) > 0).max_by_key(share).map_or(Set::plain(), |l| l.set);
                    Part { old: true, ..part(s, n, set) }
                }).collect();
                p.share_checks(&[]);
                // what was changed may be in any of them
                for i in 0..p.parts.len() {
                    let open = p.parts[i].set != Set::plain() && p.free(&p.parts[i].stretch);
                    p.parts[i].due = p.parts[i].due.max(usize::from(open));
                }
            }
            From::Nothing if p.rows.len() < 240 => {
                // too short for a search: one setting for all of it, and one check
                let all = Stretch { frames: all, take: 0, ..found[0].clone() };
                let due = usize::from(p.free(&all));
                p.parts = vec![Part { due, ..part(all, names(1, &taken).remove(0), Set::plain().with("spp", SHORT)) }];
            }
            From::Nothing => {
                let names = names(found.len(), &taken);
                p.parts = found.into_iter().zip(names).map(|(s, n)| part(s, n, Set::plain())).collect();
                p.test(b)?;
                p.share_checks(&[]);
            }
        }
        let _ = b.ask(&Ask::Forget);
        Ok(p)
    }

    /// Test the noisiest groups; the rest takes the dearest value found.
    fn test(&mut self, b: &mut dyn Bench) -> Result<(), String> {
        let all: Vec<Stretch> = self.parts.iter().map(|p| p.stretch.clone()).collect();
        // of each stretch the frames that show something, the noisiest first
        let mut seen: Vec<Vec<(f32, i32)>> = Vec::new();
        for (s, frames) in all.iter().zip(scouts(&self.rows, &all)) {
            let mut mine = Vec::new();
            for f in frames {
                // a black one says nothing, a frame a little later takes its place
                for f in (0..4).map(|k| f + k * (self.film.fps / 4.0).ceil() as i32).filter(|f| s.has(*f)) {
                    if self.by_hand(f) {
                        continue;
                    }
                    match b.ask(&Ask::Scout(f))? {
                        Got::Scout(Some(v)) => {
                            mine.push((v, f));
                            break;
                        }
                        Got::Scout(None) => self.black.push(f),
                        o => return Err(odd(&o)),
                    }
                }
            }
            mine.sort_by(|a: &(f32, i32), b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            seen.push(mine);
        }
        let groups = groups(&all, &seen.iter().map(|s| s.first().map(|s| s.0)).collect::<Vec<_>>());
        let mut dearest: Option<Set> = None;
        let most = tests(self.rows.len()).min(groups.len());
        for (k, g) in groups.iter().enumerate().take(most) {
            b.says(&format!("stretch {} of {most}", k + 1));
            if self.spent > self.allowed {
                self.early = true;
                break;
            }
            // the noisiest frame may show too little to be judged: then the next one
            let mut told = None;
            for (who, frame) in g.iter().flat_map(|i| seen[*i].iter().map(move |s| (*i, s.1))).take(4) {
                // one bad minute must not decide over hours: the same test once more
                let t = self.moment(b, frame).or_else(|_| {
                    let _ = b.ask(&Ask::Forget);
                    self.moment(b, frame)
                })?;
                if self.allowed == f64::MAX {
                    let plain = self.model.secs(&Set::plain(), self.wanted(frame));
                    self.allowed = 2.0 * plain * (1.5 * tests(self.rows.len()) as f64 + 1.3 * checks(self.rows.len()) as f64);
                }
                if let Some(t) = t {
                    told = Some((who, frame, t));
                    break;
                }
                self.blank.push(frame);
            }
            let Some((who, frame, t)) = told else { continue };
            dearest = Some(dearest.map_or(t.set, |d| d.dearer(&t.set)));
            let (name, model) = (self.parts[who].name.clone(), Some(self.model));
            for i in g {
                let first = *i == who;
                let p = &mut self.parts[*i];
                (p.set, p.light, p.model) = (t.set, t.light, model);
                p.like = (!first).then(|| name.clone());
                if first {
                    (p.seen, p.not, p.moment) = (Some(Noted { seen: t.seen.seen, by: t.seen.by.word().into(), frame }), t.not.clone(), Some(frame));
                }
            }
        }
        if dearest.is_none() && !self.blank.is_empty() {
            return Err("no frame shows enough".into());
        }
        for p in self.parts.iter_mut().filter(|p| p.seen.is_none() && p.like.is_none()) {
            p.set = dearest.unwrap_or_default();
        }
        Ok(())
    }

    /// Does a hand name the samples of this frame?
    fn by_hand(&self, frame: i32) -> bool {
        self.hand.iter().any(|h| (h[0]..=h[1]).contains(&frame))
    }

    /// Is there a frame in it that Kiln decides about?
    fn free(&self, s: &Stretch) -> bool {
        self.rows.iter().any(|r| s.has(r.frame) && !self.by_hand(r.frame))
    }

    /// Poses that plain takes for this frame; for one that an edit leaves out, those of the frame before.
    fn wanted(&self, frame: i32) -> u32 {
        let next = self.rows.partition_point(|r| r.frame <= frame);
        self.rows[next.saturating_sub(1)].poses
    }

    fn drawn(&self, frame: i32, set: &Set) -> u32 {
        poses(set.spp(), self.wanted(frame), set.get("poses"))
    }

    /// The sum of a trace.
    fn trace(&mut self, b: &mut dyn Bench, frame: i32, set: Set, seed: u32, area: &[Rect]) -> Result<(usize, Secs), String> {
        // seeds of tests never meet those of the film
        self.sum(b.ask(&Ask::Trace { frame, set, seed: seed | 1 << 31, area })?)
    }

    fn sum(&mut self, g: Got) -> Result<(usize, Secs), String> {
        match g {
            Got::Sum(n, t) => {
                self.spent += t.wall;
                Ok((n, t))
            }
            o => Err(odd(&o)),
        }
    }

    fn view(&mut self, b: &mut dyn Bench, frame: i32, ground: usize, add: &[usize], with_ground: bool, area: &[Rect]) -> Result<View, String> {
        let (v, t) = b.view(Shot { frame, ground, add, with_ground }, area)?;
        self.spent += t.wall;
        Ok(v)
    }

    /// The lowest count of samples that passes against plain, at one frame. Nothing: it shows too little to be judged.
    fn moment(&mut self, b: &mut dyn Bench, frame: i32) -> Result<Option<Tested>, String> {
        let plain = Set::plain();
        let spp = |n: u32| plain.with("spp", n as f32);
        let mut part = 0;
        let mut seed = |side: usize| {
            part += 1;
            (side as u32) << 8 | part
        };
        // both sides everywhere, with few samples and plain's poses
        let mut ground = [0; 2];
        let mut wholes = [Secs::default(); 2];
        for side in 0..2 {
            (ground[side], wholes[side]) = self.trace(b, frame, spp(8), seed(side), &[])?;
        }
        let (noise, finish) = b.noise(frame, ground)?;
        self.spent += 2.0 * finish.wall;
        self.model = Model::of(&wholes, 8, self.drawn(frame, &spp(8)), finish);
        let (fine, _) = map(b, frame, ground[0])?;
        let area = choose(self.film.size, &noise, &noise, &fine, self.key ^ frame as u64, None);
        let shares = shares(self.film.size, &noise, &area);
        if area.is_empty() {
            return Err("the picture is too small to be tested".into());
        }
        let mut few = Vec::new();
        for g in ground {
            few.push(self.view(b, frame, g, &[], true, &area)?);
        }
        let mut more = [[0; 2]; 2];
        for (k, n) in [16, 40].into_iter().enumerate() {
            for (side, more) in more.iter_mut().enumerate() {
                more[k] = self.trace(b, frame, spp(n), seed(side), &area)?.0;
            }
        }
        let (mut some, mut all) = (Vec::new(), Vec::new());
        for side in 0..2 {
            some.push(self.view(b, frame, ground[side], &more[side][..1], true, &area)?);
            all.push(self.view(b, frame, ground[side], &more[side], true, &area)?);
        }
        let judge = |v: &[View]| Numbers::of(&[&v[0], &v[1]], &[&all[0], &all[1]], &shares);
        let (n8, n24) = (judge(&few), judge(&some));
        let n64 = n24.plain();
        if !n64.seen().known {
            let _ = b.ask(&Ask::Forget);
            return Ok(None);
        }
        let told = |n: u32| if n <= 24 { n8.at(8, &n24, 24, n) } else { n24.at(24, &n64, 64, n) };

        let mut fails = 0;
        let mut below: Option<(u32, f64, String)> = None;
        // what is refused must not read like the 1.0 that is allowed
        let note = |n: u32, s: &Seen| Some((n, if s.seen > PASS { (10.0 * s.seen).ceil() / 10.0 } else { s.seen }, s.by.word().to_string()));
        for n in counts() {
            let guess = told(n).seen();
            if n < 64 && guess.seen > PASS {
                below = note(n, &guess);
                continue;
            }
            if n == 64 || fails == 2 {
                break;
            }
            // judged for real, drawn as the film would draw it
            let numbers = match n {
                8 => n8.clone(),
                _ => {
                    let mut v = Vec::new();
                    for side in 0..2 {
                        let s = if n == 16 { more[side][0] } else { self.trace(b, frame, spp(n), seed(side), &area)?.0 };
                        v.push(self.view(b, frame, ground[side], &[s], false, &area)?);
                    }
                    judge(&v)
                }
            };
            let s = numbers.seen();
            if s.known && s.seen <= PASS {
                let _ = b.ask(&Ask::Forget);
                return Ok(Some(Tested { set: spp(n), seen: s, not: below, light: numbers.light() }));
            }
            below = note(n, &s);
            fails += 1;
        }
        let _ = b.ask(&Ask::Forget);
        Ok(Some(Tested { set: plain, seen: n64.seen(), not: below, light: 0.0 }))
    }

    /// Who is checked how often: one frame each, a second one where a frame has fewer poses than plain's; the longest way in
    /// the open shutter first, then the longest stretches. None for those that are `done`, and none where a hand rules.
    fn share_checks(&mut self, done: &[bool]) {
        let fewer: Vec<bool> = self.parts.iter().map(|p| self.fewer(p)).collect();
        let frames: Vec<usize> = self.parts.iter().map(|p| self.rows.iter().filter(|r| p.stretch.has(r.frame)).count()).collect();
        let wants = |i: &usize| self.parts[*i].set != Set::plain() && done.get(*i) != Some(&true) && self.free(&self.parts[*i].stretch);
        let open = |p: &Part| self.rows.iter().filter(|r| p.stretch.has(r.frame)).map(|r| r.open).fold(0.0, f32::max);
        let way: Vec<f32> = self.parts.iter().map(open).collect();
        let mut order: Vec<usize> = (0..self.parts.len()).filter(wants).collect();
        order.sort_by(|a, b| {
            let first = |i: usize| if fewer[i] { way[i] } else { 0.0 };
            first(*b).total_cmp(&first(*a)).then(frames[*b].cmp(&frames[*a])).then(a.cmp(b))
        });
        let mut left = checks(self.rows.len());
        for second in [false, true] {
            for i in order.iter().copied().filter(|i| !second || fewer[*i]) {
                if left > 0 {
                    self.parts[i].due += 1;
                    left -= 1;
                }
            }
        }
    }

    /// Is a frame drawn with fewer poses than plain would be?
    fn fewer(&self, p: &Part) -> bool {
        self.rows.iter().any(|r| p.stretch.has(r.frame) && self.drawn(r.frame, &p.set) < self.drawn(r.frame, &Set::plain()))
    }

    /// Is something to be checked before this stretch is drawn?
    pub fn due(&self, part: usize) -> bool {
        self.parts[part].due > 0
    }

    /// This stretch is drawn without a check: pictures of it are there already.
    pub fn leave(&mut self, part: usize) {
        self.parts[part].due = 0;
    }

    /// Compare frames of a stretch with plain, before it is drawn. Not passed: dearer; twice not passed: plain. After an error
    /// the stretch keeps its setting, unless nothing of it was ever compared: then it is plain too. What was found before the
    /// error counts.
    pub fn check(&mut self, b: &mut dyn Bench, part: usize) -> (Vec<Found>, Result<(), String>) {
        // a neighbour may have raised all of it: compared is what is drawn
        let least = self.runs().into_iter().filter(|r| r.of == part).map(|r| r.set).min_by_key(Set::spp);
        let p = &mut self.parts[part];
        if let Some(s) = least.map(|s| s.dearer(&p.set)).filter(|s| *s != p.set) {
            (p.set, p.old) = (s, false);
        }
        let was = self.parts[part].set;
        let mut out = Vec::new();
        let r = self.checked(b, part, &mut out);
        let p = &mut self.parts[part];
        p.due = 0;
        if r.is_err() && p.seen.is_none() && p.like.is_none() && p.checks.is_empty() {
            p.set = Set::plain();
        }
        if self.parts[part].set != was {
            self.had = until(std::mem::take(&mut self.had), self.drawn);
        }
        (out, r)
    }

    fn checked(&mut self, b: &mut dyn Bench, part: usize, out: &mut Vec<Found>) -> Result<(), String> {
        let (mut tried, mut again): (u64, Option<i32>) = (0, None);
        while self.parts[part].due > 0 && self.parts[part].set != Set::plain() {
            let was = self.parts[part].set;
            let picked = again.take().or_else(|| self.pick(part, &mut tried));
            let Some(frame) = picked else { break };
            b.says(&format!("check of f{frame}"));
            let (s, light) = self.compare(b, frame, was).or_else(|_| {
                let _ = b.ask(&Ask::Forget);
                self.compare(b, frame, was)
            }).inspect_err(|_| {
                let p = &self.parts[part];
                self.guessed |= p.seen.is_none() && p.like.is_none() && p.checks.is_empty();
            })?;
            let _ = b.ask(&Ask::Forget);
            // black, or white: look elsewhere
            if !s.known {
                self.blank.push(frame);
                continue;
            }
            let (kind, up) = (self.kind.clone(), self.dearer(frame, was, s.by));
            let p = &mut self.parts[part];
            p.checks.push(Check { frame, seen: s.seen, on: kind });
            p.due -= 1;
            if s.seen > PASS {
                p.fails += 1;
                p.set = if p.fails == 2 { Set::plain() } else { up };
                // what a test said was about the samples that have just failed
                (p.seen, p.like) = (None, None);
                if p.set.spp() > was.spp() {
                    p.not = Some((was.spp(), s.seen, s.by.word().into()));
                }
                // the same frame must pass now, and one more
                let p = &mut self.parts[part];
                p.due = 2;
                again = Some(frame);
            } else {
                p.light = light;
                if p.old && s.seen < DEAR && p.fails == 0 && counts().any(|n| n < was.spp()) {
                    p.old = false;
                    let t = self.moment(b, frame).inspect_err(|_| _ = b.ask(&Ask::Forget));
                    let p = &mut self.parts[part];
                    // without an answer it stays with what has just passed
                    if let Some(t) = t.ok().flatten().filter(|t| t.set != was) {
                        (p.set, p.light, p.not, p.moment) = (t.set, t.light, t.not, Some(frame));
                        p.seen = Some(Noted { seen: t.seen.seen, by: t.seen.by.word().into(), frame });
                        p.due = 1;
                    }
                }
            }
            self.parts[part].model = Some(self.model);
            out.push(Found { frame, seen: s.seen, by: s.by, was, now: self.parts[part].set });
        }
        // nothing of the film could be compared: as after an error
        let (p, bare) = (&self.parts[part], |p: &Part| p.seen.is_none() && p.like.is_none() && p.checks.is_empty());
        if p.due > 0 && p.set != Set::plain() && self.parts.iter().all(bare) {
            return Err("no frame shows enough".into());
        }
        Ok(())
    }

    /// One value up; when the poses were too few, more of them. A frame with as many as plain cannot have too few.
    fn dearer(&self, frame: i32, was: Set, by: Harm) -> Set {
        let wide = |s: Set| s.with("poses", s.get("poses").max(1.5));
        if by == Harm::Steps && was.get("poses") < 1.5 && self.drawn(frame, &was) < self.drawn(frame, &Set::plain()) {
            return wide(was);
        }
        let up = counts().find(|n| *n > was.spp()).unwrap_or(64);
        let new = was.with("spp", up as f32);
        // never fewer poses than what failed
        if self.drawn(frame, &new) < self.drawn(frame, &was) { wide(new) } else { new }
    }

    /// The next frame to check: the one with the longest way in the open shutter where poses are saved, then by chance, away
    /// from the frame that was tested. Not a black one; at most 5 tries.
    fn pick(&self, part: usize, tried: &mut u64) -> Option<i32> {
        let p = &self.parts[part];
        let free = |f: &i32| !self.by_hand(*f) && !self.black.contains(f) && !self.blank.contains(f);
        let good = |f: &i32| free(f) && !p.checks.iter().any(|c| c.frame == *f && c.on == self.kind);
        let rows = || self.rows.iter().filter(|r| p.stretch.has(r.frame));
        if *tried == 0 && self.fewer(p) {
            *tried += 1;
            let far = rows().map(|r| (r.open, r.frame)).reduce(|a, b| if b.0 > a.0 { b } else { a }).map(|r| r.1).filter(good);
            if far.is_some() {
                return far;
            }
        }
        let frames: Vec<i32> = rows().map(|r| r.frame).collect();
        let second = self.film.fps.ceil() as i32;
        let away = |f: &i32| p.moment.is_none_or(|m| (m - f).abs() >= second) || frames.len() < 4 * second as usize;
        let free: Vec<i32> = frames.iter().copied().filter(|f| good(f) && away(f)).collect();
        if free.is_empty() || *tried > 5 {
            return None;
        }
        *tried += 1;
        Some(free[(crate::dice(self.key ^ (part as u64) << 32, *tried) % free.len() as u64) as usize])
    }

    /// A frame of the film as it will be drawn, against plain.
    fn compare(&mut self, b: &mut dyn Bench, frame: i32, set: Set) -> Result<(Seen, f64), String> {
        let (film, t) = self.sum(b.ask(&Ask::Film { frame, set })?)?;
        let (fine, way) = map(b, frame, film)?;
        // a quick second picture tells where noise is, as in a test
        let few = Set::plain().with("spp", 8.0);
        let (quick, q) = self.trace(b, frame, few, 0x300, &[])?;
        let (noise, finish) = b.noise(frame, [film, quick])?;
        self.spent += 2.0 * finish.wall;
        if self.model == Model::default() {
            // no test has told the seconds yet
            self.model = Model::of(&[q], 8, self.drawn(frame, &few), finish);
        }
        // the first picture of a program takes longer than the others will, the second one does not
        let rest = (t.wall - t.trace).min(q.wall - q.trace + finish.wall);
        self.model.learn(&set, self.wanted(frame), Secs { wall: t.trace + rest, ..t });
        let second = if way.iter().any(|w| *w > 0.0) { &way } else { &noise };
        let area = choose(self.film.size, &noise, second, &fine, self.key ^ frame as u64, None);
        if area.is_empty() {
            return Err("the picture is too small to be tested".into());
        }
        let shares = shares(self.film.size, &noise, &area);
        let mut cand = vec![self.view(b, frame, film, &[], true, &area)?];
        let mut plain = Vec::new();
        let weigh = |c: &[View], p: &[View]| {
            let n = Numbers::of(&c.iter().collect::<Vec<_>>(), &p.iter().collect::<Vec<_>>(), &shares);
            (n.seen(), n.light())
        };
        // the film's frame is the first side of the cheap way
        for side in 0..3 {
            if side > 0 {
                let (s, _) = self.trace(b, frame, set, 0x100 + side, &area)?;
                cand.push(self.view(b, frame, film, &[s], false, &area)?);
            }
            let (s, _) = self.trace(b, frame, Set::plain(), 0x200 + side, &area)?;
            plain.push(self.view(b, frame, film, &[s], false, &area)?);
            if side == 1 {
                let (s, light) = weigh(&cand, &plain);
                // between the two it is too near to tell without a third side of each
                if !s.known || s.seen <= PASS || s.seen > FAIL {
                    return Ok((s, light));
                }
            }
        }
        let (mut s, light) = weigh(&cand, &plain);
        if s.seen <= THIRD {
            s.seen = s.seen.min(PASS);
        }
        Ok((s, light))
    }

    /// Frames before this one are drawn: their settings stay.
    pub fn drawn_to(&mut self, frame: i32) {
        if self.had.last().is_none_or(|r| r.frames[1] + 1 < frame) {
            self.had = until(self.runs(), frame);
        }
        self.drawn = self.drawn.max(frame);
    }

    /// The settings of the film, frame by frame.
    pub fn runs(&self) -> Vec<steps::Run> {
        // one that became plain is as bright as plain, whatever its test said of fewer samples
        let light = |p: &Part| if p.set == Set::plain() { 0.0 } else { p.light };
        let want: Vec<Want> = self.parts.iter().map(|p| Want { stretch: &p.stretch, set: p.set, light: light(p) }).collect();
        let mut out = self.had.clone();
        let from = out.last().map_or(i32::MIN, |r| r.frames[1] + 1);
        for r in steps::plan(&want, &self.rows, &self.black, self.film.fps).into_iter().filter(|r| r.frames[1] >= from) {
            match out.last_mut().filter(|o| (o.of, o.set) == (r.of, r.set)) {
                Some(o) => o.frames[1] = r.frames[1],
                None => out.push(Run { frames: [r.frames[0].max(from), r.frames[1]], ..r }),
            }
        }
        out
    }

    /// Seconds of these frames, each drawn with what `set` says for it.
    pub fn takes(&self, frames: &[i32], set: &dyn Fn(i32) -> Set) -> f64 {
        frames.iter().map(|f| self.model_at(*f).secs(&set(*f), self.wanted(*f))).sum()
    }

    /// Mean seconds of a frame of these frames.
    pub fn secs(&self, frames: [i32; 2], set: &Set) -> f64 {
        let of: Vec<f64> = self.rows.iter().filter(|r| (frames[0]..=frames[1]).contains(&r.frame)).map(|r| self.model_at(r.frame).secs(set, r.poses)).collect();
        of.iter().sum::<f64>() / of.len().max(1) as f64
    }

    /// What was measured in the stretch that has this frame, or else in the last one that was tested.
    fn model_at(&self, frame: i32) -> Model {
        self.parts.iter().find(|p| p.stretch.has(frame)).and_then(|p| p.model).unwrap_or(self.model)
    }

    /// The seconds in a result `old` of this very machine and program.
    pub fn timed(&mut self, old: &Block) {
        let Some(model) = Model::read(&old.machine) else { return };
        self.model = model;
        for i in 0..self.parts.len() {
            let Some(l) = old.lines.iter().find(|l| l.name == self.parts[i].name) else { continue };
            self.parts[i].model = None;
            let off = l.secs / self.secs(l.frames, &l.set);
            self.parts[i].model = (off.is_finite() && off > 0.0).then(|| model.times(off));
        }
    }

    /// The result as it is written down.
    pub fn block(&self, machine: &str) -> Block {
        let mut lines: Vec<Line> = Vec::new();
        // frames that an edit leaves out stand in no line: nobody has looked at them
        let far = far(&self.rows.iter().map(|r| r.frame).collect::<Vec<_>>(), self.film.fps);
        let mut runs: Vec<Run> = Vec::new();
        for r in self.runs() {
            let mut own = false;
            for f in self.rows.iter().map(|row| row.frame).filter(|f| (r.frames[0]..=r.frames[1]).contains(f)) {
                match runs.last_mut().filter(|o| own && f - o.frames[1] <= far) {
                    Some(o) => o.frames[1] = f,
                    None => runs.push(Run { frames: [f, f], ..r }),
                }
                own = true;
            }
        }
        // the run with the stretch's own setting carries its name and its story
        runs.sort_by_key(|r| (r.of, r.set != self.parts[r.of].set, r.frames[0]));
        let mut nth = 0;
        for (i, r) in runs.iter().enumerate() {
            let p = &self.parts[r.of];
            nth = if i > 0 && runs[i - 1].of == r.of { nth + 1 } else { 1 };
            let line = Line { name: p.name.clone(), frames: r.frames, set: r.set, secs: self.secs(r.frames, &r.set), ..Line::default() };
            lines.push(if nth == 1 {
                Line { seen: p.seen.clone(), not: p.not.clone(), like: p.like.clone(), checks: p.checks.clone(), ..line }
            } else {
                Line { name: format!("{}{nth}", p.name), like: Some(p.name.clone()), ..line }
            });
        }
        lines.sort_by_key(|l| l.frames[0]);
        let all = [self.rows[0].frame, self.rows[self.rows.len() - 1].frame];
        Block {
            frames: all, size: self.film.size, fps: self.film.fps, key: self.key, cam: String::new(), played: Default::default(), early: self.early, plain_secs: self.secs(all, &Set::plain()),
            lines, machine: format!("{machine} {}", self.model.text()),
        }
    }

    /// The result `old` for exactly these files, of which only some frames are drawn now, with what their checks said. A stretch that
    /// a check made dearer is dearer in all its frames: a larger step to the next one is better than samples that are known to
    /// fail. Nothing when `old` is about other stretches.
    pub fn onto(&self, old: &Block) -> Option<Block> {
        let mut out = old.clone();
        for p in &self.parts {
            let own = old.lines.iter().find(|l| l.name == p.name)?;
            let mine = |l: &Line| l.name == own.name || l.step_of(own);
            let mut frames = self.rows.iter().map(|r| r.frame).filter(|f| p.stretch.has(*f));
            if p.set.dearer(&own.set) != p.set || !frames.all(|f| old.at(f).is_some_and(mine)) {
                return None;
            }
            for l in out.lines.iter_mut().filter(|l| mine(l)) {
                let set = l.set.dearer(&p.set);
                if set != l.set {
                    let times = self.secs(p.stretch.frames, &set) / self.secs(p.stretch.frames, &l.set);
                    (l.set, l.secs) = (set, if times.is_finite() { l.secs * times } else { l.secs });
                }
                if l.name == p.name {
                    (l.seen, l.not, l.like, l.checks) = (p.seen.clone(), p.not.clone(), p.like.clone(), p.checks.clone());
                }
            }
        }
        Some(out)
    }
}

/// What `runs` say of the frames before `end`.
fn until(mut runs: Vec<Run>, end: i32) -> Vec<Run> {
    runs.retain(|r| r.frames[0] < end);
    if let Some(r) = runs.last_mut() {
        r.frames[1] = r.frames[1].min(end - 1);
    }
    runs
}

/// Fine contrast and way.
fn map(b: &mut dyn Bench, frame: i32, sum: usize) -> Result<(Vec<f32>, Vec<f32>), String> {
    match b.ask(&Ask::Map { frame, sum })? {
        Got::Map { fine, way } => Ok((fine, way)),
        o => Err(odd(&o)),
    }
}

//! `film.tune`: the result as text beside the scene. Goes into git with it; a block that was changed by hand is not used.
//!
//! ```text
//! kiln-tune 2 film.kiln
//! # Kiln's notebook; not read after a change by hand. To overrule: kiln edit 'film.kiln' 'tune B spp=24', or put a line up to its first | into the scene
//! film frames=1..1740 1920x1080 60fps scene=8c1f3a92d04be771 cam=Close sum=5d20b7c1
//! plain spp=64 | about 14 s
//! tune A frames=1..412 spp=12 | 3.9 s | seen 0.8 grain f233 | not spp=8: 1.2 grain | check f388 0.9 f71 0.7 vulkan
//! tune B frames=413..790 spp=24 | 6.2 s | as A
//! machine rtx3050-vulkan build=n60 k=0.189 a=0.0138 f=0.33 d=0.47
//! ```
//! What stands before the first `|` of a `tune` line can be pasted into the scene. A film that was drawn brighter than the scene
//! says, or that an edit plays faster, has that in its head after the key: `exposure=+4 speed=2`.
use crate::knobs::Set;
use crate::time::short;
use crate::TUNE_VERSION;
use std::fmt::Write as _;
use std::path::Path;

/// So many results are kept in one file.
const KEEP: usize = 8;

/// How a number was found: 1 = at the limit; the word of what is seen first; the frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Seen {
    pub seen: f64,
    pub by: String,
    pub frame: i32,
}

/// A frame of the film that was compared with plain on one kind of card.
#[derive(Clone, Debug, PartialEq)]
pub struct Check {
    pub frame: i32,
    pub seen: f64,
    pub on: String,
}

/// One `tune` line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Line {
    pub name: String,
    pub frames: [i32; 2],
    pub set: Set,
    pub secs: f64,
    pub seen: Option<Seen>,
    /// The next cheaper samples and why they were not taken.
    pub not: Option<(u32, f64, String)>,
    /// Not tested itself but like this one.
    pub like: Option<String>,
    pub checks: Vec<Check>,
}

/// What a render changes of the scene as it was written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Played {
    /// Stops brighter: the exposure that was measured for it.
    pub stops: f64,
    /// So many times as fast, in an edit: more of it goes by while the shutter is open, or less.
    pub speed: f64,
}

impl Default for Played {
    fn default() -> Played {
        Played { stops: 0.0, speed: 1.0 }
    }
}

impl Played {
    /// Near enough for one result to serve both.
    pub fn like(&self, o: &Played) -> bool {
        (self.stops - o.stops).abs() <= 0.25 && (self.speed - o.speed).abs() <= 0.01 * self.speed.max(o.speed)
    }

    /// ` exposure=+4 speed=2`; nothing for the scene as it is.
    pub fn text(&self) -> String {
        let stops = if self.stops == 0.0 { String::new() } else { format!(" exposure={:+}", self.stops) };
        let speed = if self.speed == 1.0 { String::new() } else { format!(" speed={}", self.speed) };
        stops + &speed
    }
}

/// One film: size and frames.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    pub frames: [i32; 2],
    pub size: [u32; 2],
    pub fps: f64,
    /// Of the scene and all its files.
    pub key: u64,
    /// The camera that a call or the strip of an edit names; empty: as the scene says.
    pub cam: String,
    pub played: Played,
    /// The tests were cut short.
    pub early: bool,
    pub plain_secs: f64,
    pub lines: Vec<Line>,
    /// Name, build and constants of the machine that tested.
    pub machine: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notebook {
    pub film: String,
    pub blocks: Vec<Block>,
    /// Blocks that were changed by hand, or are of another version.
    pub unread: usize,
    /// It was written with other limits ([`TUNE_VERSION`]): nobody changed it.
    pub old: bool,
}

impl Notebook {
    /// An empty one when there is no file.
    pub fn read(path: &Path) -> std::io::Result<Notebook> {
        match std::fs::read_to_string(path) {
            Ok(s) => Ok(Notebook::parse(&s)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Notebook::default()),
            Err(e) => Err(e),
        }
    }

    pub fn parse(text: &str) -> Notebook {
        let mut out = Notebook::default();
        let mut lines = text.lines().filter(|l| !l.trim().is_empty() && !l.starts_with('#')).peekable();
        let version = lines.next_if(|l| l.starts_with("kiln-tune ")).and_then(|l| {
            let (v, film) = l["kiln-tune ".len()..].split_once(' ')?;
            out.film = film.to_string();
            v.parse::<u32>().ok()
        });
        out.old = version.is_some_and(|v| v != TUNE_VERSION);
        while let Some(head) = lines.next() {
            let mut block = vec![head];
            while let Some(l) = lines.next_if(|l| !l.starts_with("film ")) {
                block.push(l);
            }
            match Block::parse(&block).filter(|_| version == Some(TUNE_VERSION)) {
                Some(b) => out.blocks.push(b),
                None => out.unread += 1,
            }
        }
        out
    }

    pub fn text(&self) -> String {
        let film = &self.film;
        let how = format!("kiln edit '{film}' 'tune B spp=24', or put a line up to its first | into the scene");
        let mut s = format!("kiln-tune {TUNE_VERSION} {film}\n# Kiln's notebook; not read after a change by hand. To overrule: {how}\n");
        // as many for each camera and size: all lenses of one film stand here
        let later = |i: usize| self.blocks[i + 1..].iter().filter(|o| (o.size, &o.cam) == (self.blocks[i].size, &self.blocks[i].cam)).count();
        (0..self.blocks.len()).filter(|i| later(*i) < KEEP).for_each(|i| s += &self.blocks[i].text());
        s
    }

    /// A result for all these frames, seen through `cam`: one for exactly these files, played like this, comes first, of those the
    /// one that begins and ends with them (a film that was stopped goes on with it), then the newest.
    pub fn known(&self, frames: &[i32], size: [u32; 2], key: u64, cam: &str, played: &Played) -> Option<&Block> {
        let ends = [*frames.first()?, *frames.last()?];
        let mine = self.blocks.iter().filter(|b| b.size == size && b.cam == cam && frames.iter().all(|f| b.at(*f).is_some()));
        // the last of the best
        mine.max_by_key(|b| (b.is(key, played), b.is(key, played) && b.frames == ends))
    }

    /// What to draw a frame with, for programs that keep their own films.
    pub fn at(&self, frame: i32, size: [u32; 2]) -> Option<Set> {
        let mine = self.blocks.iter().rev().filter(|b| b.size == size && b.cam.is_empty() && b.played.speed == 1.0);
        mine.filter_map(|b| b.at(frame)).map(|l| l.set).next()
    }

    /// Put a result in; one for the same frames, size and camera that was played like this goes.
    pub fn put(&mut self, b: Block) {
        self.blocks.retain(|o| (o.frames, o.size, &o.cam) != (b.frames, b.size, &b.cam) || !o.played.like(&b.played));
        self.blocks.push(b);
    }
}

impl Block {
    /// Is it of exactly these files, played like this?
    pub fn is(&self, key: u64, played: &Played) -> bool {
        self.key == key && self.played.like(played)
    }

    pub fn at(&self, frame: i32) -> Option<&Line> {
        self.lines.iter().find(|l| (l.frames[0]..=l.frames[1]).contains(&frame))
    }

    pub fn text(&self) -> String {
        let early = if self.early { " stopped early" } else { "" };
        let cam = if self.cam.is_empty() { String::new() } else { format!(" cam={}", self.cam) };
        let played = self.played.text();
        let head = format!("film frames={}..{} {}x{} {}fps scene={:016x}{played}{early}{cam}", self.frames[0], self.frames[1], self.size[0], self.size[1], self.fps, self.key);
        let mut s = format!("plain {} | about {} s\n", Set::plain().text(), short(self.plain_secs));
        self.lines.iter().for_each(|l| s += &(l.text() + "\n"));
        let _ = writeln!(s, "machine {}", self.machine);
        format!("{head} sum={:08x}\n{s}", sum(&head, &s))
    }

    fn parse(lines: &[&str]) -> Option<Block> {
        let (head, said) = lines[0].rsplit_once(" sum=")?;
        let body: String = lines[1..].iter().map(|l| format!("{l}\n")).collect();
        if u32::from_str_radix(said, 16).ok()? != sum(head, &body) {
            return None;
        }
        // last, for the name of a camera may be several words
        let (head, cam) = head.split_once(" cam=").unwrap_or((head, ""));
        let mut b = Block { early: head.ends_with(" stopped early"), cam: cam.to_string(), ..Block::default() };
        let mut words = head.strip_prefix("film ")?.split(' ');
        b.frames = range(words.next()?.strip_prefix("frames=")?)?;
        let (w, h) = words.next()?.split_once('x')?;
        b.size = [w.parse().ok()?, h.parse().ok()?];
        b.fps = words.next()?.strip_suffix("fps")?.parse().ok()?;
        b.key = u64::from_str_radix(words.next()?.strip_prefix("scene=")?, 16).ok()?;
        for w in words {
            match w.split_once('=') {
                Some(("exposure", v)) => b.played.stops = v.parse().ok()?,
                Some(("speed", v)) => b.played.speed = v.parse().ok()?,
                _ => {}
            }
        }
        for l in &lines[1..] {
            if let Some(l) = l.strip_prefix("tune ") {
                b.lines.push(Line::parse(l)?);
            } else if let Some(l) = l.strip_prefix("machine ") {
                b.machine = l.to_string();
            } else {
                b.plain_secs = l.strip_prefix("plain ")?.split_once(" | about ")?.1.strip_suffix(" s")?.parse().ok()?;
            }
        }
        Some(b)
    }
}

impl Line {
    /// Is this a step into `o` or out of it, B2 beside B?
    pub fn step_of(&self, o: &Line) -> bool {
        self.like.as_ref() == Some(&o.name) && self.name.strip_prefix(o.name.as_str()).is_some_and(|n| n.parse::<u32>().is_ok())
    }

    pub fn text(&self) -> String {
        let mut s = format!("tune {} frames={}..{} {} | {} s", self.name, self.frames[0], self.frames[1], self.set.text(), short(self.secs));
        if let Some(l) = &self.like {
            let _ = write!(s, " | as {l}");
        }
        if let Some(e) = &self.seen {
            let _ = write!(s, " | seen {:.1} {} f{}", e.seen, e.by, e.frame);
        }
        if let Some((spp, seen, by)) = &self.not {
            let _ = write!(s, " | not spp={spp}: {seen:.1} {by}");
        }
        // one part for each kind of card
        let mut kinds: Vec<&str> = Vec::new();
        self.checks.iter().for_each(|c| if !kinds.contains(&c.on.as_str()) { kinds.push(&c.on) });
        for kind in kinds {
            s += " | check";
            self.checks.iter().filter(|c| c.on == kind).for_each(|c| { let _ = write!(s, " f{} {:.1}", c.frame, c.seen); });
            let _ = write!(s, " {kind}");
        }
        s
    }

    fn parse(l: &str) -> Option<Line> {
        let mut parts = l.split(" | ");
        let mut words = parts.next()?.split(' ');
        let mut out = Line { name: words.next()?.to_string(), frames: range(words.next()?.strip_prefix("frames=")?)?, ..Line::default() };
        for w in words {
            let (k, v) = w.split_once('=')?;
            out.set = out.set.read(k, v).ok()?;
        }
        for p in parts {
            let w: Vec<&str> = p.split(' ').collect();
            match w[..] {
                [secs, "s"] => out.secs = secs.parse().ok()?,
                ["as", name] => out.like = Some(name.to_string()),
                ["seen", n, by, f] => out.seen = Some(Seen { seen: n.parse().ok()?, by: by.to_string(), frame: frame(f)? }),
                ["not", spp, n, by] => out.not = Some((spp.strip_prefix("spp=")?.strip_suffix(':')?.parse().ok()?, n.parse().ok()?, by.to_string())),
                ["check", ref pairs @ .., on] if pairs.len() % 2 == 0 => {
                    for c in pairs.as_chunks::<2>().0 {
                        out.checks.push(Check { frame: frame(c[0])?, seen: c[1].parse().ok()?, on: on.to_string() });
                    }
                }
                _ => return None,
            }
        }
        Some(out)
    }
}

fn frame(s: &str) -> Option<i32> {
    s.strip_prefix('f')?.parse().ok()
}

fn range(s: &str) -> Option<[i32; 2]> {
    let (a, b) = s.split_once("..")?;
    Some([a.parse().ok()?, b.parse().ok()?])
}

fn sum(head: &str, body: &str) -> u32 {
    let h = crate::hash(format!("{head}\n{body}").as_bytes());
    (h ^ (h >> 32)) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(frames: [i32; 2], size: [u32; 2]) -> Block {
        let line = |name: &str, frames, spp| Line { name: name.into(), frames, set: Set::plain().with("spp", spp), secs: 3.9, ..Line::default() };
        let check = |frame, seen, on: &str| Check { frame, seen, on: on.into() };
        let m = (frames[0] + frames[1]) / 2;
        let a = Line {
            seen: Some(Seen { seen: 0.8, by: "grain".into(), frame: 233 }),
            not: Some((8, 1.2, "grain".into())),
            checks: vec![check(388, 0.9, "vulkan"), check(71, 0.7, "vulkan"), check(388, 1.0, "metal")],
            ..line("A", [frames[0], m], 12.0)
        };
        let b = Line { like: Some("A".into()), set: Set::plain().with("spp", 24.0).with("poses", 1.5), ..line("B", [m + 1, frames[1]], 24.0) };
        let machine = "rtx3050-vulkan build=n60 k=0.189".into();
        let played = Played::default();
        Block { frames, size, fps: 60.0, key: 0x8c1f_3a92_d04b_e771, cam: String::new(), played, early: false, plain_secs: 14.0, lines: vec![a, b], machine }
    }

    fn book() -> Notebook {
        let played = Played { stops: 3.7, speed: 0.25 };
        let other = Block { early: true, fps: 23.976, cam: "Cam 2 = near".into(), played, ..block([0, 88], [960, 540]) };
        Notebook { film: "film.kiln".into(), blocks: vec![block([0, 899], [1920, 1080]), other], unread: 0, old: false }
    }

    #[test]
    fn out_and_in_is_the_same() {
        let (n, text) = (book(), book().text());
        assert!(text.contains("\ntune A frames=0..449 spp=12 | 3.9 s | seen 0.8 grain f233 | not spp=8: 1.2 grain | check f388 0.9 f71 0.7 vulkan | check f388 1.0 metal\n"), "{text}");
        assert!(text.contains("\ntune B frames=450..899 spp=24 poses=1.5 | 3.9 s | as A\n"), "{text}");
        // a command that works as it stands: the short line alone is an error in the file
        assert!(text.lines().nth(1).unwrap().contains(" kiln edit 'film.kiln' 'tune B spp=24', or "), "{text}");
        assert_eq!(Notebook::parse(&text), n);
        assert_eq!(Notebook::parse(&text).text(), text);
    }

    #[test]
    fn a_block_changed_by_hand_is_not_used() {
        let text = book().text();
        let changed = text.replacen("spp=12", "spp=16", 1);
        let n = Notebook::parse(&changed);
        assert_eq!((n.blocks.len(), n.unread, n.old), (1, 1, false));
        // each single character counts, but for those of the first two lines
        let start = text.find("film frames").unwrap();
        for i in (start..text.len()).step_by(7).filter(|i| text.as_bytes()[*i] != b'\n') {
            let mut b = text.clone().into_bytes();
            b[i] = if b[i] == b'0' { b'1' } else { b'0' };
            assert!(Notebook::parse(&String::from_utf8(b).unwrap()).unread > 0, "byte {i}");
        }
        let old = Notebook::parse(&text.replacen(&format!("kiln-tune {}", crate::TUNE_VERSION), "kiln-tune 0", 1));
        assert_eq!((old.unread, old.old), (2, true));
        assert_eq!(Notebook::parse("nothing of this kind\n").blocks.len(), 0);
        assert_eq!(Notebook::parse(""), Notebook::default());
    }

    #[test]
    fn frames_are_found_in_a_larger_block() {
        let mut n = book();
        let as_it_is = Played::default();
        let known = |n: &Notebook, a, z, key, cam: &str| n.known(&(a..=z).collect::<Vec<_>>(), [1920, 1080], key, cam, &as_it_is).map(|b| (b.key, b.frames[1]));
        assert_eq!((known(&n, 120, 149, 0, "").map(|b| b.1), known(&n, 800, 900, 0, "")), (Some(899), None));
        assert_eq!(n.at(500, [1920, 1080]).map(|s| s.text()), Some("spp=24 poses=1.5".into()));
        assert!(n.at(5, [1280, 720]).is_none());
        n.put(Block { key: 1, ..block([0, 899], [1920, 1080]) });
        assert_eq!((n.blocks.len(), known(&n, 1, 2, 0, "")), (2, Some((1, 899))));
        // the result for these very files goes before a newer one for others
        n.put(Block { key: 2, ..block([0, 100], [1920, 1080]) });
        assert_eq!([1, 2, 3].map(|k| known(&n, 1, 2, k, "").map(|b| b.0)), [Some(1), Some(2), Some(2)]);
        // and the one for these very frames before a newer one that holds them
        for z in [50, 200, 300] {
            n.put(Block { key: 4, ..block([0, z], [1920, 1080]) });
        }
        assert_eq!([50, 60].map(|z| known(&n, 0, z, 4, "")), [Some((4, 50)), Some((4, 300))]);
        // another camera sees another picture
        assert_eq!(known(&n, 0, 50, 4, "B"), None);
        n.put(Block { cam: "B".into(), ..block([0, 50], [1920, 1080]) });
        assert_eq!([known(&n, 0, 50, 4, ""), known(&n, 0, 50, 4, "B").map(|b| (4, b.1))], [Some((4, 50)); 2]);
        // the oldest go, but only those of the same size and camera
        let others = n.blocks.len();
        (0..20).for_each(|i| n.put(block([0, 1000 + i], [64, 64])));
        (0..20).for_each(|i| n.put(Block { cam: format!("Lens{i}"), ..block([0, 50], [64, 64]) }));
        let back = Notebook::parse(&n.text());
        assert_eq!((back.blocks.len(), known(&back, 0, 50, 4, "B").map(|b| b.1)), (others + KEEP + 20, Some(50)));
        assert_eq!((back.known(&[1019], [64, 64], 0, "", &as_it_is).is_some(), back.blocks.iter().filter(|b| b.cam.is_empty() && b.size == [64, 64]).map(|b| b.frames[1]).min()), (true, Some(1012)));
    }

    /// Drawn in another light, or played at another speed, it is another film of the same files.
    #[test]
    fn results_played_otherwise_stand_side_by_side() {
        let of = |stops, speed, plain_secs| Block { plain_secs, played: Played { stops, speed }, ..block([0, 99], [64, 64]) };
        let mut n = Notebook::default();
        [(0.0, 1.0, 1.0), (4.0, 1.0, 2.0), (0.0, 2.0, 3.0)].into_iter().for_each(|(s, v, t)| n.put(of(s, v, t)));
        let mut n = Notebook::parse(&n.text());
        let known = |n: &Notebook, stops, speed| n.known(&[5], [64, 64], 0x8c1f_3a92_d04b_e771, "", &Played { stops, speed }).map(|b| b.plain_secs);
        assert_eq!([known(&n, 0.0, 1.0), known(&n, 4.0, 1.0), known(&n, 0.0, 2.0)], [Some(1.0), Some(2.0), Some(3.0)]);
        // near enough: it takes the place of the one that was there
        n.put(of(4.2, 0.995, 4.0));
        assert_eq!((n.blocks.len(), known(&n, 4.0, 1.0)), (3, Some(4.0)));
        // nothing like it: the newest, to begin with
        assert_eq!(known(&n, -3.0, 1.0), Some(4.0));
        let text = n.text();
        assert!(text.contains(" exposure=+4.2 speed=0.995 sum=") && text.contains(" speed=2 sum="), "{text}");
    }

    /// The film of an edit that shows two parts of a scene says nothing of what lies between them.
    #[test]
    fn a_block_with_a_hole_serves_what_it_holds() {
        let mut n = Notebook::default();
        let whole = block([0, 300], [64, 64]);
        let mut parts = whole.clone();
        (parts.lines[0].frames, parts.lines[1].frames) = ([0, 50], [200, 300]);
        let known = |n: &Notebook, frames: &[i32]| n.known(frames, [64, 64], whole.key, "", &Played::default()).map(|b| b.lines[0].frames[1]);
        let (shown, all) = ((0..=50).chain(200..=300).collect::<Vec<_>>(), (0..=300).collect::<Vec<_>>());
        n.put(parts.clone());
        assert_eq!((known(&n, &shown), known(&n, &all), n.at(100, [64, 64])), (Some(50), None, None));
        // a longer film is known as well: it serves the whole scene
        n.put(block([0, 400], [64, 64]));
        n.put(parts);
        assert_eq!((known(&n, &shown), known(&n, &all), n.at(100, [64, 64]).is_some()), (Some(50), Some(200), true));
    }
}

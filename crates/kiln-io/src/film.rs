//! A long film on its way: the finished frames are kept in parts beside the output, so a film that was stopped, killed
//! or cut off by a power failure goes on where it was when the same render is asked for again.
//!
//! `renders/a.mp4` keeps its parts in `renders/.a.mp4.parts/`: `film.txt` (what is rendered, and a key over everything
//! the pictures depend on) and one MP4 per part, named after its first frame and its length. The output itself is only
//! written when all parts are there: an older `a.mp4` stays whole until then.
use std::fs::{File, OpenOptions, TryLockError};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// ffmpeg filter from RGB frames to the video everyone expects: BT.709, and the file says so. Without it ffmpeg turns HD
/// frames into BT.601 and does not say it; players take BT.709 for granted, and red comes out orange.
pub const TO_VIDEO: &str = "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p,\
     setparams=range=tv:color_primaries=bt709:color_trc=bt709:colorspace=bt709";

/// A part has at least so many frames (every part starts with a full picture, which costs file size) ...
pub const PART_FRAMES: usize = 12;
/// ... and at least this much render time: what a killed render loses at most, when a frame takes less than 5 s.
pub const PART_TIME: Duration = Duration::from_secs(60);

const HEAD: &str = "kiln film 1";
const NOTE: &str = "film.txt";

/// The parts of one film.
#[derive(Debug)]
pub struct Parts {
    dir: PathBuf,
    /// Locked as long as the film renders.
    note: File,
    /// File and frames, in order from the film's first frame.
    parts: Vec<(PathBuf, usize)>,
    total: usize,
    was: bool,
}

/// The folder of the parts of `out`.
///
/// ```
/// let p = kiln_io::film::folder("r/a.mp4".as_ref());
/// assert_eq!(p, std::path::Path::new("r/.a.mp4.parts"));
/// ```
pub fn folder(out: &Path) -> PathBuf {
    let name = out
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    out.with_file_name(format!(".{name}.parts"))
}

fn part_name(first: usize, frames: usize) -> String {
    format!("part_{first:06}_{frames:06}.mp4")
}

fn parse_part(name: &str) -> Option<(usize, usize)> {
    let (a, n) = name
        .strip_prefix("part_")?
        .strip_suffix(".mp4")?
        .split_once('_')?;
    Some((a.parse().ok()?, n.parse().ok()?))
}

/// The files Kiln itself puts into a parts folder.
fn ours(name: &str) -> bool {
    parse_part(name).is_some()
        || [NOTE, "open.mp4", "whole.mp4", "list.txt", "sound.wav"].contains(&name)
}

impl Parts {
    /// The film `out` of `total` frames. Parts of an earlier render with the same `key` are kept; with another key they
    /// are of an older version of the scene and go. `call` is the render call that goes on with it. An error of kind
    /// `WouldBlock`: another process renders this film right now.
    ///
    /// ```
    /// use kiln_io::film::Parts;
    /// let d = std::env::temp_dir().join(format!("kiln-film-{}", std::process::id()));
    /// let out = d.join("a.mp4");
    /// let mut p = Parts::open(&out, 7, "render", 30).unwrap();
    /// std::fs::write(p.next(), "x").unwrap();
    /// p.add(12).unwrap();
    /// assert!(Parts::open(&out, 7, "render", 30).is_err()); // still rendering
    /// drop(p);
    /// assert_eq!(Parts::open(&out, 7, "render", 30).unwrap().done(), 12);
    /// assert_eq!(Parts::open(&out, 8, "render", 30).unwrap().done(), 0); // the scene changed
    /// assert!(!kiln_io::film::folder(&out).exists()); // nothing kept, nothing left behind
    /// # std::fs::remove_dir_all(&d).unwrap();
    /// ```
    pub fn open(out: &Path, key: u64, call: &str, total: usize) -> Result<Parts> {
        let dir = folder(out);
        std::fs::create_dir_all(&dir)?;
        let mut note = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(NOTE))?;
        match note.try_lock() {
            Err(TryLockError::WouldBlock) => {
                let m = format!("{} is being rendered by another process", out.display());
                return Err(Error::new(ErrorKind::WouldBlock, m));
            }
            // a file system without locks: go on without one
            Err(TryLockError::Error(_)) | Ok(()) => {}
        }
        let mut old = String::new();
        let _ = note.read_to_string(&mut old);
        let head = format!("{HEAD}\nkey {key:016x} {total}\n");
        let same = old.starts_with(&head);
        let mut found = vec![];
        for e in std::fs::read_dir(&dir)?.flatten() {
            if let Some(p) = parse_part(&e.file_name().to_string_lossy()) {
                found.push((p, e.path()));
            }
        }
        found.sort();
        let mut p = Parts {
            dir,
            note,
            parts: vec![],
            total,
            was: false,
        };
        for ((first, n), file) in found {
            let whole = n > 0 && std::fs::metadata(&file).is_ok_and(|m| m.len() > 0);
            if same && whole && first == p.done() && first + n <= total {
                p.parts.push((file, n));
            } else {
                std::fs::remove_file(&file)?;
            }
        }
        p.was = p.done() > 0;
        p.note.set_len(0)?;
        p.note.seek(SeekFrom::Start(0))?;
        p.note
            .write_all(format!("{head}{}\n", call.replace('\n', " ")).as_bytes())?;
        p.note.sync_all()?;
        Ok(p)
    }

    /// Frames finished and kept.
    pub fn done(&self) -> usize {
        self.parts.iter().map(|p| p.1).sum()
    }

    /// Frames of the whole film.
    pub fn total(&self) -> usize {
        self.total
    }

    /// Frames were there when the film was opened: this render goes on with an earlier one.
    pub fn goes_on(&self) -> bool {
        self.was
    }

    /// Where the next part is written; [`Parts::add`] takes it over.
    pub fn next(&self) -> PathBuf {
        self.dir.join("open.mp4")
    }

    /// Is a part of `frames` frames that took `time` long enough to be closed?
    ///
    /// ```
    /// use std::time::Duration;
    /// let full = |n, s| kiln_io::film::Parts::full(n, Duration::from_secs(s));
    /// assert!(full(12, 60) && full(600, 61) && !full(11, 300) && !full(600, 59));
    /// ```
    pub fn full(frames: usize, time: Duration) -> bool {
        frames >= PART_FRAMES && time >= PART_TIME
    }

    /// The part at [`Parts::next`] is a complete file of `frames` frames.
    pub fn add(&mut self, frames: usize) -> Result<()> {
        if frames == 0 {
            return Ok(());
        }
        let from = self.next();
        // on the disk before it gets its name: a named part is a whole one, also after a power failure
        File::open(&from)?.sync_all()?;
        let to = self.dir.join(part_name(self.done(), frames));
        std::fs::rename(&from, &to)?;
        self.parts.push((to, frames));
        Ok(())
    }

    /// Put the parts together as `out` and remove them. `join` writes one file from several ([`join`]).
    pub fn finish(
        self,
        out: &Path,
        join: impl FnOnce(&[(PathBuf, usize)], &Path) -> Result<()>,
    ) -> Result<()> {
        if self.done() != self.total {
            return Err(Error::other(format!(
                "{} of {} frames are there",
                self.done(),
                self.total
            )));
        }
        let whole = self.dir.join("whole.mp4");
        join(&self.parts, &whole)?;
        std::fs::rename(&whole, out)?;
        self.clear();
        Ok(())
    }

    /// Remove what Kiln wrote; a folder with anything else in it stays.
    fn clear(&self) {
        for e in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if ours(&e.file_name().to_string_lossy()) {
                let _ = std::fs::remove_file(e.path());
            }
        }
        let _ = std::fs::remove_dir(&self.dir);
    }
}

impl Drop for Parts {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.next());
        if self.parts.is_empty() {
            self.clear();
        }
        // closing the file is not enough: a program being started by another thread holds a copy of it for a moment
        let _ = self.note.unlock();
    }
}

/// Films in `dir` that were not finished and that nobody renders now: frames kept, all frames, the call that goes on.
///
/// ```
/// assert!(kiln_io::film::open_films("/nowhere".as_ref()).is_empty());
/// ```
pub fn open_films(dir: &Path) -> Vec<(usize, usize, String)> {
    let mut v = vec![];
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !(name.starts_with('.') && name.ends_with(".parts")) {
            continue;
        }
        let Ok(mut f) = File::open(e.path().join(NOTE)) else {
            continue;
        };
        if matches!(f.try_lock_shared(), Err(TryLockError::WouldBlock)) {
            continue;
        }
        let mut t = String::new();
        let _ = f.read_to_string(&mut t);
        let _ = f.unlock(); // as in `Parts::drop`
        let mut l = t.lines();
        let (Some(HEAD), Some(key), Some(call)) = (l.next(), l.next(), l.next()) else {
            continue;
        };
        let total = key
            .rsplit(' ')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        let files = std::fs::read_dir(e.path()).into_iter().flatten().flatten();
        let done = files
            .filter_map(|f| parse_part(&f.file_name().to_string_lossy()))
            .map(|p| p.1)
            .sum();
        if done > 0 {
            v.push((done, total, call.to_string()));
        }
    }
    v.sort_by(|a, b| a.2.cmp(&b.2));
    v
}

/// One MP4 from the parts of a film, pictures untouched. `args` go between the parts and the output (a sound track).
pub fn join(
    ffmpeg: &Path,
    parts: &[(PathBuf, usize)],
    fps: f64,
    args: &[String],
    out: &Path,
) -> Result<()> {
    if let ([(one, _)], []) = (parts, args) {
        return std::fs::rename(one, out);
    }
    let list = out.with_file_name("list.txt");
    let mut t = String::from("ffconcat version 1.0\n");
    let (mut n, mut at) = (0, 0.0);
    for (p, frames) in parts {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        n += frames;
        // ends are rounded, not lengths: nothing adds up over hundreds of parts
        let end = (n as f64 / fps * 1e6).round() / 1e6;
        t += &format!("file {name}\nduration {:.6}\n", end - at);
        at = end;
    }
    std::fs::write(&list, t)?;
    let mut c = Command::new(ffmpeg);
    c.args([
        "-hide_banner",
        "-loglevel",
        "error",
        "-y",
        "-f",
        "concat",
        "-i",
    ])
    .arg(&list);
    if args.is_empty() {
        c.args(["-c", "copy"]);
    }
    let o = c
        .args(args)
        .args(["-movflags", "+faststart"])
        .arg(out)
        .stdin(std::process::Stdio::null())
        .output()?;
    if !o.status.success() {
        let e = String::from_utf8_lossy(&o.stderr);
        return Err(Error::other(format!(
            "ffmpeg {}: {}",
            o.status,
            e.lines().last().unwrap_or("")
        )));
    }
    Ok(())
}

/// A key over `text` (the scene as text and the settings) and every file it names: size and time of change, and for a
/// `.kiln` file its text and the files that one names. The program itself counts too: another build may draw another
/// picture.
///
/// ```
/// use kiln_io::film::key;
/// let d = std::env::temp_dir().join(format!("kiln-key-{}", std::process::id()));
/// std::fs::create_dir_all(&d).unwrap();
/// std::fs::write(d.join("a b.png"), "1").unwrap();
/// let t = "mat m tex=\"a b.png\"";
/// let k = key(t, &d);
/// assert_eq!(key(t, &d), k);
/// assert_ne!(key("mat m", &d), k);
/// std::fs::write(d.join("a b.png"), "22").unwrap();
/// assert_ne!(key(t, &d), k);
/// # std::fs::remove_dir_all(&d).unwrap();
/// ```
pub fn key(text: &str, dir: &Path) -> u64 {
    let mut h = DefaultHasher::new();
    if let Ok(exe) = std::env::current_exe() {
        stamp(&exe, &mut h);
    }
    files(text, dir, 0, &mut h);
    h.finish()
}

fn stamp(p: &Path, h: &mut DefaultHasher) {
    if let Ok(m) = std::fs::metadata(p) {
        (p, m.len(), m.modified().ok()).hash(h);
    }
}

fn files(text: &str, dir: &Path, depth: usize, h: &mut DefaultHasher) {
    text.hash(h);
    let words = text.split(|c: char| c.is_whitespace() || c == '"' || c == '=' || c == ',');
    // every second piece is inside quotes: names with blanks
    let quoted = text.lines().flat_map(|l| l.split('"').skip(1).step_by(2));
    let mut names: Vec<&str> = words
        .chain(quoted)
        .filter(|w| w.contains(['.', '/', '#']))
        .collect();
    names.sort_unstable();
    names.dedup();
    for w in names {
        let p = dir.join(w);
        if p.is_file() {
            stamp(&p, h);
            let kiln = p.extension().is_some_and(|e| e == "kiln");
            if let (true, Ok(t)) = (kiln && depth < 4, std::fs::read_to_string(&p)) {
                files(&t, p.parent().unwrap_or(dir), depth + 1, h);
            }
        } else if w.contains('#') {
            many(p.parent().unwrap_or(dir), h);
        }
    }
    // a folder of frames
    for l in text.lines().filter(|l| l.contains(" images=")) {
        let v = l.split(" images=").nth(1).unwrap_or("");
        let v = match v.strip_prefix('"') {
            Some(q) => q.split('"').next(),
            None => v.split_whitespace().next(),
        };
        let p = dir.join(v.unwrap_or(""));
        if p.is_dir() {
            many(&p, h);
        }
    }
}

fn many(dir: &Path, h: &mut DefaultHasher) {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .collect();
    v.retain(|p| p.is_file());
    v.sort();
    v.iter().for_each(|p| stamp(p, h));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kiln-film-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn cat(parts: &[(PathBuf, usize)], out: &Path) -> Result<()> {
        let mut t = String::new();
        for (p, _) in parts {
            t += &std::fs::read_to_string(p)?;
        }
        std::fs::write(out, t)
    }

    #[test]
    fn a_film_goes_on_and_ends_as_one_file() {
        let d = dir("on");
        let out = d.join("a.mp4");
        std::fs::write(&out, "older film").unwrap();
        let mut p = Parts::open(&out, 1, "render frames=0..29\nx", 30).unwrap();
        for t in ["one ", "two "] {
            std::fs::write(p.next(), t).unwrap();
            p.add(12).unwrap();
        }
        assert!(open_films(&d).is_empty(), "it is rendering");
        // killed in the third part
        std::fs::write(p.next(), "half").unwrap();
        drop(p);
        assert_eq!(
            open_films(&d),
            vec![(24, 30, "render frames=0..29 x".to_string())]
        );
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "older film");
        let mut p = Parts::open(&out, 1, "render", 30).unwrap();
        assert!(p.goes_on() && p.done() == 24);
        std::fs::write(p.next(), "three").unwrap();
        p.add(6).unwrap();
        p.finish(&out, cat).unwrap();
        assert_eq!(std::fs::read_to_string(&out).unwrap(), "one two three");
        assert!(!folder(&out).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Another thread starts programs all the time; each gets a copy of the lock until it runs.
    #[test]
    fn a_stopped_film_is_free_at_once() {
        let d = dir("free");
        let out = d.join("a.mp4");
        let on = std::sync::atomic::AtomicBool::new(true);
        let missed = std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while on.load(std::sync::atomic::Ordering::Relaxed) {
                        let _ = Command::new("true").current_dir("/").output();
                    }
                });
            }
            let missed = (0..200).filter(|_| {
                let Ok(mut p) = Parts::open(&out, 1, "render", 30) else { return true };
                if p.done() == 0 {
                    std::fs::write(p.next(), "x").unwrap();
                    p.add(12).unwrap();
                }
                drop(p);
                open_films(&d).is_empty()
            });
            let n = missed.count();
            on.store(false, std::sync::atomic::Ordering::Relaxed);
            n
        });
        assert_eq!(missed, 0, "of 200");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A missing or empty part: what comes after it is rendered again. Files that are not Kiln's stay.
    #[test]
    fn a_gap_is_rendered_again() {
        let d = dir("gap");
        let out = d.join("a.mp4");
        let mut p = Parts::open(&out, 1, "render", 60).unwrap();
        for _ in 0..4 {
            std::fs::write(p.next(), "x").unwrap();
            p.add(12).unwrap();
        }
        drop(p);
        let f = folder(&out);
        std::fs::write(f.join(part_name(24, 12)), "").unwrap();
        std::fs::write(f.join("mine.txt"), "x").unwrap();
        let p = Parts::open(&out, 1, "render", 60).unwrap();
        assert_eq!(p.done(), 24);
        assert!(p.finish(&out, cat).is_err(), "36 frames are missing");
        assert!(!out.exists());
        drop(Parts::open(&out, 2, "render", 60).unwrap());
        assert!(f.join("mine.txt").exists() && !f.join(part_name(0, 12)).exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_key_follows_the_files_of_the_shots() {
        let d = dir("key");
        std::fs::create_dir_all(d.join("s/frames")).unwrap();
        std::fs::write(
            d.join("s/shot.kiln"),
            "mat m tex=wood.png\nstrip f images=\"frames\" ch=1",
        )
        .unwrap();
        std::fs::write(d.join("s/wood.png"), "1").unwrap();
        std::fs::write(d.join("s/frames/f_1.png"), "1").unwrap();
        let k = || key("strip a scene=s/shot.kiln", &d);
        let a = k();
        assert_eq!(a, k());
        std::fs::write(d.join("s/wood.png"), "12").unwrap();
        let b = k();
        std::fs::write(d.join("s/frames/f_1.png"), "12").unwrap();
        let c = k();
        std::fs::write(d.join("other.png"), "12").unwrap();
        assert!(a != b && b != c && c == k());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn red_stays_red_in_a_video() {
        let vf = format!("color=c=0xC03020:s=1280x720:d=0.1,format=rgba,{TO_VIDEO}");
        let o = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-f", "lavfi", "-i", &vf, "-frames:v", "1", "-f", "rawvideo", "-"])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        // BT.709: 16 + 219 * (0.2126 r + 0.7152 g + 0.0722 b); BT.601 gives 93 here
        assert_eq!((o.stdout.len(), o.stdout[0].abs_diff(83) <= 1), (1280 * 720 * 3 / 2, true), "{}", o.stdout[0]);
    }
}

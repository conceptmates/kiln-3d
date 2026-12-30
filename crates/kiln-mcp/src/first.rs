//! The first picture of a new `kiln` waits while the graphics driver compiles the renderer, seconds on a Mac and up to
//! minutes on Linux; later ones start at once. While it waits the renderer itself says so (`jobs::preparing`); this
//! says afterwards how long it took: `$KILN_HOME/renderer` remembers which build has rendered in which mode here. Also
//! the search path for ffmpeg.
use crate::backend::NativeMode;
use std::path::PathBuf;

fn file() -> Option<PathBuf> {
    let home = std::env::var_os("KILN_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(std::env::home_dir()?.join(".kiln")))?;
    Some(home.join("renderer"))
}

/// This build: another one has other shaders.
fn build() -> String {
    let len = std::env::current_exe().and_then(std::fs::metadata);
    let len = len.map_or(0, |m| m.len());
    format!("{}-{len}", env!("CARGO_PKG_VERSION"))
}

fn name(m: NativeMode) -> &'static str {
    match m {
        NativeMode::Fast => "fast",
        NativeMode::Pt => "pt",
    }
}

/// `text` is the memory: a line `<mode> <build> <seconds>` each. (This build has rendered, seconds of the last first
/// picture.)
fn look(text: &str, mode: &str, build: &str) -> (bool, Option<f64>) {
    let mut out = (false, None);
    for l in text.lines() {
        let mut w = l.split(' ');
        if w.next() == Some(mode) {
            out.0 |= w.next() == Some(build);
            out.1 = w.next().and_then(|s| s.parse().ok()).or(out.1);
        }
    }
    out
}

/// This build has not rendered in this mode here.
pub fn is_new(m: NativeMode) -> bool {
    let text = file().and_then(|p| std::fs::read_to_string(p).ok());
    !look(&text.unwrap_or_default(), name(m), &build()).0
}

/// Seconds the first picture of this build took, once it is done.
pub fn took(m: NativeMode) -> Option<f64> {
    let text = std::fs::read_to_string(file()?).ok()?;
    let (ready, secs) = look(&text, name(m), &build());
    secs.filter(|_| ready)
}

/// The first picture of this process is done after `secs`: remembered when it was the first of this build.
pub fn done(m: NativeMode, secs: f64) {
    let Some(p) = file() else { return };
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let (mode, build) = (name(m), build());
    if look(&text, mode, &build).0 {
        return;
    }
    // one line for each mode is enough: the last build
    let mut t: String = text
        .lines()
        .filter(|l| !l.starts_with(&format!("{mode} ")))
        .map(|l| format!("{l}\n"))
        .collect();
    t += &format!("{mode} {build} {secs:.1}\n");
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    // without a home the note comes again, nothing else
    let _ = std::fs::write(p, t);
}

/// Seconds a picture takes here for each million pixels and sample, by mode: `$KILN_HOME/speed`.
fn speeds() -> Option<PathBuf> {
    Some(file()?.with_file_name("speed"))
}

/// Millions of pixels times samples.
fn work(w: u32, h: u32, spp: u32) -> f64 {
    f64::from(w) * f64::from(h) * f64::from(spp) / 1e6
}

fn rate(text: &str, mode: &str) -> Option<f64> {
    let r: f64 = text.lines().find_map(|l| l.strip_prefix(mode)?.trim().parse().ok())?;
    (r.is_finite() && r > 0.0).then_some(r)
}

/// A picture of this size took `secs` (not the first one of a process: it waits for the driver). Small ones say little.
pub fn timed(m: NativeMode, [w, h]: [u32; 2], spp: u32, secs: f64) {
    if w * h < 200_000 || secs <= 0.0 {
        return;
    }
    let Some(p) = speeds() else { return };
    let text = std::fs::read_to_string(&p).unwrap_or_default();
    let (mode, now) = (name(m), secs / work(w, h, spp));
    // written when it changes, not for every picture of a film
    if rate(&text, mode).is_some_and(|r| (r / now - 1.0).abs() < 0.25) {
        return;
    }
    let mut t: String = text.lines().filter(|l| !l.starts_with(mode)).map(|l| format!("{l}\n")).collect();
    t += &format!("{mode} {now:.6}\n");
    if let Some(d) = p.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(p, t);
}

/// What a pt picture of this size takes here, in words: measured, else from the fast ones, else how much slower.
pub fn pt_takes(size: [u32; 2], spp: u32) -> String {
    let text = speeds().and_then(|p| std::fs::read_to_string(p).ok());
    words(&text.unwrap_or_default(), size, spp)
}

fn words(speeds: &str, [w, h]: [u32; 2], spp: u32) -> String {
    let s = |x: f64| match x < 9.5 {
        true => kiln_oracle::report::num(x.max(0.1), 1),
        false => format!("{x:.0}"),
    };
    match (rate(speeds, "pt"), rate(speeds, "fast")) {
        (Some(r), _) => format!("about {} s a picture here", s(r * work(w, h, spp))),
        (None, Some(r)) => {
            // a pt sample costs one to six fast ones, more where light bounces a lot
            let one = r * work(w, h, spp);
            format!("a guess: {}-{} s a picture here", s(one), s(one * 6.0))
        }
        _ => "slower".into(),
    }
}

/// Programs started from a desktop app get a short search path without Homebrew: its folders go to the end, so ffmpeg and
/// ffprobe are found everywhere in this process and whatever the user has set up still comes first. And the library that runs
/// the networks reports nothing to anybody. Called once at the start of a program.
pub fn search_path() {
    kiln_ref::no_reports();
    let old = std::env::var_os("PATH").unwrap_or_default();
    if let Some(p) = with_brew(&old) {
        std::env::set_var("PATH", p);
    }
}

fn with_brew(old: &std::ffi::OsStr) -> Option<std::ffi::OsString> {
    if cfg!(windows) {
        return None;
    }
    let mut dirs: Vec<PathBuf> = std::env::split_paths(old).collect();
    let n = dirs.len();
    for d in ["/opt/homebrew/bin", "/usr/local/bin"] {
        if !dirs.iter().any(|x| x.as_os_str() == d) {
            dirs.push(d.into());
        }
    }
    (dirs.len() > n)
        .then(|| std::env::join_paths(dirs).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn best_quality_says_what_it_takes_here() {
        let at = |t: &str| words(t, [1000, 1000], 64);
        assert_eq!(at(""), "slower");
        assert_eq!(at("fast 0.01\n"), "a guess: 0.6-3.8 s a picture here");
        assert_eq!(at("fast 0.01\npt 0.05\n"), "about 3.2 s a picture here");
        assert_eq!(at("pt nan\nfast 0\n"), "slower");
    }

    #[test]
    fn a_new_build_prepares_again_and_knows_how_long() {
        let t = "fast 0.1-10 3.0\npt 0.1-10 42.5\n";
        assert_eq!(look(t, "pt", "0.1-10"), (true, Some(42.5)));
        assert_eq!(look(t, "pt", "0.1-11"), (false, Some(42.5)));
        assert_eq!(look("", "pt", "0.1-11"), (false, None));
    }

    #[cfg(unix)]
    #[test]
    fn homebrew_is_looked_in_last() {
        let p = with_brew("/usr/bin:/bin".as_ref()).unwrap();
        assert_eq!(p, "/usr/bin:/bin:/opt/homebrew/bin:/usr/local/bin");
        assert_eq!(with_brew(&p), None);
        let own = with_brew("/usr/local/bin:/bin".as_ref()).unwrap();
        assert_eq!(own, "/usr/local/bin:/bin:/opt/homebrew/bin");
    }
}

//! Checks on the video edit (the `seq`/`strip`/`sound` lines): what `inspect what=seq` lists,
//! what an edit reports as `!` lines, and what a sequence render reviews. Every item has a stable
//! code; most carry a fix line (`⟨fix ...⟩`, see [`crate::digest`]) that `edit` applies as is.
//!
//! Hard items (a missing file, an unknown scene or camera, a missing font) stop a render before
//! it starts. The others are review items:
//! - `E_SEQ_GAP` frames no strip covers (black); `E_SEQ_HIDDEN` a strip under an opaque one;
//! - `E_SEQ_RANGE` a scene strip running past its scene's timeline;
//! - `E_TEXT_EDGE` / `E_TEXT_SMALL` / `E_TEXT_CONTRAST` titles cut, tiny or unreadable;
//! - `E_AUDIO_PEAK` the mix over -1 dBFS; `E_AUDIO_SHORT` / `E_AUDIO_LONG` / `E_AUDIO_ENDS`
//!   sounds that stop before their strip, run past the picture or end before it.
use crate::review::fix;
use kiln_ir::seq::*;
use kiln_ir::{ObjKind, Scene};
use std::path::Path;

/// Peak the mix should stay under: -1 dBFS.
pub const PEAK_MAX: f32 = 0.891;
/// Peak a volume fix aims at: -1.5 dBFS.
pub const PEAK_AIM: f32 = 0.841;

/// One finding.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub code: &'static str,
    pub text: String,
    /// Edit lines that fix it.
    pub fixes: Vec<String>,
    /// Stops a render (missing input).
    pub hard: bool,
}

impl Item {
    fn new(code: &'static str, text: String) -> Item {
        Item {
            code,
            text,
            fixes: vec![],
            hard: false,
        }
    }
    fn hard(code: &'static str, text: String) -> Item {
        Item {
            hard: true,
            ..Item::new(code, text)
        }
    }
    fn fix(mut self, f: String) -> Item {
        self.fixes.push(f);
        self
    }

    /// The `!` line with its fix markers.
    ///
    /// ```
    /// let i = kiln_mcp::seqcheck::Item { code: "E_SEQ_GAP", text: "frames 5..9 are black".into(), fixes: vec!["strip a frames=1..9".into()], hard: false };
    /// assert_eq!(i.line(), "! E_SEQ_GAP: frames 5..9 are black⟨fix strip a frames=1..9⟩");
    /// ```
    pub fn line(&self) -> String {
        let mut l = format!("! {}: {}", self.code, self.text);
        for f in &self.fixes {
            l += &fix(f);
        }
        l
    }
}

/// One fix line per strip or sound: fixes for the same target (`sound music vol=` and `sound
/// music frames=`) are merged into one line that every item carries, since the reply's fix block
/// keeps one line per target ([`crate::digest`]).
///
/// ```
/// use kiln_mcp::seqcheck::*;
/// let mut v = vec![
///     Item { code: "E_AUDIO_PEAK", text: "peak".into(), fixes: vec!["sound m vol=0.5".into()], hard: false },
///     Item { code: "E_AUDIO_SHORT", text: "short".into(), fixes: vec!["sound m frames=1..90 fade_out=15".into()], hard: false },
/// ];
/// merge_fixes(&mut v);
/// assert_eq!(v[0].fixes, vec!["sound m vol=0.5 frames=1..90 fade_out=15".to_string()]);
/// assert_eq!(v[1].fixes, v[0].fixes);
/// ```
pub fn merge_fixes(items: &mut [Item]) {
    let target = |f: &str| f.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    let mut merged: Vec<(String, String)> = vec![];
    for f in items.iter().flat_map(|i| &i.fixes) {
        let k = target(f);
        match merged.iter_mut().find(|(t, _)| *t == k) {
            Some((_, line)) => {
                if let Ok(m) = crate::seqedit::merge(line, f) {
                    *line = m;
                }
            }
            None => merged.push((k, f.clone())),
        }
    }
    for i in items.iter_mut() {
        for f in i.fixes.iter_mut() {
            if let Some((_, m)) = merged.iter().find(|(t, _)| *t == target(f)) {
                *f = m.clone();
            }
        }
    }
}

/// Number for a fix line (3 decimals at most).
fn num(x: f64) -> String {
    kiln_lang::edit::short((x * 1000.0).round() / 1000.0)
}

/// Frame rate of the edit: the `seq` line's, else the scene's.
pub fn fps(scene: &Scene, q: &Sequence) -> f32 {
    q.fps.unwrap_or(scene.timeline.fps)
}

/// Output size of the edit (as `kiln_seq::settings`): the `seq` line's, else the scene's render
/// size × pct (width a multiple of 8, height even).
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nrender res=1920x1080 pct=50\n").unwrap();
/// assert_eq!(kiln_mcp::seqcheck::res(&s, &Default::default()), [960, 540]);
/// ```
pub fn res(scene: &Scene, q: &Sequence) -> [u32; 2] {
    q.res.unwrap_or_else(|| {
        let p = scene.render.pct.max(1);
        let even = |v: u32, m: u32| (v * p / 100 / m * m).max(m);
        [even(scene.render.res[0], 8), even(scene.render.res[1], 2)]
    })
}

/// Strips that draw a picture (all but adjustment layers).
fn picture(q: &Sequence) -> impl Iterator<Item = &Strip> {
    q.strips
        .iter()
        .filter(|s| !matches!(s.kind, StripKind::Adjust { .. }))
}

/// First and last frame any picture strip covers.
pub fn picture_span(q: &Sequence) -> Option<[i32; 2]> {
    picture(q).fold(None, |a: Option<[i32; 2]>, s| {
        Some(match a {
            None => s.frames,
            Some(a) => [a[0].min(s.frames[0]), a[1].max(s.frames[1])],
        })
    })
}

/// The scene a scene strip shows: this file's, or a `.kiln` path's (`Err`: the item why not).
pub fn shot_scene(scene: &Scene, dir: &Path, st: &Strip) -> Option<Result<Scene, Item>> {
    let StripKind::Scene { scene: name, cam } = &st.kind else {
        return None;
    };
    let sc = if name.ends_with(".kiln") {
        let p = dir.join(name);
        let Ok(txt) = std::fs::read_to_string(&p) else {
            return Some(Err(Item::hard(
                "E_SEQ_FILE",
                format!(
                    "strip {}: no file {name} (paths are relative to the .kiln file)",
                    st.name
                ),
            )));
        };
        match kiln_lang::seq::parse_doc(&txt) {
            Ok(kiln_lang::seq::Doc { scene: Some(s), .. }) => s,
            Ok(_) => {
                return Some(Err(Item::hard(
                    "E_SEQ_SCENE",
                    format!("strip {}: {name} has no 3D scene", st.name),
                )))
            }
            Err(e) => {
                return Some(Err(Item::hard(
                    "E_SEQ_SCENE",
                    format!("strip {}: {name}:{}: {}", st.name, e[0].line, e[0].msg),
                )))
            }
        }
    } else if *name == scene.name {
        scene.clone()
    } else {
        return Some(Err(Item::hard(
            "E_SEQ_SCENE",
            format!(
                "strip {}: unknown scene '{name}' (this file's scene is '{}', or give a .kiln path)",
                st.name, scene.name
            ),
        )));
    };
    if let Some(c) = cam {
        let cams: Vec<&str> = sc
            .objects
            .iter()
            .filter(|o| matches!(o.kind, ObjKind::Camera(_)))
            .map(|o| o.name.as_str())
            .collect();
        if !cams.contains(&c.as_str()) {
            return Some(Err(Item::hard(
                "E_SEQ_CAM",
                format!(
                    "strip {}: no camera '{c}' in scene {} (cameras: {})",
                    st.name,
                    sc.name,
                    cams.join(" ")
                ),
            )));
        }
    }
    Some(Ok(sc))
}

/// Files the edit reads that are missing, and bad scene references.
fn inputs(scene: &Scene, q: &Sequence, dir: &Path, out: &mut Vec<Item>) {
    let missing = |what: &str, name: &str, f: &str| {
        Item::hard(
            "E_SEQ_FILE",
            format!("{what} {name}: no file {f} (paths are relative to the .kiln file); {}", crate::near::files(dir, f)),
        )
    };
    for st in &q.strips {
        match &st.kind {
            StripKind::Image { file } | StripKind::Movie { file } if !dir.join(file).is_file() => {
                out.push(missing("strip", &st.name, file))
            }
            StripKind::Images { pattern } => {
                let p = dir.join(pattern);
                let ok = if pattern.contains('#') {
                    let stem = p
                        .file_name()
                        .map(|n| {
                            n.to_string_lossy()
                                .split('#')
                                .next()
                                .unwrap_or("")
                                .to_string()
                        })
                        .unwrap_or_default();
                    p.parent()
                        .and_then(|d| std::fs::read_dir(d).ok())
                        .is_some_and(|mut rd| {
                            rd.any(|e| {
                                e.is_ok_and(|e| e.file_name().to_string_lossy().starts_with(&stem))
                            })
                        })
                } else {
                    p.is_dir()
                };
                if !ok {
                    out.push(missing("strip", &st.name, pattern));
                }
            }
            StripKind::Scene { .. } => {
                if let Some(Err(i)) = shot_scene(scene, dir, st) {
                    out.push(i);
                }
            }
            _ => {}
        }
    }
    for s in &q.sounds {
        if !(s.hits.is_some() && s.file.is_empty()) && !dir.join(&s.file).is_file() {
            out.push(missing("sound", &s.name, &s.file));
        }
    }
}

/// What a strip plays, as far as it has an end.
struct Clip {
    /// `scene Room`, `film.mp4`.
    name: String,
    /// First and last source frame, at the edit's rate.
    first: i32,
    last: i32,
    /// Frames past the end that are no fault yet: the length of a film is rounded.
    slack: f64,
}

fn clip(scene: &Scene, q: &Sequence, dir: &Path, st: &Strip) -> Option<Clip> {
    if let Some(sc) = shot_scene(scene, dir, st) {
        let sc = sc.ok()?;
        return Some(Clip {
            name: format!("scene {}", sc.name),
            first: sc.timeline.start,
            last: sc.timeline.end,
            slack: 0.5,
        });
    }
    #[cfg(feature = "render")]
    {
        let (file, m) = media(st, dir)?;
        let n = match m.frames {
            // one picture is a still, meant to stand
            Some(1) => return None,
            Some(n) => n as f64,
            None => (m.secs? * f64::from(fps(scene, q))).round(),
        };
        (n >= 1.0).then(|| Clip {
            name: file.to_string(),
            first: 0,
            last: n as i32 - 1,
            slack: if m.frames.is_some() { 0.5 } else { 1.5 },
        })
    }
    #[cfg(not(feature = "render"))]
    {
        let _ = q;
        None
    }
}

/// Size of a file a strip shows, and how much there is of it.
#[cfg(feature = "render")]
#[derive(Clone, Copy)]
struct Media {
    size: [u32; 2],
    /// Pictures of a row.
    frames: Option<usize>,
    /// Length of a film.
    secs: Option<f64>,
}

/// The file or row a strip shows; films are asked once for each state of the file.
#[cfg(feature = "render")]
fn media<'a>(st: &'a Strip, dir: &Path) -> Option<(&'a str, Media)> {
    use std::sync::Mutex;
    type Key = (std::path::PathBuf, u64, Option<std::time::SystemTime>);
    static FILMS: Mutex<Vec<(Key, Option<kiln_seq::sources::MovieInfo>)>> = Mutex::new(vec![]);
    let still = |p: &Path| image::image_dimensions(p).ok().map(|(w, h)| [w, h]);
    match &st.kind {
        StripKind::Image { file } => Some((
            file,
            Media {
                size: still(&dir.join(file))?,
                frames: Some(1),
                secs: None,
            },
        )),
        StripKind::Images { pattern } => {
            let v = kiln_seq::sources::sequence_files(pattern, dir).ok()?;
            Some((
                pattern,
                Media {
                    size: still(v.first()?)?,
                    frames: Some(v.len()),
                    secs: None,
                },
            ))
        }
        StripKind::Movie { file } => {
            let p = dir.join(file);
            let m = std::fs::metadata(&p).ok()?;
            let key: Key = (p.clone(), m.len(), m.modified().ok());
            let mut films = FILMS.lock().ok()?;
            let known = films.iter().find(|x| x.0 == key).map(|x| x.1);
            let i = known.unwrap_or_else(|| {
                let i = kiln_seq::sources::movie_info(Path::new("ffprobe"), &p).ok();
                films.retain(|x| x.0 .0 != p);
                films.push((key, i));
                i
            })?;
            Some((
                file,
                Media {
                    size: [i.w, i.h],
                    frames: None,
                    secs: i.secs,
                },
            ))
        }
        _ => None,
    }
}

/// Strips that run past the end of what they play: a scene's timeline, a film, a row of pictures (the last frame
/// holds).
fn ranges(scene: &Scene, q: &Sequence, dir: &Path, out: &mut Vec<Item>) {
    for st in &q.strips {
        let Some(c) = clip(scene, q, dir, st) else {
            continue;
        };
        let (start, end) = (c.first, c.last);
        let sp = st.speed as f64;
        let len = (end - start) as f64;
        if !st.clock().is_plain() {
            out.extend(keyed_range(st, &c.name, len));
            continue;
        }
        let last = start as f64 + st.clock().at(st.frames[1] as f64);
        if last <= end as f64 + c.slack {
            continue;
        }
        let first = start + st.trim;
        let avail = (end - first) as f64;
        let has = match st.kind {
            StripKind::Scene { .. } => "its timeline ends at",
            _ => "it ends at",
        };
        let mut it = Item::new(
            "E_SEQ_RANGE",
            format!(
                "strip {} plays {} f{first}..{} but {has} f{end}: the last {} frames hold still",
                st.name,
                c.name,
                last.round(),
                ((last - end as f64) / sp).round()
            ),
        );
        if avail >= 0.0 {
            let n = (avail / sp).floor() as i32 + 1;
            if st.len() > 1 {
                it.text += &format!(
                    "; speed={} fits the clip to the strip",
                    num(avail / (st.len() - 1) as f64)
                );
            }
            it = it.fix(format!(
                "strip {} frames={}..{}",
                st.name,
                st.frames[0],
                st.frames[0] + n - 1
            ));
        }
        out.push(it);
    }
}

/// Films and pictures of another shape than the edit, with nothing under them: the background shows as bars. One who
/// placed or scaled the strip, or named the background, has decided.
#[cfg(feature = "render")]
fn bars(scene: &Scene, q: &Sequence, dir: &Path, out: &mut Vec<Item>) {
    if q.bg.is_some() {
        return;
    }
    let [fw, fh] = res(scene, q).map(f64::from);
    let mut found: Vec<([u32; 2], Vec<&str>)> = vec![];
    for st in &q.strips {
        let under =
            |b: &&Strip| b.ch < st.ch && b.frames[0] <= st.frames[1] && st.frames[0] <= b.frames[1];
        if st.scale != 1.0
            || st.offset != [0.0, 0.0]
            || st.blend != Blend::Over
            || picture(q).any(|b| under(&b))
        {
            continue;
        }
        let Some((_, m)) = media(st, dir) else {
            continue;
        };
        // a logo or a cut-out is no full picture
        if let StripKind::Image { file } = &st.kind {
            if !image_alpha(&dir.join(file)).is_some_and(|a| a.2) {
                continue;
            }
        }
        match found.iter_mut().find(|x| x.0 == m.size) {
            Some(x) => x.1.push(&st.name),
            None => found.push((m.size, vec![&st.name])),
        }
    }
    for ([w, h], names) in found {
        let (kx, ky) = (fw / f64::from(w), fh / f64::from(h));
        let k = kx.min(ky);
        let side = (fw - f64::from(w) * k) / 2.0;
        let (px, at) = match side > 0.5 {
            true => (side, "left and right"),
            false => ((fh - f64::from(h) * k) / 2.0, "above and below"),
        };
        // 1366x768 in 16:9: nobody sees that
        if px < 0.005 * fw.max(fh) {
            continue;
        }
        let fill = kx.max(ky) / k;
        let cut = 100.0 * (1.0 - 1.0 / fill);
        let mut it = Item::new(
            "E_SEQ_BARS",
            format!(
                "strip {}: {w}x{h} in a {fw}x{fh} edit leaves bars of {px:.0} px {at}",
                names.join(", ")
            ),
        );
        if cut <= 35.0 {
            let fill = num((fill * 1000.0).ceil() / 1000.0);
            it.text += &format!("; scale={fill} fills the picture and cuts {cut:.0} % off");
            for n in names {
                it = it.fix(format!("strip {n} scale={fill}"));
            }
        } else {
            it.text += "; put a picture or colour under it (a lower ch=)";
        }
        it.text += "; seq bg=#000000 keeps them";
        out.push(it);
    }
}

/// The first and last frame of the longest run of `frames` on which `ok` holds.
fn longest(frames: [i32; 2], ok: impl Fn(i32) -> bool) -> Option<[i32; 2]> {
    let (mut best, mut from) = (None::<[i32; 2]>, None);
    for f in frames[0]..=frames[1] + 1 {
        if f <= frames[1] && ok(f) {
            from.get_or_insert(f);
        } else if let Some(a) = from.take() {
            if best.is_none_or(|b| b[1] - b[0] < f - 1 - a) {
                best = Some([a, f - 1]);
            }
        }
    }
    best
}

/// A strip with speed keys, `time=` or reverse that asks for frames its source (`0..len`) does not have.
fn keyed_range(st: &Strip, source: &str, len: f64) -> Option<Item> {
    let has = |v: f64| (-0.5..=len + 0.5).contains(&v);
    let c = st.clock();
    let bad = (st.frames[0]..=st.frames[1])
        .filter(|f| !has(c.at(*f as f64)))
        .count();
    if bad == 0 {
        return None;
    }
    let [lo, hi] = c.span(st.frames);
    let it = Item::new(
        "E_SEQ_RANGE",
        format!(
            "strip {} goes to source frames {}..{} but {source} has 0..{}: {bad} frames hold still",
            st.name,
            num(lo),
            num(hi),
            num(len)
        ),
    );
    // reverse starts at the far end: a shorter strip starts nearer, so look at it forwards
    let mut fwd = st.clone();
    fwd.reverse = false;
    let run = longest(st.frames, |f| has(fwd.clock().at(f as f64)));
    Some(match run {
        Some([a, b]) if a == st.frames[0] => it.fix(format!("strip {} frames={a}..{b}", st.name)),
        _ => it,
    })
}

/// Scene shots whose scene runs at another frame rate than the edit: kiln-seq plays them frame
/// for frame (scene frame = start + trim + (f - strip start) * speed), so their motion runs fast
/// or slow. The fix sets the speed that keeps real time. Speed and time keys are a choice: no word on those.
fn rates(scene: &Scene, q: &Sequence, dir: &Path, out: &mut Vec<Item>) {
    let edit = fps(scene, q);
    for st in &q.strips {
        let Some(Ok(sc)) = shot_scene(scene, dir, st) else {
            continue;
        };
        let own = sc.timeline.fps;
        if own <= 0.0 || edit <= 0.0 || (own - edit).abs() < 0.01 || st.remap.is_some() {
            continue;
        }
        let want = st.speed as f64 * own as f64 / edit as f64;
        // already timed for real time
        if (st.speed as f64 - own as f64 / edit as f64).abs() < 0.01 {
            continue;
        }
        out.push(
            Item::new(
                "E_SEQ_FPS",
                format!(
                    "strip {}: scene {} runs at {} fps, the edit at {}: frame for frame its motion plays {}x {}; speed={} keeps real time",
                    st.name,
                    sc.name,
                    num(own as f64),
                    num(edit as f64),
                    num(edit as f64 / own as f64),
                    if edit > own { "fast" } else { "slow" },
                    num(want)
                ),
            )
            .fix(format!("strip {} speed={}", st.name, num(want))),
        );
    }
}

/// Is channel `ch` free over frames `a..=b` (ignoring strip `skip`)?
fn ch_free(q: &Sequence, ch: u32, a: i32, b: i32, skip: &str) -> bool {
    !q.strips
        .iter()
        .any(|s| s.name != skip && s.ch == ch && s.frames[0] <= b && a <= s.frames[1])
}

/// Size of an image file and whether every pixel is opaque (no alpha channel, or alpha 250+
/// everywhere), cached by path, size and mtime. `None`: unreadable.
pub fn image_alpha(p: &Path) -> Option<(u32, u32, bool)> {
    use std::sync::{Mutex, OnceLock};
    type Key = (std::path::PathBuf, u64, Option<std::time::SystemTime>);
    type Entry = (Key, (u32, u32, bool));
    static CACHE: OnceLock<Mutex<Vec<Entry>>> = OnceLock::new();
    let m = std::fs::metadata(p).ok()?;
    let key: Key = (p.to_path_buf(), m.len(), m.modified().ok());
    let cache = CACHE.get_or_init(|| Mutex::new(vec![]));
    if let Some((_, v)) = cache.lock().ok()?.iter().find(|(k, _)| *k == key) {
        return Some(*v);
    }
    let bytes = std::fs::read(p).ok()?;
    let (_, _, has_alpha) = crate::texinfo::header(&bytes);
    let i = image::load_from_memory(&bytes).ok()?.to_rgba8();
    let solid = !has_alpha || i.pixels().all(|px| px.0[3] >= 250);
    let v = (i.width(), i.height(), solid);
    if let Ok(mut c) = cache.lock() {
        if c.len() > 64 {
            c.remove(0);
        }
        c.push((key, v));
    }
    Some(v)
}

/// Frames that show only the background, and strips no frame shows.
fn coverage(scene: &Scene, q: &Sequence, dir: &Path, out: &mut Vec<Item>) {
    let (Some(r), Some(p)) = (q.range(), picture_span(q)) else {
        return;
    };
    let covered = |f: i32| picture(q).any(|s| s.covers(f));
    let mut f = r[0];
    while f <= r[1] {
        if covered(f) {
            f += 1;
            continue;
        }
        let g0 = f;
        while f <= r[1] && !covered(f) {
            f += 1;
        }
        let g1 = f - 1;
        let n = g1 - g0 + 1;
        let what = format!("frames {g0}..{g1} are black: no strip covers them");
        if g0 > p[1] || g1 < p[0] {
            // past the picture: a sound runs on (E_AUDIO_LONG says so), else the seq range
            let sound = q
                .sounds
                .iter()
                .any(|s| s.frames[0] <= g1 && g0 <= s.frames[1]);
            if !sound && q.frames.is_some() {
                out.push(Item::new("E_SEQ_GAP", what).fix(format!(
                    "seq frames={}..{}",
                    p[0].max(r[0]),
                    p[1].min(r[1])
                )));
            }
            continue;
        }
        // stretch the strip before the gap over it, else pull the one after back
        let stretch = |s: &Strip, a: i32, b: i32| {
            if !ch_free(q, s.ch, a, b, &s.name) || matches!(s.kind, StripKind::Text { .. }) {
                return false;
            }
            // only as far as its scene, film or row reaches
            let mut t = s.clone();
            t.frames = [s.frames[0].min(a), s.frames[1].max(b)];
            let one = Sequence {
                strips: vec![t],
                ..Default::default()
            };
            let mut probe = vec![];
            ranges(scene, &one, dir, &mut probe);
            probe.is_empty()
        };
        let before = picture(q).find(|s| s.frames[1] == g0 - 1 && stretch(s, g0, g1));
        let after = picture(q).find(|s| s.frames[0] == g1 + 1 && stretch(s, g0, g1));
        let it = Item::new("E_SEQ_GAP", what);
        out.push(match (before, after) {
            (Some(s), _) => it.fix(format!("strip {} frames={}..{g1}", s.name, s.frames[0])),
            (None, Some(s)) => it.fix(format!("strip {} frames={g0}..{}", s.name, s.frames[1])),
            _ => {
                let mut it = it;
                it.text +=
                    &format!(" ({n} frames); lengthen a strip over them or move the next one up");
                it
            }
        });
    }
    // strips under a full-frame opaque strip: a picture that fills the frame where it is drawn
    // (fit to frame x scale + offset, as kiln-seq places it) and has no see-through pixels
    let [fw, fh] = res(scene, q).map(|v| v as f32);
    let fills = |nat: [f32; 2], b: &Strip, fit: bool| {
        if nat[0] <= 0.0 || nat[1] <= 0.0 {
            return false;
        }
        let k = if fit {
            (fw / nat[0]).min(fh / nat[1])
        } else {
            1.0
        } * b.scale;
        let (dw, dh) = (nat[0] * k / 2.0, nat[1] * k / 2.0);
        let (cx, cy) = (fw / 2.0 + b.offset[0], fh / 2.0 + b.offset[1]);
        cx - dw <= 0.5 && cy - dh <= 0.5 && cx + dw >= fw - 0.5 && cy + dh >= fh - 0.5
    };
    let solid: std::collections::HashMap<&str, bool> = q
        .strips
        .iter()
        .map(|b| {
            let s = match &b.kind {
                StripKind::Scene { .. } => match shot_scene(scene, dir, b) {
                    Some(Ok(sc)) => {
                        let r = sc.render.res;
                        fills([r[0] as f32, r[1] as f32], b, true)
                    }
                    _ => false,
                },
                StripKind::Color { color } => color[3] >= 0.999 && fills([fw, fh], b, false),
                StripKind::Image { file } => match image_alpha(&dir.join(file)) {
                    Some((w, h, true)) => fills([w as f32, h as f32], b, true),
                    _ => false,
                },
                _ => false,
            };
            (b.name.as_str(), s)
        })
        .collect();
    let opaque = |b: &Strip, f: i32| {
        let kind = solid.get(b.name.as_str()).copied().unwrap_or(false);
        let tin = !b.tin.is_cut() && f < b.frames[0] + b.tin.frames as i32;
        let tout = !b.tout.is_cut() && f > b.frames[1] - b.tout.frames as i32;
        kind && b.covers(f)
            && b.opacity.at(f as f64) >= 0.999
            && b.blend == Blend::Over
            && !tin
            && !tout
    };
    // channels earlier fixes in this list move strips to (so two fixes never collide)
    let mut taken: Vec<(u32, [i32; 2])> = vec![];
    for a in picture(q) {
        let mut by: Vec<&Strip> = vec![];
        let mut hid = 0;
        for f in a.frames[0]..=a.frames[1] {
            let cov: Vec<&Strip> = q
                .strips
                .iter()
                .filter(|b| b.ch > a.ch && opaque(b, f))
                .collect();
            if !cov.is_empty() {
                hid += 1;
                for b in cov {
                    if !by.iter().any(|x| x.name == b.name) {
                        by.push(b);
                    }
                }
            }
        }
        if a.is_empty() || (hid as f64) < 0.5 * a.len() as f64 {
            continue;
        }
        let top = by.iter().map(|b| b.ch).max().unwrap_or(a.ch);
        let free = (top + 1..top + 64)
            .find(|c| {
                ch_free(q, *c, a.frames[0], a.frames[1], &a.name)
                    && !taken
                        .iter()
                        .any(|(tc, f)| tc == c && f[0] <= a.frames[1] && a.frames[0] <= f[1])
            })
            .unwrap_or(top + 1);
        taken.push((free, a.frames));
        let names: Vec<String> = by
            .iter()
            .map(|b| format!("{} (ch{})", b.name, b.ch))
            .collect();
        let when = if hid == a.len() as usize {
            "at every frame: it never shows".to_string()
        } else {
            format!("at {hid} of its {} frames", a.len())
        };
        out.push(
            Item::new(
                "E_SEQ_HIDDEN",
                format!(
                    "strip {} (ch{}) is under opaque {} {when}",
                    a.name,
                    a.ch,
                    names.join(", ")
                ),
            )
            .fix(format!("strip {} ch={free}", a.name)),
        );
    }
}

/// Every check that needs no GPU and no audio decode (plus text boxes where fonts are
/// available): inputs, clips that end early, black gaps, hidden strips, bars, title placement.
pub fn check(scene: &Scene, q: &Sequence, dir: &Path) -> Vec<Item> {
    let mut out = vec![];
    if q.strips.is_empty() && q.sounds.is_empty() {
        return out;
    }
    inputs(scene, q, dir, &mut out);
    ranges(scene, q, dir, &mut out);
    rates(scene, q, dir, &mut out);
    coverage(scene, q, dir, &mut out);
    #[cfg(feature = "render")]
    {
        bars(scene, q, dir, &mut out);
        text::boxes(scene, q, dir, &mut out);
    }
    out
}

/// Timeline frames a preview sheet shows: `n` spread over the edit, plus the middle of each
/// title (where it is fully in), sorted, at most 9.
///
/// ```
/// let q = kiln_lang::seq::parse_seq("strip a color=#000 frames=1..100\nstrip t text=Hi frames=40..60 ch=2").unwrap();
/// assert_eq!(kiln_mcp::seqcheck::sheet_frames(&q, 4), vec![1, 34, 50, 67, 100]);
/// ```
pub fn sheet_frames(q: &Sequence, n: usize) -> Vec<i32> {
    let Some(r) = q.range() else { return vec![] };
    let mut f: Vec<i32> = (0..n)
        .map(|i| r[0] + ((r[1] - r[0]) as f64 * i as f64 / (n.max(2) - 1) as f64).round() as i32)
        .collect();
    f.extend(title_frames(q));
    f.sort();
    f.dedup();
    if f.len() > 9 {
        let keep = title_frames(q);
        let extra = f.len() - 9;
        let mut dropped = 0;
        f.retain(|x| {
            if dropped < extra && !keep.contains(x) {
                dropped += 1;
                false
            } else {
                true
            }
        });
    }
    f
}

/// The frame in the middle of each text strip's fully-in part.
pub fn title_frames(q: &Sequence) -> Vec<i32> {
    q.strips
        .iter()
        .filter(|s| matches!(s.kind, StripKind::Text { .. }))
        .map(|s| {
            let a = s.frames[0]
                + if s.tin.is_cut() {
                    0
                } else {
                    s.tin.frames as i32
                };
            let b = s.frames[1]
                - if s.tout.is_cut() {
                    0
                } else {
                    s.tout.frames as i32
                };
            if a <= b {
                (a + b) / 2
            } else {
                (s.frames[0] + s.frames[1]) / 2
            }
        })
        .collect()
}

/// `inspect what=seq`: the edit per channel, its sounds, then the items.
pub fn summary(
    scene: &Scene,
    q: &Sequence,
    dir: &Path,
    items: &[Item],
    audio: Option<&Audio>,
) -> String {
    let Some(r) = q.range() else {
        return format!("no video edit yet.\n{SEQ_HELP}");
    };
    let fps = fps(scene, q);
    let [w, h] = res(scene, q);
    let n = r[1] - r[0] + 1;
    let chans: std::collections::BTreeSet<u32> = q.strips.iter().map(|s| s.ch).collect();
    let mut t = format!(
        "seq f{}..{} @{}fps {w}x{h} ({} s): {} strips on {} ch, {} sound{}",
        r[0],
        r[1],
        num(fps as f64),
        num(n as f64 / fps as f64),
        q.strips.len(),
        chans.len(),
        q.sounds.len(),
        if q.sounds.len() == 1 { "" } else { "s" }
    );
    for c in &chans {
        let mut ss: Vec<&Strip> = q.strips.iter().filter(|s| s.ch == *c).collect();
        ss.sort_by_key(|s| s.frames[0]);
        let parts: Vec<String> = ss
            .iter()
            .map(|s| {
                let what = match &s.kind {
                    StripKind::Scene { scene: sname, cam } => {
                        let mut w = format!("scene {sname}");
                        if let Some(c) = cam {
                            w += &format!(" cam {c}");
                        }
                        if let Some(Ok(sc)) = shot_scene(scene, dir, s) {
                            let at = |f: i32| {
                                (sc.timeline.start as f64 + s.clock().at(f as f64)).round()
                            };
                            let how = match (&s.remap, s.reverse) {
                                (Some(Remap::Speed(_)), false) => ", speed keys",
                                (Some(Remap::Speed(_)), true) => ", speed keys, backwards",
                                (Some(Remap::Time(_)), _) => ", time keys",
                                (None, true) => ", backwards",
                                (None, false) => "",
                            };
                            w +=
                                &format!(" (scene f{}..{}{how})", at(s.frames[0]), at(s.frames[1]));
                        }
                        w
                    }
                    StripKind::Image { file } => format!("image {file}"),
                    StripKind::Images { pattern } => format!("images {pattern}"),
                    StripKind::Movie { file } => format!("movie {file}"),
                    StripKind::Color { color } => {
                        format!("color {}", kiln_lang::seq::fmt_color(*color))
                    }
                    StripKind::Text { text, size, .. } => format!("text {text:?} size {size}"),
                    StripKind::Adjust { .. } => "adjust".into(),
                };
                let mut l = format!("{} {what} f{}..{}", s.name, s.frames[0], s.frames[1]);
                if !s.tin.is_cut() {
                    l += &format!(" in {}:{}", s.tin.kind.name(), s.tin.frames);
                }
                if !s.tout.is_cut() {
                    l += &format!(" out {}:{}", s.tout.kind.name(), s.tout.frames);
                }
                l
            })
            .collect();
        t += &format!("\nch{c}: {}", parts.join(" | "));
    }
    for (i, s) in q.sounds.iter().enumerate() {
        t += &format!(
            "\nsound {} {} f{}..{}",
            s.name,
            match &s.hits {
                Some(h) => format!("hits of {h}"),
                None => s.file.clone(),
            },
            s.frames[0],
            s.frames[1]
        );
        if let Some(a) = audio.and_then(|a| a.secs.get(i)) {
            t += &format!(", file {} s", num(*a));
        }
    }
    if let Some(a) = audio {
        t += &format!(
            "\nmix peak {} dBFS{}",
            num(db(a.peak)),
            if a.clipped > 0 {
                format!(", {} samples clipped", a.clipped)
            } else {
                String::new()
            }
        );
        #[cfg(feature = "render")]
        if let Some(l) = a.loudness {
            t += &format!(", {} LUFS, true peak {} dBTP", num(l.lufs), num(l.peak));
        }
    }
    if items.is_empty() {
        t += "\nno black frames, nothing hidden or cut";
    }
    for i in items {
        t += "\n";
        t += &i.line();
    }
    t
}

/// Linear peak to dBFS.
pub fn db(x: f32) -> f64 {
    20.0 * (x.max(1e-6) as f64).log10()
}

/// The sound side of the edit: mix peak and each sound file's length.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Audio {
    pub peak: f32,
    pub clipped: usize,
    /// Seconds of audio in each sound's file (as `q.sounds`).
    pub secs: Vec<f64>,
    /// What the sounds take from the picture.
    #[cfg(feature = "render")]
    pub links: kiln_seq::motion::Links,
    /// Loudness and true peak of the finished mix, when the edit sets them.
    #[cfg(feature = "render")]
    pub loudness: Option<kiln_seq::master::Loudness>,
}

/// Decoded sound files, kept while their file is unchanged.
#[derive(Default)]
pub struct AudioCache {
    #[allow(dead_code)]
    files: std::collections::HashMap<
        std::path::PathBuf,
        (std::time::SystemTime, u64, std::sync::Arc<Vec<f32>>),
    >,
}

/// The longest run of timeline frames `frames` on which `s` has sound, and the longest on which its file of `secs`
/// seconds has none, as the mix reads it.
fn sounding(
    q: &Sequence,
    s: &Sound,
    frames: [i32; 2],
    fps: f32,
    a: &Audio,
    secs: f64,
) -> [Option<[i32; 2]>; 2] {
    if s.looped {
        return [Some(frames), None];
    }
    let end = secs * fps as f64;
    let mut t = s.clone();
    t.frames = frames;
    let run = |t: &Sound, want: bool| {
        #[cfg(feature = "render")]
        let place = kiln_seq::audio::Position::new(q, t, fps, &a.links);
        #[cfg(not(feature = "render"))]
        let place = (q.sound_clock(t), a).0;
        longest(frames, |f| {
            (0.0..end).contains(&place.at(f as f64 + 1e-6)) == want
        })
    };
    let silent = run(&t, false);
    // reverse starts at the far end: a shorter sound starts nearer, so look at it forwards
    t.reverse &= t.follow.is_some();
    [run(&t, true), silent]
}

/// Sound items from the mix: peak, sounds that run dry before their strip ends, past the
/// picture, or end well before it.
pub fn audio_items(q: &Sequence, fps: f32, a: &Audio) -> Vec<Item> {
    let mut out = vec![];
    if a.peak > PEAK_MAX || a.clipped > 0 {
        let k = PEAK_AIM / a.peak.max(1e-6);
        let mut it = Item::new(
            "E_AUDIO_PEAK",
            format!(
                "the mix peaks at {} dBFS{}; keep it under -1 dBFS: vol x{} on every sound gives -1.5",
                num(db(a.peak)),
                if a.clipped > 0 {
                    format!(" ({} samples clipped)", a.clipped)
                } else {
                    String::new()
                },
                num(k as f64)
            ),
        );
        for s in &q.sounds {
            let v = match &s.vol {
                Keyed::Const(v) => num((v * k) as f64),
                Keyed::Keys(ks) => ks
                    .iter()
                    .map(|(f, v)| format!("{f}:{}", num((v * k) as f64)))
                    .collect::<Vec<_>>()
                    .join(","),
            };
            it = it.fix(format!("sound {} vol={v}", s.name));
        }
        out.push(it);
    }
    let pic = picture_span(q);
    let fade = |len: u32| (fps.round() as u32 / 2).min(len / 3).max(1);
    for (i, s) in q.sounds.iter().enumerate() {
        let Some(secs) = a.secs.get(i) else { continue };
        // the timeline frames the file has no sound for
        let [keep, silent] = sounding(q, s, s.frames, fps, a, *secs);
        if let Some(gap) = silent.filter(|g| g[1] - g[0] >= 2) {
            let mut it = Item::new(
                "E_AUDIO_SHORT",
                format!(
                    "sound {}: {} holds {} s, so it is silent from f{} to f{}",
                    s.name,
                    s.file,
                    num(*secs),
                    gap[0],
                    gap[1]
                ),
            );
            if let Some([k0, k1]) = keep {
                let len = (k1 - k0 + 1).max(1) as u32;
                it = it.fix(format!(
                    "sound {} frames={k0}..{k1} fade_out={}",
                    s.name,
                    fade(len)
                ));
            }
            out.push(it);
            continue;
        }
        let Some(p) = pic else { continue };
        let (late, early) = (s.frames[1] > p[1] + 2, s.frames[0] < p[0] - 2);
        if late || early {
            let a0 = if early { p[0] } else { s.frames[0] };
            let a1 = if late { p[1] } else { s.frames[1] };
            if a0 <= a1 {
                let mut f = format!("sound {} frames={a0}..{a1}", s.name);
                // a sound that follows a strip or has time= stays in place by itself; one played backwards loses
                // its head by itself, and its tail by the trim
                let timed = s.follow.is_some() || matches!(s.remap, Some(Remap::Time(_)));
                let mut fwd = s.clone();
                fwd.reverse = false;
                let trim = match s.reverse {
                    false => fwd.clock().at(a0 as f64),
                    true => {
                        let c = fwd.clock();
                        s.trim as f64 + c.at(s.frames[1] as f64) - c.at(a1 as f64)
                    }
                };
                if !timed && trim.round() as i32 != s.trim {
                    f += &format!(" trim={}", trim.round());
                }
                if late {
                    f += &format!(" fade_out={}", fade((a1 - a0 + 1) as u32));
                }
                let mut why = vec![];
                if early {
                    why.push(format!(
                        "starts {} frames before the picture (f{})",
                        p[0] - s.frames[0],
                        p[0]
                    ));
                }
                if late {
                    why.push(format!(
                        "runs {} frames past the picture (f{}): black frames with sound",
                        s.frames[1] - p[1],
                        p[1]
                    ));
                }
                out.push(
                    Item::new(
                        "E_AUDIO_LONG",
                        format!("sound {} {}", s.name, why.join(" and ")),
                    )
                    .fix(f),
                );
            }
        }
    }
    // the bed (longest sound) ending well before the picture
    if let (Some(p), Some((i, s))) = (
        pic,
        q.sounds.iter().enumerate().max_by_key(|(_, s)| s.len()),
    ) {
        let plen = (p[1] - p[0] + 1) as f64;
        let quiet = out
            .iter()
            .any(|it| it.text.starts_with(&format!("sound {}:", s.name)));
        if !quiet && s.len() as f64 >= 0.5 * plen && (s.frames[1] as f64) < p[1] as f64 - fps as f64
        {
            let mut it = Item::new(
                "E_AUDIO_ENDS",
                format!(
                    "the longest sound {} ends at f{}, {} s before the picture (f{}): a silent tail",
                    s.name,
                    s.frames[1],
                    num((p[1] - s.frames[1]) as f64 / fps as f64),
                    p[1]
                ),
            );
            let whole = [s.frames[0], p[1]];
            let more = a
                .secs
                .get(i)
                .is_some_and(|secs| sounding(q, s, whole, fps, a, *secs)[0] == Some(whole));
            if more {
                it = it.fix(format!("sound {} frames={}..{}", s.name, s.frames[0], p[1]));
            } else {
                it.text += "; its file has no more: end the picture there or use a longer file";
            }
            out.push(it);
        }
    }
    out
}

/// `inspect what=seq` with no edit yet, and the seq part of `inspect what=help`.
pub const SEQ_HELP: &str = "video edit lines (edit adds, sets and rm's them by name, like objects; render then renders the edit to one MP4 with audio):
seq fps=30 res=1920x1080 frames=1..300 bg=#000000   (optional; default: scene fps and size, first..last strip)
strip shot1 scene=<scene name or file.kiln> cam=CamA frames=1..150 ch=1   (a live shot; trim= skips scene frames, speed=)
time of any clip: speed=0.5 or keys speed=30:1,45:0.2,80:0.2,95:1 (ramp; 0 holds, <0 runs back) | time=1:0,40:39,80:39 (source frame keys; time=12 a freeze) | reverse=1
strip title text=\"KILN\" size=120 color=#ffcc00 pos=0.5,0.8 frames=20..110 ch=2 fade=12
strip logo image=logo.png frames=200..300 ch=3 scale=0.5 offset=0,-200 opacity=0.8 blend=over|add|mul
strip c color=#000000 / images=f_####.png / movie=clip.mp4 / adjust gain= lift= sat=
transitions: fade=N (cross, both ends) fade_in= fade_out= in=/out=wipe|wipe_left|wipe_up|wipe_down|black:N
sound music file=music.wav frames=1..300 vol=0.8 (or 1:0,30:0.8 keys) pan=-1..1 fade_in= fade_out= trim=, time as clips; keep_pitch=1; follow=clip1 (same time as that strip); loop=1 pitch=1.2 lowpass=800 (keys too)
sound from motion of an object or camera on screen: vol_from=\"Car.speed 0:0.1,20:1\" pitch_from=\"Car.height 0:0.8,5:1.4\" lowpass_from=\"Car.dist 2:12000,40:800\"
sound from a place: at=Car (or at=3,0,1) near=2: pans and gets quieter from 2 m on, heard from the camera
sound of physics hits: sound knocks hits=Ball,Box* frames=1..240 (built from the material; kind=wood|metal|glass|stone|plastic|rubber|soft, or file=knock.wav)
seq loudness=-14 peak=-1: LUFS and true-peak limit of the mix
higher ch draws on top; frames inclusive; text pos 0..1 from top-left. render (no Blender, GPU encode): no frames or a range = the MP4 with AAC audio, reviewed (each scene strip as its scene says, pt or fast; mode=fast out=x.mp4 = all fast, 32 samples; spp=8 about 4 times quicker); listed frames or mode=fast = a contact sheet. inspect what=seq: the edit per channel, sounds, mix peak and every item with its fix.";

#[cfg(feature = "render")]
pub mod text {
    //! Title checks that need the font (placement, size) or the composited frame (contrast).
    use super::*;

    /// Text raster and its rectangle in output pixels (`x0, y0, x1, y1`).
    pub struct Boxed {
        pub rect: [f32; 4],
        pub w: u32,
        pub h: u32,
        pub alpha: Vec<u8>,
    }

    /// Where a text strip draws (as `kiln_seq::sources::Sources::ops`).
    pub fn boxed(st: &Strip, dir: &Path, wh: [u32; 2]) -> Result<Option<Boxed>, Item> {
        let StripKind::Text {
            text,
            font,
            size,
            color,
            pos,
        } = &st.kind
        else {
            return Ok(None);
        };
        let f = kiln_seq::sources::find_font(font.as_deref(), dir).map_err(|e| {
            Item::hard(
                "E_SEQ_FONT",
                format!("strip {}: {} ({})", st.name, e.msg, e.hint),
            )
        })?;
        let (w, h, px) = kiln_seq::sources::raster_text(&f, text, *size, *color)
            .map_err(|e| Item::hard("E_SEQ_FONT", format!("strip {}: {}", st.name, e.msg)))?;
        let (fw, fh) = (wh[0] as f32, wh[1] as f32);
        let (cx, cy) = (pos[0] * fw + st.offset[0], pos[1] * fh + st.offset[1]);
        let (hw, hh) = (w as f32 * st.scale / 2.0, h as f32 * st.scale / 2.0);
        Ok(Some(Boxed {
            rect: [cx - hw, cy - hh, cx + hw, cy + hh],
            w,
            h,
            alpha: px.chunks(4).map(|p| p[3]).collect(),
        }))
    }

    /// Titles cut by the frame edge or outside title-safe, and titles too small to read.
    pub fn boxes(scene: &Scene, q: &Sequence, dir: &Path, out: &mut Vec<Item>) {
        let wh = res(scene, q);
        let (fw, fh) = (wh[0] as f32, wh[1] as f32);
        for st in &q.strips {
            let StripKind::Text { size, pos, .. } = &st.kind else {
                continue;
            };
            let b = match boxed(st, dir, wh) {
                Ok(Some(b)) => b,
                Ok(None) => continue,
                Err(i) => {
                    out.push(i);
                    continue;
                }
            };
            let [x0, y0, x1, y1] = b.rect;
            let px = size * st.scale;
            if px < 0.025 * fh {
                out.push(
                    Item::new(
                        "E_TEXT_SMALL",
                        format!(
                            "strip {}: {}px text on a {}px-high frame reads small (titles 4%+ of the height)",
                            st.name,
                            num(px as f64),
                            wh[1]
                        ),
                    )
                    .fix(format!(
                        "strip {} size={}",
                        st.name,
                        (0.045 * fh / st.scale).ceil()
                    )),
                );
            }
            let (mx, my) = (0.05 * fw, 0.05 * fh);
            let cut = x0 < 0.0 || y0 < 0.0 || x1 > fw || y1 > fh;
            let unsafe_ = x0 < mx || y0 < my || x1 > fw - mx || y1 > fh - my;
            if !unsafe_ {
                continue;
            }
            // shrink to 88% of the width when wider, then move inside title-safe
            let mut k = 1.0f32;
            if x1 - x0 > 0.9 * fw {
                k = 0.88 * fw / (x1 - x0);
            }
            let (hw, hh) = ((x1 - x0) * k / 2.0, (y1 - y0) * k / 2.0);
            let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
            let ncx = cx.clamp(mx + hw, (fw - mx - hw).max(mx + hw));
            let ncy = cy.clamp(my + hh, (fh - my - hh).max(my + hh));
            let npos = [(ncx - st.offset[0]) / fw, (ncy - st.offset[1]) / fh];
            let mut f = format!("strip {}", st.name);
            if k < 1.0 {
                f += &format!(" size={}", (size * k).floor());
            }
            if (npos[0] - pos[0]).abs() > 1e-3 || (npos[1] - pos[1]).abs() > 1e-3 {
                f += &format!(" pos={},{}", num(npos[0] as f64), num(npos[1] as f64));
            }
            out.push(
                Item::new(
                    "E_TEXT_EDGE",
                    format!(
                        "strip {}: the text spans x {}..{} y {}..{} of {}x{}: {}",
                        st.name,
                        x0.round(),
                        x1.round(),
                        y0.round(),
                        y1.round(),
                        wh[0],
                        wh[1],
                        if cut {
                            "the frame edge cuts it"
                        } else {
                            "outside title-safe (5% in from each edge)"
                        }
                    ),
                )
                .fix(f),
            );
        }
    }

    fn lin(c: f32) -> f32 {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    }

    /// Relative luminance of display sRGB 0..1.
    pub fn lum(c: [f32; 3]) -> f32 {
        0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
    }

    /// WCAG contrast ratio of two luminances.
    ///
    /// ```
    /// use kiln_mcp::seqcheck::text::*;
    /// assert!((ratio(lum([1.0; 3]), lum([0.0; 3])) - 21.0).abs() < 0.01);
    /// ```
    pub fn ratio(a: f32, b: f32) -> f32 {
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// `m` grown by `r` pixels (square), separable.
    fn dilate(m: &[bool], w: usize, h: usize, r: usize) -> Vec<bool> {
        let mut a = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                a[y * w + x] = (x.saturating_sub(r)..(x + r + 1).min(w)).any(|xx| m[y * w + xx]);
            }
        }
        let mut b = vec![false; w * h];
        for y in 0..h {
            for x in 0..w {
                b[y * w + x] = (y.saturating_sub(r)..(y + r + 1).min(h)).any(|yy| a[yy * w + x]);
            }
        }
        b
    }

    /// Titles whose colour does not stand off what is right behind them (per column across the
    /// title), read on composited stills.
    pub fn contrast(q: &Sequence, dir: &Path, stills: &[kiln_seq::Still]) -> Vec<Item> {
        let mut out = vec![];
        for (st, f) in q
            .strips
            .iter()
            .filter(|s| matches!(s.kind, StripKind::Text { .. }))
            .zip(title_frames(q))
        {
            let StripKind::Text { color, .. } = &st.kind else {
                continue;
            };
            // text is drawn at its size in pixels whatever the output size: box it on the still
            let Some(img) = stills.iter().find(|s| s.frame == f) else {
                continue;
            };
            let wh = [img.w, img.h];
            let Ok(Some(b)) = boxed(st, dir, wh) else {
                continue;
            };
            // background right behind the strokes: rendered pixels 2..6 px from a glyph (in the
            // text's own pixels), per column across the title, so a bright patch under one word
            // shows even when the rest of the box is dark
            let [x0, y0, x1, y1] = b.rect;
            let (gw, gh) = (b.w as usize, b.h as usize);
            let glyph: Vec<bool> = b.alpha.iter().map(|a| *a > 0).collect();
            let core = dilate(&glyph, gw, gh, 1);
            let ring = dilate(&glyph, gw, gh, 6);
            let (ix0, iy0) = (x0.max(0.0) as u32, y0.max(0.0) as u32);
            let (ix1, iy1) = (x1.min(img.w as f32) as u32, y1.min(img.h as f32) as u32);
            let step = (((ix1.saturating_sub(ix0)) * (iy1.saturating_sub(iy0))) as f64 / 60_000.0)
                .sqrt()
                .max(1.0) as u32;
            let cols = (((x1 - x0) / (y1 - y0).max(1.0)).round() as usize).clamp(1, 8);
            let mut ys: Vec<Vec<f32>> = vec![vec![]; cols];
            let sc = st.scale.max(1e-3);
            for y in (iy0..iy1).step_by(step as usize) {
                for x in (ix0..ix1).step_by(step as usize) {
                    let (rx, ry) = (
                        ((x as f32 - x0) / sc) as usize,
                        ((y as f32 - y0) / sc) as usize,
                    );
                    if rx >= gw || ry >= gh || core[ry * gw + rx] || !ring[ry * gw + rx] {
                        continue;
                    }
                    let i = ((y * img.w + x) * 3) as usize;
                    let p = &img.rgb[i..i + 3];
                    let c = (((x as f32 - x0) / (x1 - x0).max(1.0)) * cols as f32) as usize;
                    ys[c.min(cols - 1)].push(lum([
                        p[0] as f32 / 255.0,
                        p[1] as f32 / 255.0,
                        p[2] as f32 / 255.0,
                    ]));
                }
            }
            let a = (color[3] * st.opacity.at(f as f64)).clamp(0.0, 1.0);
            // per column: (index, background luminance)
            let bgs: Vec<(usize, f32)> = ys
                .iter_mut()
                .enumerate()
                .filter(|(_, v)| v.len() >= 12)
                .map(|(c, v)| {
                    v.sort_by(|a, b| a.total_cmp(b));
                    (c, v[v.len() / 2])
                })
                .collect();
            if bgs.is_empty() {
                continue;
            }
            let worst = |l: f32| {
                bgs.iter()
                    .map(|(c, bg)| (*c, *bg, ratio(l * a + bg * (1.0 - a), *bg)))
                    .min_by(|x, y| x.2.total_cmp(&y.2))
                    .unwrap_or((0, 0.0, 21.0))
            };
            let (c, bg, r) = worst(lum([color[0], color[1], color[2]]));
            if r >= 3.0 {
                continue;
            }
            let hex = kiln_lang::seq::fmt_color(*color);
            let (best, br) = [("#ffffff", lum([1.0; 3])), ("#000000", 0.0)]
                .into_iter()
                .map(|(h, l)| (h, worst(l).2))
                .max_by(|x, y| x.1.total_cmp(&y.1))
                .unwrap_or(("#ffffff", 1.0));
            let at = if cols == 1 {
                String::new()
            } else {
                format!(
                    " at {}..{}% of its width",
                    c * 100 / cols,
                    (c + 1) * 100 / cols
                )
            };
            let mut it = Item::new(
                "E_TEXT_CONTRAST",
                format!(
                    "strip {}: {hex} text on what is right behind it at f{f}{at} (luminance {:.2}) is {:.1}:1; titles need 3:1+",
                    st.name, bg, r
                ),
            );
            if br >= 3.0 {
                it.text += &format!("; {best} gives {br:.1}:1 there");
                it = it.fix(format!("strip {} color={best}", st.name));
            } else {
                it.text += "; put a dark color strip (opacity=0.6) under it";
            }
            out.push(it);
        }
        out
    }
}

#[cfg(feature = "render")]
impl AudioCache {
    /// Decode (or reuse) every sound and mix the edit's range: peak and file lengths.
    pub fn analyse(&mut self, scene: &Scene, q: &Sequence, dir: &Path) -> Result<Audio, Item> {
        let ff = std::path::PathBuf::from("ffmpeg");
        let mut srcs = vec![];
        let mut secs = vec![];
        let hit = |s: &Sound, clip: Option<&[f32]>| {
            kiln_seq::hits::sound(q, s, Some(scene), dir, fps(scene, q), clip)
                .map(std::sync::Arc::new)
                .map_err(|e| Item::hard(e.code, format!("{} ({})", e.msg, e.hint)))
        };
        for s in &q.sounds {
            if s.hits.is_some() && s.file.is_empty() {
                srcs.push(hit(s, None)?);
                secs.push(f64::from(s.len()) / f64::from(fps(scene, q)));
                continue;
            }
            let p = dir.join(&s.file);
            let md = std::fs::metadata(&p).map_err(|_| {
                Item::hard(
                    "E_SEQ_FILE",
                    format!("sound {}: no file {}", s.name, s.file),
                )
            })?;
            let stamp = (md.modified().unwrap_or(std::time::UNIX_EPOCH), md.len());
            let data = match self.files.get(&p) {
                Some((t, n, d)) if (*t, *n) == stamp => d.clone(),
                _ => {
                    let d = std::sync::Arc::new(kiln_seq::audio::decode(&ff, &p).map_err(|e| {
                        Item::hard("E_AUDIO", format!("sound {}: {}", s.name, e.msg))
                    })?);
                    self.files.insert(p.clone(), (stamp.0, stamp.1, d.clone()));
                    d
                }
            };
            let data = match &s.hits {
                Some(_) => hit(s, Some(&data))?,
                None => data,
            };
            secs.push(data.len() as f64 / 2.0 / kiln_seq::audio::RATE as f64);
            srcs.push(data);
        }
        let Some(r) = q.range() else {
            return Ok(Audio::default());
        };
        let owned: Vec<Vec<f32>> = srcs.iter().map(|d| d.as_ref().clone()).collect();
        let edit = fps(scene, q);
        let links = kiln_seq::motion::links(q, Some(scene), dir, edit)
            .map_err(|e| Item::hard(e.code, format!("{} ({})", e.msg, e.hint)))?;
        let m = kiln_seq::audio::mix(q, &owned, r, edit, &links);
        Ok(Audio {
            peak: m.peak,
            clipped: m.clipped,
            secs,
            links,
            loudness: m.loudness,
        })
    }
}

#[cfg(test)]
#[cfg_attr(not(feature = "render"), allow(clippy::needless_update))] // `Audio` has fewer fields there
mod tests {
    use super::*;

    fn q(src: &str) -> Sequence {
        kiln_lang::seq::parse_seq(src).unwrap()
    }

    fn scene() -> Scene {
        kiln_lang::parse("kiln 1\nscene s\ntimeline fps=30 frames=1..100\ncam C\n").unwrap()
    }

    fn codes(items: &[Item]) -> Vec<&str> {
        items.iter().map(|i| i.code).collect()
    }

    #[test]
    fn gaps_pull_the_next_strip_back_when_the_one_before_cannot_grow() {
        let d = std::env::temp_dir();
        // the strip before is a scene shot already at its timeline's end: pull the next one back
        let s = q("strip a scene=s frames=1..100\nstrip b color=#ff0000 frames=111..140");
        let items = check(&scene(), &s, &d);
        assert_eq!(codes(&items), vec!["E_SEQ_GAP"]);
        assert_eq!(items[0].fixes, vec!["strip b frames=101..140".to_string()]);
        // a title alone over black is not a gap
        let s = q("strip t text=Hi frames=1..20\nstrip b color=#ff0000 frames=21..40");
        assert!(coverage_items(&s).is_empty());
    }

    fn coverage_items(s: &Sequence) -> Vec<Item> {
        let mut v = vec![];
        coverage(&scene(), s, &std::env::temp_dir(), &mut v);
        v
    }

    #[cfg(feature = "render")]
    #[test]
    fn a_clip_that_ends_early_or_leaves_bars_is_said() {
        let d = std::env::temp_dir().join(format!("kiln_strips_{}", std::process::id()));
        std::fs::create_dir_all(d.join("row")).unwrap();
        for i in 0..12 {
            let p = d.join(format!("row/f_{i:04}.png"));
            image::RgbImage::from_pixel(80, 34, image::Rgb([i * 9, 90, 200]))
                .save(p)
                .unwrap();
        }
        let film = |out: &str, more: &[&str]| {
            let ok = std::process::Command::new("ffmpeg")
                .args(["-v", "error", "-y"])
                .args(more)
                .arg(d.join(out))
                .status()
                .unwrap();
            assert!(ok.success(), "{out}");
        };
        let row = d.join("row/f_%04d.png").display().to_string();
        film(
            "film.mp4",
            &["-framerate", "30", "-i", &row, "-c:v", "mpeg4"],
        );
        let wide = d.join("film.mp4").display().to_string();
        film(
            "up.mp4",
            &["-display_rotation", "90", "-i", &wide, "-c", "copy"],
        );
        let with = |head: &str, line: &str| {
            check(
                &scene(),
                &q(&format!("seq fps=30 res=1920x1080{head}\n{line}")),
                &d,
            )
        };
        let at = |line: &str| with("", line);

        for src in ["movie=film.mp4", "images=row/f_####.png"] {
            let v = at(&format!("strip a {src} frames=1..20 scale=1.4"));
            assert_eq!(codes(&v), ["E_SEQ_RANGE"], "{src}");
            assert!(
                v[0].text
                    .contains("ends at f11: the last 8 frames hold still"),
                "{}",
                v[0].text
            );
            assert_eq!(v[0].fixes, ["strip a frames=1..12"]);
            // as long as it is, and slower
            assert!(at(&format!("strip a {src} frames=1..12 scale=1.4")).is_empty());
            assert!(at(&format!("strip a {src} frames=1..20 speed=0.5 scale=1.4")).is_empty());

            let v = at(&format!("strip a {src} frames=1..12"));
            assert_eq!(codes(&v), ["E_SEQ_BARS"], "{src}");
            assert!(
                v[0].text.contains("bars of 132 px above and below"),
                "{}",
                v[0].text
            );
            assert_eq!(v[0].fixes, ["strip a scale=1.324"]);
            assert!(
                at(&v[0].fixes[0].replace("strip a", &format!("strip a {src} frames=1..12")))
                    .is_empty()
            );
        }
        // upright in a wide edit: filling it would cut most of it off
        let v = at("strip a movie=up.mp4 frames=1..12");
        assert_eq!(codes(&v), ["E_SEQ_BARS"]);
        assert!(
            v[0].text.contains("34x80") && v[0].fixes.is_empty(),
            "{}",
            v[0].text
        );
        // decided: a named background, something under it
        assert!(with(" bg=#000000", "strip a movie=up.mp4 frames=1..12").is_empty());
        assert!(
            at("strip b color=#203040 frames=1..12\nstrip a movie=up.mp4 frames=1..12 ch=2")
                .is_empty()
        );
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn hidden_strips_move_above_without_colliding() {
        let s = q("strip a color=#ff0000 frames=1..50\nstrip b color=#00ff00 frames=1..50 ch=2\nstrip top color=#000000 frames=1..50 ch=3");
        let items = coverage_items(&s);
        let fixes: Vec<&str> = items
            .iter()
            .flat_map(|i| &i.fixes)
            .map(|f| f.as_str())
            .collect();
        assert_eq!(fixes, vec!["strip a ch=4", "strip b ch=5"]);
        // a crossfade in is not hiding
        let s = q("strip a color=#ff0000 frames=1..50\nstrip b color=#00ff00 frames=30..80 ch=2 fade_in=21");
        assert!(coverage_items(&s).is_empty());
    }

    #[test]
    fn audio_items_peak_short_long_and_ends() {
        let s = q("strip a color=#000 frames=1..90\nsound m file=m.wav frames=1..120 vol=1.5\nsound v file=v.wav frames=10..40 vol=1:0,10:1");
        let a = Audio {
            peak: 1.3,
            clipped: 10,
            secs: vec![2.0, 5.0],
            ..Default::default()
        };
        let items = audio_items(&s, 30.0, &a);
        assert_eq!(codes(&items), vec!["E_AUDIO_PEAK", "E_AUDIO_SHORT"]);
        let k = PEAK_AIM / 1.3;
        assert_eq!(
            items[0].fixes[0],
            format!("sound m vol={}", num((1.5 * k) as f64))
        );
        assert_eq!(
            items[0].fixes[1],
            format!("sound v vol=1:0,10:{}", num(k as f64))
        );
        // m holds 2 s = 60 frames: silent from f61
        assert!(
            items[1].text.contains("silent from f61 to f120"),
            "{}",
            items[1].text
        );
        assert_eq!(items[1].fixes[0], "sound m frames=1..60 fade_out=15");
        // a long enough file past the picture: cut it at the picture's end with a fade
        let a = Audio {
            peak: 0.5,
            clipped: 0,
            secs: vec![10.0, 5.0],
            ..Default::default()
        };
        let items = audio_items(&s, 30.0, &a);
        assert_eq!(codes(&items), vec!["E_AUDIO_LONG"]);
        assert_eq!(items[0].fixes[0], "sound m frames=1..90 fade_out=15");
        // the bed ends two seconds early but the file has more: lengthen it
        let s = q("strip a color=#000 frames=1..300\nsound m file=m.wav frames=1..240");
        let a = Audio {
            peak: 0.5,
            clipped: 0,
            secs: vec![12.0],
            ..Default::default()
        };
        let items = audio_items(&s, 30.0, &a);
        assert_eq!(codes(&items), vec!["E_AUDIO_ENDS"]);
        assert_eq!(items[0].fixes[0], "sound m frames=1..300");
    }

    #[test]
    fn ranges_offer_the_strip_that_fits() {
        let s = q("strip a scene=s cam=C frames=1..150 speed=1");
        let mut v = vec![];
        ranges(&scene(), &s, &std::env::temp_dir(), &mut v);
        assert_eq!(codes(&v), vec!["E_SEQ_RANGE"]);
        assert_eq!(v[0].fixes, vec!["strip a frames=1..100".to_string()]);
        assert!(v[0].text.contains("speed=0.664"), "{}", v[0].text);
    }

    /// Codes and fixes of a strip on the 100-frame scene.
    fn range_of(line: &str) -> Vec<String> {
        let mut v = vec![];
        ranges(&scene(), &q(line), &std::env::temp_dir(), &mut v);
        v.into_iter().flat_map(|i| i.fixes).collect()
    }

    #[test]
    fn keyed_time_is_checked_as_it_plays() {
        for (what, long, just, fix) in [
            // 1 to f50, then half: f149 is source frame 98.75; f151 is 99.75
            (
                "speed keys",
                "frames=1..160 speed=50:1,51:0.5",
                "frames=1..150 speed=50:1,51:0.5",
                "frames=1..150",
            ),
            (
                "time keys",
                "frames=1..60 time=1:0,60:118",
                "frames=1..60 time=1:0,60:99",
                "frames=1..50",
            ),
            (
                "reverse",
                "frames=1..140 reverse=1",
                "frames=1..100 reverse=1",
                "frames=1..100",
            ),
            (
                "hold",
                "frames=1..200 speed=110:1,111:0",
                "frames=1..200 speed=99:1,100:0",
                "frames=1..100",
            ),
        ] {
            let l = |t: &str| format!("strip a scene=s cam=C {t}");
            assert_eq!(range_of(&l(long)), [format!("strip a {fix}")], "{what}");
            let mut v = vec![];
            ranges(&scene(), &q(&l(just)), &std::env::temp_dir(), &mut v);
            assert!(v.is_empty(), "{what}: {}", v[0].text);
        }
        // running back past the first frame counts too
        let mut v = vec![];
        let s = q("strip a scene=s frames=1..60 speed=10:1,20:-1");
        ranges(&scene(), &s, &std::env::temp_dir(), &mut v);
        assert_eq!(codes(&v), vec!["E_SEQ_RANGE"]);
    }

    #[test]
    fn keyed_sounds_run_dry_where_the_mix_does() {
        // files of 2 s = 60 frames
        for (what, long, just, fix) in [
            (
                "speed keys",
                "frames=1..100 speed=1:2",
                "frames=1..30 speed=1:2",
                "frames=1..30",
            ),
            (
                "time keys",
                "frames=1..60 time=1:0,61:120",
                "frames=1..60 time=1:0,61:60",
                "frames=1..30",
            ),
            (
                "reverse",
                "frames=1..90 reverse=1",
                "frames=1..60 reverse=1",
                "frames=1..60",
            ),
            (
                "hold",
                "frames=1..90 speed=80:1,81:0",
                "frames=1..90 speed=55:1,56:0",
                "frames=1..60",
            ),
        ] {
            let of = |t: &str| {
                let s = q(&format!(
                    "strip a color=#000 frames=1..100\nsound m file=m.wav {t}"
                ));
                let a = Audio {
                    peak: 0.5,
                    secs: vec![2.0],
                    ..Default::default()
                };
                audio_items(&s, 30.0, &a)
            };
            let v = of(long);
            assert_eq!(codes(&v), vec!["E_AUDIO_SHORT"], "{what}");
            assert!(
                v[0].fixes[0].starts_with(&format!("sound m {fix} ")),
                "{what}: {}",
                v[0].fixes[0]
            );
            let v: Vec<_> = of(just)
                .into_iter()
                .filter(|i| i.code == "E_AUDIO_SHORT")
                .collect();
            assert!(v.is_empty(), "{what}: {}", v[0].text);
        }
    }

    #[cfg(feature = "render")]
    #[test]
    fn a_followed_sound_is_checked_on_the_strips_clock() {
        // half speed: 100 timeline frames need 50 source frames; the scene runs at 15 fps, so twice the seconds
        let s = q("strip a scene=s frames=1..100 speed=0.5\nsound m file=m.wav follow=a");
        let a = |links| Audio {
            peak: 0.5,
            secs: vec![2.0],
            links,
            ..Default::default()
        };
        assert!(audio_items(&s, 30.0, &a(Default::default())).is_empty());
        let mut links = kiln_seq::motion::Links::default();
        links.scene_fps.insert("a".into(), 15.0);
        let v = audio_items(&s, 30.0, &a(links));
        assert_eq!(
            v[0].fixes,
            vec!["sound m frames=1..60 fade_out=15".to_string()]
        );
    }

    #[cfg(feature = "render")]
    #[test]
    fn pitch_and_loops_change_how_long_a_file_lasts() {
        let a = Audio {
            peak: 0.5,
            secs: vec![2.0],
            ..Default::default()
        };
        let of = |t: &str| {
            let s = q(&format!(
                "strip a color=#000 frames=1..60\nsound m file=m.wav frames=1..60 {t}"
            ));
            audio_items(&s, 30.0, &a)
        };
        assert!(of("").is_empty());
        // an octave up the file lasts half as long, unless only the pitch moves or it repeats
        let v = of("pitch=2");
        assert_eq!(
            v[0].fixes,
            vec!["sound m frames=1..30 fade_out=10".to_string()]
        );
        assert!(of("pitch=2 keep_pitch=1").is_empty());
        assert!(of("pitch=2 loop=1").is_empty());
    }
}

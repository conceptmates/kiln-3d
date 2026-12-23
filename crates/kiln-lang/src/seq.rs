//! Sequencer lines of a `.kiln` file: `seq`, `strip`, `sound` (one line per strip).
//!
//! ```text
//! seq fps=30 res=1920x1080 frames=1..120 bg=#000000          (optional header)
//! strip s1 scene=main cam=Cam frames=1..60 ch=1
//! strip t1 text="KILN" size=120 color=#ffcc00 pos=0.5,0.8 frames=10..50 ch=2 fade=6
//! strip w1 image=logo.png frames=40..90 ch=3 in=wipe:12 blend=add opacity=0.8
//! strip g1 adjust sat=0 frames=60..90 ch=4
//! sound m1 file=music.wav frames=1..120 vol=0.8 fade_out=24
//! sound v1 file=vo.flac frames=20..80 vol=20:0,30:1 pan=-0.3
//! strip c1 movie=run.mp4 frames=1..120 ch=5 speed=30:1,45:0.2,80:0.2,95:1   (speed ramp)
//! sound e1 file=engine.wav frames=1..120 loop=1 vol_from="Car.speed 0:0.1,20:1" pitch_from="Car.speed 0:0.7,20:1.5"
//! sound a1 file=run.mp4 follow=c1 keep_pitch=1   (the clip's own sound, same time)
//! ```
//!
//! Strip types: `scene=` (name of the scene in this file, or a `.kiln` path; `cam=`), `image=`,
//! `images=` (`f_####.png` or a directory), `movie=`, `color=`, `text=` (`font= size= color=
//! pos=`), `adjust` (`gain= lift= sat=`). Every strip: `frames=a..b` (inclusive, required)
//! `ch=` `trim=` `speed=` (or keys) `time=` (source frame, keys) `reverse=1` `opacity=` `blend=over|add|mul` `offset=x,y` `scale=`, transitions
//! `fade=N` / `fade_in=N` / `fade_out=N` (crossfade with what is below) and
//! `in=`/`out=` `wipe|wipe_left|wipe_up|wipe_down|black:N`. Keyed values: `1:0,30:1`
//! (`frame:value` pairs). Sequencer colours are display sRGB.
//!
//! [`parse_doc`] splits a file into the 3D scene (the main [`crate::parse`]) and the sequence;
//! [`print_doc`] is canonical and `parse_doc(print_doc(d)) == d`.
//!
//! ```
//! let src = "kiln 1\nstrip t1 text=\"KILN\" frames=10..50 ch=2 fade=6\nsound m1 file=music.wav frames=1..120 vol=0.8 fade_out=24\n";
//! let d = kiln_lang::seq::parse_doc(src).unwrap();
//! assert!(d.scene.is_none());
//! assert_eq!(d.seq.strips[0].tin.frames, 6);
//! assert_eq!(kiln_lang::seq::print_doc(&d), src);
//! ```
use crate::lex::{atoms, split, tokenize, unquote, Atom, Tok};
use crate::num::fmt_f32;
use crate::print::{is_ident, quote};
use crate::Error;
use kiln_ir::seq::*;
use kiln_ir::{ObjKind, Scene};
use std::collections::HashMap;

/// Statement words handled here (the rest of the file goes to the scene parser).
pub const SEQ_KEYWORDS: [&str; 3] = ["seq", "strip", "sound"];

const SEQ_KEYS: &[&str] = &["fps", "res", "frames", "bg", "loudness", "peak"];
const KIND_KEYS: &[&str] = &["scene", "image", "images", "movie", "text", "color"];
const STRIP_KEYS: &[&str] = &[
    "scene", "cam", "image", "images", "movie", "color", "text", "font", "size", "pos", "gain",
    "lift", "sat", "frames", "ch", "trim", "speed", "time", "reverse", "opacity", "blend",
    "offset", "scale", "fade", "fade_in", "fade_out", "in", "out",
];
const SOUND_KEYS: &[&str] = &[
    "file",
    "frames",
    "follow",
    "trim",
    "speed",
    "time",
    "reverse",
    "keep_pitch",
    "pitch",
    "lowpass",
    "loop",
    "vol_from",
    "pitch_from",
    "lowpass_from",
    "at",
    "hits",
    "kind",
    "near",
    "vol",
    "pan",
    "fade",
    "fade_in",
    "fade_out",
];

/// A `.kiln` file: the 3D scene (absent in a sequencer-only file) and the sequence.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    pub scene: Option<Scene>,
    pub seq: Sequence,
}

/// `true` if `line` is a sequencer statement.
///
/// ```
/// assert!(kiln_lang::seq::is_seq_line("  strip a color=#000 frames=1..2"));
/// assert!(!kiln_lang::seq::is_seq_line("obj A"));
/// ```
pub fn is_seq_line(line: &str) -> bool {
    let w = line.split_whitespace().next().unwrap_or("");
    SEQ_KEYWORDS.iter().any(|k| w.eq_ignore_ascii_case(k))
}

/// Parse a whole `.kiln` file: sequencer lines here, the rest with [`crate::parse`] (line
/// numbers kept). Scene references (`scene=`, `cam=`) are checked against the file's scene.
pub fn parse_doc(src: &str) -> Result<Doc, Vec<Error>> {
    // one edit reads the same long text several times, before and after it is written
    static LAST: std::sync::Mutex<Vec<(String, Doc)>> = std::sync::Mutex::new(vec![]);
    if src.len() < LONG {
        return read_doc(src);
    }
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(i) = last.iter().position(|(t, _)| t == src) {
        let hit = last.remove(i);
        last.insert(0, hit);
        return Ok(last[0].1.clone());
    }
    drop(last);
    let d = read_doc(src)?;
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    last.insert(0, (src.to_string(), d.clone()));
    last.truncate(3);
    Ok(d)
}

/// Texts of this many bytes are kept by [`parse_doc`], the last three of them.
const LONG: usize = 100_000;

fn read_doc(src: &str) -> Result<Doc, Vec<Error>> {
    let mut rest = String::with_capacity(src.len());
    let mut seq_src = String::new();
    let mut has_scene = false;
    // a line of code may start with any word
    let code = crate::code::inside(src);
    let block = crate::matgraph::inside(src, &code);
    let inside = |i: usize| code[i] || block[i];
    for (i, line) in src.lines().enumerate() {
        if !inside(i) && is_seq_line(line) {
            seq_src.push_str(line);
            seq_src.push('\n');
            rest.push('\n');
        } else {
            let first = line.split_whitespace().next().unwrap_or("");
            if !first.is_empty() && !first.starts_with('#') && first != "kiln" {
                has_scene = true;
            }
            rest.push_str(line);
            rest.push('\n');
            seq_src.push('\n');
        }
    }
    let mut errs = vec![];
    let scene = if has_scene {
        match crate::parse(&rest) {
            Ok(s) => Some(s),
            Err(e) => {
                errs.extend(e);
                None
            }
        }
    } else {
        // still check the header line(s)
        if let Err(e) = crate::parse(&rest) {
            errs.extend(e);
        }
        None
    };
    let seq = match parse_seq(&seq_src) {
        Ok(q) => Some(q),
        Err(e) => {
            errs.extend(e);
            None
        }
    };
    if let (Some(q), Some(s)) = (&seq, &scene) {
        check_refs(src, q, s, &mut errs);
    }
    if !errs.is_empty() {
        errs.sort_by_key(|e| (e.line, e.col));
        return Err(errs);
    }
    Ok(Doc {
        scene,
        seq: seq.unwrap_or_default(),
    })
}

/// The 3D scene of a `.kiln` file, for tools that work on the scene only (export, parts,
/// Blender, checks): `seq`/`strip`/`sound` lines are checked and left out. A file that holds only
/// a video edit is an error naming `kiln seq`.
///
/// ```
/// let s = kiln_lang::seq::parse_scene("kiln 1\nscene s\nobj A\nstrip a scene=s frames=1..10\n").unwrap();
/// assert_eq!(s.objects.len(), 1);
/// let e = kiln_lang::seq::parse_scene("kiln 1\nstrip a color=#000 frames=1..10\n").unwrap_err();
/// assert!(e[0].msg.contains("only a video edit"));
/// ```
pub fn parse_scene(src: &str) -> Result<Scene, Vec<Error>> {
    let d = parse_doc(src)?;
    match d.scene {
        Some(s) => Ok(s),
        None if d.seq.strips.is_empty() && d.seq.sounds.is_empty() => crate::parse(src),
        None => Err(vec![Error::new(
            1,
            1,
            "this file holds only a video edit (seq/strip/sound lines), no 3D scene",
            "render it with `kiln seq <file>` or the MCP render tool",
        )]),
    }
}

/// `src` with its scene replaced by `scene`, keeping its video edit lines (writers that change
/// the scene of a file that may also hold an edit).
///
/// ```
/// let src = "kiln 1\nscene s\nstrip a scene=s frames=1..10\n";
/// let mut s = kiln_lang::seq::parse_scene(src).unwrap();
/// s.name = "s".into();
/// assert!(kiln_lang::seq::with_scene(src, &s).contains("strip a scene=s frames=1..10"));
/// ```
pub fn with_scene(src: &str, scene: &Scene) -> String {
    let seq = parse_doc(src).map(|d| d.seq).unwrap_or_default();
    print_doc(&Doc {
        scene: Some(scene.clone()),
        seq,
    })
}

fn line_of(src: &str, name: &str) -> usize {
    src.lines()
        .position(|l| is_seq_line(l) && l.split_whitespace().nth(1) == Some(name))
        .map_or(0, |i| i + 1)
}

fn check_refs(src: &str, q: &Sequence, s: &Scene, errs: &mut Vec<Error>) {
    for st in &q.strips {
        let StripKind::Scene { scene, cam } = &st.kind else {
            continue;
        };
        if scene.ends_with(".kiln") {
            continue;
        }
        let no = line_of(src, &st.name);
        if *scene != s.name {
            errs.push(Error::new(
                no,
                1,
                format!("strip {}: unknown scene '{scene}'", st.name),
                format!(
                    "the scene in this file is '{}'; or give a .kiln path",
                    s.name
                ),
            ));
            continue;
        }
        if let Some(c) = cam {
            let ok = s
                .objects
                .iter()
                .any(|o| o.name == *c && matches!(o.kind, ObjKind::Camera(_)));
            if !ok {
                let cams: Vec<&str> = s
                    .objects
                    .iter()
                    .filter(|o| matches!(o.kind, ObjKind::Camera(_)))
                    .map(|o| o.name.as_str())
                    .collect();
                errs.push(Error::new(
                    no,
                    1,
                    format!("strip {}: no camera '{c}' in scene {}", st.name, s.name),
                    format!("cameras: {}", cams.join(" ")),
                ));
            }
        }
    }
}

/// Canonical text of a doc: the scene (or `kiln 1`), then the sequence.
pub fn print_doc(d: &Doc) -> String {
    let mut out = match &d.scene {
        Some(s) => crate::print(s),
        None => "kiln 1\n".to_string(),
    };
    out.push_str(&print_seq(&d.seq));
    out
}

// ------------------------------------------------------------------------------------ parse

struct Line {
    no: usize,
    kw: String,
    name: Option<Tok>,
    pos: Vec<Tok>,
    kv: Vec<(Tok, Tok)>,
}

fn lev(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for j in 0..b.len() {
            let cur = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != b[j]))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            prev = cur;
        }
    }
    row[b.len()]
}

fn key_hint(key: &str, keys: &[&str]) -> String {
    let near = keys
        .iter()
        .map(|k| (lev(key, k), *k))
        .min()
        .filter(|(d, _)| *d <= 2)
        .map(|(_, k)| format!("did you mean '{k}'? "))
        .unwrap_or_default();
    format!("{near}keys: {}", keys.join(" "))
}

fn int(t: &Tok, no: usize) -> Result<i32, Error> {
    t.text
        .parse::<i32>()
        .map_err(|_| Error::new(no, t.col, format!("bad integer '{}'", t.text), "e.g. 12"))
}

fn uint(t: &Tok, no: usize) -> Result<u32, Error> {
    t.text.parse::<u32>().map_err(|_| {
        Error::new(
            no,
            t.col,
            format!("bad count '{}'", t.text),
            "a whole number >= 0, e.g. 6",
        )
    })
}

fn float(t: &Tok, no: usize) -> Result<f32, Error> {
    let v = t
        .text
        .parse::<f32>()
        .map_err(|_| Error::new(no, t.col, format!("bad number '{}'", t.text), "e.g. 0.5"))?;
    if !v.is_finite() {
        return Err(Error::new(no, t.col, "number is not finite", "e.g. 0.5"));
    }
    Ok(v)
}

fn floats(t: &Tok, no: usize, n: usize, eg: &str) -> Result<Vec<f32>, Error> {
    let parts = split(t, ',');
    if parts.len() != n {
        return Err(Error::new(
            no,
            t.col,
            format!("expected {n} numbers, got '{}'", t.text),
            format!("e.g. {eg}"),
        ));
    }
    parts.iter().map(|p| float(p, no)).collect()
}

fn range(t: &Tok, no: usize) -> Result<[i32; 2], Error> {
    let s = t.text.trim_matches(|c| c == '[' || c == ']');
    let (a, b) = s
        .split_once("..")
        .or_else(|| s.split_once(','))
        .ok_or_else(|| {
            Error::new(
                no,
                t.col,
                format!("bad frame range '{}'", t.text),
                "write start..end, e.g. 1..60",
            )
        })?;
    let p = |x: &str| {
        x.trim().parse::<i32>().map_err(|_| {
            Error::new(
                no,
                t.col,
                format!("bad frame range '{}'", t.text),
                "write start..end, e.g. 1..60",
            )
        })
    };
    let r = [p(a)?, p(b)?];
    if r[1] < r[0] {
        return Err(Error::new(
            no,
            t.col,
            format!("frame range {}..{} ends before it starts", r[0], r[1]),
            "write start..end with start <= end",
        ));
    }
    Ok(r)
}

/// sRGB colour: `#rgb`, `#rrggbb`, `#rrggbbaa`, or `r,g,b[,a]` in 0..1.
fn color(t: &Tok, no: usize) -> Result<[f32; 4], Error> {
    let bad = || {
        Error::new(
            no,
            t.col,
            format!("bad colour '{}'", t.text),
            "#rrggbb[aa] or r,g,b[,a] in 0..1 (display sRGB)",
        )
    };
    if let Some(h) = t.text.strip_prefix('#') {
        let h: String = if h.len() == 3 {
            h.chars().flat_map(|c| [c, c]).collect()
        } else {
            h.to_string()
        };
        if !(h.len() == 6 || h.len() == 8) || !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err(bad());
        }
        let mut c = [1.0f32; 4];
        for (i, v) in c.iter_mut().enumerate().take(h.len() / 2) {
            *v = u8::from_str_radix(&h[2 * i..2 * i + 2], 16).map_err(|_| bad())? as f32 / 255.0;
        }
        return Ok(c);
    }
    let parts = split(t, ',');
    if parts.len() != 3 && parts.len() != 4 {
        return Err(bad());
    }
    let mut c = [1.0f32; 4];
    for (i, p) in parts.iter().enumerate() {
        c[i] = float(p, no)?;
    }
    Ok(c)
}

fn keyed(t: &Tok, no: usize) -> Result<Keyed, Error> {
    if !t.text.contains(':') {
        return float(t, no).map(Keyed::Const);
    }
    let mut keys: Vec<(i32, f32)> = vec![];
    for p in split(t, ',') {
        let (f, v) = p.text.split_once(':').ok_or_else(|| {
            Error::new(
                no,
                p.col,
                format!("bad key '{}'", p.text),
                "keys are frame:value pairs, e.g. 1:0,30:1",
            )
        })?;
        let f = int(
            &Tok {
                text: f.into(),
                col: p.col,
            },
            no,
        )?;
        let v = float(
            &Tok {
                text: v.into(),
                col: p.col,
            },
            no,
        )?;
        if keys.last().is_some_and(|k| k.0 >= f) {
            return Err(Error::new(
                no,
                p.col,
                format!("key frame {f} is not after the previous key"),
                "list keys in increasing frame order",
            ));
        }
        keys.push((f, v));
    }
    Ok(Keyed::Keys(keys))
}

fn trans(t: &Tok, no: usize) -> Result<Transition, Error> {
    let (k, n) = t.text.split_once(':').unwrap_or((&t.text, ""));
    let kind = TransKind::parse(&k.to_lowercase()).ok_or_else(|| {
        Error::new(
            no,
            t.col,
            format!("unknown transition '{k}'"),
            format!(
                "{} (with :frames, e.g. wipe:12)",
                TransKind::NAMES.join(" ")
            ),
        )
    })?;
    if kind == TransKind::Cut {
        return Ok(Transition::default());
    }
    if n.is_empty() {
        return Err(Error::new(
            no,
            t.col,
            format!("transition '{k}' needs a length"),
            format!("e.g. {k}:12 (frames)"),
        ));
    }
    let frames = uint(
        &Tok {
            text: n.into(),
            col: t.col,
        },
        no,
    )?;
    Ok(if frames == 0 {
        Transition::default()
    } else {
        Transition::new(kind, frames)
    })
}

fn cross(n: u32) -> Transition {
    if n == 0 {
        Transition::default()
    } else {
        Transition::new(TransKind::Cross, n)
    }
}

fn lines(src: &str) -> (Vec<Line>, Vec<Error>) {
    let mut out = vec![];
    let mut errs = vec![];
    for (i, l) in src.lines().enumerate() {
        let no = i + 1;
        let toks = match tokenize(l, no) {
            Ok(t) => t,
            Err(e) => {
                errs.push(e);
                continue;
            }
        };
        let mut at = atoms(toks).into_iter();
        let kw = match at.next() {
            Some(Atom::Pos(t)) => t.text.to_lowercase(),
            Some(Atom::Kv(k, _)) => {
                errs.push(Error::new(
                    no,
                    k.col,
                    format!("line starts with '{}='", k.text),
                    "start with strip/sound/seq",
                ));
                continue;
            }
            None => continue,
        };
        let mut ln = Line {
            no,
            kw,
            name: None,
            pos: vec![],
            kv: vec![],
        };
        for a in at {
            match a {
                Atom::Pos(t) if ln.name.is_none() && ln.kw != "seq" => ln.name = Some(t),
                Atom::Pos(t) => ln.pos.push(t),
                Atom::Kv(k, v) => {
                    let k = Tok {
                        text: k.text.to_lowercase(),
                        col: k.col,
                    };
                    if let Some((d, _)) = ln.kv.iter().find(|(d, _)| d.text == k.text) {
                        errs.push(Error::new(
                            no,
                            k.col,
                            format!("'{}' given twice", k.text),
                            format!("first at column {}", d.col),
                        ));
                        continue;
                    }
                    ln.kv.push((k, v))
                }
            }
        }
        out.push(ln);
    }
    (out, errs)
}

/// Parse sequencer lines only (`seq`, `strip`, `sound`; blank and `#` lines skipped).
///
/// ```
/// let q = kiln_lang::seq::parse_seq("strip s1 scene=main frames=1..60 ch=1").unwrap();
/// assert_eq!(q.strips[0].frames, [1, 60]);
/// let e = kiln_lang::seq::parse_seq("strip s1 colr=#000 frames=1..2").unwrap_err();
/// assert!(e[0].hint.contains("did you mean 'color'"), "{}", e[0].hint);
/// ```
pub fn parse_seq(src: &str) -> Result<Sequence, Vec<Error>> {
    let (ls, mut errs) = lines(src);
    let mut q = Sequence::default();
    let mut names: HashMap<String, usize> = HashMap::new();
    let mut seen_seq = None;
    let clips = clips(&ls);
    for ln in &ls {
        let r = match ln.kw.as_str() {
            "seq" => {
                if let Some(prev) = seen_seq {
                    Err(Error::new(
                        ln.no,
                        1,
                        "second seq line",
                        format!("merge it into line {prev}"),
                    ))
                } else {
                    seen_seq = Some(ln.no);
                    seq_line(ln, &mut q)
                }
            }
            "strip" | "sound" => match &ln.name {
                None => Err(Error::new(
                    ln.no,
                    1,
                    format!("{} needs a name", ln.kw),
                    format!("e.g. `{} s1 ...`", ln.kw),
                )),
                Some(n) if names.contains_key(&n.text) => Err(Error::new(
                    ln.no,
                    n.col,
                    format!("name '{}' already used", n.text),
                    format!("line {}; pick another name", names[&n.text]),
                )),
                Some(n) => {
                    names.insert(n.text.clone(), ln.no);
                    if ln.kw == "strip" {
                        strip_line(ln, n).map(|s| q.strips.push(s))
                    } else {
                        sound_line(ln, n, &clips).map(|s| q.sounds.push(s))
                    }
                }
            },
            other => Err(Error::new(
                ln.no,
                1,
                format!("unknown sequencer statement '{other}'"),
                "seq strip sound",
            )),
        };
        if let Err(e) = r {
            errs.push(e);
        }
    }
    // channel overlaps
    for (i, a) in q.strips.iter().enumerate() {
        for b in &q.strips[..i] {
            if a.ch == b.ch && a.frames[0] <= b.frames[1] && b.frames[0] <= a.frames[1] {
                let free = (1..)
                    .find(|c| {
                        !q.strips.iter().any(|s| {
                            s.ch == *c && s.frames[0] <= a.frames[1] && a.frames[0] <= s.frames[1]
                        })
                    })
                    .unwrap_or(a.ch + 1);
                errs.push(Error::new(
                    names.get(&a.name).copied().unwrap_or(0),
                    1,
                    format!(
                        "strip {} overlaps {} on ch={} (frames {}..{} vs {}..{})",
                        a.name, b.name, a.ch, a.frames[0], a.frames[1], b.frames[0], b.frames[1]
                    ),
                    format!("put it on ch={free}, or move it"),
                ));
            }
        }
    }
    if errs.is_empty() {
        Ok(q)
    } else {
        Err(errs)
    }
}

fn unknown_pos(ln: &Line, keys: &[&str]) -> Result<(), Error> {
    match ln.pos.first() {
        Some(t) => Err(Error::new(
            ln.no,
            t.col,
            format!("unexpected word '{}'", t.text),
            format!("values are key=value; {}", key_hint(&t.text, keys)),
        )),
        None => Ok(()),
    }
}

fn within(t: &Tok, no: usize, lo: f32, hi: f32, hint: &str) -> Result<f32, Error> {
    let v = float(t, no)?;
    if (lo..=hi).contains(&v) {
        return Ok(v);
    }
    Err(Error::new(
        no,
        t.col,
        format!("{} is outside {lo}..{hi}", t.text),
        hint,
    ))
}

/// Keyed value whose every key lies in `lo..=hi`.
fn keyed_within(t: &Tok, no: usize, lo: f32, hi: f32, hint: &str) -> Result<Keyed, Error> {
    let k = keyed(t, no)?;
    let ok = |v: f32| (lo..=hi).contains(&v);
    let fine = match &k {
        Keyed::Const(v) => ok(*v),
        Keyed::Keys(ks) => ks.iter().all(|k| ok(k.1)),
    };
    if fine {
        return Ok(k);
    }
    Err(Error::new(
        no,
        t.col,
        format!("'{}' leaves {lo}..{hi}", t.text),
        hint,
    ))
}

/// `"Car.speed 0:0.2,20:1"`: a setting read off an object's motion.
fn drive(t: &Tok, no: usize, lo: f32, hi: f32) -> Result<Drive, Error> {
    let eg = "e.g. vol_from=\"Car.speed 0:0.2,20:1\" (object.speed|height|dist|side, then value:setting pairs)";
    let bad = |msg: String| Error::new(no, t.col, msg, eg);
    let s = unquote(t, no)?;
    let (from, keys) = s
        .trim()
        .rsplit_once(char::is_whitespace)
        .ok_or_else(|| bad(format!("'{s}' has no pairs")))?;
    let (obj, what) = from
        .trim()
        .rsplit_once('.')
        .ok_or_else(|| bad(format!("'{from}' is not object.motion")))?;
    let what = Motion::parse(&what.to_lowercase()).ok_or_else(|| {
        bad(format!(
            "unknown motion '{what}' ({})",
            Motion::NAMES.join(" ")
        ))
    })?;
    let mut out: Vec<(f32, f32)> = vec![];
    for p in keys.split(',') {
        let kv = p
            .split_once(':')
            .and_then(|(a, b)| Some((a.parse::<f32>().ok()?, b.parse::<f32>().ok()?)));
        let Some((x, v)) = kv.filter(|k| k.0.is_finite() && (lo..=hi).contains(&k.1)) else {
            return Err(bad(format!("bad pair '{p}' (settings {lo}..{hi})")));
        };
        if out.last().is_some_and(|k| k.0 >= x) {
            return Err(bad(format!("{x} is not above the pair before it")));
        }
        out.push((x, v));
    }
    Ok(Drive {
        obj: obj.trim().to_string(),
        what,
        keys: out,
    })
}

fn fmt_drive(d: &Drive) -> String {
    let keys: Vec<String> = d
        .keys
        .iter()
        .map(|(x, v)| format!("{}:{}", fmt_f32(*x), fmt_f32(*v)))
        .collect();
    quote(&format!("{}.{} {}", d.obj, d.what.name(), keys.join(",")))
}

fn seq_line(ln: &Line, q: &mut Sequence) -> Result<(), Error> {
    unknown_pos(ln, SEQ_KEYS)?;
    for (k, v) in &ln.kv {
        match k.text.as_str() {
            "fps" => {
                let f = float(v, ln.no)?;
                if f <= 0.0 {
                    return Err(Error::new(ln.no, v.col, "fps must be > 0", "e.g. fps=30"));
                }
                q.fps = Some(f)
            }
            "res" => {
                let (w, h) = v
                    .text
                    .split_once(['x', 'X', ','])
                    .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
                    .filter(|(w, h)| *w >= 2 && *h >= 2 && w % 2 == 0 && h % 2 == 0)
                    .ok_or_else(|| {
                        Error::new(
                            ln.no,
                            v.col,
                            format!("bad res '{}'", v.text),
                            "even WxH, e.g. 1920x1080",
                        )
                    })?;
                q.res = Some([w, h])
            }
            "frames" => q.frames = Some(range(v, ln.no)?),
            "bg" => q.bg = Some(color(v, ln.no)?),
            "loudness" => {
                q.loudness = Some(within(
                    v,
                    ln.no,
                    -40.0,
                    -5.0,
                    "LUFS, e.g. -14 (web) or -23 (TV)",
                )?)
            }
            "peak" => q.peak = Some(within(v, ln.no, -20.0, 0.0, "dBTP, e.g. -1")?),
            _ => {
                return Err(Error::new(
                    ln.no,
                    k.col,
                    format!("unknown seq key '{}'", k.text),
                    key_hint(&k.text, SEQ_KEYS),
                ))
            }
        }
    }
    Ok(())
}

fn strip_line(ln: &Line, name: &Tok) -> Result<Strip, Error> {
    let no = ln.no;
    let get = |k: &str| ln.kv.iter().find(|(x, _)| x.text == k).map(|(_, v)| v);
    // the kind: a kind key, or the `adjust` word
    let adjust = match ln.pos.first() {
        Some(t) if t.text.eq_ignore_ascii_case("adjust") => {
            if let Some(t2) = ln.pos.get(1) {
                return Err(Error::new(
                    no,
                    t2.col,
                    format!("unexpected word '{}'", t2.text),
                    "values are key=value",
                ));
            }
            true
        }
        Some(_) => {
            unknown_pos(ln, STRIP_KEYS)?;
            false
        }
        None => false,
    };
    for (k, _) in &ln.kv {
        if !STRIP_KEYS.contains(&k.text.as_str()) {
            return Err(Error::new(
                no,
                k.col,
                format!("unknown strip key '{}'", k.text),
                key_hint(&k.text, STRIP_KEYS),
            ));
        }
    }
    let kinds: Vec<&Tok> = ln
        .kv
        .iter()
        .filter(|(k, _)| KIND_KEYS.contains(&k.text.as_str()))
        .filter(|(k, _)| !(k.text == "color" && get("text").is_some()))
        .map(|(k, _)| k)
        .collect();
    let kind_err = |msg: String, col: usize| {
        Error::new(
            no,
            col,
            msg,
            "give one of scene= image= images= movie= color= text=, or the word adjust",
        )
    };
    if kinds.len() + usize::from(adjust) != 1 {
        return Err(match kinds.get(1) {
            Some(t) => kind_err(format!("strip {} has two types", name.text), t.col),
            None if adjust => kind_err(format!("strip {} has two types", name.text), kinds[0].col),
            None => kind_err(format!("strip {} has no type", name.text), name.col),
        });
    }
    let s = |k: &str| -> Result<String, Error> {
        get(k)
            .map(|v| unquote(v, no))
            .transpose()
            .map(|o| o.unwrap_or_default())
    };
    let f = |k: &str, d: f32| -> Result<f32, Error> { get(k).map_or(Ok(d), |v| float(v, no)) };
    let kind = if adjust {
        StripKind::Adjust {
            gain: f("gain", 1.0)?,
            lift: f("lift", 0.0)?,
            sat: f("sat", 1.0)?,
        }
    } else {
        match kinds[0].text.as_str() {
            "scene" => StripKind::Scene {
                scene: s("scene")?,
                cam: get("cam").map(|v| unquote(v, no)).transpose()?,
            },
            "image" => StripKind::Image { file: s("image")? },
            "images" => StripKind::Images {
                pattern: s("images")?,
            },
            "movie" => StripKind::Movie { file: s("movie")? },
            "color" => StripKind::Color {
                color: color(get("color").unwrap_or(kinds[0]), no)?,
            },
            _ => StripKind::Text {
                text: s("text")?,
                font: get("font").map(|v| unquote(v, no)).transpose()?,
                size: f("size", TEXT_SIZE)?,
                color: get("color").map_or(Ok(TEXT_COLOR), |v| color(v, no))?,
                pos: match get("pos") {
                    Some(v) => {
                        let p = floats(v, no, 2, "0.5,0.8")?;
                        [p[0], p[1]]
                    }
                    None => TEXT_POS,
                },
            },
        }
    };
    // keys that only some kinds take
    let only: &[(&str, &[&str])] = &[
        ("cam", &["scene"]),
        ("font", &["text"]),
        ("size", &["text"]),
        ("pos", &["text"]),
        ("gain", &["adjust"]),
        ("lift", &["adjust"]),
        ("sat", &["adjust"]),
    ];
    for (k, _) in &ln.kv {
        if let Some((_, ok)) = only.iter().find(|(x, _)| *x == k.text) {
            if !ok.contains(&kind.word()) {
                return Err(Error::new(
                    no,
                    k.col,
                    format!("'{}' is for {} strips, not {}", k.text, ok[0], kind.word()),
                    "remove it",
                ));
            }
        }
    }
    let frames = range(
        get("frames").ok_or_else(|| {
            Error::new(
                no,
                name.col,
                format!("strip {} needs frames=", name.text),
                "e.g. frames=1..60 (timeline frames, inclusive)",
            )
        })?,
        no,
    )?;
    let mut st = Strip::new(&name.text, kind, frames);
    if let Some(v) = get("ch") {
        st.ch = uint(v, no)?;
        if st.ch == 0 {
            return Err(Error::new(no, v.col, "channels start at 1", "ch=1"));
        }
    }
    if let Some(v) = get("trim") {
        st.trim = int(v, no)?;
        if st.trim < 0 {
            return Err(Error::new(
                no,
                v.col,
                "trim must be >= 0",
                "source frames to skip at the head",
            ));
        }
    }
    (st.speed, st.remap, st.reverse) = clip_time(ln)?;
    if let Some(v) = get("opacity") {
        st.opacity = keyed(v, no)?;
    }
    if let Some(v) = get("blend") {
        st.blend = Blend::parse(&v.text.to_lowercase()).ok_or_else(|| {
            Error::new(
                no,
                v.col,
                format!("unknown blend '{}'", v.text),
                Blend::NAMES.join(" "),
            )
        })?;
    }
    if let Some(v) = get("offset") {
        let p = floats(v, no, 2, "100,-40 (pixels)")?;
        st.offset = [p[0], p[1]];
    }
    st.scale = f("scale", 1.0)?;
    if st.scale <= 0.0 {
        return Err(Error::new(no, 1, "scale must be > 0", "e.g. scale=0.5"));
    }
    let (tin, tout) = fades(ln)?;
    st.tin = tin;
    st.tout = tout;
    if let Some(v) = get("in") {
        st.tin = trans(v, no)?;
    }
    if let Some(v) = get("out") {
        st.tout = trans(v, no)?;
    }
    if st.tin.frames + st.tout.frames > st.len() {
        return Err(Error::new(
            no,
            1,
            format!(
                "strip {}: transitions ({} + {} frames) are longer than the strip ({})",
                st.name,
                st.tin.frames,
                st.tout.frames,
                st.len()
            ),
            "shorten them or lengthen frames=",
        ));
    }
    Ok(st)
}

/// `key=1` / `key=0`.
fn flag(ln: &Line, key: &str) -> Result<bool, Error> {
    match ln.kv.iter().find(|(x, _)| x.text == key) {
        None => Ok(false),
        Some((_, v)) => match v.text.as_str() {
            "1" | "true" => Ok(true),
            "0" | "false" => Ok(false),
            t => Err(Error::new(
                ln.no,
                v.col,
                format!("bad {key} '{t}'"),
                format!("{key}=1"),
            )),
        },
    }
}

/// `speed=`, `time=`, `reverse=`: constant speed, keys, direction.
fn clip_time(ln: &Line) -> Result<(f32, Option<Remap>, bool), Error> {
    let no = ln.no;
    let get = |k: &str| ln.kv.iter().find(|(x, _)| x.text == k).map(|(_, v)| v);
    let reverse = flag(ln, "reverse")?;
    if let Some(t) = get("time") {
        if let Some(k) = ["speed", "trim", "reverse"]
            .iter()
            .find(|k| get(k).is_some())
        {
            return Err(Error::new(
                no,
                t.col,
                format!("'time' and '{k}' both set"),
                "time= names the source frames themselves: time=1:0,40:20,60:20 (falling values run backwards)",
            ));
        }
        return Ok((1.0, Some(Remap::Time(keyed(t, no)?)), false));
    }
    let Some(v) = get("speed") else {
        return Ok((1.0, None, reverse));
    };
    match keyed(v, no)? {
        Keyed::Keys(k) => Ok((1.0, Some(Remap::Speed(k)), reverse)),
        Keyed::Const(s) if s > 0.0 => Ok((s, None, reverse)),
        Keyed::Const(_) => Err(Error::new(
            no,
            v.col,
            "speed must be > 0",
            "e.g. speed=0.5; backwards: reverse=1; hold source frame 40: time=40; ramp: speed=1:1,30:0.2",
        )),
    }
}

fn fmt_time(o: &mut String, trim: i32, speed: f32, remap: Option<&Remap>, reverse: bool) {
    if trim != 0 && !matches!(remap, Some(Remap::Time(_))) {
        o.push_str(&format!(" trim={trim}"));
    }
    match remap {
        None if speed == 1.0 => {}
        None => o.push_str(&format!(" speed={}", fmt_f32(speed))),
        Some(Remap::Speed(k)) => {
            o.push_str(&format!(" speed={}", fmt_keyed(&Keyed::Keys(k.clone()))))
        }
        Some(Remap::Time(k)) => o.push_str(&format!(" time={}", fmt_keyed(k))),
    }
    if reverse {
        o.push_str(" reverse=1");
    }
}

/// `fade=`, `fade_in=`, `fade_out=` (and conflicts with `in=`/`out=`).
fn fades(ln: &Line) -> Result<(Transition, Transition), Error> {
    let get = |k: &str| ln.kv.iter().find(|(x, _)| x.text == k);
    let n = |k: &str| get(k).map(|(_, v)| uint(v, ln.no)).transpose();
    let conflict = |a: &str, b: &str| {
        if let (Some((ka, _)), Some(_)) = (get(a), get(b)) {
            return Err(Error::new(
                ln.no,
                ka.col,
                format!("'{a}' and '{b}' both set"),
                format!("keep one: {b} overrides {a}"),
            ));
        }
        Ok(())
    };
    conflict("fade", "fade_in")?;
    conflict("fade", "fade_out")?;
    conflict("fade", "in")?;
    conflict("fade", "out")?;
    conflict("fade_in", "in")?;
    conflict("fade_out", "out")?;
    let both = n("fade")?.unwrap_or(0);
    Ok((
        cross(n("fade_in")?.unwrap_or(both)),
        cross(n("fade_out")?.unwrap_or(both)),
    ))
}

/// Strips a sound can follow: name, frames, and whether their source runs in time.
type Clips = HashMap<String, ([i32; 2], bool)>;

fn clips(ls: &[Line]) -> Clips {
    let mut out = Clips::new();
    for ln in ls.iter().filter(|l| l.kw == "strip") {
        let get = |k: &str| ln.kv.iter().find(|(x, _)| x.text == k).map(|(_, v)| v);
        if let (Some(n), Some(f)) = (&ln.name, get("frames").and_then(|v| range(v, ln.no).ok())) {
            let runs = ["scene", "images", "movie"]
                .iter()
                .any(|k| get(k).is_some());
            out.insert(n.text.clone(), (f, runs));
        }
    }
    out
}

fn sound_line(ln: &Line, name: &Tok, clips: &Clips) -> Result<Sound, Error> {
    let no = ln.no;
    unknown_pos(ln, SOUND_KEYS)?;
    let get = |k: &str| ln.kv.iter().find(|(x, _)| x.text == k).map(|(_, v)| v);
    for (k, _) in &ln.kv {
        if !SOUND_KEYS.contains(&k.text.as_str()) {
            return Err(Error::new(
                no,
                k.col,
                format!("unknown sound key '{}'", k.text),
                key_hint(&k.text, SOUND_KEYS),
            ));
        }
    }
    let hits = get("hits").map(|v| unquote(v, no)).transpose()?;
    let file =
        match get("file") {
            Some(v) => unquote(v, no)?,
            // built from what is hit
            None if hits.is_some() => String::new(),
            None => return Err(Error::new(
                no,
                name.col,
                format!("sound {} needs file=", name.text),
                "e.g. file=music.wav (wav flac mp3 ogg), or hits=Ball for the sound of its impacts",
            )),
        };
    let follow = match get("follow") {
        None => None,
        Some(v) => {
            let n = unquote(v, no)?;
            match clips.get(&n) {
                Some((f, true)) => Some((n, *f)),
                Some(_) => {
                    return Err(Error::new(
                        no,
                        v.col,
                        format!("strip {n} has no running time to follow"),
                        "follow a scene, images or movie strip",
                    ))
                }
                None => {
                    let mut all: Vec<&str> = clips
                        .iter()
                        .filter(|c| c.1 .1)
                        .map(|c| c.0.as_str())
                        .collect();
                    all.sort_unstable();
                    return Err(Error::new(
                        no,
                        v.col,
                        format!("no strip '{n}' to follow"),
                        format!("strips: {}", all.join(" ")),
                    ));
                }
            }
        }
    };
    let frames = match (get("frames"), &follow) {
        (Some(v), _) => range(v, no)?,
        (None, Some((_, f))) => *f,
        _ => {
            return Err(Error::new(
                no,
                name.col,
                format!("sound {} needs frames=", name.text),
                "e.g. frames=1..120",
            ))
        }
    };
    let mut s = Sound::new(&name.text, &file, frames);
    if let Some(v) = get("trim") {
        s.trim = int(v, no)?;
        if s.trim < 0 {
            return Err(Error::new(no, v.col, "trim must be >= 0", "frames to skip"));
        }
    }
    (s.speed, s.remap, s.reverse) = clip_time(ln)?;
    s.keep_pitch = flag(ln, "keep_pitch")?;
    if let Some((n, _)) = follow {
        if let Some(k) = ["trim", "speed", "time", "reverse"]
            .iter()
            .find(|k| get(k).is_some())
        {
            return Err(Error::new(
                no,
                name.col,
                format!("'follow' and '{k}' both set"),
                "follow= takes the time from the strip; set it there",
            ));
        }
        s.follow = Some(n);
    }
    if let Some(v) = get("vol") {
        s.vol = keyed(v, no)?;
    }
    let (p, l) = ((0.05, 16.0), (20.0, 24_000.0));
    if let Some(v) = get("pitch") {
        s.pitch = Some(keyed_within(
            v,
            no,
            p.0,
            p.1,
            "1 = as recorded, 2 = an octave up",
        )?);
    }
    if let Some(v) = get("lowpass") {
        s.lowpass = Some(keyed_within(v, no, l.0, l.1, "cutoff in Hz, e.g. 800")?);
    }
    s.looped = flag(ln, "loop")?;
    let from = |k: &str, lo, hi| get(k).map(|v| drive(v, no, lo, hi)).transpose();
    s.vol_from = from("vol_from", 0.0, 100.0)?;
    s.pitch_from = from("pitch_from", p.0, p.1)?;
    s.lowpass_from = from("lowpass_from", l.0, l.1)?;
    if let Some(v) = get("at") {
        let t = unquote(v, no)?;
        let place = if t.contains(',') {
            kiln_ir::seq::point(&t).is_some()
        } else {
            !t.trim().is_empty()
        };
        if !place {
            return Err(Error::new(
                no,
                v.col,
                format!("bad place '{t}'"),
                "at=Car (an object) or at=3,0,1 (metres)",
            ));
        }
        s.at = Some(t);
    }
    if let Some(list) = hits {
        let clock = [
            "trim",
            "speed",
            "time",
            "reverse",
            "follow",
            "loop",
            "keep_pitch",
            "pitch",
            "pitch_from",
            "at",
        ];
        if let Some((k, _)) = ln.kv.iter().find(|(k, _)| clock.contains(&k.text.as_str())) {
            let m = format!("'hits' and '{}' both set", k.text);
            return Err(Error::new(
                no,
                k.col,
                m,
                "the hits give the time and the place",
            ));
        }
        s.hits = Some(list);
    }
    if let Some(v) = get("kind") {
        let k = unquote(v, no)?;
        let kinds = kiln_ir::seq::HIT_KINDS;
        if s.hits.is_none() || !s.file.is_empty() || !kinds.contains(&k.as_str()) {
            let e = format!(
                "sound x hits=Ball kind=wood, without file= ({})",
                kinds.join(" ")
            );
            return Err(Error::new(no, v.col, format!("kind={k}"), e));
        }
        s.kind = Some(k).filter(|k| k != "auto");
    }
    if let Some(v) = get("near") {
        s.near = float(v, no)?;
        if (s.at.is_none() && s.hits.is_none()) || !(0.01..=10_000.0).contains(&s.near) {
            let e = "metres of full level around the place, e.g. at=Car near=2";
            return Err(Error::new(
                no,
                v.col,
                "near= needs at= or hits=, and 0.01..10000 m",
                e,
            ));
        }
    }
    if let Some(v) = get("pan") {
        s.pan = keyed(v, no)?;
    }
    let n = |k: &str| get(k).map(|v| uint(v, no)).transpose();
    if get("fade").is_some() && (get("fade_in").is_some() || get("fade_out").is_some()) {
        return Err(Error::new(
            no,
            1,
            "'fade' and 'fade_in'/'fade_out' both set",
            "keep one",
        ));
    }
    let both = n("fade")?.unwrap_or(0);
    s.fade_in = n("fade_in")?.unwrap_or(both);
    s.fade_out = n("fade_out")?.unwrap_or(both);
    if s.fade_in + s.fade_out > s.len() {
        return Err(Error::new(
            no,
            1,
            format!("sound {}: fades are longer than the sound", s.name),
            "shorten them",
        ));
    }
    Ok(s)
}

// ------------------------------------------------------------------------------------ print

fn text(s: &str) -> String {
    if is_ident(s) {
        s.to_string()
    } else {
        quote(s)
    }
}

/// Canonical colour text: `#rrggbb[aa]` when exact bytes, else `r,g,b[,a]`.
///
/// ```
/// assert_eq!(kiln_lang::seq::fmt_color([1.0, 0.0, 0.0, 1.0]), "#ff0000");
/// assert_eq!(kiln_lang::seq::fmt_color([0.5, 0.5, 0.5, 1.0]), "0.5,0.5,0.5");
/// ```
pub fn fmt_color(c: [f32; 4]) -> String {
    let byte = |v: f32| {
        let b = (v * 255.0).round();
        ((0.0..=255.0).contains(&b) && b / 255.0 == v).then_some(b as u8)
    };
    let bytes: Option<Vec<u8>> = c.iter().map(|v| byte(*v)).collect();
    match bytes {
        Some(b) if b[3] == 255 => format!("#{:02x}{:02x}{:02x}", b[0], b[1], b[2]),
        Some(b) => format!("#{:02x}{:02x}{:02x}{:02x}", b[0], b[1], b[2], b[3]),
        None if c[3] == 1.0 => format!("{},{},{}", fmt_f32(c[0]), fmt_f32(c[1]), fmt_f32(c[2])),
        None => c.map(fmt_f32).join(","),
    }
}

fn fmt_keyed(k: &Keyed) -> String {
    match k {
        Keyed::Const(v) => fmt_f32(*v),
        Keyed::Keys(ks) => ks
            .iter()
            .map(|(f, v)| format!("{f}:{}", fmt_f32(*v)))
            .collect::<Vec<_>>()
            .join(","),
    }
}

fn fmt_trans(o: &mut String, side: &str, t: Transition) {
    match t.kind {
        _ if t.is_cut() => {}
        TransKind::Cross => o.push_str(&format!(" fade_{side}={}", t.frames)),
        k => o.push_str(&format!(" {side}={}:{}", k.name(), t.frames)),
    }
}

/// Canonical sequencer lines (empty for an empty sequence).
pub fn print_seq(q: &Sequence) -> String {
    let mut o = String::new();
    if q.fps.is_some()
        || q.res.is_some()
        || q.frames.is_some()
        || q.bg.is_some()
        || q.loudness.is_some()
        || q.peak.is_some()
    {
        o.push_str("seq");
        if let Some(f) = q.fps {
            o.push_str(&format!(" fps={}", fmt_f32(f)));
        }
        if let Some([w, h]) = q.res {
            o.push_str(&format!(" res={w}x{h}"));
        }
        if let Some([a, b]) = q.frames {
            o.push_str(&format!(" frames={a}..{b}"));
        }
        if let Some(c) = q.bg {
            o.push_str(&format!(" bg={}", fmt_color(c)));
        }
        for (k, v) in [("loudness", q.loudness), ("peak", q.peak)] {
            if let Some(v) = v {
                o.push_str(&format!(" {k}={}", fmt_f32(v)));
            }
        }
        o.push('\n');
    }
    for s in &q.strips {
        o.push_str(&format!("strip {}", text(&s.name)));
        match &s.kind {
            StripKind::Scene { scene, cam } => {
                o.push_str(&format!(" scene={}", text(scene)));
                if let Some(c) = cam {
                    o.push_str(&format!(" cam={}", text(c)));
                }
            }
            StripKind::Image { file } => o.push_str(&format!(" image={}", text(file))),
            StripKind::Images { pattern } => o.push_str(&format!(" images={}", text(pattern))),
            StripKind::Movie { file } => o.push_str(&format!(" movie={}", text(file))),
            StripKind::Color { color } => o.push_str(&format!(" color={}", fmt_color(*color))),
            StripKind::Text {
                text: t,
                font,
                size,
                color,
                pos,
            } => {
                o.push_str(&format!(" text={}", quote(t)));
                if let Some(f) = font {
                    o.push_str(&format!(" font={}", text(f)));
                }
                if *size != TEXT_SIZE {
                    o.push_str(&format!(" size={}", fmt_f32(*size)));
                }
                if *color != TEXT_COLOR {
                    o.push_str(&format!(" color={}", fmt_color(*color)));
                }
                if *pos != TEXT_POS {
                    o.push_str(&format!(" pos={},{}", fmt_f32(pos[0]), fmt_f32(pos[1])));
                }
            }
            StripKind::Adjust { gain, lift, sat } => {
                o.push_str(" adjust");
                if *gain != 1.0 {
                    o.push_str(&format!(" gain={}", fmt_f32(*gain)));
                }
                if *lift != 0.0 {
                    o.push_str(&format!(" lift={}", fmt_f32(*lift)));
                }
                if *sat != 1.0 {
                    o.push_str(&format!(" sat={}", fmt_f32(*sat)));
                }
            }
        }
        o.push_str(&format!(
            " frames={}..{} ch={}",
            s.frames[0], s.frames[1], s.ch
        ));
        fmt_time(&mut o, s.trim, s.speed, s.remap.as_ref(), s.reverse);
        if !s.opacity.is(1.0) {
            o.push_str(&format!(" opacity={}", fmt_keyed(&s.opacity)));
        }
        if s.blend != Blend::Over {
            o.push_str(&format!(" blend={}", s.blend.name()));
        }
        if s.offset != [0.0, 0.0] {
            o.push_str(&format!(
                " offset={},{}",
                fmt_f32(s.offset[0]),
                fmt_f32(s.offset[1])
            ));
        }
        if s.scale != 1.0 {
            o.push_str(&format!(" scale={}", fmt_f32(s.scale)));
        }
        if s.tin == s.tout && s.tin.kind == TransKind::Cross && !s.tin.is_cut() {
            o.push_str(&format!(" fade={}", s.tin.frames));
        } else {
            fmt_trans(&mut o, "in", s.tin);
            fmt_trans(&mut o, "out", s.tout);
        }
        o.push('\n');
    }
    for s in &q.sounds {
        o.push_str(&format!("sound {}", text(&s.name)));
        if let Some(h) = &s.hits {
            o.push_str(&format!(" hits={}", text(h)));
        }
        if !s.file.is_empty() {
            o.push_str(&format!(" file={}", text(&s.file)));
        }
        if let Some(k) = &s.kind {
            o.push_str(&format!(" kind={k}"));
        }
        o.push_str(&format!(" frames={}..{}", s.frames[0], s.frames[1]));
        if let Some(f) = &s.follow {
            o.push_str(&format!(" follow={}", text(f)));
        }
        fmt_time(&mut o, s.trim, s.speed, s.remap.as_ref(), s.reverse);
        if s.keep_pitch {
            o.push_str(" keep_pitch=1");
        }
        for (k, v) in [("pitch", &s.pitch), ("lowpass", &s.lowpass)] {
            if let Some(v) = v {
                o.push_str(&format!(" {k}={}", fmt_keyed(v)));
            }
        }
        if s.looped {
            o.push_str(" loop=1");
        }
        for (k, v) in [
            ("vol_from", &s.vol_from),
            ("pitch_from", &s.pitch_from),
            ("lowpass_from", &s.lowpass_from),
        ] {
            if let Some(v) = v {
                o.push_str(&format!(" {k}={}", fmt_drive(v)));
            }
        }
        if let Some(at) = &s.at {
            o.push_str(&format!(" at={}", text(at)));
        }
        if s.near != 2.0 {
            o.push_str(&format!(" near={}", fmt_f32(s.near)));
        }
        if !s.vol.is(1.0) {
            o.push_str(&format!(" vol={}", fmt_keyed(&s.vol)));
        }
        if !s.pan.is(0.0) {
            o.push_str(&format!(" pan={}", fmt_keyed(&s.pan)));
        }
        if s.fade_in == s.fade_out && s.fade_in > 0 {
            o.push_str(&format!(" fade={}", s.fade_in));
        } else {
            if s.fade_in > 0 {
                o.push_str(&format!(" fade_in={}", s.fade_in));
            }
            if s.fade_out > 0 {
                o.push_str(&format!(" fade_out={}", s.fade_out));
            }
        }
        o.push('\n');
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = "kiln 1
seq fps=24 res=1280x720 frames=0..95 bg=#101010
strip s1 scene=main cam=Cam frames=0..59 ch=1
strip s2 scene=\"other shots/b.kiln\" frames=50..95 ch=2 trim=12 speed=0.5 fade_in=10
strip i1 image=logo.png frames=10..40 ch=3 opacity=0.8 blend=add offset=100,-40 scale=0.5 in=wipe:8 out=black:6
strip q1 images=\"seq/f_####.png\" frames=0..20 ch=4 blend=mul in=wipe_up:4
strip m1 movie=clip.mp4 frames=30..60 ch=5 opacity=30:0,40:1 out=wipe_left:5
strip c1 color=0.25,0.5,0.75,0.5 frames=0..95 ch=6 fade=12
strip t1 text=\"KILN \\\"seq\\\"\" font=DejaVuSans size=120 color=#ffcc00 pos=0.5,0.8 frames=10..50 ch=7 fade_in=6 out=wipe_down:4
strip a1 adjust gain=1.2 lift=-0.05 sat=0 frames=60..90 ch=8
strip r1 movie=a.mp4 frames=200..260 ch=1 trim=5 speed=200:1,220:0.25,240:-1 reverse=1
strip r2 images=shots frames=200..260 ch=2 time=200:0,220:20,240:20,260:0
strip r3 movie=a.mp4 frames=200..260 ch=3 time=12
sound m1x file=music.wav frames=0..95 vol=0.8 fade_out=24
sound v1 file=\"vo take 2.flac\" frames=20..80 trim=3 speed=1.5 vol=20:0,30:1 pan=-0.3 fade=4
sound r4 file=a.mp4 frames=200..260 follow=r1 keep_pitch=1
sound r5 file=a.wav frames=200..260 trim=4 speed=0.5 reverse=1
sound r6 file=a.wav frames=200..260 pitch=200:1,260:1.5 lowpass=900 loop=1 vol_from=\"Car.speed 0:0.2,20:1\" pitch_from=\"Big Car.001.height 0:0.5,3:2\" lowpass_from=\"Car.dist 2:12000,40:600\" at=\"Big Car\" near=3.5
sound r7 hits=\"Ball,Box*\" kind=wood frames=200..260 near=4 vol=0.5
sound r8 hits=\"*\" file=a.wav frames=200..260
";

    #[test]
    fn round_trip_is_lossless() {
        let d = parse_doc(FULL).unwrap();
        assert_eq!(d.seq.strips.len(), 11);
        assert_eq!(d.seq.sounds.len(), 7);
        let p = print_doc(&d);
        assert_eq!(p, FULL);
        assert_eq!(parse_doc(&p).unwrap(), d);
    }

    #[test]
    fn values() {
        let d = parse_doc(FULL).unwrap();
        let q = &d.seq;
        assert_eq!(q.fps, Some(24.0));
        assert_eq!(q.res, Some([1280, 720]));
        assert_eq!(q.bg, Some([16.0 / 255.0, 16.0 / 255.0, 16.0 / 255.0, 1.0]));
        let i1 = &q.strips[2];
        assert_eq!(i1.blend, Blend::Add);
        assert_eq!(i1.tin, Transition::new(TransKind::Wipe(WipeDir::Right), 8));
        assert_eq!(i1.tout, Transition::new(TransKind::Black, 6));
        assert_eq!(i1.offset, [100.0, -40.0]);
        let t1 = &q.strips[6];
        match &t1.kind {
            StripKind::Text { text, color, .. } => {
                assert_eq!(text, "KILN \"seq\"");
                assert_eq!(color[1], 0.8);
            }
            k => panic!("{k:?}"),
        }
        assert_eq!(q.sounds[1].vol, Keyed::Keys(vec![(20, 0.0), (30, 1.0)]));
        assert_eq!(q.sounds[1].fade_in, 4);
    }

    #[test]
    fn lenient_input_prints_canonical() {
        let src = "kiln 1\nSTRIP t1 frames=[10,50] text=KILN ch=2 fade_in=6 fade_out=6 blend=alpha\nstrip c color=#abc frames=1..2 in=cut out=crossfade:0\nsound m file=a.wav frames=1..9 fade_in=2 fade_out=2 pan=0 vol=1\n";
        let d = parse_doc(src).unwrap();
        assert_eq!(
            print_doc(&d),
            "kiln 1\nstrip t1 text=\"KILN\" frames=10..50 ch=2 fade=6\nstrip c color=#aabbcc frames=1..2 ch=1\nsound m file=a.wav frames=1..9 fade=2\n"
        );
    }

    #[test]
    fn spec_examples() {
        let src = "strip s1 scene=main frames=1..60 ch=1\nstrip t1 text=\"KILN\" frames=10..50 ch=2 fade=6\nsound m1 file=music.wav frames=1..120 vol=0.8 fade_out=24\n";
        let q = parse_seq(src).unwrap();
        assert_eq!(print_seq(&q), src);
    }

    #[test]
    fn mixed_with_scene() {
        let src = "kiln 1\nscene main\ncam Cam pos=0,-4,1\nstrip s1 scene=main cam=Cam frames=1..60 ch=1\n";
        let d = parse_doc(src).unwrap();
        assert_eq!(d.scene.as_ref().unwrap().name, "main");
        let p = print_doc(&d);
        assert!(
            p.ends_with("strip s1 scene=main cam=Cam frames=1..60 ch=1\n"),
            "{p}"
        );
        assert_eq!(parse_doc(&p).unwrap(), d);
    }

    fn err(src: &str) -> Error {
        parse_doc(src).unwrap_err().remove(0)
    }

    #[test]
    fn errors_have_hints() {
        let e = err("kiln 1\nscene main\ncam Cam\nstrip s1 scene=mian frames=1..2\n");
        assert_eq!(e.line, 4);
        assert!(e.hint.contains("'main'"), "{e}");
        let e = err("kiln 1\nscene main\ncam Cam\nstrip s1 scene=main cam=Cma frames=1..2\n");
        assert!(e.hint.contains("Cam"), "{e}");
        let e = err("strip a color=#000 frames=1..10\nstrip b color=#fff frames=5..20\n");
        assert!(e.msg.contains("overlaps") && e.hint.contains("ch=2"), "{e}");
        let e = err("strip a color=#000\n");
        assert!(e.msg.contains("frames="), "{e}");
        let e = err("strip a frames=1..3\n");
        assert!(e.msg.contains("no type"), "{e}");
        let e = err("strip a color=#000 image=x.png frames=1..3\n");
        assert!(e.msg.contains("two types"), "{e}");
        let e = err("strip a color=#000 frames=1..3 in=wipe:3 out=black:3\n");
        assert!(e.msg.contains("longer than the strip"), "{e}");
        let e = err("strip a color=#000 frames=1..3 in=swirl:2\n");
        assert!(e.hint.contains("wipe_left"), "{e}");
        let e = err("strip a color=#000 frames=1..3 size=3\n");
        assert!(e.msg.contains("text strips"), "{e}");
        let e = err("sound m frames=1..3\n");
        assert!(e.msg.contains("file="), "{e}");
        let e = err("sound m file=a.wav frames=1..3 vol=5:1,2:0\n");
        assert!(e.hint.contains("increasing"), "{e}");
        let e = err("strip a color=#000 frames=1..3\nsound a file=x.wav frames=1..2\n");
        assert!(e.msg.contains("already used"), "{e}");
        let e = err("strip a color=#000 frames=5..3\n");
        assert!(e.msg.contains("ends before"), "{e}");
        let e = err("seq res=1919x1080\n");
        assert!(e.hint.contains("even"), "{e}");
    }

    #[test]
    fn scene_errors_keep_line_numbers() {
        let e = err("kiln 1\nstrip a color=#000 frames=1..3\nscene x\nbogus y\n");
        assert_eq!(e.line, 4);
    }

    #[test]
    fn clip_time_lines() {
        let q = |l: &str| parse_seq(&format!("strip c movie=a.mp4 frames=1..60\n{l}\n"));
        let s = q("sound a file=a.mp4 follow=c").unwrap();
        assert_eq!(s.sounds[0].frames, [1, 60]);
        assert_eq!(s.sounds[0].follow.as_deref(), Some("c"));
        // `follow` finds strips further down too
        let s =
            parse_seq("sound a file=a.mp4 follow=c\nstrip c movie=a.mp4 frames=3..9\n").unwrap();
        assert_eq!(s.sounds[0].frames, [3, 9]);
        for (l, want) in [
            ("sound a file=a.mp4 follow=x", "no strip 'x'"),
            (
                "sound a file=a.wav frames=1..9 vol_from=\"Car.size 0:1\"",
                "unknown motion 'size'",
            ),
            (
                "sound a file=a.wav frames=1..9 pitch_from=\"Car.speed 9:1,3:2\"",
                "not above the pair",
            ),
            (
                "sound a file=a.wav frames=1..9 lowpass_from=\"Car.dist 0:5\"",
                "bad pair '0:5'",
            ),
            (
                "sound a file=a.wav frames=1..9 pitch=1:1,5:0",
                "leaves 0.05..16",
            ),
            ("sound a file=a.wav frames=1..9 at=1,2", "bad place"),
            ("sound a file=a.wav frames=1..9 near=3", "needs at="),
            ("sound a hits=Ball frames=1..9 loop=1", "'hits' and 'loop'"),
            ("sound a hits=Ball frames=1..9 kind=jelly", "kind=jelly"),
            ("sound a file=a.wav frames=1..9 kind=wood", "kind=wood"),
            ("seq loudness=14", "outside -40..-5"),
            (
                "sound a file=a.mp4 follow=c speed=2",
                "'follow' and 'speed'",
            ),
            (
                "strip b movie=a.mp4 frames=70..80 speed=0",
                "speed must be > 0",
            ),
            (
                "strip b movie=a.mp4 frames=70..80 time=70:0,80:9 trim=3",
                "'time' and 'trim'",
            ),
            (
                "strip b movie=a.mp4 frames=70..80 reverse=yes",
                "bad reverse",
            ),
            (
                "strip b color=#000 frames=70..80\nsound a file=a.mp4 follow=b",
                "no running time",
            ),
        ] {
            let e = q(l).unwrap_err();
            assert!(e[0].msg.contains(want), "{l}: {}", e[0].msg);
        }
    }
}

// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! A scene beside a real picture or film: `kiln look real.mp4 at=3 vs=mine.png` (over MCP `inspect what=look sel="real.mp4 at=3"`) says
//! what the real one shows and what the render does otherwise, and `comp <name> grade like=real.jpg` in an edit becomes the
//! ordinary grade that brings the render to its tones.
use crate::out::ToolError;
use crate::text::{kv, quote, tokens, unquote, Stmt};
use kiln_io::deep::Deep;
use kiln_io::like::{self, Shows};
use kiln_io::reel::Reel;
use kiln_io::seen::{self, At, Look, Shown};
use kiln_ir::{ObjKind, Scene};
use std::path::{Path, PathBuf};

pub const USAGE: &str = "usage: kiln look <real.jpg|png|webp|mp4> [at=<second>|a..b]   brightness, tints, main colours, what is sharp, light spots, blur;
                             a film without at=: one line for every shot
  vs=<render.png>            only what the render does otherwise, what moves it, and the grade that fits
  scene=<shot.kiln>          its view, exposure and camera (else AgX, exposure 0), for vs= and the f-stop
  depth=<file>               how far things stand: .npz of `kiln ref` or .npy, .exr, or a 16 bit PNG with near= far= (metres of black
                             and white; inverse=true: it holds 1/distance). With vs= the render's own depth: --layers depth in
                             `kiln render` writes it beside the PNG, or vsdepth=<file>
  size=x0,y0,x1,y1,<metres>  one size you know, places 0..1 from the top left: depth in metres (lens=<mm> when the file has none)
  focus=<metres> [lens=50]   the f-stop that makes its light spots
A grade in one step: kiln edit shot.kiln 'comp Match grade like=real.jpg'";

/// Most tokens of the page about a whole film.
const PAGE: usize = 1200;

/// What is asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub file: String,
    pub at: At,
    pub vs: Option<String>,
    pub vsat: At,
    pub scene: Option<String>,
    pub depth: Option<String>,
    pub vsdepth: Option<String>,
    pub ends: Option<[f32; 2]>,
    pub inverse: bool,
    pub size: Option<[f32; 5]>,
    pub focus: Option<f32>,
    pub lens: Option<f32>,
}

/// Is this a question about a picture? Its first word is a file with a name of a picture or a film.
///
/// ```
/// use kiln_mcp::likeness::is_file;
/// assert!(is_file("refs/real.MP4 at=3") && is_file("\"my photo.jpg\"") && !is_file("rainy city neon"));
/// ```
pub fn is_file(sel: &str) -> bool {
    const KINDS: [&str; 10] = ["jpg", "jpeg", "png", "webp", "mp4", "mov", "m4v", "webm", "mkv", "avi"];
    let t = tokens(sel);
    let ext = t.first().and_then(|t| unquote(&t.text).rsplit_once('.').map(|x| x.1.to_ascii_lowercase()));
    ext.is_some_and(|e| KINDS.contains(&e.as_str()))
}

impl Ask {
    /// ```
    /// use kiln_mcp::likeness::Ask;
    /// let a = Ask::parse(&["real.mp4".into(), "at=3".into(), "depth=d.png".into(), "near=0.5".into(), "far=20".into()]).unwrap();
    /// assert!(a.file == "real.mp4" && a.ends == Some([0.5, 20.0]));
    /// assert!(Ask::parse(&["at=3".into()]).is_err());
    /// assert!(Ask::parse(&["a.jpg".into(), "vz=b.png".into()]).unwrap_err().contains("vs="));
    /// ```
    pub fn parse(words: &[String]) -> Result<Ask, String> {
        let mut a = Ask::default();
        let (mut near, mut far) = (None, None);
        for w in words {
            let w = w.trim_start_matches("--");
            let Some((k, v)) = w.split_once('=').filter(|(k, _)| k.chars().all(|c| c.is_ascii_alphabetic())) else {
                if !a.file.is_empty() {
                    return Err(format!("one picture at a time: {w} is a second one; compare with vs={w}"));
                }
                a.file = unquote(w);
                continue;
            };
            let v = unquote(v);
            let n = || v.parse::<f32>().ok().filter(|x| x.is_finite() && *x > 0.0).ok_or_else(|| format!("{k}={v}: a number over 0"));
            match k {
                "at" => a.at = At::parse(&v)?,
                "vsat" => a.vsat = At::parse(&v)?,
                "vs" => a.vs = Some(v),
                "scene" => a.scene = Some(v),
                "depth" => a.depth = Some(v),
                "vsdepth" => a.vsdepth = Some(v),
                "near" => near = Some(n()?),
                "far" => far = Some(n()?),
                "inverse" => a.inverse = v != "false",
                "focus" => a.focus = Some(n()?),
                "lens" => a.lens = Some(n()?),
                "size" => {
                    let p: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok()).collect();
                    let ok = |p: &[f32; 5]| p[..4].iter().all(|x| (0.0..=1.0).contains(x)) && p[4] > 0.0;
                    let p = <[f32; 5]>::try_from(p).ok().filter(ok);
                    a.size = Some(p.ok_or("size=x0,y0,x1,y1,metres: two places, 0..1 from the top left, and how far they are apart")?);
                }
                _ => return Err(format!("unknown {k}=; there is at= vs= vsat= scene= depth= vsdepth= near= far= inverse= size= focus= lens=")),
            }
        }
        a.ends = near.zip(far).map(|(a, b)| [a, b]);
        if a.file.is_empty() { Err("which picture or film?".into()) } else { Ok(a) }
    }

    /// The last line of the answer: where its depth, its camera and every frame are, as a call of the MCP tool or for a `shell`.
    ///
    /// ```
    /// use kiln_mcp::likeness::Ask;
    /// let more = |w: &[&str], shell| Ask::parse(&w.iter().map(|w| w.to_string()).collect::<Vec<_>>()).unwrap().more(shell);
    /// assert!(more(&["real.mp4"], true).unwrap().ends_with("of every shot, a graph of its colours: kiln ref real.mp4"));
    /// assert!(more(&["my real.mp4", "vs=mine.mp4"], true).unwrap().ends_with(": kiln ref 'my real.mp4' vs=mine.mp4"));
    /// assert!(more(&["my real.mp4"], false).unwrap().ends_with(r#": what=ref sel="\"my real.mp4\"""#));
    /// assert!(more(&["real.mp4", "vs=mine.png"], true).is_none() && more(&["a.jpg", "depth=a.npz"], true).is_none());
    /// ```
    pub fn more(&self, shell: bool) -> Option<String> {
        let film = |f: &str| kiln_io::pano::film(f);
        let name = |f: &str| match (f.contains(' '), shell) {
            (false, _) => f.to_string(),
            (true, true) => format!("'{f}'"),
            (true, false) => format!("\\\"{f}\\\""),
        };
        let (what, words) = match &self.vs {
            _ if self.depth.is_some() => return None,
            None if film(&self.file) => ("depth in metres and camera of every shot, a graph of its colours", name(&self.file)),
            None => ("its depth in metres, its camera, a graph of its colours", name(&self.file)),
            Some(m) if film(&self.file) && film(m) => ("every frame of both, pixel by pixel", format!("{} vs={}", name(&self.file), name(m))),
            Some(_) => return None,
        };
        Some(if shell { format!("{what}: kiln ref {words}") } else { format!("{what}: what=ref sel=\"{words}\"") })
    }
}

fn under(dir: &Path, f: &str) -> PathBuf {
    let p = Path::new(f);
    if p.is_absolute() { p.into() } else { dir.join(p) }
}

/// Lens and sensor width (mm), f-stop and focus distance of the first camera, as far as its line says them.
fn camera(s: &Scene) -> Option<(f32, f32, Option<f32>, Option<f32>)> {
    let id = s.active_camera(s.timeline.start)?;
    let ObjKind::Camera(c) = &s.object(id)?.kind else { return None };
    let d = c.dof.as_ref();
    Some((c.lens, c.sensor, d.map(|d| d.fstop).filter(|f| *f > 0.0), d.filter(|d| d.focus_obj.is_none()).map(|d| d.focus).filter(|f| *f > 0.0)))
}

/// How a scene is shown; an error for what a grade cannot be fitted through.
pub fn shows(s: &Scene, stops: f32) -> Result<Shows, String> {
    if s.render.lut.is_some() {
        return Err("a grade cannot be fitted under a lut=: `render lut=none` first".into());
    }
    Shows::of(&s.render.view, &s.render.look, stops)
}

/// The answer. `scene`: the open one.
pub fn run(a: &Ask, dir: &Path, scene: Option<&Scene>) -> Result<String, String> {
    let own;
    let scene = match &a.scene {
        Some(f) => {
            let t = std::fs::read_to_string(under(dir, f)).map_err(|e| format!("{f}: {e}"))?;
            own = kiln_lang::seq::parse_scene(&t).map_err(|e| format!("{f} has errors: {}", e.first().map_or(String::new(), |e| e.to_string())))?;
            Some(&own)
        }
        None => scene,
    };
    let path = under(dir, &a.file);
    // a film alone: all of it on one page
    if kiln_io::pano::film(&a.file) && a.at == At(None) && a.vs.is_none() && a.depth.is_none() {
        return overview(&Reel::of(&path)?, &a.file);
    }
    let real = seen::load(&path, a.at)?;
    let whole = real.len() > 1 && a.at == At(None);
    let look = Look::of(&real, whole);
    let mut out = vec![];
    let cam = scene.and_then(camera);
    let lens = a.lens.or(cam.map(|c| c.0));
    match &a.vs {
        None => {
            out.push(format!("{} {}x{}{}", a.file, real[0].w, real[0].h, if real.len() > 1 { format!(", {} pictures", real.len()) } else { String::new() }));
            out.push(look.text());
            if let (Some(s), Some(focus)) = (&look.spots, a.focus.or(cam.and_then(|c| c.3))) {
                // a photo says which lens it had
                let own = std::fs::read(&path).ok().and_then(|b| kiln_io::photo::lens(&b)).filter(|_| a.lens.is_none());
                let (lens, sensor) = own.map_or((lens.unwrap_or(50.0), cam.map_or(36.0, |c| c.1)), |l| (l, 36.0));
                out.push(match seen::fstop(s.wide, lens, sensor, focus) {
                    Some(n) => format!("such spots: fstop={n:.1} for a {lens:.0} mm lens with the focus at {focus} m, if the lights are far behind"),
                    None => format!("no f-stop of a {lens:.0} mm lens with the focus at {focus} m makes such spots: a longer lens= or a nearer focus="),
                });
            }
        }
        Some(f) => {
            let mine = seen::load(&under(dir, f), a.vsat)?;
            compare(&real, &mine, whole, scene, f, &mut out)?;
        }
    }
    if let Some(d) = &a.depth {
        let deep = Deep::read(&under(dir, d), a.ends, a.inverse)?;
        let fov = lens.map(|l| 2.0 * (18.0 / l).atan().to_degrees());
        let k = a.size.map(|s| deep.factor([s[0], s[1]], [s[2], s[3]], s[4], fov)).transpose()?;
        let mine = match (&a.vsdepth, &a.vs) {
            (Some(f), _) => Some(under(dir, f)),
            (None, Some(f)) => Some(under(dir, f).with_extension("exr")).filter(|p| p.exists()),
            _ => None,
        };
        match mine {
            Some(m) => {
                let real = Deep { z: deep.z.iter().map(|z| z * k.unwrap_or(1.0)).collect(), ..deep };
                out.extend(real.against(&Deep::read(&m, a.ends, a.inverse)?, k.is_some()));
            }
            None => {
                out.extend(deep.text(k));
                if a.vs.is_some() {
                    out.push("the render's own depth is not there: `render layers=depth` to the same name, or vsdepth=<file>".into());
                }
            }
        }
    }
    Ok(out.join("\n"))
}

/// A line for each shot, in at most [`PAGE`] tokens: fewer colours first, then fewer lines.
fn overview(r: &Reel, name: &str) -> Result<String, String> {
    let rows = r.parts.len();
    let all = [(3, rows), (2, rows), (1, rows)].into_iter().chain((1..rows).rev().map(|n| (1, n)));
    let mut t = String::new();
    for (colors, rows) in all {
        t = r.text(name, colors, rows);
        if kiln_check::tokens(&t) <= PAGE {
            break;
        }
    }
    Ok(t)
}

fn compare(real: &[Shown], mine: &[Shown], whole: bool, scene: Option<&Scene>, name: &str, out: &mut Vec<String>) -> Result<(), String> {
    // sharpness only compares at one size
    let wide = real[0].w.min(mine[0].w);
    let fit = |v: &[Shown]| v.iter().map(|s| s.clone().fit(wide)).collect::<Vec<_>>();
    let (real, mine) = (fit(real), fit(mine));
    let (r, m) = (Look::of(&real, whole), Look::of(&mine, whole));
    let own = scene.map_or_else(|| Shows::of("AgX", "None", 0.0), |s| shows(s, s.render.exposure));
    let stops = own.as_ref().ok().map(|o| {
        // Lab L back to the shown grey
        let grey = |l: f32| {
            let y = if l > 8.0 { ((l + 16.0) / 116.0).powi(3) } else { l / 903.3 };
            if y <= 0.003_130_8 { 12.92 * y } else { 1.055 * y.powf(1.0 / 2.4) - 0.055 }
        };
        o.stops_between(grey(m.bright[2]), grey(r.bright[2]))
    });
    let said = seen::against(&r, &m, stops, scene.and_then(camera).and_then(|c| c.2));
    out.push(if said.is_empty() { format!("{name}: nothing that shows is otherwise") } else { format!("{name}, what is otherwise:") });
    out.extend(said);
    let f = like::fit(&real, &mine, &own?);
    let l = f.grade.lines("Match");
    if !l.is_empty() {
        out.push(format!("a grade for the rest, after the light is right{}: {}", if scene.is_some() { "" } else { " (for view=AgX and exposure=0; scene= takes them from yours)" }, f.text()));
        out.extend(l);
    }
    Ok(())
}

/// `comp <name> grade like=<file> [at=] [frame=]` in an edit.
#[derive(Clone, Debug, PartialEq)]
pub struct Like {
    pub no: usize,
    pub name: String,
    pub file: String,
    pub at: At,
    /// Frames of the scene to measure (at most three); empty: its start, middle and end.
    pub frames: Vec<i32>,
}

/// Takes the `grade like=` lines out of an edit; `None` without one.
///
/// ```
/// let st = kiln_mcp::text::statements("comp M grade like=\"a b.jpg\"; light Sun strength=2");
/// let (l, rest) = kiln_mcp::likeness::take(&st).unwrap().unwrap();
/// assert!(l.name == "M" && l.file == "a b.jpg" && rest.len() == 1);
/// let st = kiln_mcp::text::statements("comp M grade like=film.mp4 at=2..4 frame=60..120");
/// assert_eq!(kiln_mcp::likeness::take(&st).unwrap().unwrap().0.frames, [60, 90, 120]);
/// let st = kiln_mcp::text::statements("comp g color_balance gain=2");
/// assert_eq!(kiln_mcp::likeness::take(&st).unwrap(), None);
/// let st = kiln_mcp::text::statements("comp g grade gain=2");
/// assert!(kiln_mcp::likeness::take(&st).is_err());
/// ```
pub fn take(st: &[Stmt]) -> Result<Option<(Like, Vec<Stmt>)>, ToolError> {
    let of = |l: &str| {
        if !l.trim_start().starts_with("comp") {
            return false;
        }
        let t = tokens(l);
        t.first().is_some_and(|w| w.text == "comp") && t.get(2).is_some_and(|w| w.text == "grade")
    };
    if !st.iter().any(|s| of(&s.1)) {
        return Ok(None);
    }
    let mut found = None;
    let mut rest = vec![];
    for (no, l) in st {
        if !of(l) {
            rest.push((*no, l.clone()));
            continue;
        }
        const HOW: &str = "comp Match grade like=real.jpg (a film: at=<second> or a..b; frame=<n> or a..b: what of the scene is measured); by hand: comp Match color_balance gain=";
        let bad = |m: String| ToolError::new("E_ARG", m, HOW).at(*no, 1);
        if found.is_some() {
            return Err(bad("one grade like= in an edit".into()));
        }
        let t = tokens(l);
        let mut one = Like { no: *no, name: unquote(&t[1].text), file: String::new(), at: At(None), frames: vec![] };
        for w in &t[3..] {
            match kv(&w.text) {
                Some(("like", v)) => one.file = unquote(v),
                Some(("at", v)) => one.at = At::parse(&unquote(v)).map_err(bad)?,
                Some(("frame", v)) => {
                    let n = |x: &str| x.trim().parse::<i32>().map_err(|_| bad(format!("frame={v}: a frame of the scene, or a..b")));
                    let (a, b) = v.split_once("..").unwrap_or((v, v));
                    let (a, b) = (n(a)?, n(b)?);
                    one.frames = vec![a, a.midpoint(b), b];
                    one.frames.dedup();
                }
                _ => return Err(bad(format!("a grade takes like=, at= and frame=, not {}", w.text))),
            }
        }
        if one.file.is_empty() {
            return Err(bad("a grade is fitted to a real picture: like=<file>".into()));
        }
        found = Some(one);
    }
    Ok(found.map(|f| (f, rest)))
}

/// `s` without the grade it had from before, so that it is not graded twice.
pub fn without(s: &Scene, name: &str) -> Scene {
    let mut s = s.clone();
    let sat = format!("{name}_sat");
    s.render.comp.retain(|l| kiln_lang::comp::line_name(l).is_none_or(|n| n != name && n != sat));
    s
}

/// The lines of the edit and the reply, from pictures of the scene as it is without the grade. `stops`: the exposure they have.
pub fn grade(l: &Like, dir: &Path, was: &Scene, mine: &[Shown], stops: f32) -> Result<(Vec<Stmt>, String), String> {
    let real = seen::load(&under(dir, &l.file), l.at)?;
    let f = like::fit(&real, mine, &shows(was, stops)?);
    let has = |n: &str| was.render.comp.iter().any(|x| kiln_lang::comp::line_name(x) == Some(n));
    let sat = format!("{}_sat", l.name);
    let mut out: Vec<Stmt> = vec![];
    let mut new = f.grade.lines(&quote(&l.name));
    // a new grade takes the place of the old one: no number of that stays
    for n in [l.name.as_str(), sat.as_str()].into_iter().filter(|n| has(n)) {
        out.push((l.no, format!("rm comp {}", quote(n))));
    }
    let said = if new.is_empty() {
        format!("\n{} is met already: no grade needed", l.file)
    } else {
        format!("\ngrade like {}: {}; the same numbers in every frame, change them as you like:\n{}", l.file, f.text(), new.join("\n"))
    };
    out.extend(new.drain(..).map(|x| (l.no, x)));
    Ok((out, said))
}

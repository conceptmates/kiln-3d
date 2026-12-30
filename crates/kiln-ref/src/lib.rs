// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `kiln ref real.mp4`: a real film or photo taken apart so that it can be built again. For every shot how far everything stands, the
//! camera with its lens and its way, and the colours as a graph; for every frame its numbers. After that `vs=mine.mp4` holds a
//! render against it, frame by frame and pixel by pixel.
//!
//! The film is read once and the networks see each shot once ([`scan`]); what they said is kept in the folder, so that a known
//! height, another lens and every comparison answer quickly.
pub mod close;
pub mod eye;
pub mod fit;
pub mod frames;
pub mod glass;
pub mod lay;
pub mod pair;
pub mod scan;
pub mod sheet;
pub mod tell;
mod trace;
pub mod walk;
pub mod way;
pub use kiln_depth::ort::no_reports;

use close::Ours;
use frames::{Film, Want};
use kiln_io::seen::{window_in, At, Look, Shown, WHOLE, WIDE};
use kiln_track::video::Clip;
use rayon::prelude::*;
use scan::Scan;
use serde_json::{json, Map, Value};
use sheet::Page;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tell::{file, Known, Shot};

pub const USAGE: &str = "usage: kiln ref <real.mp4|mov|jpg|png> [out=<folder>]
  a real film (or photo) shot by shot, into <name>_ref/: how far everything stands in metres, the camera (lens, height, tilt, its way),
  a colour graph, each frame in numbers. shots_1.jpg shows it, cams.kiln has the cameras to build in, ref.md every number
  at=<second>|a..b           only that moment or stretch, in a folder of its own
  height=<m> lens=<mm>       when you know how high the camera was (else 1.5 is taken) and its lens (36 mm film); height=2:0.4 is shot 2 alone
  size=2:x0,y0,x1,y1,<m>     or one length you know in shot_02.jpg, places 0..1 from the top left. These answer at once: nothing is read again
  depth=off                  colours, light and movement only, without the networks
  crop=x0,y0,x1,y1 or off    where the film lies in its frame. Bars above and below or beside it are found and cut off, words on them too
  shot=<n>                   everything about that one shot, its picture large and ten of its moments
  zoom=x0,y0,x1,y1           with shot=<n> or at=<second>: that piece of the picture alone, large, in its own pixels; places 0..1
  trace                      a drawn film or picture (anime, cartoon) again in 3D: every new picture an object, its areas with their real
                             outlines and colours, every point as far away as it is, faces too; drawn.kiln opens and renders at once.
                             shot=<n> or at=<second>|a..b: that part alone. Of a filmed one only a second or two: every frame is a new picture
then, with a render of yours:
  vs=<mine.mp4|png>          ours against the real one: every frame, every pixel, worst shot first, better or worse than last time. Of the
                             worst also how its outlines lie on the real ones and what turns the camera there, its lens, tilt and depth, its
                             worst piece; and what grain, glow, fringes and corners of the real film are missing, and its rhythm
  shot=<n> or at=<second>|a..b   which part of the real film yours shows, if not all of it
  zoom=x0,y0,x1,y1           that piece of both, large, at shot=<n> or at=<second>
  at=0.5,1.2,3               these moments of both on one sheet, each with its numbers; with zoom= that piece of them
And the camera of a scene is put where the real one stood, in an edit: kiln edit mine.kiln 'cam Cam1 like=real.mp4 shot=1'
The first use fetches 550 MB once: Depth Anything 3 base (Apache-2.0), GeoCalib (CC BY 4.0), ONNX Runtime (MIT).";

/// Most tokens and bytes of an answer.
const PAGE: [usize; 2] = [1200, 3900];
/// Most moments that one sheet shows.
const MOMENTS: usize = 8;

/// What `kiln ref` answers: the words, and the first sheet as a JPEG.
pub struct Answer {
    pub text: String,
    pub sheet: Vec<u8>,
}

/// Something that is known: `lens=35`, `height=2:0.4` of shot 2 alone, `size=2b:0.1,0.2,0.1,0.7,1.8` in one picture.
#[derive(Clone, Debug, PartialEq)]
struct Fact {
    key: String,
    /// Shot and part, from 0.
    of: Option<(usize, usize)>,
    v: Vec<f32>,
}

/// `x0,y0,x1,y1`, two corners in parts of a picture and at least `least` of it apart: the first and how far the other is from it.
fn corners(v: &str, least: f64) -> Option<[f64; 4]> {
    let n: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok().filter(|x| (0.0..=1.0).contains(x))).collect();
    match n[..] {
        [x0, y0, x1, y1] if x1 - x0 >= least && y1 - y0 >= least => Some([x0, y0, x1 - x0, y1 - y0]),
        _ => None,
    }
}

/// `3b` is part 1 of shot 2.
fn numbered(t: &str) -> Option<(usize, usize)> {
    let at = t.find(|c: char| !c.is_ascii_digit()).unwrap_or(t.len());
    let shot: usize = t[..at].parse().ok()?;
    let part = t[at..].bytes().try_fold(0usize, |k, c| c.is_ascii_lowercase().then(|| k * 26 + usize::from(c - b'a')).filter(|k| *k < 1000))?;
    Some((shot.checked_sub(1)?, part))
}

impl Fact {
    fn parse(t: &str) -> Result<Fact, String> {
        let (key, v) = t.split_once('=').ok_or(t)?;
        let (of, v) = match v.split_once(':') {
            Some((n, v)) => (Some(numbered(n).ok_or(format!("{t}: {n} is no shot; as {key}=2:.. for shot 2"))?), v),
            None => (None, v),
        };
        let v: Vec<f32> = v.split(',').filter_map(|x| x.trim().parse().ok().filter(|x: &f32| x.is_finite())).collect();
        let good = match key {
            "size" => v.len() == 5 && v[..4].iter().all(|x| (0.0..=1.0).contains(x)) && v[4] > 0.0,
            _ => v.len() == 1 && v[0] > 0.0,
        };
        match (good, key) {
            (true, _) => Ok(Fact { key: key.into(), of, v }),
            (_, "size") => Err(format!("{t}: size=2:x0,y0,x1,y1,<metres>, two places in shot_02.jpg, 0..1 from the top left, and how far they are apart")),
            _ => Err(format!("{t}: a number over 0, or {key}=2:<number> for shot 2 alone")),
        }
    }

    /// Does `new` make this one old? Height and size both say how large a metre is.
    fn old(&self, new: &Fact) -> bool {
        (self.key == "lens") == (new.key == "lens") && (new.of.is_none() || self.of.map(|o| o.0) == new.of.map(|o| o.0))
    }
}

fn known(facts: &[Fact], shot: usize) -> Known {
    let mut k = Known::default();
    // what is said of all shots first
    for all in [true, false] {
        for f in facts.iter().filter(|f| if all { f.of.is_none() } else { f.of.is_some_and(|o| o.0 == shot) }) {
            match f.key.as_str() {
                "lens" => k.lens = Some(f.v[0]),
                "height" => (k.high, k.size) = (Some(f.v[0]), None),
                // without a name it is about the first picture
                _ if f.of.is_some() || shot == 0 => (k.high, k.size) = (None, Some(([0, 1, 2, 3, 4].map(|i| f.v[i]), f.of.map_or(0, |o| o.1)))),
                _ => {}
            }
        }
    }
    k
}

/// What is asked for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    pub file: String,
    pub out: Option<String>,
    pub at: Option<[f64; 2]>,
    /// `at=0,1.75,3.6`: pictures of these seconds on one sheet.
    pub moments: Vec<f64>,
    /// From 0; and which part of it, `3b` is 1.
    pub shot: Option<usize>,
    pub part: usize,
    pub vs: Option<String>,
    /// This part of the frame is the film, not what lies between bars.
    pub crop: Option<[f64; 4]>,
    /// Only this piece of one picture, large.
    pub zoom: Option<[f64; 4]>,
    /// Make a scene of its drawings.
    pub trace: bool,
    /// Do not ask the networks.
    pub flat: bool,
    facts: Vec<(String, Fact)>,
}

impl Ask {
    /// ```
    /// use kiln_ref::Ask;
    /// let a = Ask::parse(&["real.mp4".into(), "vs=mine.mp4".into(), "shot=2".into()]).unwrap();
    /// assert!(a.file == "real.mp4" && a.vs.as_deref() == Some("mine.mp4") && a.shot == Some(1));
    /// assert!(Ask::parse(&["real.mp4".into(), "height=2:0.4".into(), "size=0.1,0.2,0.1,0.8,1.8".into()]).is_ok());
    /// assert!(Ask::parse(&["real.mp4".into(), "size=1,2".into()]).unwrap_err().contains("metres"));
    /// assert_eq!(Ask::parse(&["real.mp4".into(), "crop=0,0.25,1,0.75".into()]).unwrap().crop, Some([0.0, 0.25, 1.0, 0.5]));
    /// assert!(Ask::parse(&["real.mp4".into(), "crop=0,0.7,1,0.3".into()]).is_err());
    /// assert_eq!(Ask::parse(&["real.mp4".into(), "zoom=0.5,0.25,0.75,0.5".into(), "at=3".into()]).unwrap().zoom, Some([0.5, 0.25, 0.25, 0.25]));
    /// assert_eq!(Ask::parse(&["real.mp4".into(), "at=0,1.75,3.6".into()]).unwrap().moments, [0.0, 1.75, 3.6]);
    /// assert!(Ask::parse(&["at=3".into()]).is_err());
    /// ```
    pub fn parse(words: &[String]) -> Result<Ask, String> {
        let mut a = Ask::default();
        let mut words = words.iter();
        while let Some(w) = words.next() {
            let w = w.trim_start_matches("--");
            if w == "-o" {
                a.out = Some(words.next().ok_or("-o: which folder?")?.clone());
                continue;
            }
            if w == "trace" {
                a.trace = true;
                continue;
            }
            let Some((k, v)) = w.split_once('=').filter(|(k, _)| k.chars().all(|c| c.is_ascii_alphabetic())) else {
                if !a.file.is_empty() {
                    return Err(format!("one film at a time: {w} is a second one; a render is held against it with vs={w}"));
                }
                a.file = w.trim_matches('"').into();
                continue;
            };
            let v = v.trim_matches('"');
            match k {
                "out" => a.out = Some(v.into()),
                "at" if v.contains(',') => {
                    a.moments = v.split(',').filter_map(|x| x.trim().parse().ok().filter(|x: &f64| x.is_finite() && *x >= 0.0)).collect();
                    if a.moments.len() != v.split(',').count() || a.moments.len() > MOMENTS {
                        return Err(format!("at={v}: up to {MOMENTS} moments in seconds, as at=0.5,1.75,3"));
                    }
                }
                "at" => a.at = At::parse(v)?.0.map(|(a, b)| [a, b]),
                "shot" => {
                    let (shot, part) = numbered(v).ok_or(format!("shot={v}: the number of a shot, as shot=2"))?;
                    (a.shot, a.part) = (Some(shot), part);
                }
                "vs" => a.vs = Some(v.into()),
                "crop" if matches!(v, "off" | "false" | "no") => a.crop = Some(WHOLE),
                "crop" => {
                    let part = corners(v, 0.05);
                    a.crop = Some(part.ok_or(format!("crop={v}: x0,y0,x1,y1, two corners of the film in its frame, 0..1 from the top left; crop=off takes all of it"))?);
                }
                "zoom" => {
                    let part = corners(v, 0.01);
                    a.zoom = Some(part.ok_or(format!("zoom={v}: x0,y0,x1,y1, two corners of the piece, 0..1 from the top left of the picture"))?);
                }
                "depth" => a.flat = matches!(v, "off" | "false" | "no"),
                "lens" | "height" | "size" => a.facts.push((format!("{k}={v}"), Fact::parse(&format!("{k}={v}"))?)),
                _ => return Err(format!("unknown {k}=; there is out= at= height= lens= size= crop= zoom= depth=off vs= shot=")),
            }
        }
        if a.file.is_empty() {
            return Err("which film or picture? kiln ref real.mp4".into());
        }
        if a.trace && (a.vs.is_some() || a.zoom.is_some() || !a.moments.is_empty()) {
            return Err(format!("trace goes with shot=<n> or at=<second>|a..b alone; first kiln ref {} trace, then vs= or zoom=", a.file));
        }
        Ok(a)
    }
}

/// A file that is there: from here, else from one folder up. Who builds in `real_ref/cams.kiln` still says `real.mp4`.
fn find(dir: &Path, f: &str) -> Result<PathBuf, String> {
    let here = dir.canonicalize().unwrap_or_else(|_| dir.into());
    let all = [dir.join(f), here.parent().unwrap_or(&here).join(f)];
    all.iter().find(|p| p.is_file()).cloned().ok_or_else(|| format!("{f}: no such file in {} or one folder up", here.display()))
}

/// What `ref.json` holds: which film the folder is about, what is known, its files, and the last comparison.
struct State {
    out: PathBuf,
    all: Map<String, Value>,
}

impl State {
    /// Only a folder that is new or ours: nobody's files are written over.
    fn open(out: &Path) -> Result<State, String> {
        let t = std::fs::read_to_string(out.join("ref.json")).ok();
        let all: Option<Map<String, Value>> = t.and_then(|t| serde_json::from_str(&t).ok()).filter(|m: &Map<String, Value>| m.contains_key("kiln_ref"));
        let used = std::fs::read_dir(out).is_ok_and(|mut d| d.next().is_some()) || out.is_file();
        if all.is_none() && used {
            return Err(format!("{} is there already and not from `kiln ref`: choose another with out=<folder>", out.display()));
        }
        Ok(State { out: out.into(), all: all.unwrap_or_default() })
    }

    fn write(&self, name: &str, b: &[u8]) -> Result<(), String> {
        let to = self.out.join(name);
        std::fs::write(&to, b).map_err(|e| format!("{}: {e}", to.display()))
    }

    fn save(&mut self) -> Result<(), String> {
        self.all.insert("kiln_ref".into(), json!(1));
        let t = serde_json::to_string_pretty(&self.all).map_err(|e| e.to_string())?;
        self.write("ref.json", t.as_bytes())
    }

    /// Is this scene another one than we wrote? Then somebody builds in it, and it is theirs.
    fn built(&self, scene: &str) -> bool {
        std::fs::read(self.out.join(scene)).is_ok_and(|t| std::fs::read(self.out.join(CACHE).join(scene)).ok() != Some(t))
    }

    /// Writes a scene, and a copy that shows later whether somebody builds in it.
    fn scene(&self, name: &str, b: &[u8]) -> Result<(), String> {
        std::fs::create_dir_all(self.out.join(CACHE)).map_err(|e| format!("{}: {e}", self.out.display()))?;
        self.write(name, b)?;
        self.write(&format!("{CACHE}/{name}"), b)
    }
}

/// Where the scenes lie as we wrote them.
const CACHE: &str = ".kiln-cache";

/// Seconds as short as they are said: `3`, `3.5`.
fn sec(t: f64) -> String {
    format!("{}", (t * 100.0).round() / 100.0)
}

/// A film, and where what is known of it lies.
struct Place {
    film: PathBuf,
    /// Which one it is: its path, bytes and time.
    whose: [Value; 3],
    here: PathBuf,
    /// We stand in this film's own folder, with a scene in it open: what was read is there, and other folders stand beside it. The
    /// stretch of the film that folder is about.
    inside: Option<Value>,
    /// `real_ref` without the stretch.
    folder: PathBuf,
}

impl Place {
    fn of(dir: &Path, file: &str) -> Result<Place, String> {
        let film = find(dir, file)?;
        let about = std::fs::metadata(&film).map_err(|e| format!("{file}: {e}"))?;
        let time = about.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
        let path = film.canonicalize().unwrap_or_else(|_| film.clone()).display().to_string();
        let whose = [json!(path), json!(about.len()), json!(time)];
        let here = dir.canonicalize().unwrap_or_else(|_| dir.into());
        let inside = State::open(&here).ok().and_then(|s| s.all.get("of").filter(|o| o["film"] == whose[0]).map(|o| o["at"].clone()));
        let home = if inside.is_some() { here.parent().unwrap_or(&here) } else { dir };
        let stem = film.file_stem().map_or("film".into(), |s| s.to_string_lossy().into_owned());
        let folder = home.join(format!("{stem}_ref"));
        Ok(Place { film, whose, here, inside, folder })
    }

    /// The folder of a stretch of it.
    fn folder(&self, at: Option<[f64; 2]>) -> PathBuf {
        let at = at.map_or(String::new(), |[a, b]| if a == b { format!("_{}", sec(a)) } else { format!("_{}-{}", sec(a), sec(b)) });
        PathBuf::from(format!("{}{at}", self.folder.display()))
    }

    /// What a scan is about: only the same is opened again.
    fn about(&self, at: Value, crop: Value) -> Value {
        let [film, bytes, time] = &self.whose;
        json!({"film": film, "bytes": bytes, "time": time, "at": at, "crop": crop})
    }

    /// What was said of its frame before, in the folder with `was`.
    fn crop(&self, was: &Value) -> Value {
        if was["film"] == self.whose[0] { was["crop"].clone() } else { Value::Null }
    }
}

/// The numbers of a list that was kept.
fn listed<const N: usize>(v: &Value) -> Option<[f64; N]> {
    v.as_array().map(|v| std::array::from_fn(|k| v.get(k).and_then(Value::as_f64).unwrap_or(0.0)))
}

/// A real film with its shots, for whoever lays something over its pictures.
pub struct Real {
    pub film: PathBuf,
    pub scan: Scan,
}

impl Real {
    /// `file`, looked for from `dir`. What `kiln ref` read of it is taken from its folder; if nothing was read yet, that is done now
    /// and kept there, without the networks.
    pub fn open(file: &str, dir: &Path, say: &(dyn Fn(&str) + Sync)) -> Result<Real, String> {
        let p = Place::of(dir, file)?;
        let out = if p.inside.is_some() { p.here.clone() } else { p.folder(None) };
        let mut state = State::open(&out)?;
        let was = state.all.get("of").cloned().unwrap_or_default();
        let of = p.about(if was["film"] == p.whose[0] { was["at"].clone() } else { Value::Null }, p.crop(&was));
        let cache = out.join(".kiln-cache");
        if let Some(scan) = Scan::open(&cache.join("scan"), &of) {
            return Ok(Real { film: p.film, scan });
        }
        let scan = Scan::new(&p.film, listed(&of["at"]), listed(&of["crop"]), say)?;
        std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
        scan.save(&cache.join("scan"), &of)?;
        state.all.insert("of".into(), of);
        state.save()?;
        Ok(Real { film: p.film, scan })
    }

    /// The first frame of each shot, and the one after its last, counted from the start of the film.
    pub fn shots(&self) -> Vec<(usize, usize)> {
        ends(&self.scan)
    }

    /// One frame of it without the bars, as large as [`Real::size`].
    pub fn frame(&self, i: usize) -> Result<Shown, String> {
        self.scan.frame(&self.film, i, WIDE)
    }

    pub fn size(&self) -> [usize; 2] {
        self.scan.size(WIDE)
    }
}

/// The answer. `dir`: where files are looked for and the folder is made; `say`: how far it is, while it works.
pub fn run(a: &Ask, dir: &Path, say: &(dyn Fn(&str) + Sync)) -> Result<Answer, String> {
    let p = Place::of(dir, &a.file)?;
    let (film, here) = (p.film.clone(), p.here.clone());
    let own = p.folder(a.at);
    // these are about what was read already
    let after = a.vs.is_some() || a.zoom.is_some() || !a.moments.is_empty() || a.trace;
    let out = match (&a.out, &p.inside) {
        (Some(o), _) => dir.join(o),
        (_, Some(at)) if *at == json!(a.at) => here.clone(),
        // a render of a stretch belongs to the whole film, if there is no folder of that stretch
        _ if !after || (p.inside.is_none() || a.at.is_some()) && own.join("ref.json").exists() => own,
        (_, Some(_)) => here.clone(),
        _ => p.folder(None),
    };
    let mut state = State::open(&out)?;
    let was = state.all.get("of").cloned().unwrap_or_default();
    // which stretch the folder is about: a comparison takes what is there
    let at = if after { was["at"].clone() } else { json!(a.at) };
    // what was said of the frame still holds
    let of = p.about(at.clone(), a.crop.map_or_else(|| p.crop(&was), |c| json!(c)));
    let cache = out.join(".kiln-cache");
    let begin = Instant::now();
    let had = Scan::open(&cache.join("scan"), &of);
    let mut new = had.is_none();
    let blind = !after && !a.flat && had.as_ref().is_none_or(|s| s.parts.iter().any(|p| p.raw.is_none()));
    // one shot of what stands there already
    let one = a.shot.filter(|_| !after);
    let there = one.is_some() && !new && !blind && a.facts.is_empty() && out.join("ref.md").exists();
    // the networks are fetched and opened while the film is read
    let (scan, nets) = std::thread::scope(|s| {
        let nets = blind.then(|| s.spawn(|| eye::nets(say)));
        let scan = had.map_or_else(|| Scan::new(&film, listed(&at), listed(&of["crop"]), say), Ok);
        (scan, nets.map(|n| n.join().unwrap_or_else(|_| Err("the networks did not start".into()))))
    });
    let mut scan = scan?;
    let read = begin.elapsed();
    let mut note = None;
    let mut keys = vec![];
    if !after && !there {
        keys = scan.keys(&film, 0..scan.parts.len())?;
        match nets {
            Some(Ok(n)) => {
                scan.ask(&n, &keys, say)?;
                new = true;
            }
            Some(Err(e)) => note = Some(format!("! no depth and no camera this time: {e}")),
            None => {}
        }
    }
    let asked = begin.elapsed();
    std::fs::create_dir_all(&cache).map_err(|e| format!("{}: {e}", cache.display()))?;
    if new {
        scan.save(&cache.join("scan"), &of)?;
    }
    state.all.insert("of".into(), of);
    let name = if out == here { ".".into() } else { out.strip_prefix(dir).unwrap_or(&out).display().to_string() };
    if a.trace {
        let (t, asked) = trace::run(a, &film, &mut scan, &state, &name, say)?;
        if asked {
            scan.save(&cache.join("scan"), &state.all["of"])?;
        }
        state.save()?;
        return Ok(t);
    }
    let mut t = match (a.zoom.or((!a.moments.is_empty()).then_some(WHOLE)), &a.vs) {
        (Some(z), _) => piece(a, z, dir, &film, &scan, &state, &name)?,
        (_, Some(vs)) => against((a, vs), dir, &film, &scan, &mut state, &name, say)?,
        _ if there => Answer { text: String::new(), sheet: vec![] },
        _ => apart(a, &scan, &keys, &mut state, &name, note.clone())?,
    };
    if let Some(n) = one {
        t = alone(a, n, &film, &mut scan, &state, &name, note)?;
    }
    state.save()?;
    say(&format!("done in {:.1} s: read {:.1}, depth and camera {:.1}, the rest {:.1}", begin.elapsed().as_secs_f32(), read.as_secs_f32(), (asked - read).as_secs_f32(), (begin.elapsed() - asked).as_secs_f32()));
    Ok(t)
}

/// Size of a picture on a sheet whose longer side may be `side`.
fn panel(w: usize, h: usize, side: usize) -> [usize; 2] {
    // upright pictures stand a little lower than wide ones are wide
    let side = if h > w { side * 7 / 8 } else { side };
    let k = side as f64 / w.max(h) as f64;
    [w, h].map(|n| ((n as f64 * k).round() as usize).max(1))
}

/// What was said of the film so far, as it was said.
fn told(state: &State) -> Vec<String> {
    state.all.get("facts").and_then(Value::as_array).into_iter().flatten().filter_map(|f| f.as_str().map(String::from)).collect()
}

/// `n` frames spread evenly over `a..b`.
fn spread(a: usize, b: usize, n: usize) -> Vec<usize> {
    let mut v: Vec<usize> = (0..n).map(|i| a + (b - a) * (2 * i + 1) / (2 * n)).collect();
    v.dedup();
    v
}

/// Pictures beside each other in rows of `per`, as wide together as `wide`, the second of each written on it.
fn strip(all: &[(usize, &Shown)], per: usize, wide: usize, fps: f64, title: &str) -> Vec<(String, Vec<Page>)> {
    let Some((_, s)) = all.first() else { return vec![] };
    let w = (wide.saturating_sub(6 * (per - 1)) / per).max(24);
    let h = (w * s.h / s.w.max(1)).max(2);
    let one = |(f, s): &(usize, &Shown)| {
        let mut p = sheet::picture(s, w, h);
        p.text(4, h.saturating_sub(18), 2, &format!("{:.2}", *f as f64 / fps), [235; 3], true);
        p
    };
    all.chunks(per).enumerate().map(|(i, v)| (if i == 0 { title.into() } else { String::new() }, v.iter().map(one).collect())).collect()
}

/// How a drawn film becomes a scene.
fn again(a: &Ask, what: &str) -> String {
    format!("kiln ref {}{what} trace makes a 3D scene of it with the same faces, lines and colours", a.file)
}

/// Everything about shot `n` of a film that was taken apart: its part of `ref.md`, its picture large, its depth, its colours and how it
/// goes on.
fn alone(a: &Ask, n: usize, film: &Path, scan: &mut Scan, state: &State, folder: &str, note: Option<String>) -> Result<Answer, String> {
    let ranges = scan.shots();
    let r = ranges.get(n).filter(|r| a.part < r.len()).ok_or(format!("shot={}: the film has {} shots", tell::name(n, a.part), ranges.len()))?.clone();
    let facts: Vec<Fact> = told(state).iter().filter_map(|f| Fact::parse(f).ok()).collect();
    let keys = scan.keys(film, r.clone())?;
    let scan = &*scan;
    let looks: Vec<Look> = keys.par_iter().map(|s| Look::of(std::slice::from_ref(s), false)).collect();
    let shot = scan.parts[r.clone()].iter().all(|p| p.raw.is_some()).then(|| Shot::of(scan, r.clone(), &keys, known(&facts, n))).transpose()?;
    let k = a.part;
    let f = file(n, k);
    let mut t = format!("{} shot {} of {}: {folder}/{f}.jpg is its picture", a.file, n + 1, ranges.len());
    if shot.is_some() {
        t += &format!(", {f}.npz how far every pixel is, cams.kiln has its camera Shot{}", n + 1);
    }
    if scan.film {
        t += ", frames.csv every frame";
    }
    let mut foot = note.unwrap_or_else(|| format!("next: a render of this shot against it: kiln ref {} vs=<mine.mp4|png> shot={}", a.file, n + 1));
    if tell::rhythm(scan, r.clone()).is_some_and(|b| b < 0.75 * scan.fps) {
        foot = format!("if it is drawn, do not copy it by eye: {}\n{foot}", again(a, &format!(" shot={}", n + 1)));
    }
    let part = |k: usize| shot.as_ref().map_or_else(|| format!("\n## Shot {}\n{}\n", tell::name(n, k), looks[k].text()), |s| tell::about(scan, s, &looks[k], n, k));
    // as many of its parts as an answer holds
    for i in k..r.len() {
        let more = if i + 1 < r.len() { format!("it goes on: shot={}\n", tell::name(n, i + 1)) } else { String::new() };
        let long = format!("{t}{}{more}{foot}", part(i));
        if i > k && (kiln_check::tokens(&long) > PAGE[0] || long.len() > PAGE[1]) {
            t += &format!("it goes on: shot={}\n", tell::name(n, i));
            break;
        }
        t += &part(i);
    }
    let s = &keys[k];
    let [w, h] = panel(s.w, s.h, 960);
    let [sw, sh] = panel(s.w, s.h, 480);
    let mut under = vec![sheet::graph(&scan.parts[r.start + k].graph, None, &looks[k].colors)];
    if let Some(e) = shot.as_ref().map(|s| &s.eyes[k]) {
        under.insert(0, sheet::depth(&e.deep.z, e.deep.w, e.deep.h, sw, sh, &e.fields(), sheet::reach(&e.deep.z)));
    }
    let across = |v: &[Page]| v.iter().map(|p| p.w + 6).sum::<usize>().saturating_sub(6);
    let wide = across(&under).max(w);
    let at = if scan.film { format!(" AT {:.2} S", scan.parts[r.start + k].key as f64 / scan.fps) } else { String::new() };
    let under = (if shot.is_some() { "METRES | COLOURS".into() } else { "COLOURS".into() }, under);
    let mut rows = vec![(format!("SHOT {}{at}", tell::name(n, k).to_uppercase()), vec![sheet::picture(s, w, h)]), under];
    if scan.film {
        // what moves in it is seen in a row of its moments
        let (a, b) = (scan.parts[r.start].a, scan.parts[r.end - 1].b);
        let side = if s.w >= s.h { 240 } else { 200 };
        let all: Vec<(usize, Shown)> = spread(a, b, 10).into_par_iter().filter_map(|f| Some((f, scan.frame(film, f, side).ok()?))).collect();
        let all: Vec<(usize, &Shown)> = all.iter().map(|(f, s)| (*f, s)).collect();
        rows.extend(strip(&all, if s.w >= s.h { 5 } else { 10 }, wide, scan.fps, "HOW IT GOES ON, SECONDS"));
    }
    let sheet = sheet::pages(&rows);
    Ok(Answer { text: t + &foot, sheet: sheet.first().map_or(Ok(vec![]), |p| p.jpeg(88))? })
}

/// Writes all that is known of the film into its folder and says the main things.
fn apart(a: &Ask, scan: &Scan, keys: &[Shown], state: &mut State, folder: &str, note: Option<String>) -> Result<Answer, String> {
    // what was said before still holds
    let mut facts = told(state);
    for (t, new) in &a.facts {
        facts.retain(|f| Fact::parse(f).is_ok_and(|f| !f.old(new)));
        facts.push(t.clone());
    }
    let told: Vec<Fact> = facts.iter().filter_map(|f| Fact::parse(f).ok()).collect();
    let ranges = scan.shots();
    if let Some(f) = told.iter().find(|f| f.of.is_some_and(|(s, p)| ranges.get(s).is_none_or(|r| p >= r.len()))) {
        let (s, p) = f.of.unwrap_or_default();
        return Err(format!("{}={}: there is no shot {0}; the film has {}", f.key, tell::name(s, p), ranges.len()));
    }
    let seen = scan.parts.iter().all(|p| p.raw.is_some());
    let shots: Vec<Shot> = if seen { ranges.par_iter().enumerate().map(|(i, r)| Shot::of(scan, r.clone(), &keys[r.clone()], known(&told, i))).collect::<Result<_, _>>()? } else { vec![] };
    let looks: Vec<Look> = keys.par_iter().map(|s| Look::of(std::slice::from_ref(s), false)).collect();
    let mut files: Vec<(String, Vec<u8>)> = vec![];
    // a picture, its depth and its colours a part
    let at: Vec<(usize, usize, usize)> = ranges.iter().enumerate().flat_map(|(i, r)| r.clone().enumerate().map(move |(k, j)| (i, k, j))).collect();
    let made: Vec<_> = at
        .par_iter()
        .map(|&(i, k, j)| -> Result<_, String> {
            let (s, p) = (&keys[j], &scan.parts[j]);
            let n = file(i, k);
            let [w, h] = panel(s.w, s.h, 480);
            let mut row = vec![sheet::picture(s, w, h)];
            let mut own = vec![(format!("{n}.jpg"), Page { w: s.w, h: s.h, px: s.px.clone() }.jpeg(93)?)];
            if let Some(e) = shots.get(i).map(|s| &s.eyes[k]) {
                row.push(sheet::depth(&e.deep.z, e.deep.w, e.deep.h, w, h, &e.fields(), sheet::reach(&e.deep.z)));
                let z = e.deep.z.iter().map(|z| z * e.metres).collect();
                own.push((format!("{n}.npz"), kiln_io::deep::Deep { z, ..e.deep.clone() }.npz()));
            }
            row.push(sheet::graph(&p.graph, None, &looks[j].colors));
            let mut t = format!("SHOT {}", tell::name(i, k).to_uppercase());
            if scan.film {
                t += &format!("  {:.2}-{:.2} S, SEEN AT {:.2}", p.a as f64 / scan.fps, p.b as f64 / scan.fps, p.key as f64 / scan.fps);
            }
            if !shots.is_empty() {
                t += "  |  METRES";
            }
            Ok((own, (t, row)))
        })
        .collect::<Result<_, _>>()?;
    let mut rows = vec![];
    for (own, row) in made {
        files.extend(own);
        rows.push(row);
    }
    let sheets: Vec<Vec<u8>> = sheet::pages(&rows).par_iter().map(|p| p.jpeg(86)).collect::<Result<_, _>>()?;
    let n = sheets.len();
    let sheet = sheets.first().cloned().unwrap_or_default();
    files.extend(sheets.into_iter().enumerate().map(|(i, b)| (format!("shots_{}.jpg", i + 1), b)));
    let part = |f: usize| scan.parts.iter().position(|p| (p.a..p.b).contains(&f));
    let shot = |f: usize| part(f).and_then(|j| ranges.iter().position(|r| r.contains(&j))).map_or(0, |s| s + 1);
    if scan.film {
        files.push(("frames.csv".into(), frames::table(&scan.frames, scan.first, scan.fps, &shot).into_bytes()));
    }
    let stem: String = state.out.file_name().map_or("ref".into(), |f| f.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect());
    let scene = if stem.starts_with(|c: char| c.is_ascii_alphabetic()) { stem } else { format!("s_{stem}") };
    // somebody's scene is never written over
    let built = state.built("cams.kiln");
    let cams = if built { "cams_new.kiln" } else { "cams.kiln" };
    if !shots.is_empty() {
        let t = tell::cams(scan, &shots, &a.file, &scene).into_bytes();
        // the same cameras as the last time: nothing new to say
        if !built || std::fs::read(state.out.join(CACHE).join("cams.kiln")).ok().as_ref() != Some(&t) {
            files.push((cams.into(), t));
        }
        files.push(("ref.md".into(), tell::page(scan, &shots, &looks, &a.file).into_bytes()));
    }
    files.par_iter().try_for_each(|(n, b)| state.write(n, b))?;
    if let Some((_, t)) = files.iter().find(|f| f.0 == "cams.kiln") {
        state.scene("cams.kiln", t)?;
    }
    let names: Vec<&str> = files.iter().map(|f| f.0.as_str()).collect();
    // what an earlier run wrote and this one did not
    for old in state.all.get("files").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        if !names.contains(&old) && !old.contains(['/', '\\']) && !(built && old == "cams.kiln") {
            let _ = std::fs::remove_file(state.out.join(old));
        }
    }
    let anew = names.contains(&"cams_new.kiln");
    state.all.insert("files".into(), json!(names));
    state.all.insert("facts".into(), json!(facts));

    let [w, h] = scan.size(usize::MAX);
    let mut head = format!("{} {w}x{h}", a.file);
    if scan.film {
        let end = scan.parts.last().map_or(0, |p| p.b);
        let sound = scan.sound.map_or("", |s| if s { ", with sound" } else { ", no sound" });
        head += &format!(", {:.2} s at {} a second, {} shot{}{sound}", (end - scan.first) as f64 / scan.fps, (scan.fps * 100.0).round() / 100.0, ranges.len(), if ranges.len() == 1 { "" } else { "s" });
    }
    let [x, y, wide, high] = scan.keep;
    if scan.keep != WHOLE {
        let at = [x, y, x + wide, y + high].map(|v| format!("{}", (v * 1000.0).round() / 1000.0)).join(",");
        head += &format!("; only the film between its bars, crop={at} of {}x{} (all of it: crop=off)", scan.full[0], scan.full[1]);
    }
    if !facts.is_empty() {
        head += &format!("; with {}", facts.join(" "));
    }
    let sheets = if n == 1 { "shots_1.jpg".into() } else { format!("shots_1.jpg to shots_{n}.jpg") };
    let mut foot = vec![];
    if shots.is_empty() {
        head += &format!(" -> {folder}/: look at {sheets} (picture | colour graph)");
        foot.push(note.unwrap_or_else(|| "without depth=off also depth and cameras".into()));
    } else {
        head += &format!(" -> {folder}/: look at {sheets} first (picture | depth in metres | colour graph)");
        foot.push(format!("cams.kiln: a camera with that lens and way for every shot{}: build in it. ref.md: what stands where in x,y,z, tints, the picture as a background with depth; shot=<n> says it for one, its picture large", if scan.film { ", cut as the film" } else { "" }));
        if anew {
            foot.push("! cams.kiln is built in and stays as it is; the cameras as they are now: cams_new.kiln".into());
        }
        let mut guess = vec![];
        if shots.iter().any(|s| s.off > 0.0) {
            guess.push("lens (4 of 5 are right within the +-)");
        }
        guess.push("tilt (1 or 2 degrees)");
        if !told.iter().any(|f| f.key != "lens") {
            guess.push("metres: every camera is taken to be 1.5 m high. Know better? height=<m>, or size=<shot>:x0,y0,x1,y1,<m>, one length in its picture");
        }
        foot.push(format!("! estimates from pictures: {}", guess.join(", ")));
        if shots.iter().any(|s| s.eyes.iter().any(|e| e.guess)) {
            foot.push("! metres with ?: no ground seen there, the middle is taken to be 3 m away; size= makes it right".into());
        }
        for (i, s) in shots.iter().enumerate().filter(|s| s.1.lost).take(3) {
            let (from, to) = (scan.parts[s.parts.start].a, scan.parts[s.parts.end - 1].b - 1);
            foot.push(format!("! shot {}: the camera passes near things or much moves in it. Its way, if it has one: kiln track {} --frames {from}..{to} --lens {:.0}", i + 1, a.file, s.lens));
        }
        if scan.keep != WHOLE && shots.iter().any(|s| s.lost) {
            // words that stand still on a bar would be followed too
            let [x, y] = [x * scan.full[0] as f64, y * scan.full[1] as f64].map(|v| v.round());
            foot.push(format!("! before kiln track, a film without its bars: ffmpeg -i {} -vf crop={w}:{h}:{x}:{y} <film.mp4>", a.file));
        }
    }
    // what most shots have, all are given
    let glass: Vec<&glass::Glass> = scan.parts.iter().filter_map(|p| p.glass.as_ref()).collect();
    let adds = glass::said(&glass);
    if !adds.is_empty() {
        foot.push(format!("lens and film add {}", adds.join("; ")));
    }
    let beats: Vec<f64> = ranges.iter().filter_map(|r| tell::rhythm(scan, r.clone())).collect();
    let often = |b: &f64| beats.iter().filter(|x| *x == b).count();
    if let Some(b) = beats.iter().copied().max_by_key(often).filter(|b| scan.film && 2 * often(b) > beats.len()) {
        let n = ranges.len() - often(&b);
        foot.push(format!("rhythm: {}{}", frames::paced(Some(b), scan.fps), if n > 0 { format!(" ({n} shot{} without it, or still)", if n == 1 { "" } else { "s" }) } else { String::new() }));
    }
    if let Some(t) = scan.more {
        foot.push(format!("! read up to {} s; the next: at={}..{}", sec(t), sec(t), sec(t + 180.0)));
    }
    foot.push(format!("drawn (anime, cartoon)? Do not copy it by eye: {}", again(a, "")));
    foot.push(format!("next: render, then kiln ref {} vs=<mine.mp4|png>: every frame and pixel against it, worst first", a.file));
    let title = format!("shot{}{} | light at 10/50/90%, tint | colours", if scan.film { " seconds" } else { "" }, if shots.is_empty() { "" } else { " | camera; how it moves | metres nearest middle farthest" });
    // fewer colours first, then fewer lines
    let rows = scan.parts.len();
    let mut t = String::new();
    for (colors, most) in [(4, rows), (2, rows), (1, rows)].into_iter().chain((1..rows).rev().map(|n| (1, n))) {
        let mut l = tell::lines(scan, &shots, &looks, colors);
        if most < rows {
            l.truncate(most);
            l.push(format!("and {} more in ref.md", rows - most));
        }
        t = [&[head.clone(), title.clone()][..], &l, &foot].concat().join("\n");
        if kiln_check::tokens(&t) <= PAGE[0] && t.len() <= PAGE[1] {
            break;
        }
    }
    Ok(Answer { text: t, sheet })
}

/// The middle of the part `win` of a frame of `w` x `h`, as much of it as has the shape of `size`.
fn middle(w: usize, h: usize, win: [f64; 4], size: [usize; 2]) -> [f64; 4] {
    let [x, y, wide, high] = win;
    let k = (size[0] as f64 / size[1] as f64) / (w as f64 * wide / (h as f64 * high));
    // as good as the same shape
    if (k - 1.0).abs() < 0.02 {
        return win;
    }
    let (a, b) = (wide * k.min(1.0), high / k.max(1.0));
    [x + (wide - a) / 2.0, y + (high - b) / 2.0, a, b]
}

/// First and end frame of each shot.
fn ends(scan: &Scan) -> Vec<(usize, usize)> {
    scan.shots().iter().map(|r| (scan.parts[r.start].a, scan.parts[r.end - 1].b)).collect()
}

/// The render `vs` at `path` beside the real film, which of its frames `shot=` or `at=` mean, and what of its picture lies between bars.
type Beside<'a> = (Ours<'a>, Option<(usize, usize)>, [f64; 4]);

fn beside<'a>(a: &Ask, vs: &str, path: &'a Path, scan: &Scan) -> Result<Beside<'a>, String> {
    let ranges = ends(scan);
    let end = ranges.last().map_or(0, |r| r.1);
    let stretch = match (a.shot, a.at) {
        (Some(n), _) => Some(*ranges.get(n).ok_or(format!("shot={}: the film has {}", n + 1, ranges.len()))?),
        // a moment of a piece is not where ours begins
        (_, Some(at)) if a.zoom.is_none() || at[0] < at[1] => Some(stretch(at, scan.fps, scan.first, end)),
        _ => None,
    };
    let moving = scan.film && kiln_io::pano::film(vs);
    let clip = Clip::of(path).map_err(|e| e.to_string())?;
    let win = if moving { window_in(path, clip.long) } else { WHOLE };
    let keep = middle(clip.full[0], clip.full[1], win, scan.size(pair::SIDE));
    // as long as the whole film: then it shows all of it, and only a part is looked at
    let whole = (clip.long * scan.fps).round() as usize + 2 >= end - scan.first;
    let first = stretch.filter(|_| !whole).map_or(scan.first, |s| s.0);
    Ok((Ours { path, clip, keep, first, moving }, stretch, win))
}

/// First and end frame of these seconds in a film that is known from `first` to `end`: one frame at least, and the last one too.
fn stretch(at: [f64; 2], fps: f64, first: usize, end: usize) -> (usize, usize) {
    let [s, e] = at.map(|t| (t * fps).round() as usize);
    let s = s.clamp(first, end.max(first + 1) - 1);
    (s, e.clamp(s + 1, end.max(s + 1)))
}

/// The piece `zoom=` of one picture, in its own pixels, or of several moments; with `vs=` ours beside it.
fn piece(a: &Ask, at: [f64; 4], dir: &Path, film: &Path, scan: &Scan, state: &State, folder: &str) -> Result<Answer, String> {
    let shots = scan.shots();
    let end = scan.parts.last().map_or(1, |p| p.b);
    let moment = |s: f64| ((s * scan.fps).round() as usize).clamp(scan.first, end - 1);
    let mut frames = match (a.at, a.shot) {
        _ if !scan.film => vec![scan.parts[0].key],
        _ if !a.moments.is_empty() => a.moments.iter().map(|s| moment(*s)).collect(),
        (Some([s, e]), _) => vec![moment((s + e) / 2.0)],
        (_, Some(n)) => {
            let r = shots.get(n).filter(|r| a.part < r.len()).ok_or(format!("shot={}: the film has {} shots", tell::name(n, a.part), shots.len()))?;
            vec![scan.parts[r.start + a.part].key]
        }
        _ if shots.len() == 1 => vec![scan.parts[0].key],
        _ => return Err("zoom= of which moment? at=<second> or shot=<n>".into()),
    };
    frames.sort_unstable();
    frames.dedup();
    let f = frames[0];
    let path = a.vs.as_ref().map(|v| find(dir, v)).transpose()?;
    let ours = match (&path, &a.vs) {
        (Some(p), Some(vs)) => {
            let mut o = beside(a, vs, p, scan)?.0;
            if !o.moving && frames.len() > 1 {
                return Err(format!("{vs} is one picture: of which moment? at=<second>"));
            }
            if !o.moving {
                o.first = f;
            }
            Some(o)
        }
        _ => None,
    };
    if let Some(o) = ours.as_ref().filter(|o| f < o.first) {
        return Err(format!("ours begins at {} s of the real film: at= a moment after that", sec(o.first as f64 / scan.fps)));
    }
    let many = frames.len() > 1;
    let (text, rows) = if many { close::several(scan, film, ours.as_ref(), &frames, at)? } else { close::zoom(scan, film, ours.as_ref(), f, at)? };
    let sheet = sheet::pages(&rows).first().map_or(Ok(vec![]), |p| p.jpeg(92))?;
    state.write("zoom.jpg", &sheet)?;
    let when = if scan.film { format!(" at {} s", frames.iter().map(|f| sec(*f as f64 / scan.fps)).collect::<Vec<_>>().join(", ")) } else { String::new() };
    let what = a.vs.as_ref().map_or(String::new(), |v| format!(", {v} beside it"));
    let part = if at == WHOLE { String::new() } else { "a piece of ".into() };
    Ok(Answer { text: format!("{folder}/zoom.jpg: {part}{}{when}{what}{}{text}", a.file, if many { "" } else { "; " }), sheet })
}

/// Holds the render `vs` against the real film.
fn against((a, vs): (&Ask, &str), dir: &Path, film: &Path, scan: &Scan, state: &mut State, folder: &str, say: &(dyn Fn(&str) + Sync)) -> Result<Answer, String> {
    let path = find(dir, vs)?;
    let ranges = ends(scan);
    let end = ranges.last().map_or(0, |r| r.1);
    let (mut ours, stretch, win) = beside(a, vs, &path, scan)?;
    let size = scan.size(pair::SIDE);
    let full = ours.clip.full;
    let mine = Want { fps: scan.fps, first: 0, count: 1, keep: ours.keep, size };
    let (s, e) = stretch.unwrap_or((scan.first, end));
    // of one shot alone also a row of its moments
    let single = ours.moving && ranges.iter().filter(|r| r.0 < e && s < r.1).count() == 1;
    let long = (ours.clip.long * scan.fps).round() as usize;
    let strips = if single { spread(s, e.min(ours.first + long).max(s + 1), 8) } else { vec![] };
    // one picture against one frame
    let i = match (stretch, a.shot) {
        _ if ours.moving => 0,
        (Some(_), Some(n)) => scan.parts[scan.shots()[n].start].key,
        (Some((s, _)), None) => s,
        _ if scan.film => return Err(format!("{vs} is one picture: of which moment? at=<second> or shot=<n>")),
        _ => 0,
    };
    let compare = || -> Result<Vec<pair::Held>, String> {
        if ours.moving {
            let real = Want { fps: scan.fps, first: s, count: e - s, keep: scan.keep, size };
            let mine = Want { first: s - ours.first, count: e - s, ..mine };
            let keep = [close::moments(scan), strips.clone()].concat();
            return pair::films([film, &path], [&real, &mine], &ranges, &keep, &|n| say(&format!("compared {n} of {} frames", e - s)));
        }
        let real = Film::open(film, &Want { fps: scan.fps, first: i, count: 1, keep: scan.keep, size })?.next(1).pop();
        let ours = Film::open(&path, &mine)?.next(1).pop();
        let (Some(real), Some(ours)) = (real, ours) else { return Err(format!("{vs}: there is no picture in it")) };
        let at = ranges.iter().position(|r| (r.0..r.1).contains(&i)).unwrap_or(0);
        let one = pair::picture(&real, &ours, i);
        Ok(ranges.iter().enumerate().map(|(k, r)| if k == at { one.clone() } else { pair::Held::none(r.0) }).collect())
    };
    // the networks that saw the real pictures look at ours too; they are opened while the frames are compared
    let see = !a.flat && scan.parts.iter().all(|p| p.raw.is_some());
    let (held, nets) = std::thread::scope(|s| {
        let nets = see.then(|| s.spawn(|| eye::nets(say)));
        (compare(), nets.map(|n| n.join().unwrap_or_else(|_| Err("the networks did not start".into()))))
    });
    let held = held?;
    if !ours.moving {
        ours.first = i;
    }
    let n: usize = held.iter().map(|h| h.rows.len()).sum();
    if n == 0 {
        return Err(format!("{vs}: there is no picture in it"));
    }
    // how far off it was the last time, a shot
    let mut last = state.all.get("vs").and_then(Value::as_object).cloned().unwrap_or_default();
    let was = |k: usize| last.get(&(k + 1).to_string()).and_then(|v| Some([v[0].as_f64()? as f32, v[1].as_f64()? as f32]));
    let mut order: Vec<usize> = (0..held.len()).filter(|k| !held[*k].rows.is_empty()).collect();
    let off = |k: &usize| held[*k].sum().map_or(0.0, |s| s.off);
    order.sort_by(|a, b| off(b).total_cmp(&off(a)));
    let mut all = held.iter().fold(pair::Held::none(0), |mut a, h| {
        a.rows.extend(h.rows.iter().cloned());
        a
    });
    let sum = all.sum().ok_or("nothing to compare")?;
    all.rows.clear();
    let blind = match &nets {
        Some(Err(e)) => Some(format!("! lens and depth of ours were not looked at: {e}")),
        _ => None,
    };
    say("looking at the worst ones from near");
    let (near, pairs) = close::look(scan, film, &ours, nets.as_ref().and_then(|n| n.as_ref().ok()), &held, &order)?;
    let mut head = vec![format!(
        "{vs} against {}: {n} frame{}, each pixel at {}x{} (distance of two colours in Lab: under 5 they look the same, over 15 plainly not; form: 1 is the same)",
        a.file, if n == 1 { "" } else { "s" }, size[0], size[1]
    )];
    if order.len() > 1 {
        head.push(format!("all: {}", sum.text()));
    }
    // the worst first, and under the first ones what was seen from near; the lines of the rest are in vs.csv
    let second = |f: usize| scan.film.then_some(f as f64 / scan.fps);
    let told: Vec<(usize, Vec<String>)> = order
        .iter()
        .filter_map(|k| {
            let mut t = vec![held[*k].text(k + 1, scan.fps, was(*k))?];
            t.extend(near.iter().filter(|c| c.shot == *k).flat_map(|c| c.text(second(c.frame))).map(|l| format!("  {l}")));
            Some((*k, t))
        })
        .collect();
    let mut out = vec![];
    let missing: Vec<String> = (0..held.len()).filter(|k| held[*k].rows.is_empty()).map(|k| (k + 1).to_string()).collect();
    if stretch.is_none() && !missing.is_empty() && scan.film {
        out.push(format!("! ours ends before shot{} {}; a render of one shot: shot=<n>", if missing.len() == 1 { "" } else { "s" }, missing.join(" ")));
    }
    if ours.keep != win {
        out.push(format!("! ours is {}x{}, the real one has another shape ({}x{}): only its middle was compared", full[0], full[1], size[0], size[1]));
    }
    // the worst ones as pictures, the first of them also from near, and what moves the first
    let mut shown = 0;
    let mut rows: Vec<(String, Vec<Page>)> = order
        .iter()
        .take(5)
        .filter_map(|k| {
            let w = held[*k].worst.as_ref()?;
            let [pw, ph] = panel(w.real.w, w.real.h, 360);
            let colors = Look::of(std::slice::from_ref(&w.real), false).colors;
            let g = &held[*k].graphs;
            let row = vec![sheet::picture(&w.real, pw, ph), sheet::picture(&w.mine, pw, ph), sheet::apart(&w.far, w.real.w, w.real.h, pw, ph), sheet::graph(&g[0], Some(&g[1]), &colors)];
            let at = if scan.film { format!(" AT {:.2} S", w.frame as f64 / scan.fps) } else { String::new() };
            shown += 1;
            let mut rows = vec![(format!("SHOT {}{at}: REAL | OURS | OFF: BLUE LITTLE, RED FAR | COLOURS OF THE SHOT", k + 1), row)];
            rows.extend(near.iter().find(|c| c.shot == *k).map(|c| c.row(pw, ph)));
            Some(rows)
        })
        .flatten()
        .collect();
    if let Some(h) = order.first().map(|k| &held[*k]).filter(|_| single) {
        // what moves is seen in its moments
        let wide = rows.iter().map(|r| r.1.iter().map(|p| p.w + 6).sum::<usize>()).max().unwrap_or(6) - 6;
        for (i, name) in ["ITS MOMENTS, SECONDS: REAL", "OURS"].into_iter().enumerate() {
            let all: Vec<(usize, &Shown)> = h.kept.iter().filter(|k| strips.contains(&k.0)).map(|k| (k.0, &k.1[i])).collect();
            rows.extend(strip(&all, 8, wide, scan.fps, name));
        }
    }
    let sheets: Vec<Vec<u8>> = sheet::pages(&rows).par_iter().map(|p| p.jpeg(86)).collect::<Result<_, _>>()?;
    let page = |i: usize| if i == 0 { "vs.jpg".to_string() } else { format!("vs_{}.jpg", i + 1) };
    for (i, s) in sheets.iter().enumerate() {
        state.write(&page(i), s)?;
    }
    // pages of the comparison before
    (sheets.len()..12).for_each(|i| { let _ = std::fs::remove_file(state.out.join(page(i))); });
    state.write("vs.csv", pair::table(&held, scan.fps).as_bytes())?;
    let adds = glass::apart(&pairs, sum.off < 2.0);
    if !adds.is_empty() {
        out.push(format!("lens and film: {}", adds.join("; ")));
    }
    out.extend(steps(&held, &order, scan.fps));
    out.extend(blind);
    if let Some(w) = order.first().and_then(|k| held[*k].worst.as_ref()) {
        let of = |s: &Shown| Look::of(std::slice::from_ref(s), false);
        let how = kiln_io::seen::against(&of(&w.real), &of(&w.mine), None, None);
        if !how.is_empty() {
            out.push(format!("to bring shot {} nearer: {}", order[0] + 1, how.into_iter().take(4).collect::<Vec<_>>().join("; ")));
        }
    }
    let more = if sheets.len() > 1 { format!(" and {}", (1..sheets.len()).map(page).collect::<Vec<_>>().join(" ")) } else { String::new() };
    let which = if shown == 1 { "it".into() } else { format!("the {shown} worst shots") };
    let one = order.first().map_or(1, |k| k + 1);
    if let Some(c) = near.iter().find(|c| c.aside()) {
        let shot = if held.len() > 1 { format!(" shot={}", c.shot + 1) } else { String::new() };
        out.push(format!("Kiln puts the camera there itself, in an edit of the scene: cam <its name> like={}{shot}", a.file));
    }
    let ways = if scan.film { format!("shot={one} or at=<second>; moments of both under each other: vs={vs} at=0.5,1.2,3") } else { "of 0..1".into() };
    out.push(format!("look at {folder}/vs.jpg{more}: the worst frame of {which}, outlines, depth and the worst piece; vs.csv has every frame; any piece large: vs={vs} zoom=x0,y0,x1,y1 {ways}"));
    for k in &order {
        if let Some(s) = held[*k].sum() {
            last.insert((k + 1).to_string(), json!([s.off, s.form]));
        }
    }
    state.all.insert("vs".into(), last.into());
    // as many shots as an answer holds
    let mut text = String::new();
    for most in (1..=told.len().min(12)).rev() {
        let mut t = head.clone();
        t.extend(told.iter().take(most).flat_map(|t| t.1.iter().cloned()));
        if told.len() > most {
            t.push(format!("and {} better ones: {}", told.len() - most, told[most..].iter().map(|t| (t.0 + 1).to_string()).collect::<Vec<_>>().join(" ")));
        }
        t.extend(out.iter().cloned());
        text = t.join("\n");
        if kiln_check::tokens(&text) <= PAGE[0] && text.len() <= PAGE[1] {
            break;
        }
    }
    Ok(Answer { text, sheet: sheets.into_iter().next().unwrap_or_default() })
}

/// Where the real film goes in steps and ours does not, or in others.
fn steps(held: &[pair::Held], order: &[usize], fps: f64) -> Option<String> {
    let odd: Vec<usize> = order.iter().copied().filter(|k| held[*k].beat[0] != held[*k].beat[1]).collect();
    let first = held[*odd.first()?].beat;
    let mut same: Vec<usize> = odd.into_iter().filter(|k| held[*k].beat == first).map(|k| k + 1).collect();
    same.sort_unstable();
    let one = |n: &usize| n.to_string();
    Some(format!(
        "rhythm of shot{} {}: real: {}; ours: {}",
        if same.len() == 1 { "" } else { "s" },
        same.iter().take(12).map(one).collect::<Vec<_>>().join(" "),
        frames::paced(first[0], fps),
        frames::rhythm(first[1], fps)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_stretch_has_its_last_frame() {
        // the film ends where `at=` ends
        assert_eq!(stretch([44.833, 49.833], 24.0, 1076, 1196), (1076, 1196));
        assert_eq!(stretch([0.0, 99.0], 24.0, 0, 48), (0, 48));
        assert_eq!(stretch([1.0, 1.0], 24.0, 0, 48), (24, 25));
        // a moment after the end is the last frame
        assert_eq!([stretch([9.0, 9.0], 24.0, 0, 48), stretch([0.5, 1.0], 24.0, 24, 48)], [(47, 48), (24, 25)]);
    }

    #[test]
    fn what_is_known_of_a_shot() {
        let f = |t: &[&str]| t.iter().map(|t| Fact::parse(t).unwrap()).collect::<Vec<_>>();
        let v = f(&["height=2:0.4", "lens=35", "height=1.7", "size=3b:0.1,0.2,0.1,0.8,1.8"]);
        assert_eq!([known(&v, 0).high, known(&v, 1).high, known(&v, 2).high], [Some(1.7), Some(0.4), None]);
        assert_eq!((known(&v, 2).size, known(&v, 1).lens), (Some(([0.1, 0.2, 0.1, 0.8, 1.8], 1)), Some(35.0)));
        // a new height of shot 2 takes the place of its old length, not of the lens and not of another shot
        let new = Fact::parse("height=2:0.5").unwrap();
        let old = f(&["size=2:0,0,1,1,3", "lens=2:50", "height=1.7", "height=3:2"]);
        assert_eq!(old.iter().map(|o| o.old(&new)).collect::<Vec<_>>(), [true, false, false, false]);
        assert!(old.iter().filter(|o| o.key != "lens").all(|o| o.old(&Fact::parse("height=1.2").unwrap())));
        assert_eq!([numbered("3"), numbered("3b"), numbered("0"), numbered("x"), numbered("2B")], [Some((2, 0)), Some((2, 1)), None, None, None]);
        assert!((0..60).all(|k| numbered(&tell::name(4, k)) == Some((4, k))));
    }

    #[test]
    fn another_shape_is_cut_to_its_middle() {
        assert_eq!(middle(1920, 1080, WHOLE, [480, 270]), WHOLE);
        let [x, y, w, h] = middle(1920, 1080, WHOLE, [270, 480]);
        assert!((w - 0.3164).abs() < 1e-3 && (x - 0.3418).abs() < 1e-3 && (y, h) == (0.0, 1.0));
        let [x, y, w, h] = middle(1080, 1920, WHOLE, [480, 270]);
        assert!((x, w) == (0.0, 1.0) && (h - 0.3164).abs() < 1e-3 && (y - 0.3418).abs() < 1e-3);
        // a wide film low in a tall frame, against a wider one
        let [x, y, w, h] = middle(1080, 1920, [0.0, 0.5, 1.0, 0.3164], [480, 200]);
        assert!((x, w) == (0.0, 1.0) && (h - 0.2344).abs() < 1e-3 && (y - 0.541).abs() < 1e-3);
    }

    #[test]
    fn moments_are_spread_and_other_steps_are_told() {
        assert_eq!(spread(0, 10, 4), [1, 3, 6, 8]);
        assert_eq!(spread(5, 6, 8), [5]);
        let twos = Some(12.0);
        let all = [[None, None], [twos, None], [twos, twos], [twos, None]].map(|beat| pair::Held { beat, ..pair::Held::none(0) });
        let t = steps(&all, &[3, 0, 2, 1], 24.0).unwrap();
        assert_eq!(t, "rhythm of shots 2 4: real: each picture stands for 2 frames, 12 new ones a second: `timeline fps=12`; ours: no steady steps");
        let t = steps(&[pair::Held { beat: [None, twos], ..pair::Held::none(0) }], &[0], 24.0).unwrap();
        assert_eq!(t, "rhythm of shot 1: real: no steady steps: `timeline fps=24`; ours: each picture stands for 2 frames, 12 new ones a second");
        assert!(steps(&all[..1], &[0], 24.0).is_none());
    }

    #[test]
    fn only_a_new_folder_or_our_own_is_written_to() {
        let d = std::env::temp_dir().join(format!("kiln-ref-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        assert!(State::open(&d).is_ok());
        std::fs::write(d.join("mine.txt"), "x").unwrap();
        assert!(State::open(&d).err().unwrap().contains("out=<folder>"));
        let mut s = State { out: d.clone(), all: Map::new() };
        s.save().unwrap();
        assert!(State::open(&d).is_ok());
        // a scene is ours until somebody builds in it
        assert!(!s.built("cams.kiln"));
        s.write("cams.kiln", b"kiln 1\n").unwrap();
        assert!(s.built("cams.kiln"), "not known as ours");
        s.scene("cams.kiln", b"kiln 1\n").unwrap();
        assert!(!s.built("cams.kiln"));
        s.write("cams.kiln", b"kiln 1\nobj Tree\n").unwrap();
        assert!(s.built("cams.kiln"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn from_inside_its_folder_the_film_is_the_same() {
        let d = std::env::temp_dir().join(format!("kiln-ref-in-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = Page { w: 96, h: 54, px: (0..96 * 54).map(|i| [(i % 96 * 2) as u8, (i / 96 * 4) as u8, 90]).collect() };
        std::fs::write(d.join("real.jpg"), p.jpeg(92).unwrap()).unwrap();
        let go = |t: &str, at: &Path| run(&Ask::parse(&t.split(' ').map(String::from).collect::<Vec<_>>()).unwrap(), at, &|_| ()).map(|a| a.text);
        assert!(go("real.jpg depth=off", &d).unwrap().contains("-> real_ref/"));
        let inside = d.join("real_ref");
        // somebody builds there
        std::fs::write(inside.join("cams.kiln"), "kiln 1\nobj Tree\n").unwrap();
        let t = std::fs::read_to_string(inside.join("ref.json")).unwrap().replace("\"files\": [", "\"files\": [\"cams.kiln\",");
        std::fs::write(inside.join("ref.json"), t).unwrap();
        assert!(go("real.jpg depth=off", &inside).unwrap().contains("-> ./"));
        assert!(go("real.jpg depth=off shot=1", &inside).unwrap().contains("shot 1 of 1: ./shot_01.jpg"));
        assert!(go("real.jpg shot=2 depth=off", &inside).unwrap_err().contains("the film has 1"));
        assert!(go("real.jpg vs=real.jpg", &inside).unwrap().contains("100% the same"));
        // a piece of it, alone and beside ours
        let t = go("real.jpg zoom=0.25,0.25,0.75,0.75", &inside).unwrap();
        assert!(t.starts_with("./zoom.jpg: a piece of real.jpg; 48 x 27 pixels of the real picture") && inside.join("zoom.jpg").exists(), "{t}");
        let t = go("real.jpg vs=real.jpg zoom=0.25,0.25,0.75,0.75", &inside).unwrap();
        assert!(t.contains(", real.jpg beside it; ") && t.contains("100% the same"), "{t}");
        assert!(Ask::parse(&["real.jpg".into(), "zoom=0.5,0.5,0.4,0.9".into()]).unwrap_err().contains("two corners of the piece"));
        assert!(go("reel.jpg", &inside).unwrap_err().contains("one folder up"));
        assert!(!inside.join("real_ref").exists() && std::fs::read_dir(&d).unwrap().count() == 2, "no second folder");
        assert_eq!(std::fs::read_to_string(inside.join("cams.kiln")).unwrap(), "kiln 1\nobj Tree\n");
        std::fs::remove_dir_all(&d).unwrap();
    }
}

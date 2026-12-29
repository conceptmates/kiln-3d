// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! `kiln ref real.mp4`: a real film or photo taken apart so that it can be built again. For every shot how far everything stands, the
//! camera with its lens and its way, and the colours as a graph; for every frame its numbers. After that `vs=mine.mp4` holds a
//! render against it, frame by frame and pixel by pixel.
//!
//! The film is read once and the networks see each shot once ([`scan`]); what they said is kept in the folder, so that a known
//! height, another lens and every comparison answer quickly.
pub mod eye;
pub mod frames;
pub mod pair;
pub mod scan;
pub mod sheet;
pub mod tell;
pub mod walk;
pub mod way;

use frames::{Film, Want};
use kiln_io::seen::{window_in, At, Look, Shown, WHOLE};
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
  shot=<n>                   everything about that one shot, its picture large
then, with a render of yours:
  vs=<mine.mp4|png>          ours against the real one: every frame, every pixel, worst shot first, better or worse than last time
  shot=<n> or at=<second>|a..b   which part of the real film yours shows, if not all of it
The first use fetches 550 MB once: Depth Anything 3 base (Apache-2.0), GeoCalib (CC BY 4.0), ONNX Runtime (MIT).";

/// Most tokens and bytes of an answer.
const PAGE: [usize; 2] = [1200, 3900];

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
    /// From 0; and which part of it, `3b` is 1.
    pub shot: Option<usize>,
    pub part: usize,
    pub vs: Option<String>,
    /// This part of the frame is the film, not what lies between bars.
    pub crop: Option<[f64; 4]>,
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
                "at" => a.at = At::parse(v)?.0.map(|(a, b)| [a, b]),
                "shot" => {
                    let (shot, part) = numbered(v).ok_or(format!("shot={v}: the number of a shot, as shot=2"))?;
                    (a.shot, a.part) = (Some(shot), part);
                }
                "vs" => a.vs = Some(v.into()),
                "crop" if matches!(v, "off" | "false" | "no") => a.crop = Some(WHOLE),
                "crop" => {
                    let n: Vec<f64> = v.split(',').filter_map(|x| x.trim().parse().ok().filter(|x| (0.0..=1.0).contains(x))).collect();
                    a.crop = match n[..] {
                        [x0, y0, x1, y1] if x1 - x0 >= 0.05 && y1 - y0 >= 0.05 => Some([x0, y0, x1 - x0, y1 - y0]),
                        _ => return Err(format!("crop={v}: x0,y0,x1,y1, two corners of the film in its frame, 0..1 from the top left; crop=off takes all of it")),
                    };
                }
                "depth" => a.flat = matches!(v, "off" | "false" | "no"),
                "lens" | "height" | "size" => a.facts.push((format!("{k}={v}"), Fact::parse(&format!("{k}={v}"))?)),
                _ => return Err(format!("unknown {k}=; there is out= at= height= lens= size= crop= depth=off vs= shot=")),
            }
        }
        if a.file.is_empty() {
            return Err("which film or picture? kiln ref real.mp4".into());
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

    /// Is `cams.kiln` another one than we wrote? Then somebody builds in it, and it is theirs.
    fn built(&self) -> bool {
        std::fs::read(self.out.join("cams.kiln")).is_ok_and(|t| std::fs::read(self.out.join(OURS)).ok() != Some(t))
    }
}

/// `cams.kiln` as we wrote it.
const OURS: &str = ".kiln-cache/cams.kiln";

/// Seconds as short as they are said: `3`, `3.5`.
fn sec(t: f64) -> String {
    format!("{}", (t * 100.0).round() / 100.0)
}

/// The answer. `dir`: where files are looked for and the folder is made; `say`: how far it is, while it works.
pub fn run(a: &Ask, dir: &Path, say: &(dyn Fn(&str) + Sync)) -> Result<Answer, String> {
    let film = find(dir, &a.file)?;
    let about = std::fs::metadata(&film).map_err(|e| format!("{}: {e}", a.file))?;
    let whose = json!(film.canonicalize().unwrap_or_else(|_| film.clone()).display().to_string());
    let here = dir.canonicalize().unwrap_or_else(|_| dir.into());
    // the folder of this film itself, with a scene in it open: what was read is there, and other folders stand beside it
    let inside = State::open(&here).ok().and_then(|s| s.all.get("of").filter(|o| o["film"] == whose).map(|o| o["at"].clone()));
    let home = if inside.is_some() { here.parent().unwrap_or(&here) } else { dir };
    let stem = film.file_stem().map_or("film".into(), |s| s.to_string_lossy().into_owned());
    let folder = |at: Option<[f64; 2]>| {
        let at = at.map_or(String::new(), |[a, b]| if a == b { format!("_{}", sec(a)) } else { format!("_{}-{}", sec(a), sec(b)) });
        home.join(format!("{stem}_ref{at}"))
    };
    let own = folder(a.at);
    let out = match (&a.out, &inside) {
        (Some(o), _) => dir.join(o),
        (_, Some(at)) if *at == json!(a.at) => here.clone(),
        // a render of a stretch belongs to the whole film, if there is no folder of that stretch
        _ if a.vs.is_none() || (inside.is_none() || a.at.is_some()) && own.join("ref.json").exists() => own,
        (_, Some(_)) => here.clone(),
        _ => folder(None),
    };
    let mut state = State::open(&out)?;
    let time = about.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    let was = state.all.get("of").cloned().unwrap_or_default();
    // which stretch the folder is about: a comparison takes what is there
    let at = if a.vs.is_some() { was["at"].clone() } else { json!(a.at) };
    // what was said of the frame still holds
    let crop = a.crop.map_or_else(|| if was["film"] == whose { was["crop"].clone() } else { Value::Null }, |c| json!(c));
    let of = json!({"film": whose, "bytes": about.len(), "time": time, "at": at, "crop": crop});
    let cache = out.join(".kiln-cache");
    let begin = Instant::now();
    let had = Scan::open(&cache.join("scan"), &of);
    let mut new = had.is_none();
    let blind = a.vs.is_none() && !a.flat && had.as_ref().is_none_or(|s| s.parts.iter().any(|p| p.raw.is_none()));
    // one shot of what stands there already
    let one = a.shot.filter(|_| a.vs.is_none());
    let there = one.is_some() && !new && !blind && a.facts.is_empty() && out.join("ref.md").exists();
    // the networks are fetched and opened while the film is read
    let (scan, nets) = std::thread::scope(|s| {
        let nets = blind.then(|| s.spawn(|| eye::nets(say)));
        let stretch = at.as_array().map(|v| [0, 1].map(|k| v[k].as_f64().unwrap_or(0.0)));
        let crop = crop.as_array().map(|v| [0, 1, 2, 3].map(|k| v[k].as_f64().unwrap_or(0.0)));
        let scan = had.map_or_else(|| Scan::new(&film, stretch, crop, say), Ok);
        (scan, nets.map(|n| n.join().unwrap_or_else(|_| Err("the networks did not start".into()))))
    });
    let mut scan = scan?;
    let read = begin.elapsed();
    let mut note = None;
    let mut keys = vec![];
    if a.vs.is_none() && !there {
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
    let mut t = match &a.vs {
        Some(vs) => against((a, vs), dir, &film, &scan, &mut state, &name, say)?,
        None if there => Answer { text: String::new(), sheet: vec![] },
        None => apart(a, &scan, &keys, &mut state, &name, note.clone())?,
    };
    if let Some(n) = one {
        t = alone(a, n, &film, &scan, &state, &name, note)?;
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

/// Everything about shot `n` of a film that was taken apart: its part of `ref.md`, its picture large, its depth and its colours.
fn alone(a: &Ask, n: usize, film: &Path, scan: &Scan, state: &State, folder: &str, note: Option<String>) -> Result<Answer, String> {
    let ranges = scan.shots();
    let r = ranges.get(n).filter(|r| a.part < r.len()).ok_or(format!("shot={}: the film has {} shots", tell::name(n, a.part), ranges.len()))?.clone();
    let facts: Vec<Fact> = told(state).iter().filter_map(|f| Fact::parse(f).ok()).collect();
    let keys = scan.keys(film, r.clone())?;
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
    let foot = note.unwrap_or_else(|| format!("next: a render of this shot against it: kiln ref {} vs=<mine.mp4|png> shot={}", a.file, n + 1));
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
        under.insert(0, sheet::depth(&e.deep.z, e.deep.w, e.deep.h, sw, sh, &e.fields()));
    }
    let at = if scan.film { format!(" AT {:.2} S", scan.parts[r.start + k].key as f64 / scan.fps) } else { String::new() };
    let under = (if shot.is_some() { "METRES | COLOURS".into() } else { "COLOURS".into() }, under);
    let sheet = sheet::pages(&[(format!("SHOT {}{at}", tell::name(n, k).to_uppercase()), vec![sheet::picture(s, w, h)]), under]);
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
                row.push(sheet::depth(&e.deep.z, e.deep.w, e.deep.h, w, h, &e.fields()));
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
    let built = state.built();
    let cams = if built { "cams_new.kiln" } else { "cams.kiln" };
    if !shots.is_empty() {
        let t = tell::cams(scan, &shots, &a.file, &scene).into_bytes();
        // the same cameras as the last time: nothing new to say
        if !built || std::fs::read(state.out.join(OURS)).ok().as_ref() != Some(&t) {
            files.push((cams.into(), t));
        }
        files.push(("ref.md".into(), tell::page(scan, &shots, &looks, &a.file).into_bytes()));
    }
    files.par_iter().try_for_each(|(n, b)| state.write(n, b))?;
    if let Some((_, t)) = files.iter().find(|f| f.0 == "cams.kiln") {
        state.write(OURS, t)?;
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
        head += &format!(", {:.2} s at {} a second, {} shot{}", (end - scan.first) as f64 / scan.fps, (scan.fps * 100.0).round() / 100.0, ranges.len(), if ranges.len() == 1 { "" } else { "s" });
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
    if let Some(t) = scan.more {
        foot.push(format!("! read up to {} s; the next: at={}..{}", sec(t), sec(t), sec(t + 180.0)));
    }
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

/// Holds the render `vs` against the real film.
fn against((a, vs): (&Ask, &str), dir: &Path, film: &Path, scan: &Scan, state: &mut State, folder: &str, say: &(dyn Fn(&str) + Sync)) -> Result<Answer, String> {
    let path = find(dir, vs)?;
    let ranges: Vec<(usize, usize)> = scan.shots().iter().map(|r| (scan.parts[r.start].a, scan.parts[r.end - 1].b)).collect();
    let end = ranges.last().map_or(0, |r| r.1);
    // the part of the real film that ours shows
    let stretch = match (a.shot, a.at) {
        (Some(n), _) => Some(*ranges.get(n).ok_or(format!("shot={}: the film has {}", n + 1, ranges.len()))?),
        (_, Some([s, e])) => {
            let f = |t: f64| ((t * scan.fps).round() as usize).clamp(scan.first, end - 1);
            Some((f(s), f(e).max(f(s) + 1)))
        }
        _ => None,
    };
    let size = scan.size(pair::SIDE);
    let moving = kiln_io::pano::film(vs);
    let clip = Clip::of(&path).map_err(|e| e.to_string())?;
    let win = if moving { window_in(&path, clip.long) } else { WHOLE };
    let mine = Want { fps: scan.fps, first: 0, count: 1, keep: middle(clip.full[0], clip.full[1], win, size), size };
    let mut out = vec![];
    let held = if moving && scan.film {
        let (s, e) = stretch.unwrap_or((scan.first, end));
        let real = Want { fps: scan.fps, first: s, count: e - s, keep: scan.keep, size };
        let mine = Want { count: e - s, ..mine };
        pair::films([film, &path], [&real, &mine], &ranges, &|n| say(&format!("compared {n} of {} frames", e - s)))?
    } else {
        // one picture against one frame
        let i = match (stretch, a.shot) {
            (Some(_), Some(n)) => scan.parts[scan.shots()[n].start].key,
            (Some((s, _)), None) => s,
            _ if scan.film => return Err(format!("{vs} is one picture: of which moment? at=<second> or shot=<n>")),
            _ => 0,
        };
        let real = Film::open(film, &Want { fps: scan.fps, first: if scan.film { i } else { 0 }, count: 1, keep: scan.keep, size })?.next(1).pop();
        let ours = Film::open(&path, &mine)?.next(1).pop();
        let (Some(real), Some(ours)) = (real, ours) else { return Err(format!("{vs}: there is no picture in it")) };
        let at = ranges.iter().position(|r| (r.0..r.1).contains(&i)).unwrap_or(0);
        let one = pair::picture(&real, &ours, i);
        ranges.iter().enumerate().map(|(k, r)| if k == at { one.clone() } else { pair::Held::none(r.0) }).collect()
    };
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
    out.push(format!(
        "{vs} against {}: {n} frame{}, each pixel at {}x{} (distance of two colours in Lab: under 5 they look the same, over 15 plainly not; form: 1 is the same)",
        a.file, if n == 1 { "" } else { "s" }, size[0], size[1]
    ));
    if order.len() > 1 {
        out.push(format!("all: {}", sum.text()));
    }
    let told: Vec<(usize, String)> = order.iter().filter_map(|k| Some((*k, held[*k].text(k + 1, scan.fps, was(*k))?))).collect();
    // the worst first; the lines of the rest are in vs.csv
    let most = 16;
    out.extend(told.iter().take(most).map(|t| t.1.clone()));
    if told.len() > most {
        out.push(format!("and {} better ones: {}", told.len() - most, told[most..].iter().map(|t| (t.0 + 1).to_string()).collect::<Vec<_>>().join(" ")));
    }
    let missing: Vec<String> = (0..held.len()).filter(|k| held[*k].rows.is_empty()).map(|k| (k + 1).to_string()).collect();
    if stretch.is_none() && !missing.is_empty() && scan.film {
        out.push(format!("! ours ends before shot{} {}; a render of one shot: shot=<n>", if missing.len() == 1 { "" } else { "s" }, missing.join(" ")));
    }
    if mine.keep != win {
        out.push(format!("! ours is {}x{}, the real one has another shape ({}x{}): only its middle was compared", clip.full[0], clip.full[1], size[0], size[1]));
    }
    // the worst ones as pictures, and what moves the first
    let rows: Vec<(String, Vec<Page>)> = order
        .iter()
        .take(5)
        .filter_map(|k| {
            let w = held[*k].worst.as_ref()?;
            let [pw, ph] = panel(w.real.w, w.real.h, 360);
            let colors = Look::of(std::slice::from_ref(&w.real), false).colors;
            let g = &held[*k].graphs;
            let row = vec![sheet::picture(&w.real, pw, ph), sheet::picture(&w.mine, pw, ph), sheet::apart(&w.far, w.real.w, w.real.h, pw, ph), sheet::graph(&g[0], Some(&g[1]), &colors)];
            let at = if scan.film { format!(" AT {:.2} S", w.frame as f64 / scan.fps) } else { String::new() };
            Some((format!("SHOT {}{at}: REAL | OURS | OFF: BLUE LITTLE, RED FAR | COLOURS OF THE SHOT", k + 1), row))
        })
        .collect();
    let sheet = sheet::pages(&rows).first().map_or(Ok(vec![]), |p| p.jpeg(86))?;
    state.write("vs.jpg", &sheet)?;
    state.write("vs.csv", pair::table(&held, scan.fps).as_bytes())?;
    if let Some(w) = order.first().and_then(|k| held[*k].worst.as_ref()) {
        let of = |s: &Shown| Look::of(std::slice::from_ref(s), false);
        let how = kiln_io::seen::against(&of(&w.real), &of(&w.mine), None, None);
        if !how.is_empty() {
            out.push(format!("what moves shot {}: {}", order[0] + 1, how.into_iter().take(4).collect::<Vec<_>>().join("; ")));
        }
    }
    out.push(format!("look at {folder}/vs.jpg: the worst frame of {}; vs.csv has every frame", if rows.len() == 1 { "it".into() } else { format!("the {} worst shots", rows.len()) }));
    for k in &order {
        if let Some(s) = held[*k].sum() {
            last.insert((k + 1).to_string(), json!([s.off, s.form]));
        }
    }
    state.all.insert("vs".into(), last.into());
    Ok(Answer { text: out.join("\n"), sheet })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(!s.built());
        std::fs::create_dir_all(d.join(".kiln-cache")).unwrap();
        s.write("cams.kiln", b"kiln 1\n").unwrap();
        assert!(s.built(), "not known as ours");
        s.write(OURS, b"kiln 1\n").unwrap();
        assert!(!s.built());
        s.write("cams.kiln", b"kiln 1\nobj Tree\n").unwrap();
        assert!(s.built());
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
        assert!(go("reel.jpg", &inside).unwrap_err().contains("one folder up"));
        assert!(!inside.join("real_ref").exists() && std::fs::read_dir(&d).unwrap().count() == 2, "no second folder");
        assert_eq!(std::fs::read_to_string(inside.join("cams.kiln")).unwrap(), "kiln 1\nobj Tree\n");
        std::fs::remove_dir_all(&d).unwrap();
    }
}

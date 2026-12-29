//! Runs the `code` blocks of a scene and writes what they do as plain IR: objects, meshes, materials, tracks and,
//! for moved vertices, one morph target per frame. Every renderer then shows the same thing.
//!
//! Compiled code, results and bakes are kept and reused while the text, its parameters and the scene values it reads
//! stay the same, so editing one block runs only that block.
use crate::check::{check, Env, Want};
use crate::make::{self, Maker, Seen};
use crate::mesh::Smooth;
use crate::run::{Compiled, Limits, Made};
use kiln_ir::code::{parse, CodeError, CodeKind, St};
use kiln_ir::*;
use kiln_lang::Error;
use rayon::prelude::*;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

/// Changes when the same code may give another result, so old bakes are not read.
const VERSION: u32 = 1;
/// Floats one block may bake (about 1.6 GB).
const MAX_BAKE: usize = 400_000_000;
/// Longest bake of one block.
const MAX_SECS: f64 = 300.0;
/// Bakes slower than this are kept on disk.
const DISK_MS: f64 = 100.0;

type R<T> = Result<T, CodeError>;

/// What lowering needs from outside the scene.
pub struct Host<'a> {
    pub mesh: &'a mut dyn FnMut(&Mesh) -> Result<MeshData, String>,
    /// Tracks of all clips, those in files too.
    pub tracks: Vec<Track>,
    pub sample: &'a dyn Fn(&Track, f32) -> Vec<f32>,
    /// Folder `file=` is read from.
    pub dir: Option<PathBuf>,
    /// Folder of the bakes; `None` = memory only.
    pub cache: Option<PathBuf>,
    /// Writes the pictures of `image(...)`; `None` = the block says there is no folder.
    pub draw: Option<crate::Draw<'a>>,
    /// First and last frame that will be looked at; `None` = the whole timeline.
    pub frames: Option<(i32, i32)>,
}

/// What one block did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stat {
    pub name: String,
    pub objects: usize,
    pub triangles: usize,
    /// Frames baked.
    pub frames: usize,
    /// Vertices moved.
    pub verts: usize,
    pub ms: f64,
    /// Nothing ran: the kept result was used.
    pub kept: bool,
    /// What `log(...)` wrote.
    pub log: Vec<String>,
}

impl std::fmt::Display for Stat {
    /// ```
    /// let s = kiln_code::Stat { name: "City".into(), objects: 200, triangles: 2400, ms: 1.25, ..Default::default() };
    /// assert_eq!(s.to_string(), "code City: 200 objects, 2400 triangles (1.2 ms)");
    /// ```
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut p = vec![];
        if self.objects > 0 {
            p.push(format!("{} objects", self.objects));
        }
        if self.triangles > 0 {
            p.push(format!("{} triangles", self.triangles));
        }
        if self.verts > 0 {
            p.push(format!("{} vertices moved", self.verts));
        }
        if self.frames > 0 {
            p.push(format!("{} frames", self.frames));
        }
        if p.is_empty() {
            p.push("ran".into());
        }
        write!(
            f,
            "code {}: {} ({:.1} ms{})",
            self.name,
            p.join(", "),
            self.ms,
            if self.kept { ", kept" } else { "" }
        )?;
        for l in &self.log {
            write!(f, "\n  {l}")?;
        }
        Ok(())
    }
}

// ---------------------------------------------------------------- compiled code

/// Answers of the scene the typed code depends on.
#[derive(Clone, PartialEq)]
enum Asked {
    Prop(String, String, Option<Option<(bool, bool)>>),
    Thing(String, bool),
}

struct Rec<'a> {
    env: &'a Seen<'a>,
    asked: RefCell<Vec<Asked>>,
}

impl Env for Rec<'_> {
    fn key(&self, kw: &str, key: &str) -> Result<(String, Want), (String, String)> {
        self.env.key(kw, key)
    }
    fn statement(&self, kw: &str) -> bool {
        self.env.statement(kw)
    }
    fn prop(&self, name: &str, key: &str) -> Option<Result<(bool, bool), (String, String)>> {
        let r = self.env.prop(name, key);
        self.asked.borrow_mut().push(Asked::Prop(
            name.into(),
            key.into(),
            r.as_ref().map(|r| r.as_ref().ok().copied()),
        ));
        r
    }
    fn thing(&self, name: &str) -> bool {
        let r = self.env.thing(name);
        self.asked.borrow_mut().push(Asked::Thing(name.into(), r));
        r
    }
    fn inputs(&self) -> Vec<(&'static str, bool, bool)> {
        self.env.inputs()
    }
    fn frames(&self) -> bool {
        self.env.frames()
    }
    fn names(&self) -> Vec<String> {
        self.env.names()
    }
}

struct Ready {
    key: String,
    asked: Vec<Asked>,
    code: Compiled,
    /// Results of `build` code by the values it read.
    runs: Mutex<Vec<Kept>>,
}

/// Bits of the values read, and what they gave.
type Kept = (Vec<u64>, Arc<Vec<Made>>);
/// Key and values.
type Baked = (u128, Arc<Vec<f32>>);
/// A property over the frames.
type Over = Arc<Vec<[f64; 3]>>;
/// Mesh, shape keys, their track, the objects.
type Group = (Id, Vec<f32>, Option<Track>, Vec<Id>);

static LIB: LazyLock<Vec<St>> =
    LazyLock::new(|| parse(include_str!("lib.kc")).expect("the library parses"));
static READY: LazyLock<Mutex<Vec<Arc<Ready>>>> = LazyLock::new(Default::default);
static BAKES: LazyLock<Mutex<Vec<Baked>>> = LazyLock::new(Default::default);
type Said = (u128, Vec<String>);
static SAID: LazyLock<Mutex<Vec<Said>>> = LazyLock::new(Default::default);
/// Compiled blocks kept.
const KEEP: usize = 128;
/// Floats of bakes kept in memory.
const KEEP_FLOATS: usize = 128 << 20;

/// Functions of the library, for help texts: `lathe(points, n=64)`.
pub fn library() -> Vec<String> {
    include_str!("lib.kc")
        .lines()
        .filter_map(|l| {
            l.strip_prefix("fn ")?
                .split(" {")
                .next()
                .map(str::to_string)
        })
        .filter(|l| !l.starts_with('_'))
        .collect()
}

/// Forget everything kept in memory (for measuring).
pub fn forget() {
    READY.lock().expect("no panic inside").clear();
    BAKES.lock().expect("no panic inside").clear();
    SAID.lock().expect("no panic inside").clear();
}

fn compiled(c: &Code, text: &str, env: &Seen) -> R<(Arc<Ready>, bool)> {
    let key = format!("{:?}|{}|{:?}|{text}", c.kind, env.on, c.params);
    let fits = |r: &Ready| {
        r.key == key
            && r.asked.iter().all(|a| match a {
                Asked::Prop(n, k, was) => env.prop(n, k).map(|r| r.ok()) == *was,
                Asked::Thing(n, was) => env.thing(n) == *was,
            })
    };
    let hit = READY
        .lock()
        .expect("no panic inside")
        .iter()
        .find(|r| fits(r))
        .cloned();
    if let Some(r) = hit {
        return Ok((r, true));
    }
    let rec = Rec {
        env,
        asked: RefCell::default(),
    };
    let p = check(&rec, &LIB, &parse(text)?, &kiln_lang::code::params(c))?;
    if c.kind != CodeKind::Build {
        if let Some(s) = p.sites.iter().find(|s| s.kw != "log") {
            return Err(CodeError::new(
                s.at,
                format!(
                    "{}(...) makes a thing; {} code only changes things",
                    s.kw,
                    c.kind.name()
                ),
                "make it in a block without a kind, then set its values here",
            ));
        }
    }
    let code = Compiled::new(&p, c.kind == CodeKind::Verts)?;
    let r = Arc::new(Ready {
        key,
        asked: rec.asked.into_inner(),
        code,
        runs: Mutex::default(),
    });
    let mut all = READY.lock().expect("no panic inside");
    if all.len() >= KEEP {
        all.remove(0);
    }
    all.push(r.clone());
    Ok((r, false))
}

fn bake(
    key: u128,
    cache: Option<&Path>,
    make: impl FnOnce() -> R<Vec<f32>>,
) -> R<(Arc<Vec<f32>>, bool)> {
    let find = || {
        BAKES
            .lock()
            .expect("no panic inside")
            .iter()
            .find(|b| b.0 == key)
            .map(|b| b.1.clone())
    };
    if let Some(b) = find() {
        return Ok((b, true));
    }
    let file = cache.map(|d| d.join(format!("{key:032x}.f32")));
    let keep = |b: Arc<Vec<f32>>| {
        let mut all = BAKES.lock().expect("no panic inside");
        all.push((key, b.clone()));
        while all.len() > 1 && all.iter().map(|b| b.1.len()).sum::<usize>() > KEEP_FLOATS {
            all.remove(0);
        }
        b
    };
    // the first number is the length, so a cut file is not used
    if let Some(b) = file.as_ref().and_then(|f| std::fs::read(f).ok()) {
        let v: Vec<f32> = b
            .as_chunks()
            .0
            .iter()
            .map(|c| f32::from_le_bytes(*c))
            .collect();
        if v.first().is_some_and(|n| n.to_bits() as usize == v.len()) && b.len() % 4 == 0 {
            return Ok((keep(Arc::new(v)), true));
        }
    }
    let t = Instant::now();
    let mut v = make()?;
    v.insert(0, f32::from_bits(v.len() as u32 + 1));
    if let Some(f) = file.filter(|_| t.elapsed().as_secs_f64() * 1e3 > DISK_MS) {
        // a cache that cannot be written is only slower
        let tmp = f.with_extension(format!("{}.tmp", std::process::id()));
        let bytes: Vec<u8> = v.iter().flat_map(|x| x.to_le_bytes()).collect();
        let _ = std::fs::create_dir_all(f.parent().expect("in a folder"));
        if std::fs::write(&tmp, bytes).is_ok() {
            let _ = std::fs::rename(&tmp, &f);
        }
    }
    Ok((keep(Arc::new(v)), false))
}

/// What the code of a bake said: kept with the bake, so a bake that is used again says the same.
fn said(key: u128, cache: Option<&Path>, kept: bool, log: Vec<String>) -> Vec<String> {
    let mut all = SAID.lock().expect("no panic inside");
    let file = cache.map(|d| d.join(format!("{key:032x}.log")));
    if let Some(l) = all.iter().find(|l| kept && l.0 == key) {
        return l.1.clone();
    }
    let log = match (&file, kept) {
        (Some(f), true) => std::fs::read_to_string(f)
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default(),
        (Some(f), false) if !log.is_empty() && f.with_extension("f32").exists() => {
            // a cache that cannot be written only says less
            let _ = std::fs::write(f, serde_json::to_string(&log).unwrap_or_default());
            log
        }
        _ => log,
    };
    all.retain(|l| l.0 != key);
    if all.len() >= KEEP {
        all.remove(0);
    }
    all.push((key, log.clone()));
    log
}

/// All parts, or the error of the earliest one: the same mistake is reported on every run.
fn first_error(v: Vec<R<Vec<f32>>>) -> R<Vec<Vec<f32>>> {
    v.into_iter().collect()
}

fn hash(f: impl Fn(&mut std::hash::DefaultHasher)) -> u128 {
    let half = |salt: u32| {
        let mut h = std::hash::DefaultHasher::new();
        (VERSION, salt).hash(&mut h);
        f(&mut h);
        h.finish() as u128
    };
    half(1) << 64 | half(2)
}

fn floats(h: &mut impl Hasher, v: &[f32]) {
    v.len().hash(h);
    // SAFETY-free view: hash the bits eight bytes at a time
    for c in v.chunks(2) {
        h.write_u64(c.iter().fold(0, |a, x| a << 32 | x.to_bits() as u64));
    }
}

// ---------------------------------------------------------------- lowering

/// Text of a block: its own, or that of its file inside the scene's folder.
fn text<'a>(c: &'a Code, dir: Option<&Path>) -> Result<Cow<'a, str>, Error> {
    let Some(f) = &c.file else {
        return Ok(Cow::Borrowed(&c.text));
    };
    let at = |m: String, h: &str| Error::new(c.place.0, c.place.1, m, h);
    let p = Path::new(f);
    if !p
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(at(
            format!("code {}: file '{f}' is outside the scene's folder", c.name),
            "a path below the scene file",
        ));
    }
    let Some(d) = dir else {
        return Err(at(
            format!("code {}: file '{f}' cannot be read here", c.name),
            "put the code in braces",
        ));
    };
    // a link must not lead out either
    let full = d.join(p).canonicalize().map_err(|e| {
        at(
            format!("code {}: cannot read '{f}': {e}", c.name),
            "check the path",
        )
    })?;
    if !d.canonicalize().is_ok_and(|d| full.starts_with(d)) {
        return Err(at(
            format!("code {}: file '{f}' is outside the scene's folder", c.name),
            "a path below the scene file",
        ));
    }
    if full.metadata().is_ok_and(|m| m.len() > 4 << 20) {
        return Err(at(
            format!("code {}: '{f}' is larger than 4 MB", c.name),
            "code files are text",
        ));
    }
    std::fs::read_to_string(full).map(Cow::Owned).map_err(|e| {
        at(
            format!("code {}: cannot read '{f}': {e}", c.name),
            "check the path",
        )
    })
}

/// Meshes with colours per vertex that no material shows, with a material they use.
fn hidden_colors(s: &Scene) -> Vec<(&Mesh, Option<&str>)> {
    let colored = |m: &&Mesh| matches!(&m.src, MeshSrc::Inline(d) if d.prims.iter().any(|p| p.colors.iter().any(|c| *c != [1.0; 4])));
    let mut on: HashMap<Id, Vec<Id>> = HashMap::new();
    for o in &s.objects {
        if let ObjKind::Mesh(m) = &o.kind {
            on.entry(m.mesh).or_default().extend(&o.mats);
        }
    }
    let mut v = vec![];
    // a mesh on no object is seen by nobody, whatever its material: `frame` code that moves points leaves the still one behind
    for m in s.meshes.iter().filter(colored).filter(|m| on.contains_key(&m.id)) {
        let ids = m.mats.iter().chain(on.get(&m.id).into_iter().flatten());
        let mats: Vec<_> = ids.filter_map(|i| s.material(*i)).collect();
        if !mats.iter().any(|m| m.vertex_color) {
            v.push((m, mats.first().map(|m| m.name.as_str())));
        }
    }
    v
}

/// Run all `code` blocks of `s`. On a mistake nothing is changed; the errors have the place in the `.kiln` file (or in
/// the code file, named in the message).
pub fn lower(s: &Scene, h: &mut Host) -> Result<(Scene, Vec<Stat>), Vec<Error>> {
    let mut out = s.clone();
    let blocks = std::mem::take(&mut out.code);
    if out.clips.iter().any(|c| c.src.is_some()) {
        // clips in files are written out, so code can read and replace their keys
        let mut all = Some(std::mem::take(&mut h.tracks));
        for c in &mut out.clips {
            c.src = None;
            c.bind.clear();
            c.tracks = all.take().unwrap_or_default();
        }
        out.clips.retain(|c| !c.tracks.is_empty());
    }
    let sims = blocks.iter().any(|c| c.kind == CodeKind::Sim);
    let mut made: HashMap<String, Vec<Id>> = HashMap::new();
    let mut stats = vec![];
    let mut coloured = 0;
    // things first, then what moves them
    let order = |k: CodeKind| match k {
        CodeKind::Build => 0,
        CodeKind::Frame | CodeKind::Sim => 1,
        CodeKind::Verts => 2,
    };
    for pass in 0..3 {
        for c in blocks.iter().filter(|c| order(c.kind) == pass) {
            let src = text(c, h.dir.as_deref()).map_err(|e| vec![e])?;
            let t = Instant::now();
            let r = match c.kind {
                CodeKind::Build => build(c, &src, out, &mut made, h.draw, h.mesh),
                CodeKind::Frame | CodeKind::Sim => frames(c, &src, out, &made, h, sims),
                CodeKind::Verts => verts(c, &src, out, &made, h),
            };
            let (o, mut st) = r.map_err(|e| {
                let place = if c.file.is_some() {
                    code::Place(1, 1)
                } else {
                    c.place
                };
                let (l, col) = e.line_col(&src, place);
                let file = c.file.as_ref().map_or(String::new(), |f| format!("{f}: "));
                vec![Error::new(
                    l,
                    col,
                    format!("code {}: {file}{}", c.name, e.msg),
                    e.hint,
                )]
            })?;
            out = o;
            st.name = c.name.clone();
            st.ms = t.elapsed().as_secs_f64() * 1e3;
            let hidden = hidden_colors(&out);
            if hidden.len() > coloured {
                let (m, mat) = hidden[hidden.len() - 1];
                let how = match mat {
                    Some(a) => format!("add vcol=true to mat {a}"),
                    None => "give it a material with vcol=true".into(),
                };
                st.log.push(format!(
                    "note: '{}' has colours per vertex: {how} to see them",
                    m.name
                ));
            }
            coloured = hidden.len();
            stats.push(st);
        }
    }
    lamps(&mut out, &made)?;
    Ok((out, stats))
}

/// `light X only=Hero` for a Hero that code made, or a block: what it stands for. Without any the lamp would light everything.
fn lamps(s: &mut Scene, made: &HashMap<String, Vec<Id>>) -> Result<(), Vec<Error>> {
    let names: HashMap<String, Id> = s.objects.iter().map(|o| (o.name.clone(), o.id)).collect();
    for o in &mut s.objects {
        let ObjKind::Light(l) = &mut o.kind else { continue };
        for n in std::mem::take(&mut l.only_made) {
            match (names.get(&n), made.get(&n)) {
                (Some(id), _) => l.only.push(*id),
                (_, Some(all)) if !all.is_empty() => l.only.extend(all),
                _ => {
                    let msg = format!("light {}: only={n}, but no code makes a thing of that name", o.name);
                    return Err(vec![Error::new(1, 1, msg, "name a thing the block makes, or the block")]);
                }
            }
        }
    }
    Ok(())
}

fn build(
    c: &Code,
    src: &str,
    out: Scene,
    made: &mut HashMap<String, Vec<Id>>,
    draw: Option<crate::Draw>,
    load: make::Load,
) -> R<(Scene, Stat)> {
    let env = Seen::new(&out, CodeKind::Build, false);
    let (ready, _) = compiled(c, src, &env)?;
    let slots: Vec<(Id, Prop)> = ready
        .code
        .slots
        .iter()
        .map(|s| {
            let o = env.names[s.thing.as_deref().expect("build code has no inputs")];
            (o.id, make::prop(o, &s.key).expect("checked").0)
        })
        .collect();
    drop(env);
    let vals: Vec<[f64; 3]> = slots
        .iter()
        .map(|(i, p)| make::read(out.object(*i).expect("there"), *p))
        .collect();
    let writes = ready.code.slots.iter().any(|s| s.write);
    let bits: Vec<u64> = vals.iter().flatten().map(|v| v.to_bits()).collect();
    let old = ready
        .runs
        .lock()
        .expect("no panic inside")
        .iter()
        .find(|r| r.0 == bits && !writes)
        .map(|r| r.1.clone());
    let kept = old.is_some();
    let mut out = out;
    let calls = match old {
        Some(r) => r,
        None => {
            let mut run = ready.code.start(Limits::default());
            vals.iter().enumerate().for_each(|(i, v)| run.set(i, *v));
            let r = Arc::new(run.main()?);
            for (i, (id, p)) in slots.iter().enumerate() {
                if ready.code.slots[i].write {
                    let v = run.get(i);
                    if v.iter().any(|x| !x.is_finite()) {
                        return Err(CodeError::new(
                            0,
                            format!("{} is not a finite number", ready.code.slots[i].key),
                            "check for overflow",
                        ));
                    }
                    make::write(out.object_mut(*id).expect("there"), *p, v);
                }
            }
            let mut runs = ready.runs.lock().expect("no panic inside");
            if runs.len() >= 4 {
                runs.remove(0);
            }
            runs.push((bits, r.clone()));
            r
        }
    };
    let (no, nm) = (out.objects.len(), out.meshes.len());
    let (s, log) = Maker::new(&c.name, out, draw).run(&ready.code.sites, &calls, load)?;
    let new = &s.objects[no..];
    made.insert(c.name.clone(), new.iter().map(|o| o.id).collect());
    let triangles = s.meshes[nm..]
        .iter()
        .map(|m| match &m.src {
            MeshSrc::Inline(d) => d.prims.iter().map(|p| p.indices.len() / 3).sum(),
            _ => 0,
        })
        .sum();
    let st = Stat {
        objects: new.len(),
        triangles,
        kept,
        log,
        ..Default::default()
    };
    Ok((s, st))
}

/// Objects `on=` names: objects, `Leaf*`, or everything a block made.
fn on(c: &Code, s: &Scene, made: &HashMap<String, Vec<Id>>) -> R<Vec<Id>> {
    let mut v = vec![];
    for n in &c.on {
        let n0 = v.len();
        if let Some(o) = s.objects.iter().find(|o| o.name == *n) {
            v.push(o.id);
        } else if let Some(ids) = made.get(n) {
            v.extend(ids);
        } else if let Some(p) = n.strip_suffix('*') {
            v.extend(
                s.objects
                    .iter()
                    .filter(|o| o.name.starts_with(p))
                    .map(|o| o.id),
            );
        }
        if v.len() == n0 {
            let names: Vec<&str> = s
                .objects
                .iter()
                .map(|o| o.name.as_str())
                .chain(made.keys().map(String::as_str))
                .collect();
            let hint = match crate::check::near(n, names.iter().copied()) {
                Some(s) => format!("did you mean '{s}'?"),
                None => "an object, a code block that made objects, or Leaf* for all that start so"
                    .into(),
            };
            return Err(CodeError::new(0, format!("on={n}: no such object"), hint));
        }
    }
    Ok(v)
}

/// Value of a property over the frames, as code reads it.
fn over(s: &Scene, h: &Host, id: Id, p: Prop, fr: &[i32]) -> Vec<[f64; 3]> {
    let o = s.object(id).expect("there");
    let tr = s
        .clips
        .iter()
        .flat_map(|c| &c.tracks)
        .rfind(|t| t.target == id && t.prop.group() == p.group() && !t.times.is_empty());
    let Some(t) = tr else {
        return vec![make::read(o, p); fr.len()];
    };
    fr.iter()
        .map(|f| {
            let v = (h.sample)(t, *f as f32);
            if t.prop == Prop::Quat {
                return math::quat_to_euler([v[0] as f64, v[1] as f64, v[2] as f64, v[3] as f64])
                    .map(f64::to_degrees);
            }
            let g = |i: usize| v.get(i).copied().unwrap_or(0.0) as f64;
            let x = [g(0), g(1), g(2)];
            if p == Prop::Rot {
                x.map(f64::to_degrees)
            } else {
                x
            }
        })
        .collect()
}

/// Frames to bake: the timeline, or the part `win` of it.
fn range(s: &Scene, win: Option<(i32, i32)>) -> R<(Vec<i32>, f64)> {
    let (a, b) = (s.timeline.start, s.timeline.end.max(s.timeline.start));
    if b as i64 - a as i64 > 100_000 {
        return Err(CodeError::new(
            0,
            "more than 100000 frames",
            "shorten the timeline",
        ));
    }
    let (a, b) = win.map_or((a, b), |w| (w.0.clamp(a, b), w.1.clamp(a, b)));
    Ok(((a..=b).collect(), s.timeline.fps.max(0.001) as f64))
}

/// Per frame inputs without a scene thing.
fn clock(key: &str, start: i32, frame: i32, fps: f64) -> Option<f64> {
    Some(match key {
        "time" => (frame - start) as f64 / fps,
        "frame" => frame as f64,
        "dt" => 1.0 / fps,
        _ => return None,
    })
}

/// Limits of one of many runs side by side: together they get the memory of one.
fn shared() -> Limits {
    let l = Limits::default();
    Limits {
        memory_mb: (l.memory_mb / rayon::current_num_threads()).max(32),
        ..l
    }
}

fn frames(
    c: &Code,
    src: &str,
    out: Scene,
    made: &HashMap<String, Vec<Id>>,
    h: &Host,
    sims: bool,
) -> R<(Scene, Stat)> {
    let on = on(c, &out, made)?;
    let env = Seen::new(&out, c.kind, !on.is_empty());
    let (ready, _) = compiled(c, src, &env)?;
    let slots = &ready.code.slots;
    // `sim` goes on from the frame before, and may read what `frame` code moves
    let from = if sims { i32::MIN } else { i32::MAX };
    let (fr, fps) = range(&out, h.frames.map(|w| (w.0.min(from), w.1)))?;
    let start = out.timeline.start;
    let who: Vec<Option<Id>> = if on.is_empty() {
        vec![None]
    } else {
        on.iter().map(|i| Some(*i)).collect()
    };
    // what each slot is, for each object
    let target = |s: &crate::check::Slot, w: Option<Id>| -> Option<(Id, Prop)> {
        let o = match (&s.thing, w) {
            (Some(n), _) => env.names[n.as_str()],
            (None, Some(w)) => out.object(w).expect("there"),
            _ => return None,
        };
        make::prop(o, &s.key).ok().map(|p| (o.id, p.0))
    };
    let writes: Vec<usize> = (0..slots.len()).filter(|i| slots[*i].write).collect();
    if writes.is_empty() {
        let hint = if on.is_empty() {
            "for example Ball.pos.z = sin(time)"
        } else {
            "for example pos.z += sin(time)"
        };
        return Err(CodeError::new(
            0,
            format!("{} code sets nothing", c.kind.name()),
            hint,
        ));
    }
    if who.len() * fr.len() * writes.len() * 3 > MAX_BAKE {
        return Err(CodeError::new(
            0,
            format!(
                "{} objects over {} frames is too much to bake",
                who.len(),
                fr.len()
            ),
            "fewer objects or a shorter timeline",
        ));
    }
    let mut same: HashMap<(Id, Prop), Arc<Vec<[f64; 3]>>> = HashMap::new();
    let mut base = |t: Option<(Id, Prop)>| {
        t.map(|(i, p)| {
            same.entry((i, p))
                .or_insert_with(|| Arc::new(over(&out, h, i, p, &fr)))
                .clone()
        })
    };
    let ins: Vec<Vec<Option<Over>>> = who
        .iter()
        .map(|w| slots.iter().map(|s| base(target(s, *w))).collect())
        .collect();
    let key = hash(|h| {
        (
            src,
            &c.kind.name(),
            &c.params,
            &fr,
            fps.to_bits(),
            who.len(),
        )
            .hash(h);
        for i in &ins {
            for v in i.iter().flatten() {
                v.iter().flatten().for_each(|x| h.write_u64(x.to_bits()));
            }
        }
    });
    let sim = c.kind == CodeKind::Sim;
    let t0 = Instant::now();
    let log = Mutex::new(vec![]);
    // frames ks of object w: the written slots, frame by frame
    let run = |w: usize, ks: std::ops::Range<usize>| -> R<Vec<f32>> {
        let mut r = ready.code.start(shared());
        let mut o = Vec::with_capacity(ks.len() * writes.len() * 3);
        for k in ks {
            for (i, s) in slots.iter().enumerate() {
                let mut v = match (
                    s.thing
                        .is_none()
                        .then(|| clock(&s.key, start, fr[k], fps))
                        .flatten(),
                    &ins[w][i],
                    s.key.as_str(),
                ) {
                    (Some(v), ..) => [v; 3],
                    (_, Some(b), _) => b[k],
                    (_, _, "i") => [w as f64; 3],
                    _ => [who.len() as f64; 3],
                };
                if let (true, true, Some(b)) = (sim && s.write, k > 0, &ins[w][i]) {
                    // goes on from its own last value, on top of what else moves the thing
                    let last = r.get(i);
                    v = [0, 1, 2].map(|c| last[c] + b[k][c] - b[k - 1][c]);
                }
                r.set(i, v);
            }
            let here = |mut e: CodeError| {
                e.msg += &format!(" (frame {})", fr[k]);
                e
            };
            for m in r.main().map_err(here)? {
                let mut l = log.lock().expect("no panic inside");
                if let (Some(crate::run::Val::Str(s)), true) = (m.vals.first(), l.len() < 200) {
                    l.push((w, k, s.clone()));
                }
            }
            for i in &writes {
                let v = r.get(*i);
                if v.iter().any(|x| !x.is_finite() || x.abs() > 1e30) {
                    return Err(here(CodeError::new(
                        0,
                        format!("{} is not a finite number", slots[*i].key),
                        "check for overflow",
                    )));
                }
                o.extend(v.map(|x| x as f32));
            }
            if t0.elapsed().as_secs_f64() > MAX_SECS {
                return Err(here(CodeError::new(
                    0,
                    format!("stopped after {MAX_SECS} s"),
                    "fewer frames, or less work per frame",
                )));
            }
        }
        Ok(o)
    };
    let (vals, kept) = bake(key, h.cache.as_deref(), || {
        let step = if sim { fr.len() } else { 32 };
        let jobs: Vec<(usize, usize)> = (0..who.len())
            .flat_map(|w| (0..fr.len()).step_by(step).map(move |k| (w, k)))
            .collect();
        let parts: Vec<Vec<f32>> = first_error(
            jobs.into_par_iter()
                .map(|(w, k)| run(w, k..(k + step).min(fr.len())))
                .collect(),
        )?;
        Ok(parts.concat())
    })?;
    let vals = &vals[1..];
    let mut tracks = vec![];
    let mut still = vec![];
    let nw = writes.len();
    for (w, id) in who.iter().enumerate() {
        for (j, i) in writes.iter().enumerate() {
            let Some((id, p)) = target(&slots[*i], *id) else {
                continue;
            };
            let at = |k: usize| {
                let o = ((w * fr.len() + k) * nw + j) * 3;
                [vals[o], vals[o + 1], vals[o + 2]]
            };
            let moved = out
                .clips
                .iter()
                .flat_map(|c| &c.tracks)
                .any(|t| t.target == id && t.prop.group() == p.group());
            if !moved && (1..fr.len()).all(|k| at(k) == at(0)) {
                still.push((id, p, at(0)));
                continue;
            }
            let n = p.width().unwrap_or(1);
            let (mut times, mut values) = (vec![], vec![]);
            for k in 0..fr.len() {
                let v = at(k);
                // the inner keys of a rest are not needed
                if k > 0 && k + 1 < fr.len() && at(k - 1) == v && at(k + 1) == v {
                    continue;
                }
                times.push(fr[k] as f32);
                values.extend(
                    v[..n]
                        .iter()
                        .map(|x| if p == Prop::Rot { x.to_radians() } else { *x }),
                );
            }
            let interp = if p == Prop::Vis {
                Interp::Step
            } else {
                Interp::Linear
            };
            tracks.push(Track {
                target: id,
                prop: p,
                interp,
                times,
                values,
            });
        }
    }
    drop(env);
    let mut out = out;
    for (id, p, v) in still {
        make::write(out.object_mut(id).expect("there"), p, v.map(f64::from));
    }
    make::add_tracks(&mut out, &c.name, tracks);
    let mut log = log.into_inner().expect("no panic inside");
    log.sort();
    let st = Stat {
        frames: fr.len(),
        kept,
        log: said(key, h.cache.as_deref(), kept, log.into_iter().take(200).map(|l| l.2).collect()),
        ..Default::default()
    };
    Ok((out, st))
}

fn verts(
    c: &Code,
    src: &str,
    out: Scene,
    made: &HashMap<String, Vec<Id>>,
    h: &mut Host,
) -> R<(Scene, Stat)> {
    let ids = on(c, &out, made)?;
    let env = Seen::new(&out, CodeKind::Verts, true);
    let (ready, _) = compiled(c, src, &env)?;
    let slots = &ready.code.slots;
    let writes = |k: &str| {
        slots
            .iter()
            .any(|s| s.thing.is_none() && s.write && s.key == k)
    };
    if !slots.iter().any(|s| s.write) {
        return Err(CodeError::new(
            0,
            "verts code sets nothing",
            "for example pos.z += 0.1*sin(pos.x*3 + time)",
        ));
    }
    let (all, fps) = range(&out, h.frames)?;
    let start = out.timeline.start;
    let moves = slots
        .iter()
        .any(|s| s.thing.is_some() || matches!(s.key.as_str(), "time" | "frame"));
    let things: Vec<Option<Vec<[f64; 3]>>> = slots
        .iter()
        .map(|s| {
            let o = env.names[s.thing.as_deref()?];
            Some(over(&out, h, o.id, make::prop(o, &s.key).ok()?.0, &all))
        })
        .collect();
    drop(env);
    // objects by mesh and shape keys: those that share both share the result
    let mut groups: Vec<Group> = vec![];
    for id in ids {
        let o = out.object(id).expect("there");
        let ObjKind::Mesh(m) = &o.kind else {
            if c.on.contains(&o.name) {
                return Err(CodeError::new(
                    0,
                    format!("on={}: it has no mesh", o.name),
                    "verts code moves the vertices of a mesh",
                ));
            }
            continue;
        };
        let t = out
            .clips
            .iter()
            .flat_map(|c| &c.tracks)
            .find(|t| t.target == id && t.prop == Prop::Morph)
            .cloned();
        let same = |g: &&mut (Id, Vec<f32>, Option<Track>, Vec<Id>)| {
            g.0 == m.mesh
                && g.1 == m.morph
                && g.2.as_ref().map(|t| (&t.times, &t.values))
                    == t.as_ref().map(|t| (&t.times, &t.values))
        };
        match groups.iter_mut().find(same) {
            Some(g) => g.3.push(id),
            None => groups.push((m.mesh, m.morph.clone(), t, vec![id])),
        }
    }
    let mut out = out;
    let mut st = Stat {
        kept: true,
        ..Default::default()
    };
    let mut tracks = vec![];
    for (mesh, morph, mt, users) in groups {
        let m = out.mesh(mesh).expect("there").clone();
        let mut data = (h.mesh)(&m).map_err(|e| {
            CodeError::new(
                0,
                format!("mesh '{}': {e}", m.name),
                "verts code needs its vertices",
            )
        })?;
        let n: usize = data.prims.iter().map(|p| p.positions.len()).sum();
        let old = data.prims.iter().any(|p| !p.targets.is_empty());
        let fr: &[i32] = if moves || (old && mt.is_some()) {
            &all
        } else {
            &all[..1]
        };
        if n == 0 {
            continue;
        }
        if n * 6 * fr.len() > MAX_BAKE {
            return Err(CodeError::new(
                0,
                format!("{n} vertices over {} frames is too much to bake", fr.len()),
                format!(
                    "at most {} frames for this mesh: shorten the timeline or use fewer vertices",
                    MAX_BAKE / 6 / n
                ),
            ));
        }
        // the mesh at a frame, with its shape keys
        let weights = |f: i32| -> Vec<f32> {
            match &mt {
                Some(t) => (h.sample)(t, f as f32),
                None => morph.clone(),
            }
        };
        let ws: Vec<Vec<f32>> = if old {
            fr.iter().map(|f| weights(*f)).collect()
        } else {
            vec![]
        };
        let flat = |k: usize| -> (Vec<f32>, Vec<f32>) {
            let (mut p, mut nn) = (Vec::with_capacity(n * 3), Vec::with_capacity(n * 3));
            for pr in &data.prims {
                let (a, b) = (p.len(), nn.len());
                p.extend(pr.positions.iter().flatten());
                nn.extend(pr.normals.iter().flatten());
                nn.resize(p.len(), 0.0);
                for (t, w) in pr
                    .targets
                    .iter()
                    .zip(ws.get(k).into_iter().flatten())
                    .filter(|x| *x.1 != 0.0)
                {
                    p[a..]
                        .iter_mut()
                        .zip(t.positions.iter().flatten())
                        .for_each(|(x, d)| *x += w * d);
                    nn[b..]
                        .iter_mut()
                        .zip(t.normals.iter().flatten())
                        .for_each(|(x, d)| *x += w * d);
                }
            }
            (p, nn)
        };
        let mut uv: Vec<f32> = vec![];
        let mut col: Vec<f32> = vec![];
        for p in &data.prims {
            let e = (
                uv.len() + p.positions.len() * 2,
                col.len() + p.positions.len() * 3,
            );
            // v up in code, as in Blender; meshes count it from the top
            uv.extend(p.uv0.iter().flat_map(|t| [t[0], 1.0 - t[1]]));
            uv.resize(e.0, 0.0);
            col.extend(p.colors.iter().flat_map(|c| &c[..3]));
            col.resize(e.1, 1.0);
        }
        let rest = flat(0);
        let mut smooth: Option<Vec<Smooth>> = None;
        let (wp, wn, wu, wc) = (
            writes("pos"),
            writes("normal"),
            writes("uv"),
            writes("color"),
        );
        let key = hash(|h| {
            (src, &c.params, fr, fps.to_bits()).hash(h);
            floats(h, &rest.0);
            floats(h, &rest.1);
            floats(h, &uv);
            floats(h, &col);
            ws.iter().for_each(|w| floats(h, w));
            if old {
                data.prims
                    .iter()
                    .flat_map(|p| &p.targets)
                    .for_each(|t| t.positions.iter().for_each(|p| floats(h, p)));
            }
            things
                .iter()
                .flatten()
                .flatten()
                .flatten()
                .for_each(|x| h.write_u64(x.to_bits()));
        });
        let t0 = Instant::now();
        // written columns, per frame: pos 3 | normal 3 | uv 2 | color 3
        let on = [wp, wn, wu, wc];
        let width: usize = crate::gen::ATTRS
            .iter()
            .zip(on)
            .filter(|a| a.1)
            .map(|a| a.0 .1 as usize)
            .sum();
        let (vals, kept) = bake(key, h.cache.as_deref(), || {
            let size = (n / (rayon::current_num_threads() * 2)).clamp(1024, 65536);
            let starts: Vec<usize> = (0..n).step_by(size).collect();
            let parts: Vec<R<Vec<f32>>> = starts
                .par_iter()
                .map(|a| -> R<Vec<f32>> {
                    let b = (a + size).min(n);
                    let mut o = vec![0.0; (b - a) * width * fr.len()];
                    // no sandbox needed: the values of a frame, then all its vertices
                    let value = |i: usize, k: usize| -> [f64; 3] {
                        match (&things[i], slots[i].key.as_str()) {
                            (Some(v), _) => v[k],
                            (_, "n") => [n as f64; 3],
                            (_, key) => [clock(key, start, fr[k], fps).unwrap_or(0.0); 3],
                        }
                    };
                    let mut r = if ready.code.flat.is_none() {
                        Some(ready.code.start(shared()))
                    } else {
                        None
                    };
                    if let (Some(r), false) = (&mut r, old) {
                        r.load(
                            b - a,
                            [
                                &rest.0[a * 3..b * 3],
                                &rest.1[a * 3..b * 3],
                                &uv[a * 2..b * 2],
                                &col[a * 3..b * 3],
                            ],
                        )?;
                    }
                    for k in 0..fr.len() {
                        let here = |mut e: CodeError| {
                            e.msg += &format!(" (frame {})", fr[k]);
                            e
                        };
                        let now = if old { Some(flat(k)) } else { None };
                        let (p, nn) = now.as_ref().unwrap_or(&rest);
                        let cols = [
                            &p[a * 3..b * 3],
                            &nn[a * 3..b * 3],
                            &uv[a * 2..b * 2],
                            &col[a * 3..b * 3],
                        ];
                        if let Some(f) = &ready.code.flat {
                            let w = (b - a) * width;
                            f.run(
                                *a,
                                b - a,
                                slots.len(),
                                |i| value(i, k),
                                cols,
                                &mut o[w * k..w * (k + 1)],
                            );
                        }
                        if let Some(r) = &mut r {
                            if old {
                                *r = ready.code.start(shared());
                                r.load(b - a, cols)?;
                            }
                            (0..slots.len()).for_each(|i| r.set(i, value(i, k)));
                            r.verts(*a as u32, (b - a) as u32).map_err(here)?;
                        }
                        let mut at = (b - a) * width * k;
                        for (c, on) in on.iter().enumerate() {
                            if *on {
                                let l = (b - a) * crate::gen::ATTRS[c].1 as usize;
                                if let Some(r) = &mut r {
                                    r.column(c, &mut o[at..at + l]);
                                }
                                if o[at..at + l].iter().any(|x| !x.is_finite()) {
                                    return Err(here(CodeError::new(
                                        0,
                                        format!(
                                            "{} is not a finite number",
                                            crate::gen::ATTRS[c].0
                                        ),
                                        "check for overflow",
                                    )));
                                }
                                at += l;
                            }
                        }
                        if t0.elapsed().as_secs_f64() > MAX_SECS {
                            return Err(here(CodeError::new(
                                0,
                                format!("stopped after {MAX_SECS} s"),
                                "fewer frames or vertices",
                            )));
                        }
                    }
                    Ok(o)
                })
                .collect();
            let parts = first_error(parts)?;
            // by frame and column, then vertex
            let mut v = vec![0.0f32; n * width * fr.len()];
            v.par_chunks_mut(n * width).enumerate().for_each(|(k, v)| {
                let mut at = 0;
                let mut inner = 0;
                for w in crate::gen::ATTRS
                    .iter()
                    .zip(on)
                    .filter(|a| a.1)
                    .map(|a| a.0 .1 as usize)
                {
                    for (p, a) in parts.iter().zip(&starts) {
                        let m = (a + size).min(n) - a;
                        let o = m * width * k + m * inner;
                        v[at + a * w..at + (a + m) * w].copy_from_slice(&p[o..o + m * w]);
                    }
                    at += n * w;
                    inner += w;
                }
            });
            Ok(v)
        })?;
        let vals = &vals[1..];
        st.kept &= kept;
        // normals follow the vertices unless the code sets them
        let three = |v: &[f32]| -> Vec<[f32; 3]> { v.as_chunks().0.to_vec() };
        let col_at = |k: usize, c: usize| -> &[f32] {
            let o: usize = (0..c)
                .filter(|c| on[*c])
                .map(|c| crate::gen::ATTRS[c].1 as usize)
                .sum();
            &vals[(k * width + o) * n..(k * width + o + crate::gen::ATTRS[c].1 as usize) * n]
        };
        if (wu || wc) && fr.len() > 1 {
            let c = if wu && (1..fr.len()).any(|k| col_at(k, 2) != col_at(0, 2)) {
                Some("uv")
            } else {
                None
            };
            let c = c
                .or((wc && (1..fr.len()).any(|k| col_at(k, 3) != col_at(0, 3))).then_some("color"));
            if let Some(c) = c {
                return Err(CodeError::new(
                    0,
                    format!("{c} changes over time; only pos and normal can"),
                    "take time out of it",
                ));
            }
        }
        if wp && !wn {
            smooth = Some(data.prims.iter().map(Smooth::new).collect());
        }
        // the shape at each frame
        type Shape = Vec<(Vec<[f32; 3]>, Vec<[f32; 3]>)>;
        let shape = |k: usize| -> Shape {
            let (p, nn) = if (wp && wn) || !old {
                (vec![], vec![])
            } else {
                flat(k)
            };
            let (rp, rn) = if old { (&p, &nn) } else { (&rest.0, &rest.1) };
            let p = if wp { col_at(k, 0) } else { rp };
            let nn = if wn { col_at(k, 1) } else { rn };
            let mut a = 0;
            data.prims
                .iter()
                .enumerate()
                .map(|(i, pr)| {
                    let b = a + pr.positions.len();
                    let pos = three(&p[a * 3..b * 3]);
                    let nor = match &smooth {
                        Some(s) if s[i].used => s[i].normals(&pos),
                        _ if pr.normals.is_empty() && !wn => vec![],
                        _ => three(&nn[a * 3..b * 3]),
                    };
                    a = b;
                    (pos, nor)
                })
                .collect()
        };
        let mut shapes: Vec<Shape> = (0..fr.len()).into_par_iter().map(shape).collect();
        let first = shapes.remove(0);
        let sub = |a: &[[f32; 3]], b: &[[f32; 3]]| -> Vec<[f32; 3]> {
            a.iter()
                .zip(b)
                .map(|(a, b)| [a[0] - b[0], a[1] - b[1], a[2] - b[2]])
                .collect()
        };
        let still = shapes.iter().all(|s| *s == first);
        let mut a = 0;
        for (i, pr) in data.prims.iter_mut().enumerate() {
            let b = a + pr.positions.len();
            if wu {
                let uv = col_at(0, 2)[a * 2..b * 2].as_chunks::<2>().0;
                pr.uv0 = uv.iter().map(|t| [t[0], 1.0 - t[1]]).collect();
            }
            if wc {
                pr.colors = three(&col_at(0, 3)[a * 3..b * 3])
                    .iter()
                    .map(|c| [c[0], c[1], c[2], 1.0])
                    .collect();
            }
            pr.targets = if still {
                vec![]
            } else {
                shapes
                    .par_iter()
                    .map(|s| MorphData {
                        positions: sub(&s[i].0, &first[i].0),
                        normals: sub(&s[i].1, &first[i].1),
                        tangents: vec![],
                    })
                    .collect()
            };
            pr.positions = first[i].0.clone();
            pr.normals = first[i].1.clone();
            pr.tangents.clear();
            a = b;
        }
        let nt = if still { 0 } else { shapes.len() };
        let id = out.alloc_id();
        let mut name = format!("{}.{}", m.name, c.name);
        while out.meshes.iter().any(|m| m.name == name) {
            name.push('_');
        }
        let targets = fr[1..].iter().take(nt).map(|f| format!("f{f}")).collect();
        st.verts += n;
        out.meshes.push(Mesh {
            id,
            name,
            src: MeshSrc::Inline(Box::new(data)),
            mats: m.mats.clone(),
            targets,
            extras: Extras::new(),
        });
        for u in users {
            if let Some(ObjKind::Mesh(mi)) = out.object_mut(u).map(|o| &mut o.kind) {
                mi.mesh = id;
                mi.morph = vec![0.0; nt];
            }
            for c in &mut out.clips {
                c.tracks
                    .retain(|t| !(t.target == u && t.prop == Prop::Morph));
            }
            if nt > 0 {
                st.frames = fr.len();
                let mut values = vec![0.0; nt * fr.len()];
                (0..nt).for_each(|k| values[(k + 1) * nt + k] = 1.0);
                let times = fr.iter().map(|f| *f as f32).collect();
                tracks.push(Track {
                    target: u,
                    prop: Prop::Morph,
                    interp: Interp::Linear,
                    times,
                    values,
                });
            }
        }
    }
    make::add_tracks(&mut out, &c.name, tracks);
    out.clips
        .retain(|c| !c.tracks.is_empty() || c.src.is_some());
    Ok((out, st))
}

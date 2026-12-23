//! Particle effects by name: `add preset=rain at=x,y,z [name=N]` puts the lines of `presets/particles/rain.kiln` that
//! make the effect into the scene, and what it falls on becomes solid. Its example ground, lights and camera stay out.
//!
//! The effects and the leaves are Kiln's own work, made from formulas (`presets/particles/make_leaves.py`): no credit
//! is owed to anybody.
use crate::out::ToolError;
use crate::project::Project;
use crate::text::{self, Stmt};
use kiln_io::glb::Assets;
use kiln_ir::{Id, ObjKind, Object, Scene};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// One effect.
pub struct Preset {
    pub name: &'static str,
    src: &'static str,
    /// Systems of the example that are scenery.
    skip: &'static [&'static str],
    /// What helps it to be seen.
    tip: &'static str,
}

const GLOWS: &str = "glows: `bloom strength=0.3` and a dark world show it";

macro_rules! preset {
    ($name:literal, $skip:expr, $tip:expr) => {
        Preset {
            name: $name,
            src: include_str!(concat!("../../../presets/particles/", $name, ".kiln")),
            skip: $skip,
            tip: $tip,
        }
    };
}

/// All of them.
pub const PRESETS: &[Preset] = &[
    preset!("rain", &[], ""),
    preset!("snow", &[], ""),
    preset!("sparks", &[], GLOWS),
    preset!("embers", &[], GLOWS),
    preset!(
        "dust",
        &[],
        "seen where light falls on it: `light Beam spot power=3000 cone=24` through it"
    ),
    preset!("leaves", &[], ""),
    preset!("confetti", &[], "two bursts, at frames 5 and 65"),
    preset!("fireworks", &[], "50 m wide: look from far away"),
    preset!("smoke", &[], ""),
    preset!("magic", &[], GLOWS),
    preset!("fireflies", &["Meadow"], GLOWS),
    preset!("flock", &[], "birds 6 m up, 10 m across"),
];

/// Files the leaves need, written to `assets/presets/` of the project.
const FILES: [(&str, &[u8]); 3] = [
    (
        "leaves.glb",
        include_bytes!("../../../presets/particles/leaves.glb"),
    ),
    (
        "leaves.png",
        include_bytes!("../../../presets/particles/leaves.png"),
    ),
    (
        "leaves_nor.png",
        include_bytes!("../../../presets/particles/leaves_nor.png"),
    ),
];

/// More things than this are not made solid by a preset: the largest go first.
const SOLID: usize = 8;

/// Words for the effects as a whole.
const ALL: [&str; 7] = [
    "particle",
    "particles",
    "preset",
    "presets",
    "vfx",
    "effect",
    "effects",
];

fn asked(q: &str) -> Vec<&str> {
    let w = q.split(|c: char| !c.is_alphanumeric());
    w.filter(|w| !w.is_empty()).collect()
}

/// Is `q` about the effects and nothing else? A name such as snow may also mean a texture or a model.
pub(crate) fn all(q: &str) -> bool {
    asked(&q.to_lowercase()).iter().all(|w| ALL.contains(w))
}

/// The answer of `inspect what=assets` for words about particles: all effects, or those named; `None` for other words.
///
/// ```
/// use kiln_mcp::presets::list;
/// assert!(list("particles").unwrap().contains("\nsnow: Snow that drifts, lands and stays."));
/// assert!(list("rain").unwrap().starts_with("rain: "));
/// assert!(list("sofa").is_none());
/// ```
pub fn list(q: &str) -> Option<String> {
    let q = q.to_lowercase();
    let words = asked(&q);
    let one = |name: &str, src: &str| {
        let about = src.lines().nth(1).unwrap_or("").trim_start_matches("# ");
        let about = about.split(". ").next().unwrap_or(about);
        format!(
            "{name}: {}",
            about.trim_end_matches('.').to_string() + "."
        )
    };
    let hits: Vec<String> = PRESETS
        .iter()
        .map(|p| (p.name, p.src))
        .chain(crate::library::READY.iter().copied())
        .filter(|p| words.iter().any(|w| ALL.contains(w)) || words.contains(&p.0))
        .map(|p| one(p.0, p.1))
        .collect();
    (!hits.is_empty()).then(|| {
        format!(
            "{}\nuse: edit `add preset=<name> at=x,y,z` (Kiln's own, no credit needed); then change its lines",
            hits.join("\n")
        )
    })
}

/// The statements of an edit ([`text::statements`]) with every `add preset=` replaced by the lines of the effect, which
/// keep its line number, and a note about them for the reply.
pub fn expand(pr: &mut Project, st: Vec<Stmt>) -> Result<(Vec<Stmt>, String), ToolError> {
    if !st.iter().any(|(_, l)| ask(l).is_some()) {
        return Ok((st, String::new()));
    }
    let (mut out, mut notes) = (vec![], vec![]);
    let mut first = 0;
    for (no, l) in &st {
        let Some(kv) = ask(l) else {
            out.push((*no, l.clone()));
            continue;
        };
        let e = |m: String| {
            let all: Vec<&str> = PRESETS.iter().map(|p| p.name).chain(crate::library::READY.iter().map(|p| p.0)).collect();
            let hint = format!("add preset=<{}> at=x,y,z name=N", all.join("|"));
            ToolError::new("E_ARG", m, hint).at(*no, 1)
        };
        let a = Ask::read(&kv).map_err(e)?;
        // the scene as the lines before this one leave it; if they are wrong, the edit says so
        let s = pr.tried(&out).unwrap_or_else(|| pr.scene.clone());
        let part = a.part(&mut names(&s), s.physics.is_some());
        first = if first == 0 { *no } else { first };
        let wind = part.lines.iter().find(|l| l.starts_with("physics "));
        let wind = wind.filter(|l| l.contains(" wind=")).cloned();
        if part.lines.iter().any(|l| l.contains(DIR)) {
            files(&pr.dir)
                .map_err(|m| ToolError::new("E_IO", m, "check the scene folder is writable"))?;
        }
        out.extend(part.lines.into_iter().map(|l| (*no, l)));
        let mut n = format!("preset {}: {}", a.preset.name, part.systems.join(", "));
        if let Some(r) = part.lands {
            let (on, more) = solid(pr, &s, r);
            out.extend(
                on.iter()
                    .map(|(n, k)| (*no, format!("body {} {k}", text::quote(n)))),
            );
            let on: Vec<&str> = on.iter().map(|x| x.0.as_str()).collect();
            n += &match (on.is_empty(), more) {
                (true, _) => "; `body <obj> passive` on what it falls on".to_string(),
                (false, 0) => format!("; solid for it (body): {}", on.join(", ")),
                (false, k) => format!(
                    "; solid for it (body): {}, not {k} smaller things",
                    on.join(", ")
                ),
            };
        }
        if let Some(l) = wind {
            n += &format!("; wind for the whole scene, cloth too: `{l}`");
        }
        if !a.preset.tip.is_empty() {
            n += &format!("; {}", a.preset.tip);
        }
        notes.push(n);
    }
    // an effect must not leave a scene that no renderer can simulate
    if let Some(s) = pr.tried(&out) {
        let mut a = Assets::new(&pr.dir);
        if let Err(e) = kiln_io::phys::check(&s, &mut a) {
            if kiln_io::phys::check(&pr.scene, &mut a).is_ok() {
                let m = format!("with this preset the scene cannot be simulated: {e}");
                let hint =
                    "nothing was changed; correct that first, or give the preset another at=";
                return Err(ToolError::new("E_PHYS", m, hint).at(first, 1));
            }
        }
    }
    Ok((out, format!("\n{}", notes.join("\n"))))
}

/// The `key=value` words of an `add preset=` statement.
fn ask(l: &str) -> Option<Vec<(String, String)>> {
    let t = text::tokens(l);
    if t.first().map(|t| text::keyword(&t.text)).as_deref() != Some("add") {
        return None;
    }
    let kv: Vec<(String, String)> = t[1..]
        .iter()
        .map(|t| match text::kv(&t.text) {
            Some((k, v)) => (k.to_lowercase(), text::unquote(v)),
            None => (text::unquote(&t.text), String::new()),
        })
        .collect();
    // whole things such as the camp fire are brought in like those of the library
    kv.iter().any(|(k, v)| k == "preset" && !crate::library::READY.iter().any(|p| p.0.eq_ignore_ascii_case(v))).then_some(kv)
}

struct Ask<'a> {
    preset: &'static Preset,
    at: [f64; 3],
    name: Option<&'a str>,
}

/// The lines of an effect as they go into the scene.
struct Part {
    lines: Vec<String>,
    systems: Vec<String>,
    /// Where it can land: x and y from..to, and the height it starts at.
    lands: Option<[f64; 5]>,
}

/// Folder of [`FILES`] in a project.
const DIR: &str = "assets/presets/";

type Words = Vec<(String, Option<String>)>;

impl<'a> Ask<'a> {
    fn read(kv: &'a [(String, String)]) -> Result<Ask<'a>, String> {
        let mut out: Option<Ask> = None;
        let (mut at, mut name) = ([0.0; 3], None);
        for (k, v) in kv {
            match k.as_str() {
                "preset" => {
                    let p = PRESETS.iter().find(|p| p.name.eq_ignore_ascii_case(v));
                    let p = p.ok_or(format!("no preset '{v}'"))?;
                    out = Some(Ask {
                        preset: p,
                        at,
                        name,
                    });
                }
                "at" | "pos" => {
                    let n = nums(v).filter(|n| n.len() == 3 || n.len() == 2);
                    let n = n.ok_or(format!("bad {k}={v}"))?;
                    at = [n[0], n[1], n.get(2).copied().unwrap_or(0.0)];
                }
                "name" if !v.is_empty() => name = Some(v.as_str()),
                _ => return Err(format!("unknown word '{k}' with add preset=")),
            }
        }
        out.map(|a| Ask { at, name, ..a })
            .ok_or("add preset= needs a name".into())
    }

    /// What the effect is made of: its systems and every line they need, moved to `at`, under names nobody has.
    fn part(&self, used: &mut BTreeSet<String>, blows: bool) -> Part {
        let lines: Vec<Words> = self
            .preset
            .src
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .map(words)
            .collect();
        let of = |kw: &str, name: &str| {
            lines
                .iter()
                .find(|l| l[0].0 == kw && l.get(1).is_some_and(|n| n.0 == name))
        };
        let systems: Vec<&str> = lines
            .iter()
            .filter(|l| l[0].0 == "particles" && !self.preset.skip.contains(&l[1].0.as_str()))
            .map(|l| l[1].0.as_str())
            .collect();
        // everything a system names, and what that names
        let mut keep: BTreeSet<(&str, &str)> = BTreeSet::new();
        let mut copies: BTreeSet<&str> = BTreeSet::new();
        let mut todo: Vec<(&str, &str)> = systems.iter().map(|s| ("obj", *s)).collect();
        let sys = |l: &&Words| {
            matches!(l[0].0.as_str(), "particles" | "force") && systems.contains(&l[1].0.as_str())
        };
        for l in lines.iter().filter(sys) {
            for (k, v) in l.iter().filter_map(|(k, v)| Some((k, v.as_deref()?))) {
                match k.as_str() {
                    "inst" => {
                        copies.extend(v.split(','));
                        todo.extend(v.split(',').map(|o| ("obj", o)));
                    }
                    "to" | "parent" => todo.push(("obj", v)),
                    "mat" => todo.push(("mat", v)),
                    _ => {}
                }
            }
        }
        while let Some((kw, name)) = todo.pop() {
            let Some(l) = of(kw, name) else { continue };
            if !keep.insert((l[0].0.as_str(), l[1].0.as_str())) {
                continue;
            }
            for (k, v) in l.iter().filter_map(|(k, v)| Some((k, v.as_deref()?))) {
                match k.as_str() {
                    "mesh" => todo.push(("mesh", v)),
                    "mat" => todo.push(("mat", v)),
                    "parent" => todo.push(("obj", v)),
                    _ => {}
                }
            }
        }
        let tracked = |l: &Words| {
            let of = l.get(2).and_then(|t| t.0.split('.').next()).unwrap_or("");
            l[0].0 == "track" && keep.contains(&("obj", of))
        };
        let clips: BTreeSet<&str> = lines
            .iter()
            .filter(|l| tracked(l))
            .map(|l| l[1].0.as_str())
            .collect();
        let mine = |l: &Words| match l[0].0.as_str() {
            "particles" | "force" | "rule" => systems.contains(&l[1].0.as_str()),
            "physics" => !blows,
            "clip" => clips.contains(l[1].0.as_str()),
            "track" => tracked(l),
            kw => l.len() > 1 && keep.contains(&(kw, l[1].0.as_str())),
        };
        // names nobody has: `name=` is for the first system
        let mut called: BTreeMap<String, String> = BTreeMap::new();
        for l in lines.iter().filter(|l| mine(l)) {
            if matches!(l[0].0.as_str(), "track" | "force" | "rule" | "physics") {
                continue;
            }
            let old = l[1].0.clone();
            if called.contains_key(&old) {
                continue;
            }
            let want = match self.name {
                Some(n) if systems.first() == Some(&old.as_str()) => n.to_string(),
                _ => old.clone(),
            };
            let free = |n: &String| !used.contains(n);
            let new = std::iter::once(want.clone())
                .chain((2..).map(|k| format!("{want}{k}")))
                .find(free)
                .unwrap_or(want);
            used.insert(new.clone());
            called.insert(old, new);
        }
        let mut lands: Option<[f64; 5]> = None;
        let mut out = vec![];
        for l in lines.iter().filter(|l| mine(l)) {
            let mut l = l.clone();
            let kw = l[0].0.clone();
            let name = l.get(1).map(|n| n.0.clone()).unwrap_or_default();
            let (hangs, placed) = (kv(&l, "parent").is_some(), kv(&l, "at").is_some());
            let area = kv(&l, "area").and_then(nums).unwrap_or_default();
            let hits = kv(&l, "hit").is_some_and(|h| h != "none");
            // moved: what stands in the world by itself, not what hangs on it or is only copied
            let own = match kw.as_str() {
                "obj" => !copies.contains(name.as_str()) && !hangs,
                "particles" => {
                    let event = kv(&l, "from").is_some_and(|f| f.contains(':'));
                    !event && !hangs && !keep.contains(&("obj", name.as_str()))
                }
                _ => false,
            };
            if own {
                shift(&mut l, "pos", self.at);
            }
            if kw == "force" && placed {
                shift(&mut l, "at", self.at);
            }
            if kw == "track" && l[2].0.ends_with(".pos") {
                for w in &mut l[4..] {
                    if let Some((f, p)) = w.0.split_once(':') {
                        if let Some(p) = nums(p) {
                            w.0 = format!("{f}:{}", moved(&p, self.at));
                        }
                    }
                }
            }
            if hits {
                let host = of("obj", &name).and_then(|o| kv(o, "pos")).and_then(nums);
                let p = kv(&l, "pos")
                    .and_then(nums)
                    .or(host.map(|p| (0..3).map(|i| p[i] + self.at[i]).collect()));
                let p = p.unwrap_or(self.at.to_vec());
                // thrown and blown things go further than they start
                let half = |i: usize| 0.5 * area.get(i).copied().unwrap_or(0.0) + 3.0;
                let r = [
                    p[0] - half(0),
                    p[0] + half(0),
                    p[1] - half(1),
                    p[1] + half(1),
                    p[2],
                ];
                lands = Some(lands.map_or(r, |o| {
                    [
                        o[0].min(r[0]),
                        o[1].max(r[1]),
                        o[2].min(r[2]),
                        o[3].max(r[3]),
                        o[4].max(r[4]),
                    ]
                }));
            }
            out.push(join(&l, &called));
        }
        Part {
            lines: out,
            systems: systems.iter().map(|s| called[*s].clone()).collect(),
            lands,
        }
    }
}

/// The statement as words: `(word, None)`, or `(key, Some(value))`; a rule keeps its formula in one word.
fn words(l: &str) -> Words {
    let t = text::tokens(l);
    if t.first().is_some_and(|t| t.text == "rule") {
        return l.splitn(3, ' ').map(|w| (w.to_string(), None)).collect();
    }
    t.iter()
        .map(|t| match text::kv(&t.text) {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (t.text.clone(), None),
        })
        .collect()
}

fn kv<'a>(l: &'a Words, k: &str) -> Option<&'a str> {
    l.iter().find(|w| w.0 == k)?.1.as_deref()
}

fn nums(v: &str) -> Option<Vec<f64>> {
    v.split(',').map(|x| x.trim().parse().ok()).collect()
}

fn moved(p: &[f64], by: [f64; 3]) -> String {
    let v: Vec<String> = (0..3)
        .map(|i| text::short(p.get(i).copied().unwrap_or(0.0) + by[i]))
        .collect();
    v.join(",")
}

fn shift(l: &mut Words, k: &str, by: [f64; 3]) {
    if by == [0.0; 3] {
        return;
    }
    match l.iter_mut().find(|w| w.0 == k) {
        Some((_, Some(v))) => *v = moved(&nums(v).unwrap_or_default(), by),
        _ => l.push((k.into(), Some(moved(&[], by)))),
    }
}

/// The line again, its names replaced by the ones they have in this scene and its files where the project keeps them.
fn join(l: &Words, called: &BTreeMap<String, String>) -> String {
    let named = |v: &str| {
        if let Some(path) = v.strip_prefix('"') {
            return match FILES.iter().find(|f| path.starts_with(f.0)) {
                Some(_) => format!("\"{DIR}{path}"),
                None => v.to_string(),
            };
        }
        // `L1,L2`, `hit:Rain`, `Tip.pos`
        let mut out = String::new();
        for w in v.split_inclusive([',', ':', '.', '/']) {
            let (w, end) = match w.char_indices().last() {
                Some((i, c)) if !c.is_alphanumeric() && c != '_' => w.split_at(i),
                _ => (w, ""),
            };
            match called.get(w) {
                Some(n) => out += &text::quote(n),
                None => out += w,
            }
            out += end;
        }
        out
    };
    let rule = l[0].0 == "rule";
    let v: Vec<String> = l
        .iter()
        .enumerate()
        .map(|(i, (k, v))| match v {
            Some(v) if matches!(k.as_str(), "color" | "area" | "vel" | "life" | "rate") => {
                format!("{k}={v}")
            }
            Some(v) => format!("{k}={}", named(v)),
            None if i == 0 || (rule && i > 1) => k.clone(),
            None => named(k),
        })
        .collect();
    v.join(" ")
}

fn names(s: &Scene) -> BTreeSet<String> {
    let o = s.objects.iter().map(|o| &o.name);
    let m = s.materials.iter().map(|m| &m.name);
    let g = s.meshes.iter().map(|m| &m.name);
    let c = s.clips.iter().map(|c| &c.name);
    o.chain(m).chain(g).chain(c).cloned().collect()
}

fn files(dir: &Path) -> Result<(), String> {
    let d = dir.join(DIR);
    let err = |e: std::io::Error| format!("{}: {e}", d.display());
    std::fs::create_dir_all(&d).map_err(err)?;
    for (n, b) in FILES {
        let f = d.join(n);
        if std::fs::metadata(&f).map(|m| m.len()).ok() != Some(b.len() as u64) {
            std::fs::write(&f, b).map_err(err)?;
        }
    }
    Ok(())
}

/// The things below `r` that are not solid yet, largest first, and how many more there are.
///
/// Not a part of a body or of cloth (that one is what things land on), and nothing that a rig moves.
fn solid(pr: &mut Project, s: &Scene, r: [f64; 5]) -> (Vec<(String, &'static str)>, usize) {
    let geo = pr.geo(s, s.timeline.start);
    let anim = pr.anim(s);
    let up = |id: Id| {
        let up = std::iter::successors(Some(id), |i| s.object(*i).and_then(|o| o.parent));
        up.take(s.objects.len()).filter_map(|i| s.object(i))
    };
    let moves = |id: Id| up(id).any(|o| anim.keys(o.id).is_some());
    let taken = |o: &Object| {
        let p = o.phys.as_ref();
        p.is_some_and(|p| p.body.is_some() || p.cloth.is_some())
            || o.armature.is_some()
            || o.parent_bone.is_some()
            || !o.cons.is_empty()
            || !o.rig.is_empty()
    };
    let mut v: Vec<(f64, String, &str)> = vec![];
    for i in &geo.insts {
        let Some(o) = s.object(i.id) else { continue };
        let free = !up(o.id).any(taken);
        let plain = matches!(&o.kind, ObjKind::Mesh(m) if m.skin.is_none());
        let (a, b) = (i.bb.min.map(f64::from), i.bb.max.map(f64::from));
        let below = a[0] < r[1] && b[0] > r[0] && a[1] < r[3] && b[1] > r[2] && a[2] < r[4];
        if free && plain && below && !v.iter().any(|x| x.1 == o.name) {
            let size = (b[0] - a[0]) * (b[1] - a[1]) + (b[2] - a[2]) * 0.1;
            v.push((
                size,
                o.name.clone(),
                if moves(o.id) { "animated" } else { "passive" },
            ));
        }
    }
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    let more = v.len().saturating_sub(SOLID);
    v.truncate(SOLID);
    (v.into_iter().map(|x| (x.1, x.2)).collect(), more)
}

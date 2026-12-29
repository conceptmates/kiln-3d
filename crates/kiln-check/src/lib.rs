//! # kiln-check: what looks fake, and the line that fixes it
//!
//! [`Checker::check`] looks at a scene the way a lighting or modelling teacher would and returns [`Finding`]s: a rule
//! id, the objects, one short reason and the `.kiln` lines that fix it, sorted by how much the picture should gain.
//! CPU only, no render. [`Report::text`] is the answer an agent reads (at most 10 findings and about 250 tokens, the
//! rest as a count); [`apply`] puts chosen fixes into a scene as one change. [`looks`] is a small library of runnable
//! looks. The rules, their thresholds and where the numbers come from: `docs/CHECK.md`.
//!
//! ```
//! let s = kiln_lang::parse("kiln 1\nscene s\nworld color=0.8,0.8,0.8\nmat clay rough=0.6\nmesh floor plane size=6\nmesh ball sphere r=0.5\nobj Floor mesh=floor mat=clay\nobj Ball mesh=ball mat=clay pos=0,0,0.5\ncam C pos=0,-4,1.2 rot=80,0,0\n").unwrap();
//! let r = kiln_check::check(&s, ".");
//! assert_eq!(r.findings[0].rule, "flat-light");
//! assert!(r.findings[0].fix[0].starts_with("light Key sun strength="));
//! let fixed = kiln_check::apply(&s, &r.findings[0].fix).unwrap();
//! assert!(kiln_check::check(&fixed, ".").findings.iter().all(|f| f.rule != "flat-light"));
//! ```
pub mod looks;
pub(crate) mod rules;
mod sky;
pub mod view;

use kiln_ir::Scene;
use kiln_oracle::{Aabb, Anim, Exposure, MeshCache};
use std::collections::HashMap;
use view::{Sky, View};

pub use rules::{own_exposure, Rule, RULES};

/// Findings an answer lists.
pub const MAX_LISTED: usize = 10;
/// Token budget of an answer (o200k; [`tokens`] is the estimate used).
pub const MAX_TOKENS: usize = 250;
/// `extra` key that keeps the ignore list in the scene file.
pub const IGNORE_KEY: &str = "check_ignore";
/// `extra` key naming the library look a scene uses (see [`looks`]).
pub const STYLE_KEY: &str = "style";

/// One thing that looks fake.
#[derive(Clone, Debug, PartialEq)]
pub struct Finding {
    /// Rule id, e.g. `key-axis` (see [`RULES`]).
    pub rule: &'static str,
    /// Objects, lights or materials it is about, most visible first.
    pub names: Vec<String>,
    /// One short reason with the measured number.
    pub why: String,
    /// `.kiln` edit lines that fix it.
    pub fix: Vec<String>,
    /// Expected visible gain, 0..100 (order of the list).
    pub gain: f32,
    /// It puts another thing in place of the agent's.
    pub swap: bool,
}

impl Finding {
    /// Identity across revisions: rule and first name.
    pub fn key(&self) -> String {
        match self.names.first() {
            Some(n) => format!("{}:{n}", self.rule),
            None => self.rule.to_string(),
        }
    }

    /// What the fix does to the scene, for a reply: `moves`, `turns`, `adds a pattern to`, .. `None`: it changes only
    /// small numbers of materials and edges, which no design hangs on. `fix=all` takes those alone; everything else has
    /// to be named.
    ///
    /// ```
    /// let does = |l: &str| kiln_check::Finding { rule: "x", names: vec![], why: String::new(), fix: vec![l.into()], gain: 1.0, swap: false }.does();
    /// assert_eq!([does("mat Leaf translucency=0.4"), does("mat Wall bevel=0.004"), does("mesh Ball seg=128 rings=64")], [None; 3]);
    /// assert_eq!([does("obj Crate pos+=0,0,-0.1"), does("obj Tree rot+=0,0,40 scale=1,1,1.1"), does("rm Pot")], [Some("moves"), Some("turns"), Some("removes")]);
    /// assert_eq!([does("light Key power=300"), does("mat Rug tex=polyhaven:wool"), does("render shutter=0.5")], [Some("changes"), Some("puts a picture on"), Some("changes")]);
    /// ```
    pub fn does(&self) -> Option<&'static str> {
        const SMALL: &[&str] = &[
            "base",
            "rough",
            "bevel",
            "translucency",
            "subsurface",
            "subsurface_radius",
            "vary",
            "seg",
            "rings",
            "verts",
            "subdiv",
        ];
        if self.swap {
            return Some("swaps");
        }
        self.fix.iter().find_map(|l| {
            let (about, _, kv) = parts(l);
            let has = |k: &str| kv.iter().any(|x| x.0.trim_end_matches('+') == k);
            Some(match about.split(' ').next().unwrap_or("") {
                "mat" | "mesh"
                    if !kv.is_empty() && kv.iter().all(|x| SMALL.contains(&x.0.as_str())) =>
                {
                    return None
                }
                "mat" if has("x") || l.contains(" { ") => "adds a pattern to",
                "mat" if kv.iter().any(|x| x.0.contains("tex")) => "puts a picture on",
                "rm" => "removes",
                "add" => "adds",
                "obj" if has("rot") => "turns",
                "obj" if has("pos") => "moves",
                "obj" if has("scale") => "scales",
                "track" => "changes the motion of",
                _ => "changes",
            })
        })
    }
}

/// The findings of one scene, best gain first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub findings: Vec<Finding>,
    /// Findings the scene's ignore list hides.
    pub ignored: usize,
    /// Look the rules were chosen for.
    pub style: String,
    /// Frame checked.
    pub frame: i32,
    /// The biggest near surface that a photo would show better, with words to search for: its material, and the line about it.
    /// It is no finding.
    pub photo: Option<(String, String)>,
    /// A thing with far more triangles than the picture shows: its name, and the line about it. It is no finding.
    pub slow: Option<(String, String)>,
}

/// What a caller already knows.
#[derive(Clone, Copy, Debug, Default)]
pub struct Opts<'a> {
    /// Frame to look at (default: the middle of an animated scene, else its first frame).
    pub frame: Option<i32>,
    /// Statistics of a recent preview of this scene, if one exists. Never rendered here.
    pub preview: Option<&'a Exposure>,
    /// Animation tracks already loaded for this scene.
    pub anim: Option<&'a Anim>,
}

/// Holds what is worth keeping between checks (mesh bounds, HDRI suns).
#[derive(Default)]
pub struct Checker {
    boxes: HashMap<String, Aabb>,
    skies: HashMap<String, Option<Sky>>,
    facts: rules::Facts,
    /// Print the time of each step to stderr.
    pub time: bool,
}

impl Checker {
    /// Check `s`; asset paths resolve through `cache`.
    ///
    /// ```
    /// let s = kiln_lang::parse("kiln 1\nscene s\n").unwrap();
    /// let mut c = kiln_check::Checker::default();
    /// let r = c.check(&s, &mut kiln_oracle::MeshCache::new("."), kiln_check::Opts::default());
    /// assert!(r.findings.is_empty());
    /// ```
    pub fn check(&mut self, s: &Scene, cache: &mut MeshCache, o: Opts) -> Report {
        let mut clock = std::time::Instant::now();
        let time = self.time;
        let mut lap = |w: &str| {
            if time && clock.elapsed().as_micros() > 300 {
                eprintln!("{w} {:.1?}", clock.elapsed());
            }
            clock = std::time::Instant::now();
        };
        let loaded;
        let anim = match o.anim {
            Some(a) => a,
            None => {
                loaded = Anim::load(s, &mut cache.assets);
                &loaded
            }
        };
        lap("anim");
        let (v, frame) = self.view(s, anim, cache, o.frame);
        lap("view");
        let style = style(s, &v);
        let ig = ignores(s);
        let mut r = Report {
            style: style.clone(),
            frame,
            ..Default::default()
        };
        let mut cx = rules::Cx {
            v: &v,
            cache,
            facts: &mut self.facts,
            preview: o.preview,
            out: vec![],
        };
        for rule in RULES {
            if !rule.off_for(&style) {
                (rule.run)(&mut cx, rule);
                lap(rule.id);
            }
        }
        let mut out = std::mem::take(&mut cx.out);
        cx.cache.settle(s);
        let n = out.len();
        out.retain(|f| !ig.iter().any(|g| hides(g, f)));
        r.ignored = n - out.len();
        out.sort_by(|a, b| {
            b.gain
                .total_cmp(&a.gain)
                .then(a.rule.cmp(b.rule))
                .then(a.names.cmp(&b.names))
        });
        r.findings = out;
        r.photo = rules::photo(&v, &style);
        r.slow = rules::slow(&v);
        r
    }
}

impl Checker {
    /// How bright the scene is at `frame`, exposure included, in stops from a white surface at brightness 1. `None`:
    /// nothing in view gets light.
    ///
    /// ```
    /// let s = |p: u32| kiln_lang::parse(&format!("kiln 1\nscene s\nworld color=0,0,0\nmesh m plane size=4\nobj F mesh=m\nlight L area power={p} size=1 pos=0,0,3\ncam C pos=0,-4,3 rot=55,0,0\n")).unwrap();
    /// let mut c = kiln_check::Checker::default();
    /// let mut at = |p| {
    ///     let s = s(p);
    ///     let mut m = kiln_oracle::MeshCache::new(".");
    ///     let a = kiln_oracle::Anim::load(&s, &mut m.assets);
    ///     c.stops(&s, &mut m, &a, 0)
    /// };
    /// let (one, four) = (at(100).unwrap(), at(400).unwrap());
    /// assert!((four - one - 2.0).abs() < 1e-3);
    /// assert_eq!(at(0), None);
    /// ```
    pub fn stops(
        &mut self,
        s: &Scene,
        cache: &mut MeshCache,
        anim: &Anim,
        frame: i32,
    ) -> Option<f32> {
        let (v, _) = self.view(s, anim, cache, Some(frame));
        rules::stops(&v)
    }

    /// What the rules measured, for people tuning them: subject, light levels, most visible objects.
    pub fn look(&mut self, s: &Scene, cache: &mut MeshCache, frame: Option<i32>) -> String {
        let anim = Anim::load(s, &mut cache.assets);
        let (v, _) = self.view(s, &anim, cache, frame);
        let mut t = format!("world {:?} sky {:?}\n", v.world_level, v.sky);
        for l in &v.lamps {
            t += &format!(
                "lamp {} {:?} level {:.3} dir {:.2?} free {}\n",
                s.objects[l.i].name, l.kind, l.level, l.dir, l.free
            );
        }
        if let Some(b) = &v.subject {
            t += &format!("subject {:?} {:.2?}\n", v.names(&b.obs), b.bb);
        }
        let mut k: Vec<usize> = (0..v.obs.len()).filter(|&k| v.obs[k].seen > 0.0).collect();
        k.sort_by(|a, b| v.obs[*b].seen.total_cmp(&v.obs[*a].seen));
        for k in k.into_iter().take(12) {
            let o = &v.obs[k];
            t += &format!(
                "ob {} seen {:.3} dist {:.2} set {} moves {}\n",
                v.ob(k).name,
                o.seen,
                o.dist,
                v.is_set(k),
                o.moves
            );
        }
        t
    }

    fn view<'a>(
        &mut self,
        s: &'a Scene,
        anim: &'a Anim,
        cache: &mut MeshCache,
        frame: Option<i32>,
    ) -> (View<'a>, i32) {
        let t = &s.timeline;
        let frame = frame.unwrap_or(if anim.tracks.is_empty() {
            t.start
        } else {
            (t.start + t.end) / 2
        });
        let sky = match &s.world.hdri {
            Some(h) => {
                let path = cache.assets.path(h);
                let raw = self
                    .skies
                    .entry(h.clone())
                    .or_insert_with(|| sky::read(&path));
                raw.map(|k| sky::turned(k, s.world.rot[2]))
            }
            None => sky::around(s, &cache.assets),
        };
        (
            View::build(s, anim, cache, &mut self.boxes, sky, frame),
            frame,
        )
    }
}

/// [`Checker::check`] once, with assets next to `dir`.
pub fn check(s: &Scene, dir: impl Into<std::path::PathBuf>) -> Report {
    Checker::default().check(s, &mut MeshCache::new(dir), Opts::default())
}

/// The look the rules respect: `extra style` (library looks), else `extra look`, else what the scene shows (toon
/// materials or outlines: `toon`; nothing but unlit, emissive or glass surfaces in view: `flat`), else `realistic`.
fn style(s: &Scene, v: &View) -> String {
    for k in [STYLE_KEY, "look"] {
        if let Some(x) = s.extras.get(k).and_then(|x| x.as_str()) {
            if k == STYLE_KEY || x.eq_ignore_ascii_case("toon") {
                return x.to_ascii_lowercase();
            }
        }
    }
    let toon = s.materials.iter().any(|m| m.toon.is_some())
        || s.objects
            .iter()
            .any(|o| matches!(&o.kind, kiln_ir::ObjKind::Mesh(m) if m.outline.is_some()));
    if toon {
        return "toon".into();
    }
    let (mut lit, mut own) = (0.0, 0.0);
    for (m, (seen, _)) in s.materials.iter().zip(v.mat_use()) {
        if m.unlit || rules::glows(m) {
            own += seen;
        } else {
            lit += seen;
        }
    }
    if own > 0.0 && lit < 0.1 * own {
        "flat"
    } else {
        "realistic"
    }
    .into()
}

/// The scene's ignore list: rule ids, or `rule:Object` for one object.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nextra check_ignore \"facets,floats:Kite\"\n").unwrap();
/// assert_eq!(kiln_check::ignores(&s), ["facets", "floats:Kite"]);
/// ```
pub fn ignores(s: &Scene) -> Vec<String> {
    s.extras
        .get(IGNORE_KEY)
        .and_then(|x| x.as_str())
        .map(|x| {
            x.split(',')
                .map(|w| w.trim().to_string())
                .filter(|w| !w.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn hides(g: &str, f: &Finding) -> bool {
    match g.split_once(':') {
        Some((r, n)) => r == f.rule && f.names.iter().any(|x| x == n),
        None => g == f.rule,
    }
}

/// The edit line that adds `picks` (finding numbers, rule ids or `rule:Object`) to the scene's ignore list; an empty
/// pick list clears it.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nextra check_ignore \"facets\"\n").unwrap();
/// let l = kiln_check::ignore_line(&s, &kiln_check::Report::default(), "no-blur").unwrap();
/// assert_eq!(l, "extra check_ignore \"facets,no-blur\"");
/// assert!(kiln_check::ignore_line(&s, &kiln_check::Report::default(), "nope").is_err());
/// ```
pub fn ignore_line(s: &Scene, r: &Report, picks: &str) -> Result<String, String> {
    let mut all = ignores(s);
    if picks.trim().is_empty() || picks.trim() == "none" {
        all.clear();
    }
    for w in picks
        .split(',')
        .map(str::trim)
        .filter(|w| !w.is_empty() && *w != "none")
    {
        let id = match w.parse::<usize>() {
            Ok(n) => {
                let f = r
                    .findings
                    .get(n.wrapping_sub(1))
                    .ok_or(format!("no finding {n}"))?;
                f.key()
            }
            Err(_) => {
                let rule = w.split(':').next().unwrap_or(w);
                if !RULES.iter().any(|x| x.id == rule) {
                    let ids: Vec<&str> = RULES.iter().map(|x| x.id).collect();
                    return Err(format!("no rule '{rule}'; rules: {}", ids.join(" ")));
                }
                w.to_string()
            }
        };
        if !all.contains(&id) {
            all.push(id);
        }
    }
    Ok(format!("extra {IGNORE_KEY} \"{}\"", all.join(",")))
}

/// The findings `picks` names: `all` (those that change only small numbers, [`Finding::does`]), numbers (`2,5`) or rule
/// ids.
///
/// ```
/// assert!(kiln_check::pick(&kiln_check::Report::default(), "3").is_err());
/// ```
pub fn pick<'a>(r: &'a Report, picks: &str) -> Result<Vec<&'a Finding>, String> {
    if picks.trim() == "all" {
        return Ok(r.findings.iter().filter(|f| f.does().is_none()).collect());
    }
    let mut out: Vec<&Finding> = vec![];
    for w in picks.split(',').map(str::trim).filter(|w| !w.is_empty()) {
        let hit: Vec<&Finding> = match w.parse::<usize>() {
            Ok(n) => r.findings.get(n.wrapping_sub(1)).into_iter().collect(),
            Err(_) => r
                .findings
                .iter()
                .filter(|f| f.rule == w || f.key() == w)
                .collect(),
        };
        if hit.is_empty() {
            return Err(format!(
                "no finding '{w}' (1..{} or a rule id from the list)",
                r.findings.len()
            ));
        }
        for f in hit {
            if !out.contains(&f) {
                out.push(f);
            }
        }
    }
    Ok(out)
}

/// All lines of `fs`, each once. Two findings may both add to one material's surface program: those lines become one.
///
/// ```
/// let f = |fix: &str| kiln_check::Finding { rule: "flat-rough", names: vec![], why: String::new(), fix: vec![fix.into()], gain: 1.0, swap: false };
/// let (a, b) = (f(r#"mat M x={"jolteon_shader":"rough=0.2"}"#), f(r#"mat M x={"jolteon_shader":"base=base*0.5"}"#));
/// assert_eq!(kiln_check::lines(&[&a, &b, &a]), [r#"mat M x={"jolteon_shader":"rough=0.2;base=base*0.5"}"#]);
/// ```
pub fn lines(fs: &[&Finding]) -> Vec<String> {
    merge(fs).0
}

/// [`lines`], and the findings left out whole because an earlier one changes the same thing in another way: two fixes
/// for one track, two powers for one lamp, a surface program longer than the renderer takes. Fixed one after the other
/// both can count.
///
/// ```
/// let f = |fix: &str| kiln_check::Finding { rule: "no-key", names: vec![], why: String::new(), fix: vec![fix.into()], gain: 1.0, swap: false };
/// let fs = ["light Key power=5 temp=4500", "light Key power=9", "light Key rot=5,0,0", "rm Pot", "obj Pot pos+=0,0,1"].map(f);
/// let (lines, left) = kiln_check::merge(&fs.iter().collect::<Vec<_>>());
/// assert_eq!(lines, ["light Key power=5 temp=4500", "light Key rot=5,0,0", "rm Pot"]);
/// assert_eq!(left, [&fs[1], &fs[4]]);
/// ```
pub fn merge<'a>(fs: &[&'a Finding]) -> (Vec<String>, Vec<&'a Finding>) {
    let mut out: Vec<String> = vec![];
    // what is written so far, `light Key` + `power` -> value, and what is gone
    let mut set: HashMap<(String, String), String> = HashMap::new();
    let mut gone: Vec<String> = vec![];
    let mut left = vec![];
    'next: for f in fs {
        let mut new = out.clone();
        let mut mine = vec![];
        for l in &f.fix {
            if out.contains(l) {
                continue;
            }
            let (about, name, kv) = parts(l);
            if name.is_some_and(|n| gone.contains(&n)) {
                left.push(*f);
                continue 'next;
            }
            for (k, x) in kv {
                let at = (about.clone(), k.trim_end_matches('+').to_string());
                let clash = set.get(&at).is_some_and(|old| {
                    // steps add up, and programs are joined below
                    *old != x && !(k.ends_with('+') && old.starts_with('+')) && k != "x"
                });
                if clash {
                    left.push(*f);
                    continue 'next;
                }
                let x = if k.ends_with('+') { format!("+{x}") } else { x };
                mine.push((at, x));
            }
            let two = |o: &String| {
                about.starts_with("mat ")
                    && o.contains(" x=")
                    && l.contains(" x=")
                    && parts(o).0 == about
            };
            // (a finding's own second line for a material is its last word)
            match out.iter().position(two) {
                Some(i) => match join_shaders(&new[i], l) {
                    Some(j) => new[i] = j,
                    None => {
                        left.push(*f);
                        continue 'next;
                    }
                },
                None => new.push(l.clone()),
            }
        }
        for l in &f.fix {
            if l.starts_with("rm ") {
                let t = kiln_lang::edit::tokens(l);
                gone.extend(t[1..].iter().map(|t| kiln_lang::edit::unquote(&t.text)));
            }
        }
        set.extend(mine);
        out = new;
    }
    (out, left)
}

/// What a line is about (`light Key`, `track Move Ball.pos`, `world`), the object it names, and its keys with their
/// values. A track is written whole: its keys are one value.
fn parts(l: &str) -> (String, Option<String>, Vec<(String, String)>) {
    use kiln_lang::edit::{split_kv, tokens, unquote};
    let t: Vec<String> = tokens(l).into_iter().map(|t| t.text).collect();
    let plain = t.iter().take_while(|x| split_kv(x).is_none()).count();
    let name = t.get(1).filter(|_| plain > 1).map(|x| unquote(x));
    match t.first().map(String::as_str) {
        Some("track") if t.len() > 3 => {
            let ob = unquote(&t[2]);
            let ob = ob.rsplit_once('.').map(|x| x.0.to_string());
            (
                t[..3].join(" "),
                ob,
                vec![("keys".into(), t[3..].join(" "))],
            )
        }
        // a new thing clashes with nothing but itself
        Some("rm" | "add") => (l.into(), None, vec![]),
        _ => {
            let kv = t
                .iter()
                .filter_map(|x| x.split_once('='))
                .map(|(k, x)| (k.to_string(), x.to_string()))
                .collect();
            (t[..plain.min(2)].join(" "), name, kv)
        }
    }
}

/// One line for two surface programs of the same material.
fn join_shaders(a: &str, b: &str) -> Option<String> {
    let (ha, xa) = a.split_once(" x=")?;
    let (hb, xb) = b.split_once(" x=")?;
    if ha != hb || !ha.starts_with("mat ") {
        return None;
    }
    let mut va: serde_json::Value = serde_json::from_str(xa).ok()?;
    let vb: serde_json::Value = serde_json::from_str(xb).ok()?;
    let mut prog: Vec<&str> = va["jolteon_shader"].as_str()?.split(';').collect();
    for st in vb["jolteon_shader"].as_str()?.split(';') {
        if !prog.contains(&st) {
            prog.push(st);
        }
    }
    let prog = prog.join(";");
    jolteon_ir::shader::compile(&prog).ok()?;
    va["jolteon_shader"] = prog.into();
    Some(format!("{ha} x={va}"))
}

/// Tokens (o200k) of `t`, estimated: a word counts one per 7 letters, a number one per 3 digits, any other mark one.
/// Within about 10 % of the real count on answers of this crate, and never far below (tests).
///
/// ```
/// assert_eq!(kiln_check::tokens("light Key pos=1.25,-3,2"), 12);
/// ```
pub fn tokens(t: &str) -> usize {
    let mut n = 0;
    let b: Vec<char> = t.chars().collect();
    let mut i = 0;
    while i < b.len() {
        let kind = |c: char| {
            if c.is_alphabetic() {
                0
            } else if c.is_ascii_digit() {
                1
            } else {
                2
            }
        };
        let k = kind(b[i]);
        let a = i;
        while i < b.len() && kind(b[i]) == k && k != 2 {
            i += 1;
        }
        n += match k {
            0 => (i - a).div_ceil(7),
            1 => (i - a).div_ceil(3),
            _ => {
                i += 1;
                // a space before a word is part of the word
                (b[a] != ' ') as usize
            }
        };
    }
    n
}

/// Longest fix line shown in full.
const LINE_MAX: usize = 96;
/// The same for lines with a surface program (30 tokens each otherwise; `fix=` applies the whole line).
const PROGRAM_MAX: usize = 58;

impl Report {
    /// The answer an agent reads: numbered findings with their reason and fix line, best gain first.
    ///
    /// ```
    /// let r = kiln_check::Report { style: "toon".into(), frame: 12, ..Default::default() };
    /// assert_eq!(r.text(), "realism: nothing found (toon rules, f12)");
    /// ```
    pub fn text(&self) -> String {
        self.listing().0
    }

    /// How many findings [`Report::text`] shows (`fix=all` means these).
    ///
    /// ```
    /// assert_eq!(kiln_check::Report::default().listed(), 0);
    /// ```
    pub fn listed(&self) -> usize {
        self.listing().1
    }

    fn listing(&self) -> (String, usize) {
        let hid = if self.ignored > 0 {
            format!(", {} ignored", self.ignored)
        } else {
            String::new()
        };
        let photo: String = self.photo.iter().chain(&self.slow).map(|p| format!("\n+ {}", p.1)).collect();
        if self.findings.is_empty() {
            let t = format!(
                "realism: nothing found ({} rules, f{}{hid}){photo}",
                self.style, self.frame
            );
            return (t, 0);
        }
        let n = self.findings.len();
        let mut t = format!(
            "realism f{}: {n} found{hid}, best gain first. edit fix=1,2 applies, fix=all only small numbers, ignore=1 keeps",
            self.frame
        );
        let named = |i: usize, f: &Finding| {
            let mut l = format!("\n{} {}", i + 1, f.rule);
            if let Some(x) = f.names.first() {
                l += &format!(" {x}");
                if f.names.len() > 1 {
                    l += &format!(" +{}", f.names.len() - 1);
                }
            }
            if f.swap {
                l += " (swap)";
            }
            l
        };
        // the first ones with reason and line, the rest by name: `fix=` takes every number
        let list: Vec<&Finding> = self.findings.iter().take(MAX_LISTED).collect();
        let short: Vec<usize> = list
            .iter()
            .enumerate()
            .map(|(i, f)| tokens(&named(i, f)))
            .collect();
        let (mut listed, mut used, mut full) = (0, tokens(&t) + tokens(&photo) + 12, true);
        for (i, f) in list.iter().enumerate() {
            let head = named(i, f);
            let mut l = format!("{head}: {}", f.why);
            if let Some(x) = f.fix.first() {
                let max = if x.contains("jolteon_shader") || x.contains(" { ") {
                    PROGRAM_MAX
                } else {
                    LINE_MAX
                };
                let cut: String = x.chars().take(max).collect();
                l += &format!("\n  {cut}{}", if cut.len() < x.len() { "…" } else { "" });
                if f.fix.len() > 1 && !f.swap {
                    l += &format!(" (+{} lines)", f.fix.len() - 1);
                }
            }
            let rest: usize = short[i + 1..].iter().sum();
            full &= used + tokens(&l) + rest <= MAX_TOKENS || i == 0;
            let l = if full { l } else { head };
            if used + tokens(&l) > MAX_TOKENS {
                break;
            }
            used += tokens(&l);
            t += &l;
            listed += 1;
        }
        if listed < n {
            t += &format!("\n+{} more, less visible", n - listed);
        }
        t += &photo;
        (t, listed)
    }
}

/// `s` with edit `lines` applied: a line about something that exists changes only the keys it names, a new name adds
/// it. The same meaning as `edit` in kiln-mcp for the statements fixes use.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh b cube\nobj A mesh=b pos=0,0,1\n").unwrap();
/// let t = kiln_check::apply(&s, &["obj A pos+=0,0,-0.5".into(), "render shutter=0.5".into()]).unwrap();
/// assert_eq!((t.objects[0].xf.pos[2], t.render.shutter), (0.5, 0.5));
/// assert!(kiln_check::apply(&s, &["obj A nope=1".into()]).is_err());
/// ```
pub fn apply(s: &Scene, lines: &[String]) -> Result<Scene, String> {
    use kiln_lang::edit::{keyword, patch_line, split_kv, tokens, unquote};
    let key = |l: &str| -> Option<(String, String)> {
        let t = tokens(l);
        let kw = keyword(&t.first()?.text)?;
        let arg = |i: usize| {
            t.get(i)
                .filter(|x| split_kv(&x.text).is_none())
                .map(|x| unquote(&x.text))
        };
        Some(match kw {
            "obj" | "light" | "cam" => ("obj".into(), arg(1)?),
            "track" => ("track".into(), format!("{} {}", arg(1)?, arg(2)?)),
            "mat" | "mesh" | "ramp" | "clip" | "extra" | "comp" | "tex" | "shot" | "skin" => {
                (kw.into(), arg(1)?)
            }
            "geo" => ("geo".into(), arg(1)?),
            k => (k.into(), String::new()),
        })
    };
    let mut text: Vec<String> = kiln_lang::print(s).lines().map(str::to_string).collect();
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    for (i, l) in text.iter().enumerate() {
        if let Some(k) = key(l) {
            at.entry(k).or_insert(i);
        }
    }
    for l in lines {
        if let Some(gone) = l.strip_prefix("rm ") {
            for w in tokens(gone) {
                let k = ("obj".to_string(), unquote(&w.text));
                let i = at.remove(&k).ok_or(format!("rm: no '{}'", k.1))?;
                text[i].clear();
            }
            continue;
        }
        let k = key(l);
        match k.as_ref().and_then(|k| at.get(k)) {
            // whole statements: their words after the name have no key
            Some(&i)
                if matches!(
                    k.as_ref().map(|k| k.0.as_str()),
                    Some("track" | "extra" | "comp" | "geo" | "ramp")
                ) =>
            {
                text[i] = l.clone()
            }
            Some(&i) => text[i] = patch_line(&text[i], l)?,
            None => {
                text.push(l.clone());
                if let Some(k) = k {
                    at.insert(k, text.len() - 1);
                }
            }
        }
    }
    kiln_lang::parse(&text.join("\n"))
        .map_err(|e| e.first().map(|e| e.to_string()).unwrap_or_default())
}

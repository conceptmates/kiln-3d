//! The rules: what they are called, when they are off, and what they share.
mod finish;
mod light;
mod motion;
mod shape;
mod surface;
mod things;

pub use light::{own_exposure, stops};

use crate::view::{lum, View};
use crate::Finding;
use kiln_ir::{Engine, Material, MeshSrc, Mode, Object, Prim, TexSlot};
use kiln_oracle::bvh::V3;
use kiln_oracle::{Exposure, MeshCache};
use std::collections::HashMap;

/// One rule.
pub struct Rule {
    /// Name, as answers and ignore lists use it.
    pub id: &'static str,
    /// What it looks for.
    pub what: &'static str,
    /// Gain of a fix when the thing fills the frame, 0..100.
    pub gain: f32,
    /// Looks it is off for: group names of [`GROUPS`] or style names.
    pub off: &'static [&'static str],
    pub(crate) run: fn(&mut Cx, &Rule),
}

/// Looks by group. A style that is in no group gets every rule.
pub const GROUPS: &[(&str, &[&str])] = &[
    // no light transport to judge: flat colour, lines, paper, print
    (
        "graphic",
        &["flat", "diagram", "blueprint", "paper", "halftone"],
    ),
    ("toon", &["toon"]),
    ("clay", &["clay"]),
    // dark and coloured on purpose
    ("night", &["neon", "night"]),
    // soft light on purpose
    ("soft", &["misty", "overcast"]),
    // one hard lamp on purpose
    ("shadow", &["shadow"]),
];

impl Rule {
    /// Is the rule off for a look?
    ///
    /// ```
    /// let r = kiln_check::RULES.iter().find(|r| r.id == "flat-rough").unwrap();
    /// assert!(r.off_for("toon") && r.off_for("blueprint") && !r.off_for("realistic"));
    /// ```
    pub fn off_for(&self, style: &str) -> bool {
        let group = GROUPS
            .iter()
            .find(|g| g.1.contains(&style))
            .map(|g| g.0)
            .unwrap_or(style);
        self.off.iter().any(|x| *x == group || *x == style)
    }
}

macro_rules! rules {
    ($($id:literal $gain:literal [$($off:literal)*] $run:path, $what:literal;)*) => {
        /// Every rule, in the order they run.
        pub const RULES: &[Rule] = &[$(Rule { id: $id, what: $what, gain: $gain, off: &[$($off),*], run: $run }),*];
    };
}

rules! {
    "flat-light" 100.0 ["graphic" "soft"] light::flat, "the world lights everything equally, no main light";
    "light-level" 90.0 ["graphic" "night"] light::level, "lamp power does not fit the scene's size";
    "key-axis" 70.0 ["graphic"] light::axis, "the main light sits at the camera and hides all form";
    "no-key" 60.0 ["graphic" "night"] light::no_key, "several equal lights from different sides";
    "weak-sun" 65.0 ["graphic" "toon" "clay" "soft" "night"] light::weak_sun, "a sun hardly brighter than the sky";
    "sun-vs-sky" 55.0 ["graphic" "toon"] light::sky_sun, "the sun lamp and the sun in the HDRI disagree";
    "two-suns" 50.0 ["graphic"] light::two_suns, "two suns cast two shadows";
    "dead-lamp" 40.0 ["graphic" "toon" "clay"] light::dead_lamp, "a glowing lamp lights nothing around it";
    "buried-lamp" 60.0 ["graphic" "toon" "clay"] light::buried, "a lamp inside its own pole or housing";
    "hard-shadow" 30.0 ["graphic" "toon" "shadow"] light::hard, "a point-sized source: razor-sharp shadows";
    "one-colour" 30.0 ["graphic" "toon" "clay" "shadow"] light::one_colour, "all light has one neutral colour";
    "focus-miss" 65.0 [] finish::focus, "the subject is out of focus";
    "clipped" 60.0 ["graphic"] finish::clipped, "highlights or shadows are lost in the last preview";
    "miniature" 50.0 ["graphic"] finish::miniature, "a shallow focus makes a landscape look like a model";
    "no-blur" 40.0 ["graphic" "toon"] finish::no_blur, "fast motion without motion blur";
    "strong-finish" 35.0 ["graphic" "toon"] finish::strong, "bloom, vignette, grain or fringing you notice first";
    "long-blur" 30.0 [] finish::long_blur, "a shutter longer than a real camera's";
    "tex-scale" 45.0 ["graphic"] surface::tex_scale, "a texture stretched over a large surface";
    "same-stone" 40.0 ["graphic" "toon" "clay"] surface::same_stone, "one odd stone of a photo comes back in every copy";
    "simple-object" 95.0 ["graphic" "toon" "clay"] things::simple_object, "a big thing built from a few plain shapes";
    "bare-material" 75.0 ["graphic" "toon" "clay"] things::bare_material, "leather, wood, cloth or glaze by name, one flat value by content";
    "dark-leaves" 45.0 ["graphic" "toon" "clay"] surface::leaves, "leaves that let no light through";
    "hard-skin" 50.0 ["graphic" "toon" "clay"] surface::hard_skin, "skin, wax or milk that light does not enter";
    "flat-rough" 40.0 ["graphic" "toon" "clay"] surface::flat_rough, "one roughness number over a whole surface";
    "flat-colour" 45.0 ["graphic" "toon" "clay"] surface::flat_colour, "ground, stone, wood or wool in exactly one colour";
    "same-colour" 35.0 ["graphic" "toon" "clay"] surface::same_colour, "natural copies in exactly one colour";
    "pure-colour" 35.0 ["graphic" "toon" "clay"] surface::pure, "pure black or white: nothing real is";
    "half-metal" 25.0 ["graphic" "toon" "clay"] surface::half_metal, "neither metal nor not";
    "ink-covers" 95.0 [] shape::ink, "an outline ink that hides the object it should outline";
    "floats" 60.0 ["graphic"] shape::contact, "objects that hover or sink";
    "clones" 50.0 ["graphic"] shape::clones, "natural copies with one turn and size";
    "razor-edge" 45.0 ["graphic" "toon"] shape::razor, "perfectly sharp edges near the camera";
    "facets" 45.0 ["graphic"] shape::facets, "a round outline you can count the corners of";
    "even-spacing" 40.0 ["graphic"] shape::spacing, "natural things in a perfect grid";
    "speed-jump" 45.0 [] motion::jump, "one frame far off the path";
    "in-sync" 35.0 ["graphic"] motion::in_sync, "chained parts all moving at once";
    "linear-keys" 35.0 ["graphic"] motion::linear, "motion that starts, turns and stops without easing";
}

/// See [`Report::photo`](crate::Report::photo).
pub fn photo(v: &View, style: &str) -> Option<(String, String)> {
    let like = RULES.iter().find(|r| r.id == "bare-material")?;
    (!like.off_for(style)).then(|| surface::photo(v)).flatten()
}

/// See [`Report::slow`](crate::Report::slow).
pub fn slow(v: &View) -> Option<(String, String)> {
    let [w, h] = v.s.render.res.map(|x| x as f32);
    let per = |i: usize| {
        let (o, tris) = (&v.obs[v.geo_ob[i]], v.tris[i]);
        // the half that faces the camera
        (tris > 1_000_000 && o.seen >= 0.2).then_some(tris as f32 / 2.0 / (o.seen * w * h))
    };
    let all = (0..v.tris.len()).filter_map(|i| Some((per(i)?, i)));
    let (per, i) = all.filter(|x| x.0 >= 2.0).max_by(|a, b| a.0.total_cmp(&b.0))?;
    let name = v.ob(v.geo_ob[i]).name.clone();
    let line = format!(
        "slow: {name} has {} million triangles, {} for each pixel it takes: a third of them looks the same and renders faster",
        n(v.tris[i] as f32 / 1e6),
        n(per.round()),
    );
    Some((name, line))
}

/// Mesh facts worth keeping between checks.
#[derive(Default)]
pub struct Facts {
    /// Mesh source -> length share of hard convex edges, and points on them.
    hard: HashMap<String, (f32, std::sync::Arc<[V3]>)>,
    /// Picture file -> the one spot whose colour is far off the rest, if it has one: its area share, more colourful or not.
    spot: HashMap<std::path::PathBuf, Option<(f32, bool)>>,
}

/// What a rule works with.
pub struct Cx<'a, 'v> {
    pub v: &'a View<'v>,
    pub cache: &'a mut MeshCache,
    pub facts: &'a mut Facts,
    pub preview: Option<&'a Exposure>,
    pub out: Vec<Finding>,
}

impl Cx<'_, '_> {
    /// Report; `share` (0..1) is how much of the picture the fix changes.
    fn hit(&mut self, r: &Rule, share: f32, names: Vec<String>, why: String, fix: Vec<String>) {
        let gain = r.gain * (0.5 + 0.5 * share.clamp(0.0, 1.0));
        self.out.push(Finding {
            rule: r.id,
            names,
            why,
            fix,
            gain,
            swap: false,
        });
    }

    fn fired(&self, id: &str) -> bool {
        self.out.iter().any(|f| f.rule == id)
    }
}

/// Does the material give off visible light of its own?
pub fn glows(m: &Material) -> bool {
    lum(m.emit) * m.emit_strength >= 0.9
}

/// `name` as `.kiln` writes it.
pub fn q(name: &str) -> String {
    let mut c = name.chars();
    let plain = matches!(c.next(), Some(x) if x.is_ascii_alphabetic() || x == '_')
        && c.all(|x| x.is_ascii_alphanumeric() || matches!(x, '_' | '.' | '-'));
    if plain {
        name.into()
    } else {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// A number with three significant digits.
pub fn n(x: f32) -> String {
    let x = x as f64;
    if x == 0.0 || !x.is_finite() {
        return "0".into();
    }
    let k = 10f64.powi(2 - x.abs().log10().floor() as i32);
    kiln_lang::edit::short((x * k).round() / k)
}

pub fn n3(v: V3) -> String {
    // positions to the millimetre
    v.map(|x| kiln_lang::edit::short((x as f64 * 1e3).round() / 1e3))
        .join(",")
}

pub fn pct(x: f32) -> String {
    format!("{:.0}%", x * 100.0)
}

/// The lower-case words of a name: `PineTree.003` is `pine` and `tree`.
pub fn words(name: &str) -> Vec<String> {
    let mut words: Vec<String> = vec![String::new()];
    let mut low = false;
    for c in name.chars() {
        if !c.is_alphabetic() {
            words.push(String::new());
            low = false;
            continue;
        }
        if c.is_uppercase() && low {
            words.push(String::new());
        }
        low = c.is_lowercase();
        words
            .last_mut()
            .expect("never empty")
            .extend(c.to_lowercase());
    }
    words.retain(|w| !w.is_empty());
    words
}

/// Is any word of `list` a word of `name`, plural or not?
pub fn says(name: &str, list: &[&str]) -> bool {
    words(name).iter().any(|w| {
        list.iter().any(|l| {
            let w = w.strip_suffix('s').unwrap_or(w);
            w == l.strip_suffix('s').unwrap_or(l) || w.strip_suffix('e') == Some(*l)
        })
    })
}

/// Stuff that is never one even colour. Paint, plastic and lacquer are, so walls and furniture are not in it.
pub const UNEVEN: &[&str] = &[
    "ground",
    "soil",
    "dirt",
    "earth",
    "mud",
    "sand",
    "beach",
    "dune",
    "desert",
    "gravel",
    "grass",
    "lawn",
    "meadow",
    "field",
    "moss",
    "rock",
    "stone",
    "boulder",
    "cliff",
    "concrete",
    "asphalt",
    "road",
    "street",
    "pavement",
    "sidewalk",
    "cobble",
    "brick",
    "rug",
    "carpet",
    "wool",
    "wood",
    "oak",
    "pine",
    "walnut",
    "plank",
    "bark",
    "trunk",
    "leather",
    "rust",
    "clay",
    "terracotta",
    "snow",
    "hill",
    "terrain",
    "mountain",
    "path",
    "cork",
    "linen",
    "felt",
    "floor",
    "foliage",
    "canopy",
    "treetop",
    "crown",
    "hedge",
    "bush",
];

/// Things nature or hands make, no two alike.
pub const NATURAL: &[&str] = &[
    "tree", "treetop", "crown", "canopy", "foliage", "hedge", "pine", "oak", "birch", "palm", "spruce", "trunk", "bush", "shrub", "rock", "stone",
    "boulder", "pebble", "cobble", "grass", "blade", "tuft", "leaf", "leaves", "plant", "flower",
    "petal", "fern", "reed", "cactus", "mushroom", "fruit", "apple", "orange", "lemon", "potato",
    "pumpkin", "log", "stick", "branch", "twig", "coral", "shell", "crate", "plank", "book",
    "cloud", "sheep", "cow", "bird", "fish", "person", "people", "coin", "candy", "cookie",
    "bread", "brick", "gravel", "nut", "berry", "bean", "acorn", "cushion", "pillow", "paper",
    "leafs",
];

impl View<'_> {
    /// Do `mat x={"jolteon_shader": …}` lines show in this scene's render mode?
    pub fn native(&self) -> bool {
        self.s.render.mode != Mode::Blender
    }

    /// Is light followed off surfaces (path tracing)?
    pub fn traced_light(&self) -> bool {
        match self.s.render.mode {
            Mode::Pt => true,
            Mode::Fast => false,
            Mode::Blender => self.s.render.engine == Engine::Cycles,
        }
    }

    pub fn prim(&self, k: usize) -> Option<&Prim> {
        match &self.s.meshes[self.obs[k].mesh].src {
            MeshSrc::Prim(p) => Some(p),
            _ => None,
        }
    }
}

/// Does the material have a map in this slot?
pub fn has(m: &Material, slot: TexSlot) -> bool {
    m.tex.iter().any(|t| t.slot == slot)
}

/// The surface program of a material, if any.
pub fn shader(m: &Material) -> Option<&str> {
    m.extras.get("jolteon_shader").and_then(|x| x.as_str())
}

/// Does the surface program of a material set `what` (`base`, `rough`, ..)?
pub fn sets(m: &Material, what: &str) -> bool {
    shader(m).is_some_and(|p| {
        p.split(';')
            .any(|s| s.split_once('=').is_some_and(|(n, _)| n.trim() == what))
    })
}

/// Colour that varies by a fifth in patches of 220 and 14 pixels where `px` pixels show a metre.
pub fn mottled(px: f32) -> String {
    let (a, b) = sizes(px);
    format!("base=base*(0.8+0.22*noise(pos*{a})+0.18*noise(pos*{b}))")
}

fn sizes(px: f32) -> (String, String) {
    (
        n((px / 220.0).clamp(0.01, 40.0)),
        n((px / 14.0).clamp(0.05, 400.0)),
    )
}

/// [`mottled`] as a line of the material editor, in the thing's own space: it moves with it.
pub fn mottled_on(m: &Material, px: f32) -> String {
    let (a, b) = sizes(px);
    format!(
        "mat {} {{ base = base*(0.8 + 0.22*noise(obj, {a}) + 0.18*noise(obj, {b})) }}",
        q(&m.name)
    )
}

/// The line that adds `stmt` to a material's surface program and keeps its other extras. `None`: the program would get
/// longer than the renderer takes, and the scene would no longer load.
pub fn shader_line(m: &Material, stmt: &str) -> Option<String> {
    let mut x: serde_json::Map<String, serde_json::Value> = m
        .extras
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let prog = match shader(m) {
        Some(p) if !p.trim().is_empty() => format!("{};{stmt}", p.trim().trim_end_matches(';')),
        _ => stmt.to_string(),
    };
    jolteon_ir::shader::compile(&prog).ok()?;
    x.insert("jolteon_shader".into(), prog.into());
    Some(format!(
        "mat {} x={}",
        q(&m.name),
        serde_json::Value::Object(x)
    ))
}

/// `base=` for a material in another colour, its opacity as it is.
pub fn base(m: &Material, c: V3) -> String {
    match m.base[3] {
        a if a < 1.0 => format!("base={},{}", n3(c), n(a)),
        _ => format!("base={}", n3(c)),
    }
}

/// Names of what a studio puts behind a thing: pure white or black on purpose.
pub const BEHIND: &[&str] = &[
    "sweep",
    "backdrop",
    "background",
    "cyclorama",
    "cyc",
    "void",
    "seamless",
    "infinity",
    "limbo",
];

/// Is the thing a backdrop: by its name or its material's, or as the plain surface that is most of the picture?
pub fn behind(v: &View, k: usize) -> bool {
    let o = &v.obs[k];
    says(&v.ob(k).name, BEHIND)
        || o.mats.iter().any(|&m| says(&v.s.materials[m].name, BEHIND))
        || (v.is_set(k) && o.seen > 0.6)
}

/// Pure white or pure black.
pub fn pure_of(m: &Material) -> Option<bool> {
    let c = &m.base[..3];
    match (c.iter().all(|x| *x < 0.006), c.iter().all(|x| *x > 0.92)) {
        (true, _) => Some(false),
        (_, true) => Some(true),
        _ => None,
    }
}

/// A product picture: a thing in front of a pure white or black backdrop. Its light stays neutral, its backdrop pure.
pub fn studio(v: &View) -> bool {
    let pure = |k: usize| {
        v.obs[k]
            .mats
            .iter()
            .any(|&m| pure_of(&v.s.materials[m]).is_some())
    };
    (0..v.obs.len()).any(|k| v.obs[k].seen > 0.2 && pure(k) && behind(v, k))
}

/// Materials the surface rules judge: lit, opaque, not a light, not described by a graph.
pub fn plain(m: &Material) -> bool {
    !m.unlit
        && m.graph.is_none()
        && m.toon.is_none()
        && m.transmission < 0.5
        && !glows(m)
        && m.base[3] > 0.5
}

/// The object as the edit lines name it, for `keyword`.
pub fn who(o: &Object) -> String {
    q(&o.name)
}

/// Round to a step that reads well.
pub fn degs(x: f32) -> String {
    kiln_lang::edit::short((x as f64).round())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_numbers_and_names() {
        assert!(
            says("PineTree.003", &["tree"])
                && says("rocks_12", &["rock"])
                && says("Leaves", &["leaves"])
        );
        assert!(!says("Street", &["tree"]) && !says("BookshelfFrame", &["book"]));
        assert_eq!(
            [n(1234.6), n(0.012345), n(3.0), n(-0.5), n(0.0)],
            ["1230", "0.0123", "3", "-0.5", "0"]
        );
        assert_eq!(
            [q("Key"), q("Cube 1"), q("3d")],
            ["Key", "\"Cube 1\"", "\"3d\""]
        );
    }

    #[test]
    fn rule_ids_are_unique_and_described() {
        for (i, r) in RULES.iter().enumerate() {
            assert!(!r.what.is_empty() && r.gain > 0.0);
            assert!(RULES[..i].iter().all(|x| x.id != r.id), "{}", r.id);
        }
    }
}

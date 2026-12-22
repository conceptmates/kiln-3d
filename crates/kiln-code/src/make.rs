//! What a `build` block's calls become. Shapes, copies, meshes from arrays and keys are made here directly; every
//! other call is written as a `.kiln` line and read by the normal parser, so it has the same names and checks.
use crate::check::{near, Env, Shape, Site, Want};
use crate::mesh;
use crate::run::{num_text, Made, Val};
use kiln_ir::code::CodeError;
use kiln_ir::*;
use kiln_lang::code::{keys, prim_keys, statement, takes, Takes};
use std::collections::{BTreeMap, HashMap, HashSet};

type R<T> = Result<T, CodeError>;

fn bad<X>(at: usize, m: impl Into<String>, h: impl Into<String>) -> R<X> {
    Err(CodeError::new(at, m, h))
}

/// Name, primitive, keys and values.
pub(crate) type Preset = (&'static str, &'static str, &'static [(&'static str, f64)]);

/// Shape calls: name, primitive, and finer defaults than Blender's.
const SHAPES: &[Preset] = &[
    ("box", "cube", &[("size", 1.0)]),
    ("cube", "cube", &[("size", 1.0)]),
    ("plane", "plane", &[("size", 1.0)]),
    (
        "sphere",
        "sphere",
        &[("r", 0.5), ("seg", 64.0), ("rings", 32.0)],
    ),
    ("ico", "ico", &[("r", 0.5), ("subdiv", 1.0)]),
    (
        "cylinder",
        "cylinder",
        &[("r", 0.5), ("depth", 1.0), ("verts", 64.0)],
    ),
    (
        "cone",
        "cone",
        &[("r1", 0.5), ("depth", 1.0), ("verts", 64.0)],
    ),
    (
        "torus",
        "torus",
        &[("r", 0.5), ("minor", 0.15), ("seg", 96.0), ("rings", 32.0)],
    ),
    ("star", "star", &[("r", 0.5), ("inner", 0.2)]),
    ("poly", "poly", &[("r", 0.5)]),
    ("rrect", "rrect", &[("w", 1.0), ("h", 1.0), ("round", 0.1)]),
];
const ARRAYS: &[&str] = &[
    "verts", "faces", "uvs", "normals", "colors", "slots", "smooth",
];
const ANIM: &[(&str, Prop)] = &[
    ("pos", Prop::Pos),
    ("rot", Prop::Rot),
    ("scale", Prop::Scale),
    ("power", Prop::Power),
    ("color", Prop::Color),
    ("lens", Prop::Lens),
    ("fstop", Prop::Fstop),
    ("focus", Prop::Focus),
    ("visible", Prop::Vis),
];

pub(crate) fn shape_of(kw: &str) -> Option<&'static Preset> {
    SHAPES.iter().find(|s| s.0 == kw)
}

/// Calls that are not `.kiln` statements.
const OWN: &[&str] = &["copies", "key", "kiln", "image"];

pub(crate) fn is_statement(kw: &str) -> bool {
    shape_of(kw).is_some() || OWN.contains(&kw) || statement(kw).is_some()
}

pub(crate) fn statement_names() -> Vec<String> {
    let own = [
        "obj", "mesh", "light", "cam", "mat", "world", "render", "timeline", "tex", "body",
    ];
    SHAPES
        .iter()
        .map(|s| s.0)
        .chain(OWN.iter().copied())
        .chain(own)
        .map(str::to_string)
        .collect()
}

/// Key `k` of call `kw`: canonical name and what it takes.
pub(crate) fn key(kw: &str, k: &str) -> Result<(String, Want), (String, String)> {
    let w = |t| match t {
        Takes::Num | Takes::Bool => Want::Num,
        Takes::Vec | Takes::Vec2 => Want::Vec,
        Takes::Word | Takes::Text => Want::Text,
        Takes::Any => Want::Any,
    };
    let known = |kw: &str| takes(kw, k).map(|(k, t)| (k, w(t)));
    let mut all: Vec<&str>;
    if let Some((_, prim, _)) = shape_of(kw) {
        let pk = prim_keys(prim);
        let c = match (k, *prim) {
            ("radius", "cone") => "r1",
            ("radius", _) => "r",
            ("r", "cone") => "r1",
            ("h" | "height", "cylinder" | "cone") => "depth",
            ("width", "rrect") => "w",
            ("height", "rrect") => "h",
            ("tube", "torus") => "minor",
            _ => k,
        };
        if matches!(*prim, "cube" | "plane") && matches!(k, "size" | "dims") {
            return Ok(("size".into(), Want::Vec));
        }
        if pk.contains(&c) {
            return Ok((c.into(), Want::Num));
        }
        if let Some(x) = known("obj").filter(|x| x.0 != "mesh") {
            return Ok(x);
        }
        if let Some((k, t)) = takes("mat", k).filter(|x| x.0 != "x") {
            return Ok((format!("mat.{k}"), w(t)));
        }
        all = pk;
        all.extend([
            "pos", "rot", "scale", "size", "parent", "mat", "color", "rough", "metal", "emit",
            "hide",
        ]);
    } else if kw == "copies" {
        let c = takes("obj", k).map_or(k.to_string(), |x| x.0);
        all = vec!["mesh", "pos", "rot", "scale", "mat", "parent"];
        if all.contains(&c.as_str()) {
            let t = if matches!(c.as_str(), "mesh" | "mat" | "parent") {
                Want::Text
            } else {
                Want::Any
            };
            return Ok((c, t));
        }
    } else if kw == "key" {
        let c = match k {
            "vis" => "visible",
            "energy" => "power",
            _ => k,
        };
        if let Some((n, p)) = ANIM.iter().find(|a| a.0 == c) {
            return Ok((
                (*n).into(),
                if p.width() == Some(3) {
                    Want::Vec
                } else {
                    Want::Num
                },
            ));
        }
        match c {
            "frame" | "time" => return Ok((c.into(), Want::Num)),
            "ease" | "interp" => return Ok(("ease".into(), Want::Text)),
            _ => {}
        }
        all = ANIM
            .iter()
            .map(|a| a.0)
            .chain(["frame", "time", "ease"])
            .collect();
    } else if kw == "image" {
        return Err((
            "image takes a name, a width and the pixels".into(),
            "image(Sky, 256, pixels) with pixels = list of [r, g, b], row by row from the top"
                .into(),
        ));
    } else if kw == "kiln" {
        return Err((
            "kiln takes text only".into(),
            "kiln(\"obj Extra pos=0,0,1\")".into(),
        ));
    } else {
        let kw = statement(kw).unwrap_or(kw);
        if kw == "mesh" {
            let c = match k {
                "positions" | "points" => "verts",
                "indices" | "index" | "tris" => "faces",
                "colours" => "colors",
                "uv" => "uvs",
                _ => k,
            };
            // `verts=` of a primitive is its number of sides: told apart by the value
            if ARRAYS.contains(&c) {
                return Ok((c.into(), Want::Any));
            }
        }
        if let Some(x) = known(kw) {
            return Ok(x);
        }
        all = keys(kw);
        if kw == "mesh" {
            all.splice(0..0, ARRAYS.iter().copied());
        }
    }
    if kw == "obj"
        && matches!(
            k,
            "verts" | "faces" | "colors" | "uvs" | "normals" | "slots"
        )
    {
        let h = "it belongs in the mesh: obj(mesh={verts=v, faces=f, colors=c}, mat=M)";
        return Err((format!("obj has no key '{k}'"), h.into()));
    }
    let hint = match near(k, all.iter().copied()) {
        Some(s) => format!("did you mean '{s}'?"),
        None => format!(
            "valid: {}{}",
            all[..all.len().min(16)].join(" "),
            if all.len() > 16 { " ..." } else { "" }
        ),
    };
    Err((format!("{kw} has no key '{k}'"), hint))
}

/// The view of a scene a `build` block has.
pub(crate) struct Seen<'a> {
    pub names: HashMap<&'a str, &'a Object>,
    pub kind: code::CodeKind,
    /// The block names objects with `on=`.
    pub on: bool,
}

impl<'a> Seen<'a> {
    pub fn new(s: &'a Scene, kind: code::CodeKind, on: bool) -> Self {
        Seen {
            on,
            names: s.objects.iter().map(|o| (o.name.as_str(), o)).collect(),
            kind,
        }
    }
}

/// Property of an object as code names it, and whether it is a vector.
pub(crate) fn prop(o: &Object, k: &str) -> Result<(Prop, bool), (String, String)> {
    let mut ok = vec!["pos", "rot", "scale", "visible"];
    match &o.kind {
        ObjKind::Light(_) => ok.extend(["power", "color"]),
        ObjKind::Camera(_) => ok.extend(["lens", "fstop", "focus"]),
        _ => {}
    }
    let c = match k {
        "position" | "location" => "pos",
        "rotation" => "rot",
        "vis" => "visible",
        _ => k,
    };
    match ANIM.iter().find(|a| a.0 == c && ok.contains(&a.0)) {
        Some((_, p)) => Ok((*p, p.width() == Some(3))),
        None => Err((
            format!("'{}' has no '{k}' to use here", o.name),
            match near(k, ok.iter().copied()) {
                Some(s) => format!("did you mean {}.{s}?", o.name),
                None => format!("valid: {}", ok.join(" ")),
            },
        )),
    }
}

/// Value of a property in the units code uses (degrees; watts).
pub(crate) fn read(o: &Object, p: Prop) -> [f64; 3] {
    let v = |a: [f32; 3]| a.map(f64::from);
    match (p, &o.kind) {
        (Prop::Pos, _) => v(o.xf.pos),
        (Prop::Rot, _) => v(o.xf.rot).map(f64::to_degrees),
        (Prop::Scale, _) => v(o.xf.scale),
        (Prop::Vis, _) => [f64::from(u8::from(o.visible)), 0.0, 0.0],
        (Prop::Power, ObjKind::Light(l)) => [l.power as f64, 0.0, 0.0],
        (Prop::Color, ObjKind::Light(l)) => v(l.color),
        (Prop::Lens, ObjKind::Camera(c)) => [c.lens as f64, 0.0, 0.0],
        (Prop::Fstop, ObjKind::Camera(c)) => {
            [c.dof.as_ref().map_or(0.0, |d| d.fstop) as f64, 0.0, 0.0]
        }
        (Prop::Focus, ObjKind::Camera(c)) => {
            [c.dof.as_ref().map_or(0.0, |d| d.focus) as f64, 0.0, 0.0]
        }
        _ => [0.0; 3],
    }
}

pub(crate) fn write(o: &mut Object, p: Prop, x: [f64; 3]) {
    let v = x.map(|x| x as f32);
    match (p, &mut o.kind) {
        (Prop::Pos, _) => o.xf.pos = v,
        (Prop::Rot, _) => o.xf.rot = x.map(|x| x.to_radians() as f32),
        (Prop::Scale, _) => o.xf.scale = v,
        (Prop::Vis, _) => o.visible = x[0] != 0.0,
        (Prop::Power, ObjKind::Light(l)) => l.power = v[0],
        (Prop::Color, ObjKind::Light(l)) => l.color = v,
        (Prop::Lens, ObjKind::Camera(c)) => c.lens = v[0],
        (Prop::Fstop, ObjKind::Camera(c)) => c.dof.get_or_insert_default().fstop = v[0],
        (Prop::Focus, ObjKind::Camera(c)) => c.dof.get_or_insert_default().focus = v[0],
        _ => {}
    }
}

impl Env for Seen<'_> {
    fn key(&self, kw: &str, k: &str) -> Result<(String, Want), (String, String)> {
        key(kw, k)
    }
    fn statement(&self, kw: &str) -> bool {
        is_statement(kw)
    }
    fn prop(&self, name: &str, k: &str) -> Option<Result<(bool, bool), (String, String)>> {
        let o = self.names.get(name)?;
        Some(prop(o, k).map(|(_, v)| (v, self.kind != code::CodeKind::Verts)))
    }
    fn thing(&self, name: &str) -> bool {
        self.names.contains_key(name)
    }
    fn inputs(&self) -> Vec<(&'static str, bool, bool)> {
        use code::CodeKind::*;
        let mut v = vec![];
        if self.kind != Build {
            v.extend([
                ("time", false, false),
                ("frame", false, false),
                ("dt", false, false),
            ]);
        }
        match self.kind {
            Verts => v.extend([
                ("i", false, false),
                ("n", false, false),
                ("pos", true, true),
                ("normal", true, true),
                ("uv", true, true),
                ("color", true, true),
            ]),
            Frame | Sim if self.on => v.extend([
                ("i", false, false),
                ("n", false, false),
                ("pos", true, true),
                ("rot", true, true),
                ("scale", true, true),
                ("visible", false, true),
            ]),
            _ => {}
        }
        v
    }
    fn frames(&self) -> bool {
        self.kind == code::CodeKind::Sim
    }
    fn names(&self) -> Vec<String> {
        let mut v = statement_names();
        v.extend(self.names.keys().map(|n| n.to_string()));
        v
    }
}

// ---------------------------------------------------------------- calls to scene

/// What a call made.
#[derive(Clone, Default)]
struct Thing {
    name: String,
}

/// A name used before the text lines are read.
enum Fix {
    Parent(usize, String, usize),
    Mats(usize, Vec<String>, usize),
    MeshMats(usize, Vec<String>, usize),
    /// Objects from..to show this mesh (or the mesh of this object).
    Mesh(usize, usize, String, usize),
}

/// What the numbers of a picture mean.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Picture {
    /// Linear colours, 0 to 1.
    Color,
    /// Plain numbers, 0 to 1: roughness, normals.
    Data,
    /// Light of any strength, for `world hdri=`.
    Light,
}

/// Writes a picture (width, pixels row by row from the top) and gives the path a scene names it by.
pub type Draw<'a> = &'a dyn Fn(usize, &[[f32; 3]], Picture) -> Result<String, String>;

struct Keys {
    at: usize,
    v: Vec<(f32, [f64; 3], u8)>,
}

pub(crate) struct Maker<'a> {
    block: &'a str,
    out: Scene,
    objs: HashSet<String>,
    meshes: HashSet<String>,
    mats: HashMap<String, String>,
    prims: HashMap<String, Id>,
    text: String,
    /// Line of `text` -> site, and the column where each argument starts.
    lines: Vec<(usize, Vec<(usize, usize)>)>,
    fix: Vec<Fix>,
    keys: BTreeMap<(String, u8), Keys>,
    images: HashMap<String, (usize, &'a [[f32; 3]])>,
    draw: Option<Draw<'a>>,
    n: usize,
    pub log: Vec<String>,
}

fn unique(set: &mut HashSet<String>, base: String) -> String {
    let mut s = base;
    while !set.insert(s.clone()) {
        s.push('_');
    }
    s
}

struct Call<'a> {
    site: &'a Site,
    vals: &'a [Val],
}

impl<'a> Call<'a> {
    fn get(&self, k: &str) -> Option<(&'a Val, usize)> {
        let i = self
            .site
            .args
            .iter()
            .position(|a| a.key.as_deref() == Some(k))?;
        Some((&self.vals[i], self.site.args[i].at))
    }
    fn plain(&self) -> impl Iterator<Item = (&'a Val, usize)> + '_ {
        self.site
            .args
            .iter()
            .zip(self.vals)
            .filter(|a| a.0.key.is_none())
            .map(|(a, v)| (v, a.at))
    }
    fn num(&self, k: &str) -> R<Option<f64>> {
        match self.get(k) {
            None => Ok(None),
            Some((Val::Num(v), _)) => Ok(Some(*v)),
            Some((_, at)) => bad(at, format!("{k}= needs a number"), format!("{k}=1")),
        }
    }
    fn vec(&self, k: &str) -> R<Option<[f64; 3]>> {
        match self.get(k) {
            None => Ok(None),
            Some((Val::Vec(v), _)) => Ok(Some(*v)),
            Some((Val::Num(v), _)) => Ok(Some([*v; 3])),
            Some((_, at)) => bad(
                at,
                format!("{k}= needs three numbers"),
                format!("{k}=[0, 0, 1]"),
            ),
        }
    }
}

fn finite(v: &Val) -> bool {
    match v {
        Val::Num(v) => v.is_finite(),
        Val::Vec(v) => v.iter().all(|x| x.is_finite()),
        Val::Nums(v) => v.iter().all(|x| x.is_finite()),
        Val::Vecs(v) => v.iter().flatten().all(|x| x.is_finite()),
        Val::List(v) => v.iter().all(finite),
        Val::Rec(v) => v.iter().all(|x| finite(&x.1)),
        Val::Str(_) | Val::Thing(_) => true,
    }
}

impl<'a> Maker<'a> {
    pub fn new(block: &'a str, s: Scene, draw: Option<Draw<'a>>) -> Self {
        Maker {
            block,
            objs: s.objects.iter().map(|o| o.name.clone()).collect(),
            meshes: s.meshes.iter().map(|o| o.name.clone()).collect(),
            out: s,
            mats: HashMap::new(),
            prims: HashMap::new(),
            text: String::new(),
            lines: vec![],
            fix: vec![],
            keys: BTreeMap::new(),
            images: HashMap::new(),
            draw,
            n: 0,
            log: vec![],
        }
    }
    fn auto(&mut self) -> String {
        loop {
            self.n += 1;
            let s = format!("{}.{}", self.block, self.n);
            if !self.objs.contains(&s) {
                return s;
            }
        }
    }

    /// Text of `k=`: the file of a picture where the key takes one, else [`Maker::word`].
    fn value(&self, kw: &str, k: &str, v: &Val, things: &[Thing], at: usize) -> R<String> {
        let t = takes(kw, k).map_or(Takes::Any, |x| x.1);
        let name = match v {
            Val::Str(s) => s,
            Val::Thing(i) => &things[*i].name,
            _ => return self.word(v, t, things, at),
        };
        let file = k == "hdri" || k.ends_with("_tex");
        let Some((w, px)) = self.images.get(name).filter(|_| file) else {
            return self.word(v, t, things, at);
        };
        let what = match k {
            "hdri" => Picture::Light,
            "base_tex" | "emit_tex" | "specular_color_tex" => Picture::Color,
            _ => Picture::Data,
        };
        let path = match self.draw {
            Some(d) => d(*w, px, what),
            None => Err("no folder to keep it in".into()),
        };
        let path = path.or_else(|e| {
            bad(
                at,
                format!("image '{name}': {e}"),
                "save the scene in a folder first",
            )
        })?;
        self.word(&Val::Str(path), Takes::Text, things, at)
    }

    /// Text of a value on a `.kiln` line.
    fn word(&self, v: &Val, t: Takes, things: &[Thing], at: usize) -> R<String> {
        let list = |v: &[f64]| v.iter().map(|x| num_text(*x)).collect::<Vec<_>>().join(",");
        let quote = |s: &str| {
            let plain = !s.is_empty()
                && s.chars()
                    .all(|c| c.is_alphanumeric() || "_.-:/".contains(c));
            if plain && t != Takes::Text {
                s.to_string()
            } else {
                format!(
                    "\"{}\"",
                    s.replace('\\', "\\\\")
                        .replace('"', "\\\"")
                        .replace('\n', "\\n")
                        .replace('\t', "\\t")
                        .replace('\r', "\\r")
                )
            }
        };
        Ok(match v {
            Val::Num(v) if t == Takes::Bool => if *v != 0.0 { "true" } else { "false" }.into(),
            Val::Num(v) if t == Takes::Vec => list(&[*v; 3]),
            Val::Num(v) if t == Takes::Vec2 => list(&[*v; 2]),
            Val::Num(v) => num_text(*v),
            Val::Vec(v) if t == Takes::Vec2 => list(&v[..2]),
            Val::Vec(v) => list(v),
            Val::Str(s) if t == Takes::Any => s.clone(),
            Val::Str(s) => quote(s),
            Val::Thing(i) => quote(&things[*i].name),
            Val::Nums(v) => list(v),
            Val::Vecs(v) => {
                let v: Vec<f64> = v.iter().flatten().map(|x| *x as f64).collect();
                list(&v)
            }
            Val::List(v) => v
                .iter()
                .map(|v| self.word(v, t, things, at))
                .collect::<R<Vec<_>>>()?
                .join(","),
            Val::Rec(_) => {
                return bad(
                    at,
                    "a record cannot be written on a line here",
                    "use one of its fields: r.name",
                )
            }
        })
    }
    /// The call as a `.kiln` line. `drop`: its first plain argument is already in `kw` or `name`.
    #[allow(clippy::too_many_arguments)]
    fn line(
        &mut self,
        kw: &str,
        name: Option<&str>,
        drop: bool,
        c: &Call,
        mesh: Option<&str>,
        i: usize,
        things: &[Thing],
    ) -> R<()> {
        let mut drop = drop;
        let head = kw;
        let kw = head.split(' ').next().unwrap_or(head);
        let mut t = head.to_string();
        let mut cols = vec![(0, c.site.at)];
        if let Some(n) = name {
            t += &format!(
                " {}",
                self.word(&Val::Str(n.into()), Takes::Word, things, 0)?
            );
        }
        for (a, v) in c.site.args.iter().zip(c.vals) {
            if a.key.is_none() && std::mem::take(&mut drop) {
                continue;
            }
            t.push(' ');
            cols.push((t.chars().count() + 1, a.at));
            match &a.key {
                None => t += &self.word(v, Takes::Word, things, a.at)?,
                Some(k) => {
                    let w = match (k.as_str(), mesh) {
                        ("mesh", Some(m)) => m.to_string(),
                        _ => self.value(kw, k, v, things, a.at)?,
                    };
                    t += &format!("{k}={w}");
                }
            }
        }
        if t.contains('\n') {
            return bad(
                c.site.at,
                "a line break in a value",
                "use kiln(\"...\") for several lines",
            );
        }
        self.text += &t;
        self.text.push('\n');
        self.lines.push((i, cols));
        Ok(())
    }

    fn names_of(&self, v: &Val, at: usize, things: &[Thing]) -> R<Vec<String>> {
        Ok(match v {
            Val::Str(s) => vec![s.clone()],
            Val::Thing(i) => vec![things[*i].name.clone()],
            Val::List(l) => {
                let mut o = vec![];
                for x in l {
                    o.extend(self.names_of(x, at, things)?);
                }
                o
            }
            _ => {
                return bad(
                    at,
                    "this needs a name",
                    "a name of the scene, or what mat(...), box(...) gave back",
                )
            }
        })
    }

    /// An inline mesh from arrays: call arguments or a record of them.
    fn arrays(
        &mut self,
        name: String,
        get: &dyn Fn(&str) -> Option<(&'a Val, usize)>,
        at: usize,
    ) -> R<usize> {
        let data = mesh::build(get, at)?;
        let name = if self.meshes.insert(name.clone()) {
            name
        } else {
            return bad(at, format!("second mesh '{name}'"), "names are unique");
        };
        let id = self.out.alloc_id();
        self.out.meshes.push(Mesh {
            id,
            name,
            src: MeshSrc::Inline(Box::new(data)),
            mats: vec![],
            targets: vec![],
            extras: Extras::new(),
        });
        Ok(self.out.meshes.len() - 1)
    }

    /// Mesh shared by all shapes with these numbers.
    fn prim(&mut self, kw: &str, c: &Call) -> R<Id> {
        let (_, prim, defs) = shape_of(kw).expect("a shape");
        let mut key = prim.to_string();
        let mut set = serde_json::Map::new();
        for k in prim_keys(prim) {
            let v = match (k, *prim) {
                ("size", _) => None,
                _ => c.num(k)?,
            };
            let Some(v) = v.or(defs.iter().find(|d| d.0 == k).map(|d| d.1)) else {
                continue;
            };
            let int = matches!(k, "seg" | "rings" | "verts" | "subdiv" | "points" | "sides");
            let at = c.get(k).map_or(c.site.at, |x| x.1);
            let (lo, hi) = match k {
                "subdiv" => (0.0, 7.0),
                "rings" => (2.0, 2048.0),
                _ if int => (3.0, 4096.0),
                _ => (0.0, 1e9),
            };
            if !(lo..=hi).contains(&v) {
                return bad(
                    at,
                    format!("{k}={} is out of range", num_text(v)),
                    format!("{lo} to {hi}"),
                );
            }
            key += &format!(" {k}={v}");
            set.insert(
                k.into(),
                if int {
                    (v.round() as u64).into()
                } else {
                    v.into()
                },
            );
        }
        if let Some(id) = self.prims.get(&key) {
            return Ok(*id);
        }
        let d = Prim::default_of(prim).expect("known");
        let mut j = serde_json::to_value(&d).expect("plain data");
        let m = j
            .as_object_mut()
            .and_then(|m| m.values_mut().next())
            .and_then(|v| v.as_object_mut())
            .expect("a tagged struct");
        m.extend(set);
        let p: Prim = serde_json::from_value(j).expect("same fields");
        let id = self.out.alloc_id();
        let name = unique(&mut self.meshes, format!("{}.{prim}", self.block));
        self.out.meshes.push(Mesh {
            id,
            name,
            src: MeshSrc::Prim(p),
            mats: vec![],
            targets: vec![],
            extras: Extras::new(),
        });
        self.prims.insert(key, id);
        Ok(id)
    }

    /// `color=... rough=...` on a shape: a material, one for all shapes with the same values.
    fn inline_mat(&mut self, c: &Call, things: &[Thing], i: usize) -> R<Option<String>> {
        let mut t = String::new();
        let mut cols = vec![];
        for (a, v) in c.site.args.iter().zip(c.vals) {
            let Some(k) = a.key.as_deref().and_then(|k| k.strip_prefix("mat.")) else {
                continue;
            };
            t.push(' ');
            cols.push((t.chars().count(), a.at));
            t += &format!("{k}={}", self.value("mat", k, v, things, a.at)?);
        }
        if t.is_empty() {
            return Ok(None);
        }
        if let Some(n) = self.mats.get(&t) {
            return Ok(Some(n.clone()));
        }
        let mut n = format!("{}.mat{}", self.block, self.mats.len() + 1);
        while self.out.materials.iter().any(|m| m.name == n) {
            n.push('_');
        }
        let head = format!(
            "mat {}",
            self.word(&Val::Str(n.clone()), Takes::Word, things, 0)?
        );
        let h = head.chars().count();
        self.text += &format!("{head}{t}\n");
        self.lines.push((
            i,
            std::iter::once((0, c.site.at))
                .chain(cols.into_iter().map(|(x, a)| (x + h, a)))
                .collect(),
        ));
        self.mats.insert(t, n.clone());
        Ok(Some(n))
    }

    fn call(&mut self, i: usize, c: Call<'a>, things: &[Thing]) -> R<Thing> {
        let at = c.site.at;
        for (a, v) in c.site.args.iter().zip(c.vals) {
            if !finite(v) {
                let k = a.key.as_deref().map_or("a value".into(), |k| {
                    format!("{}=", k.trim_start_matches("mat."))
                });
                return bad(
                    a.at,
                    format!("{k} is not a finite number"),
                    "check for overflow, for example exp or pow of a large number",
                );
            }
        }
        let kw = c.site.kw.as_str();
        let mut plain = c.plain();
        let first = plain.next();
        match kw {
            "log" => {
                if self.log.len() < 200 {
                    if let Some((Val::Str(s), _)) = first {
                        self.log.push(s.clone());
                    }
                }
                Ok(Thing::default())
            }
            "kiln" => {
                let Some((Val::Str(s), _)) = first else {
                    return bad(at, "kiln needs text", "kiln(\"obj Extra pos=0,0,1\")");
                };
                for l in s.lines() {
                    self.text += l;
                    self.text.push('\n');
                    self.lines.push((i, vec![(0, at)]));
                }
                Ok(Thing::default())
            }
            "key" => self.key(&c, things).map(|()| Thing::default()),
            "image" => {
                let how = "image(Sky, 256, pixels) with pixels = list of [r, g, b], row by row from the top";
                let mut v = c.plain().map(|x| x.0);
                let (Some(Val::Str(n)), Some(Val::Num(w)), Some(Val::Vecs(px)), None) =
                    (v.next(), v.next(), v.next(), v.next())
                else {
                    return bad(at, "image takes a name, a width and the pixels", how);
                };
                let w = *w as usize;
                if w == 0 || px.is_empty() || px.len() % w != 0 {
                    return bad(
                        at,
                        format!("image '{n}': {} pixels are not whole rows of {w}", px.len()),
                        how,
                    );
                }
                if w > 8192 || px.len() / w > 8192 {
                    return bad(
                        at,
                        format!("image '{n}' is too large"),
                        "at most 8192 x 8192",
                    );
                }
                self.images.insert(n.clone(), (w, px));
                Ok(Thing { name: n.clone() })
            }
            "copies" => self.copies(&c, things),
            _ if shape_of(kw).is_some() => self.shape(kw, i, &c, things, first),
            _ => {
                let kw = statement(kw).expect("checked");
                let word = |v: &Val| match v {
                    Val::Str(s) => Some(s.clone()),
                    Val::Thing(i) => Some(things[*i].name.clone()),
                    _ => None,
                };
                match kw {
                    "obj" => {
                        if let Some((Val::Rec(f), vat)) = c.get("mesh") {
                            let name = match first.and_then(|f| word(f.0)) {
                                Some(n) => n,
                                None => self.auto(),
                            };
                            self.objs.insert(name.clone());
                            let mname = unique(&mut self.meshes, format!("{name}.mesh"));
                            self.meshes.remove(&mname);
                            let get = |k: &str| f.iter().find(|x| x.0 == k).map(|x| (&x.1, vat));
                            self.arrays(mname.clone(), &get, vat)?;
                            let m = self.word(&Val::Str(mname), Takes::Word, things, vat)?;
                            self.line(kw, Some(&name), first.is_some(), &c, Some(&m), i, things)?;
                            return Ok(Thing { name });
                        }
                        self.named(kw, &c, first.and_then(|f| word(f.0)), i, things)
                    }
                    "light" | "cam" | "mat" | "tex" | "ramp" | "clip" | "skin" | "lineart"
                    | "shot" => {
                        let types = [
                            "point", "sun", "spot", "area", "rect", "disc", "ring", "star", "poly",
                        ];
                        // light(sun, ...): no name
                        let two = plain.next().is_some();
                        let n = first
                            .and_then(|f| word(f.0))
                            .filter(|n| two || !types.contains(&n.as_str()));
                        if n.is_none() && first.is_some() {
                            let name = self.auto();
                            self.objs.insert(name.clone());
                            let t = first.and_then(|f| word(f.0)).unwrap_or_default();
                            let head =
                                self.word(&Val::Str(name.clone()), Takes::Word, things, 0)?;
                            return self
                                .line(&format!("{kw} {head} {t}"), None, true, &c, None, i, things)
                                .map(|()| Thing { name });
                        }
                        self.named(kw, &c, n, i, things)
                    }
                    "mesh" => {
                        let rec = first
                            .filter(|f| matches!(f.0, Val::Rec(_)))
                            .or_else(|| c.plain().nth(1).filter(|f| matches!(f.0, Val::Rec(_))));
                        let lists =
                            matches!(c.get("verts"), Some((Val::Vecs(_) | Val::List(_), _)));
                        let n = first.and_then(|f| word(f.0));
                        if rec.is_none() && !lists {
                            return self.named(kw, &c, n, i, things);
                        }
                        let n = match n {
                            Some(n) => n,
                            None => {
                                let n = unique(&mut self.meshes, format!("{}.mesh", self.block));
                                self.meshes.remove(&n);
                                n
                            }
                        };
                        let m = match rec {
                            Some((Val::Rec(f), vat)) => {
                                let get = |k: &str| {
                                    c.get(k).or_else(|| {
                                        f.iter().find(|x| x.0 == k).map(|x| (&x.1, vat))
                                    })
                                };
                                self.arrays(n.clone(), &get, vat)?
                            }
                            _ => self.arrays(n.clone(), &|k| c.get(k), at)?,
                        };
                        if let Some((v, vat)) = c.get("mat") {
                            let ms = self.names_of(v, vat, things)?;
                            self.fix.push(Fix::MeshMats(m, ms, vat));
                        }
                        Ok(Thing { name: n })
                    }
                    _ => {
                        self.line(kw, None, false, &c, None, i, things)?;
                        Ok(Thing {
                            name: first.and_then(|f| word(f.0)).unwrap_or_default(),
                        })
                    }
                }
            }
        }
    }
    fn named(
        &mut self,
        kw: &str,
        c: &Call,
        name: Option<String>,
        i: usize,
        things: &[Thing],
    ) -> R<Thing> {
        let given = name.is_some();
        let name = match name {
            Some(n) => n,
            None => self.auto(),
        };
        if !given {
            self.objs.insert(name.clone());
            let head = self.word(&Val::Str(name.clone()), Takes::Word, things, 0)?;
            self.line(&format!("{kw} {head}"), None, false, c, None, i, things)?;
        } else {
            self.line(kw, Some(&name), true, c, None, i, things)?;
        }
        Ok(Thing { name })
    }

    fn shape(
        &mut self,
        kw: &str,
        i: usize,
        c: &Call<'a>,
        things: &[Thing],
        first: Option<(&Val, usize)>,
    ) -> R<Thing> {
        let name = match first {
            Some((Val::Str(s), at)) => {
                if self.objs.contains(s) {
                    return bad(
                        at,
                        format!("second object '{s}'"),
                        "names are unique; leave the name out for a number",
                    );
                }
                s.clone()
            }
            Some((_, at)) => {
                return bad(
                    at,
                    format!("{kw} takes a name first, then key=value"),
                    format!("{kw}(pos=[0, 0, 1], size=2)"),
                )
            }
            None => self.auto(),
        };
        self.objs.insert(name.clone());
        let mesh = self.prim(kw, c)?;
        let mut mats = match c.get("mat") {
            Some((v, at)) => Some((self.names_of(v, at, things)?, at)),
            None => None,
        };
        if let Some(m) = self.inline_mat(c, things, i)? {
            if let Some((_, at)) = mats {
                let k = c.site.args.iter().filter_map(|a| a.key.as_deref());
                let k = k.filter_map(|k| k.strip_prefix("mat.")).next();
                return bad(
                    at,
                    format!(
                        "both mat= and {}=, a value of the material",
                        k.unwrap_or("rough")
                    ),
                    "set it on the material, or leave mat= out",
                );
            }
            mats = Some((vec![m], c.site.at));
        }
        let own = |k: &str| {
            matches!(
                k,
                "pos" | "rot" | "scale" | "size" | "parent" | "hide" | "shadow" | "camera" | "mat"
            ) || k.starts_with("mat.")
        };
        let prims = prim_keys(shape_of(kw).expect("a shape").1);
        let size = c.vec("size")?.map(|s| {
            if kw == "plane" && s[2] == 0.0 {
                [s[0], s[1], 1.0]
            } else {
                s
            }
        });
        let rest: Vec<usize> = (0..c.vals.len())
            .filter(|k| {
                c.site.args[*k]
                    .key
                    .as_deref()
                    .is_some_and(|k| !own(k) && !prims.contains(&k))
            })
            .collect();
        if !rest.is_empty() {
            // keys only the parser knows: write the whole object as a line
            let id = self
                .out
                .meshes
                .iter()
                .find(|m| m.id == mesh)
                .expect("made")
                .name
                .clone();
            let mut site = Site {
                kw: "obj".into(),
                at: c.site.at,
                args: vec![],
            };
            let mut vals = vec![];
            for (a, v) in c.site.args.iter().zip(c.vals) {
                let Some(k) = a.key.as_deref() else { continue };
                if k == "size"
                    || k == "scale"
                    || k == "mat"
                    || k.starts_with("mat.")
                    || prims.contains(&k)
                {
                    continue;
                }
                site.args.push(a.clone());
                vals.push(v.clone());
            }
            let mut add = |k: &str, v: Val| {
                site.args.push(crate::check::SiteArg {
                    key: Some(k.into()),
                    at: c.site.at,
                    shape: Shape::Void,
                });
                vals.push(v);
            };
            add("mesh", Val::Str(id));
            let sc = c.vec("scale")?.unwrap_or([1.0; 3]);
            let sz = size.unwrap_or([1.0; 3]);
            add("scale", Val::Vec([0, 1, 2].map(|k| sc[k] * sz[k])));
            if let Some((m, _)) = mats {
                add("mat", Val::List(m.into_iter().map(Val::Str).collect()));
            }
            let head = self.word(&Val::Str(name.clone()), Takes::Word, things, 0)?;
            self.line_owned(&head, &site, &vals, i, things)?;
            return Ok(Thing { name });
        }
        let id = self.out.alloc_id();
        let mut o = Object::new(id, &name);
        if let Some(p) = c.vec("pos")? {
            write(&mut o, Prop::Pos, p);
        }
        if let Some(p) = c.vec("rot")? {
            write(&mut o, Prop::Rot, p);
        }
        let sc = c.vec("scale")?.unwrap_or([1.0; 3]);
        let sz = size.unwrap_or([1.0; 3]);
        write(&mut o, Prop::Scale, [0, 1, 2].map(|k| sc[k] * sz[k]));
        o.visible = c.num("hide")?.is_none_or(|h| h == 0.0);
        o.shadow = c.num("shadow")?.is_none_or(|h| h != 0.0);
        o.camera = c.num("camera")?.is_none_or(|h| h != 0.0);
        o.kind = inst(mesh);
        self.out.objects.push(o);
        let k = self.out.objects.len() - 1;
        if let Some((m, at)) = mats {
            self.fix.push(Fix::Mats(k, m, at));
        }
        self.parent(k, c, things)?;
        Ok(Thing { name })
    }
    fn line_owned(
        &mut self,
        head: &str,
        site: &Site,
        vals: &[Val],
        i: usize,
        things: &[Thing],
    ) -> R<()> {
        let kw = "obj";
        let mut t = format!("{kw} {head}");
        let mut cols = vec![(0, site.at)];
        for (a, v) in site.args.iter().zip(vals) {
            let k = a.key.as_deref().expect("keys only");
            t.push(' ');
            cols.push((t.chars().count() + 1, a.at));
            t += &format!(
                "{k}={}",
                self.word(v, takes(kw, k).map_or(Takes::Any, |x| x.1), things, a.at)?
            );
        }
        self.text += &t;
        self.text.push('\n');
        self.lines.push((i, cols));
        Ok(())
    }
    fn parent(&mut self, k: usize, c: &Call, things: &[Thing]) -> R<()> {
        if let Some((v, at)) = c.get("parent") {
            let Some(n) = self.names_of(v, at, things)?.into_iter().next() else {
                return Ok(());
            };
            self.fix.push(Fix::Parent(k, n, at));
        }
        Ok(())
    }

    /// `copies(mesh, pos=[...], rot=[...], scale=[...])`: many objects that share one mesh.
    fn copies(&mut self, c: &Call, things: &[Thing]) -> R<Thing> {
        let at = c.site.at;
        let usage = "copies(sphere(r=0.1, hide=true), pos=points, scale=sizes)";
        let Some((m, mat_at)) = c.get("mesh").or_else(|| c.plain().next()) else {
            return bad(at, "copies needs a mesh", usage);
        };
        let Some((Val::Vecs(ps), _)) = c.get("pos") else {
            return bad(at, "copies needs pos= with a list of points", usage);
        };
        let n = ps.len();
        let each = |k: &str, d: [f64; 3]| -> R<Box<dyn Fn(usize) -> [f64; 3] + '_>> {
            let wrong = |m: usize, at: usize| {
                bad(
                    at,
                    format!("{k}= has {m} items for {n} points"),
                    "one each, or one for all",
                )
            };
            match c.get(k) {
                None => Ok(Box::new(move |_| d)),
                Some((Val::Num(v), _)) => Ok(Box::new(move |_| [*v; 3])),
                Some((Val::Vec(v), _)) => Ok(Box::new(move |_| *v)),
                Some((Val::Nums(v), _)) if v.len() == n => Ok(Box::new(move |i| [v[i]; 3])),
                Some((Val::Vecs(v), _)) if v.len() == n => {
                    Ok(Box::new(move |i| v[i].map(f64::from)))
                }
                Some((Val::Nums(v), at)) => wrong(v.len(), at),
                Some((Val::Vecs(v), at)) => wrong(v.len(), at),
                Some((_, at)) => bad(
                    at,
                    format!("{k}= needs numbers or vectors"),
                    "one each, or one for all",
                ),
            }
        };
        let (rot, scale) = (each("rot", [0.0; 3])?, each("scale", [1.0; 3])?);
        let from = self.out.objects.len();
        for (i, p) in ps.iter().enumerate() {
            let name = self.auto();
            self.objs.insert(name.clone());
            let id = self.out.alloc_id();
            let mut o = Object::new(id, &name);
            o.xf.pos = *p;
            write(&mut o, Prop::Rot, rot(i));
            write(&mut o, Prop::Scale, scale(i));
            self.out.objects.push(o);
        }
        // the shape's own size and materials come along with its name
        let name = self
            .names_of(m, mat_at, things)?
            .into_iter()
            .next()
            .unwrap_or_default();
        self.fix.push(Fix::Mesh(from, from + n, name, mat_at));
        for k in from..from + n {
            if let Some((v, at)) = c.get("mat") {
                let ms = self.names_of(v, at, things)?;
                self.fix.push(Fix::Mats(k, ms, at));
            }
            self.parent(k, c, things)?;
        }
        Ok(Thing {
            name: format!("{}.{}", self.block, self.n),
        })
    }

    /// `key(Ball, 10, pos=[0, 0, 1], ease=smooth)`.
    fn key(&mut self, c: &Call, things: &[Thing]) -> R<()> {
        let at = c.site.at;
        let usage = "key(Ball, 10, pos=[0, 0, 1], ease=smooth)";
        let mut p = c.plain();
        let Some((v, vat)) = p.next() else {
            return bad(at, "key needs a thing", usage);
        };
        let who = self.names_of(v, vat, things)?;
        let fps = self.out.timeline.fps as f64;
        let start = self.out.timeline.start as f64;
        let f = match (p.next(), c.num("frame")?, c.num("time")?) {
            (Some((Val::Num(f), _)), ..) => *f,
            (Some((_, at)), ..) => return bad(at, "the frame must be a number", usage),
            (_, Some(f), _) => f,
            (_, _, Some(t)) => start + t * fps,
            _ => return bad(at, "key needs a frame", usage),
        };
        let ease = match c.get("ease") {
            None => 1,
            Some((Val::Str(s), at)) => match s.as_str() {
                "step" | "constant" => 0,
                "linear" => 1,
                "smooth" | "ease" | "cubic" => 2,
                _ => {
                    return bad(
                        at,
                        format!("unknown ease '{s}'"),
                        "valid: linear smooth step",
                    )
                }
            },
            Some((_, at)) => return bad(at, "ease= is a word", "valid: linear smooth step"),
        };
        let mut any = false;
        for (k, (name, _)) in ANIM.iter().enumerate() {
            let Some(v) = c.vec(name)? else { continue };
            any = true;
            for w in &who {
                let e = self
                    .keys
                    .entry((w.clone(), k as u8))
                    .or_insert(Keys { at, v: vec![] });
                e.v.push((f as f32, v, ease));
            }
        }
        if !any {
            return bad(at, "key sets nothing", usage);
        }
        Ok(())
    }

    /// Read everything the block did.
    pub fn run(mut self, sites: &'a [Site], made: &'a [Made]) -> R<(Scene, Vec<String>)> {
        let base = self.out.objects.len();
        let mut things: Vec<Thing> = Vec::with_capacity(made.len());
        for (i, m) in made.iter().enumerate() {
            let c = Call {
                site: &sites[m.site],
                vals: &m.vals,
            };
            let t = self.call(i, c, &things)?;
            things.push(t);
        }
        let mut s = self.out;
        let ride = s.objects[..base]
            .iter()
            .find(|o| o.name == self.block)
            .map(|o| o.id);
        if !self.text.is_empty() {
            s = kiln_lang::parse_onto(s, &self.text).map_err(|e| {
                let e = &e[0];
                let line = self.lines.get(e.line.saturating_sub(1));
                let at = line.map_or(0, |(_, cols)| {
                    cols.iter()
                        .rev()
                        .find(|c| c.0 <= e.col)
                        .map_or(cols[0].1, |c| c.1)
                });
                CodeError::new(at, e.msg.clone(), e.hint.clone())
            })?;
        }
        // names
        let objs: HashMap<String, usize> = s
            .objects
            .iter()
            .enumerate()
            .map(|(i, o)| (o.name.clone(), i))
            .collect();
        let mats: HashMap<String, Id> =
            s.materials.iter().map(|m| (m.name.clone(), m.id)).collect();
        let meshes: HashMap<String, Id> = s.meshes.iter().map(|m| (m.name.clone(), m.id)).collect();
        fn miss<X>(kind: &str, n: &str, at: usize, all: Vec<&String>, how: &str) -> R<X> {
            bad(
                at,
                format!("unknown {kind} '{n}'"),
                near(n, all.iter().map(|s| s.as_str()))
                    .map_or(how.to_string(), |s| format!("did you mean '{s}'?")),
            )
        }
        let find = |v: &[String], at: usize| -> R<Vec<Id>> {
            v.iter()
                .map(|n| match mats.get(n) {
                    Some(i) => Ok(*i),
                    None => miss(
                        "material",
                        n,
                        at,
                        mats.keys().collect(),
                        &format!("declare it: mat {n} base=0.8,0.2,0.1; or give color= here"),
                    ),
                })
                .collect()
        };
        for f in &self.fix {
            match f {
                Fix::Parent(k, n, at) => {
                    let Some(p) = objs.get(n) else {
                        return miss(
                            "object",
                            n,
                            *at,
                            objs.keys().collect(),
                            "parent= takes an object",
                        );
                    };
                    if p == k {
                        return bad(
                            *at,
                            format!("'{n}' is its own parent"),
                            "name another object",
                        );
                    }
                    s.objects[*k].parent = Some(s.objects[*p].id);
                }
                Fix::Mats(k, v, at) => s.objects[*k].mats = find(v, *at)?,
                Fix::MeshMats(k, v, at) => s.meshes[*k].mats = find(v, *at)?,
                Fix::Mesh(a, b, n, at) => match (meshes.get(n), objs.get(n)) {
                    (Some(m), _) => (*a..*b).for_each(|k| s.objects[k].kind = inst(*m)),
                    (None, Some(o)) => {
                        let src = s.objects[*o].clone();
                        let ObjKind::Mesh(m) = &src.kind else {
                            return bad(
                                *at,
                                format!("'{n}' has no mesh"),
                                "copies takes a mesh or a shape",
                            );
                        };
                        for o in &mut s.objects[*a..*b] {
                            o.kind = ObjKind::Mesh(m.clone());
                            o.mats = src.mats.clone();
                            (0..3).for_each(|i| o.xf.scale[i] *= src.xf.scale[i]);
                        }
                    }
                    _ => {
                        return miss(
                            "mesh",
                            n,
                            *at,
                            meshes.keys().collect(),
                            "make it first: mesh(...) or a shape",
                        )
                    }
                },
            }
        }
        // slots without a material
        for m in &mut s.meshes {
            if let MeshSrc::Inline(d) = &m.src {
                if m.mats.len() == 1 && d.prims.len() > 1 {
                    m.mats = vec![m.mats[0]; d.prims.len()];
                }
            }
        }
        if let Some(r) = ride {
            for o in &mut s.objects[base..] {
                if o.parent.is_none() {
                    o.parent = Some(r);
                }
            }
        }
        let mut tracks = vec![];
        for ((name, k), v) in self.keys {
            let Some(o) = objs.get(&name) else {
                return miss(
                    "object",
                    &name,
                    v.at,
                    objs.keys().collect(),
                    "key takes an object, light or camera",
                );
            };
            let o = &s.objects[*o];
            let (p, _) =
                prop(o, ANIM[k as usize].0).map_err(|(m, h)| CodeError::new(v.at, m, h))?;
            tracks.push(track(o.id, p, v.v));
        }
        add_tracks(&mut s, self.block, tracks);
        Ok((s, self.log))
    }
}

fn inst(mesh: Id) -> ObjKind {
    ObjKind::Mesh(MeshInst {
        mesh,
        skin: None,
        morph: vec![],
        outline: None,
    })
}

/// Keys to a track; `smooth` keys rest at each key.
fn track(target: Id, prop: Prop, mut v: Vec<(f32, [f64; 3], u8)>) -> Track {
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    // the last key at a frame wins
    let mut u: Vec<(f32, [f64; 3], u8)> = vec![];
    for k in v {
        match u.last_mut() {
            Some(l) if l.0 == k.0 => *l = k,
            _ => u.push(k),
        }
    }
    let w = prop.width().unwrap_or(1);
    let conv = |x: [f64; 3]| -> Vec<f32> {
        x[..w].iter().map(|x| if prop == Prop::Rot { x.to_radians() } else { *x } as f32).collect()
    };
    let interp = match () {
        _ if prop == Prop::Vis || u.iter().all(|k| k.2 == 0) => Interp::Step,
        _ => Interp::Linear,
    };
    let (mut times, mut values) = (vec![], vec![]);
    let mut put = |f: f32, x: [f64; 3]| {
        times.push(f);
        values.extend(conv(x));
    };
    for (i, k) in u.iter().enumerate() {
        put(k.0, k.1);
        let Some(n) = u.get(i + 1) else { continue };
        if interp == Interp::Step {
            continue;
        }
        // each key says how to leave it; every renderer gets the same plain keys
        match k.2 {
            0 => put(n.0 - 1e-3, k.1),
            2 => {
                let m = ((n.0 - k.0).ceil() as usize).clamp(2, 240);
                for j in 1..m {
                    let t = j as f64 / m as f64;
                    let e = t * t * (3.0 - 2.0 * t);
                    put(
                        k.0 + (n.0 - k.0) * t as f32,
                        [0, 1, 2].map(|c| k.1[c] + (n.1[c] - k.1[c]) * e),
                    );
                }
            }
            _ => {}
        }
    }
    Track {
        target,
        prop,
        interp,
        times,
        values,
    }
}

/// Add tracks as one clip; they replace other keys of the same things.
pub(crate) fn add_tracks(s: &mut Scene, block: &str, tracks: Vec<Track>) {
    if tracks.is_empty() {
        return;
    }
    let gone: HashSet<(Id, Prop)> = tracks.iter().map(|t| (t.target, t.prop.group())).collect();
    for c in &mut s.clips {
        c.tracks
            .retain(|t| !gone.contains(&(t.target, t.prop.group())));
    }
    s.clips.retain(|c| !c.tracks.is_empty() || c.src.is_some());
    let mut name = block.to_string();
    while s.clips.iter().any(|c| c.name == name) {
        name.push('_');
    }
    let id = s.alloc_id();
    s.clips.push(Clip {
        id,
        name,
        src: None,
        bind: vec![],
        tracks,
        extras: Extras::new(),
    });
}

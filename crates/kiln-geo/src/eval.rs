// SPDX-FileCopyrightText: 2011-2026 Blender Authors
// SPDX-License-Identifier: GPL-2.0-or-later
//
// Node behaviour ported from Blender 5.3.1 source/blender/nodes/geometry/nodes/:
// node_geo_distribute_points_on_faces.cc (random mode: per-triangle seeds, counts, barycentric
// samples, ids, normals, rotation), node_geo_instance_on_points.cc, node_geo_realize_instances.cc,
// node_geo_set_position.cc, node_geo_transform_geometry.cc, node_geo_mesh_to_points.cc,
// node_geo_curve_resample.cc + geometry/intern/resample_curves.cc (count mode),
// node_geo_curve_to_mesh.cc + geometry/intern/curve_to_mesh_convert.cc and
// blenkernel/intern/curve_poly.cc (tangents, minimum-twist normals).
//! Graph evaluation.
use crate::delaunay::{delaunay, Keep};
use crate::field::{as_b, as_f, as_i, as_v, Ctx, Field, RandTy};
use crate::geom::*;
use crate::hash::{hash2, hash_float3, normal_to_rotation, Rng};
use crate::more::{self, Dom, Op};
use crate::nodes::{spec, Def, In, Spec, Ty};
use crate::prim;
use kiln_ir::{GeoArg, GeoGraph, GeoNode};
use std::collections::HashMap;
use std::f32::consts::TAU;
use std::sync::Arc;

/// A socket value.
#[derive(Clone, Debug)]
pub enum Val {
    Geo(Arc<Geometry>),
    Field(Field),
    Text(String),
}

/// What a graph can see outside itself.
pub struct Env<'a> {
    /// The host object's mesh in its local space (`input`).
    pub host: Option<Arc<Mesh>>,
    /// Host object-to-world.
    pub host_world: M4,
    /// Object name -> (mesh in its local space, object-to-world).
    pub object: &'a ObjectFn<'a>,
    /// Grey pictures (`place mask=`).
    pub picture: &'a PictureFn<'a>,
    /// Where the camera is during the shots (`place fade=`).
    pub eyes: &'a [crate::displace::Eye],
}

/// Picture lookup: file -> grey.
pub type PictureFn<'a> = dyn Fn(&str) -> Result<Arc<crate::displace::Grey>, String> + 'a;

/// Object lookup: name -> (mesh in its local space, object-to-world).
pub type ObjectFn<'a> = dyn Fn(&str) -> Option<(Arc<Mesh>, M4)> + 'a;

/// Evaluation error: node name and message.
#[derive(Clone, Debug, PartialEq)]
pub struct GeoError {
    pub node: String,
    pub msg: String,
}

impl std::fmt::Display for GeoError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.node.is_empty() {
            write!(f, "{}", self.msg)
        } else {
            write!(f, "node '{}': {}", self.node, self.msg)
        }
    }
}

type R<T> = Result<T, GeoError>;

fn err<T>(node: &str, msg: impl Into<String>) -> R<T> {
    Err(GeoError {
        node: node.into(),
        msg: msg.into(),
    })
}

struct Ev<'a> {
    g: &'a GeoGraph,
    env: &'a Env<'a>,
    memo: HashMap<String, Arc<Vec<Val>>>,
    busy: Vec<String>,
}

/// Evaluate `g` to its output geometry.
pub fn eval(g: &GeoGraph, env: &Env) -> R<Geometry> {
    let mut ev = Ev {
        g,
        env,
        memo: HashMap::new(),
        busy: vec![],
    };
    let out = ev.node(&g.out)?;
    match out.first() {
        Some(Val::Geo(x)) => Ok((**x).clone()),
        _ => err(&g.out, "the output node has no geometry output"),
    }
}

/// Inverse of an affine `M4`.
pub fn inverse(m: &M4) -> M4 {
    let a = [m[0], m[1], m[2]].map(|c| [c[0], c[1], c[2]]);
    let x = cross(a[1], a[2]);
    let y = cross(a[2], a[0]);
    let z = cross(a[0], a[1]);
    let det = dot(a[0], x);
    if det.abs() < 1e-30 {
        return IDENT;
    }
    let inv_det = 1.0 / det;
    // rows of the inverse are x, y, z / det -> columns:
    let mut r = IDENT;
    for c in 0..3 {
        r[c] = [x[c] * inv_det, y[c] * inv_det, z[c] * inv_det, 0.0];
    }
    let t = [m[3][0], m[3][1], m[3][2]];
    let it = xdir(&r, t);
    r[3] = [-it[0], -it[1], -it[2], 1.0];
    r
}

impl Ev<'_> {
    fn node(&mut self, name: &str) -> R<Arc<Vec<Val>>> {
        if let Some(v) = self.memo.get(name) {
            return Ok(v.clone());
        }
        if self.busy.iter().any(|b| b == name) {
            return err(name, "cycle in the graph");
        }
        let Some(n) = self.g.node(name) else {
            return err("", format!("no node named '{name}'"));
        };
        let Some(sp) = spec(&n.kind) else {
            return err(name, format!("unknown node kind '{}'", n.kind));
        };
        self.busy.push(name.into());
        let r = self.run(n, sp);
        self.busy.pop();
        let v = Arc::new(r?);
        self.memo.insert(name.into(), v.clone());
        Ok(v)
    }

    fn input(&mut self, n: &GeoNode, i: &In) -> R<Val> {
        match n.arg(i.key) {
            Some(GeoArg::Link { node, socket }) => {
                let outs = self.node(node)?;
                let sp = spec(
                    &self
                        .g
                        .node(node)
                        .map(|x| x.kind.clone())
                        .unwrap_or_default(),
                );
                let k = sp.and_then(|s| s.out(socket));
                match k.and_then(|k| outs.get(k)) {
                    Some(v) => Ok(v.clone()),
                    None => err(&n.name, format!("'{node}' has no output '{socket}'")),
                }
            }
            Some(GeoArg::Num(v)) => {
                if i.ty == Ty::Geo {
                    return err(&n.name, format!("{} needs a node, not a number", i.key));
                }
                Ok(Val::Field(match (i.ty, v.len()) {
                    (Ty::Int, 1) => Field::I(v[0] as i32),
                    (Ty::Bool, 1) => Field::B(v[0] != 0.0),
                    (_, 1) => Field::F(v[0] as f32),
                    (_, _) if v.len() >= 3 => Field::V([v[0] as f32, v[1] as f32, v[2] as f32]),
                    _ => return err(&n.name, format!("{} takes 1 or 3 numbers", i.key)),
                }))
            }
            Some(GeoArg::Text(t)) => Ok(Val::Text(t.clone())),
            None => Ok(match i.def {
                Def::None => match i.ty {
                    Ty::Geo => Val::Geo(Arc::new(Geometry::default())),
                    _ => Val::Text(String::new()),
                },
                Def::F(f) => Val::Field(match i.ty {
                    Ty::Int => Field::I(f as i32),
                    _ => Field::F(f as f32),
                }),
                Def::V(v) => Val::Field(Field::V([v[0] as f32, v[1] as f32, v[2] as f32])),
                Def::B(b) => Val::Field(Field::B(b)),
                Def::E(e) => Val::Text(e.into()),
                Def::Pos => Val::Field(Field::Position),
                Def::Normal => Val::Field(Field::Normal),
                Def::Id => Val::Field(Field::Id),
            }),
        }
    }

    fn geo(&mut self, n: &GeoNode, sp: &Spec, key: &str) -> R<Arc<Geometry>> {
        let i = sp.input(key).expect("spec input");
        match self.input(n, i)? {
            Val::Geo(g) => Ok(g),
            _ => err(&n.name, format!("{key} needs a geometry node")),
        }
    }

    fn field(&mut self, n: &GeoNode, sp: &Spec, key: &str) -> R<Field> {
        let i = sp.input(key).expect("spec input");
        match self.input(n, i)? {
            Val::Field(f) => Ok(f),
            Val::Geo(_) => err(&n.name, format!("{key} needs a value, not geometry")),
            Val::Text(t) => err(&n.name, format!("{key}: '{t}' is not a value")),
        }
    }

    fn text(&mut self, n: &GeoNode, sp: &Spec, key: &str) -> R<String> {
        let i = sp.input(key).expect("spec input");
        match self.input(n, i)? {
            Val::Text(t) => {
                if let Ty::Enum(opts) = i.ty {
                    if !opts.contains(&t.as_str()) {
                        return err(&n.name, format!("{key}={t}: one of {}", opts.join("|")));
                    }
                }
                Ok(t)
            }
            _ => err(&n.name, format!("{key} needs a name")),
        }
    }

    /// A field that is `op` of the inputs `keys`.
    fn call(&mut self, n: &GeoNode, sp: &Spec, op: Op, keys: &[&str]) -> R<Val> {
        let a = keys.iter().map(|k| self.field(n, sp, k));
        Ok(Val::Field(Field::Call(op, a.collect::<R<Vec<_>>>()?)))
    }

    /// The surface at input `key`, with `value` worked out at its vertices.
    fn sampled(&mut self, n: &GeoNode, sp: &Spec, key: &str) -> R<Arc<more::Sampled>> {
        let x = self.geo(n, sp, key)?;
        let v = self.field(n, sp, "value")?;
        let value = x
            .mesh
            .as_ref()
            .map_or(Col::F(vec![]), |m| more::Dom::verts(m).eval(&v));
        Ok(Arc::new(more::Sampled {
            near: more::Near::new(&x, true),
            value,
        }))
    }

    /// Single value of a field input (evaluated on one element).
    fn one(&mut self, n: &GeoNode, sp: &Spec, key: &str) -> R<Col> {
        let f = self.field(n, sp, key)?;
        let attrs = Attrs::new();
        let pos = [[0.0f32; 3]];
        Ok(f.eval(&Ctx {
            n: 1,
            pos: &pos,
            normal: None,
            attrs: &attrs,
        }))
    }
    fn f1(&mut self, n: &GeoNode, sp: &Spec, key: &str) -> R<f32> {
        Ok(as_f(self.one(n, sp, key)?)[0])
    }
    fn i1(&mut self, n: &GeoNode, sp: &Spec, key: &str) -> R<i32> {
        Ok(as_i(self.one(n, sp, key)?)[0])
    }
    fn v1(&mut self, n: &GeoNode, sp: &Spec, key: &str) -> R<V3> {
        Ok(as_v(self.one(n, sp, key)?)[0])
    }

    fn run(&mut self, n: &GeoNode, sp: &Spec) -> R<Vec<Val>> {
        for (k, _) in &n.args {
            if !matches!(sp.kind, "place" | "terrain") && sp.input(k).is_none() {
                let keys: Vec<&str> = sp.ins.iter().map(|i| i.key).collect();
                return err(
                    &n.name,
                    format!("{} has no input '{k}' ({})", sp.kind, keys.join(" ")),
                );
            }
        }
        let g = |x: Geometry| Val::Geo(Arc::new(x));
        let mesh = |m: Mesh| Val::Geo(Arc::new(Geometry::mesh(m)));
        Ok(match sp.kind {
            "input" => vec![g(match &self.env.host {
                Some(m) => Geometry::mesh((**m).clone()),
                None => Geometry::default(),
            })],
            "object" => {
                let name = self.text(n, sp, "obj")?;
                let space = self.text(n, sp, "space")?;
                let Some((m, w)) = (self.env.object)(&name) else {
                    return err(&n.name, format!("no mesh object '{name}'"));
                };
                let mut out = Geometry::mesh((*m).clone());
                if space == "relative" {
                    let rel = mmul(&inverse(&self.env.host_world), &w);
                    out.transform(&rel);
                } else {
                    out.object = Some(name);
                }
                vec![g(out)]
            }
            "grid" => {
                let m = prim::grid(
                    self.f1(n, sp, "size_x")?,
                    self.f1(n, sp, "size_y")?,
                    self.i1(n, sp, "vx")?,
                    self.i1(n, sp, "vy")?,
                );
                vec![mesh(m)]
            }
            "cube" => vec![mesh(prim::cuboid(
                self.v1(n, sp, "size")?,
                self.i1(n, sp, "vx")?,
                self.i1(n, sp, "vy")?,
                self.i1(n, sp, "vz")?,
            ))],
            "sphere" => vec![mesh(prim::uv_sphere(
                self.f1(n, sp, "r")?,
                self.i1(n, sp, "seg")?,
                self.i1(n, sp, "rings")?,
            ))],
            "cylinder" | "cone" => {
                let fill =
                    prim::Fill::parse(&self.text(n, sp, "fill")?).unwrap_or(prim::Fill::Ngon);
                let (r1, r2) = if sp.kind == "cylinder" {
                    let r = self.f1(n, sp, "r")?;
                    (r, r)
                } else {
                    (self.f1(n, sp, "r1")?, self.f1(n, sp, "r2")?)
                };
                let depth = self.f1(n, sp, "depth")?;
                let mut m = prim::cone(
                    r1,
                    r2,
                    depth,
                    self.i1(n, sp, "verts")?,
                    self.i1(n, sp, "side")?,
                    self.i1(n, sp, "fill_seg")?,
                    fill,
                );
                if sp.kind == "cone" {
                    // the Cone node sits on z=0 (`mesh_translate(0, 0, depth / 2)`)
                    for p in &mut m.pos {
                        p[2] += depth * 0.5;
                    }
                }
                vec![mesh(m)]
            }
            "circle" => {
                let fill =
                    prim::Fill::parse(&self.text(n, sp, "fill")?).unwrap_or(prim::Fill::None);
                vec![mesh(prim::circle(
                    self.f1(n, sp, "r")?,
                    self.i1(n, sp, "verts")?,
                    fill,
                ))]
            }
            "line" => {
                let count = self.i1(n, sp, "count")?;
                let start = self.v1(n, sp, "start")?;
                let off = self.v1(n, sp, "offset")?;
                let m = if self.text(n, sp, "mode")? == "end" {
                    if count == 1 {
                        prim::line(start, [0.0; 3], 1)
                    } else {
                        let d = mul(sub(off, start), 1.0 / (count - 1).max(1) as f32);
                        prim::line(start, d, count)
                    }
                } else {
                    prim::line(start, off, count)
                };
                vec![mesh(m)]
            }
            "curve_line" => vec![g(Geometry {
                curves: Some(prim::curve_line(
                    self.v1(n, sp, "start")?,
                    self.v1(n, sp, "end")?,
                )),
                ..Default::default()
            })],
            "curve_circle" => vec![g(Geometry {
                curves: Some(prim::curve_circle(
                    self.i1(n, sp, "res")?,
                    self.f1(n, sp, "r")?,
                )),
                ..Default::default()
            })],
            "transform" => {
                let mut x = (*self.geo(n, sp, "geo")?).clone();
                let m = loc_rot_scale(
                    self.v1(n, sp, "pos")?,
                    &euler_m3(self.v1(n, sp, "rot")?),
                    self.v1(n, sp, "scale")?,
                );
                x.transform(&m);
                vec![g(x)]
            }
            "join" => {
                let mut out = Geometry::default();
                for k in ["a", "b", "c", "d"] {
                    let x = self.geo(n, sp, k)?;
                    out.join(&x);
                }
                vec![g(out)]
            }
            "terrain" => {
                return err(
                    &n.name,
                    "terrain is a line of its own: geo Land terrain size=1000".to_string(),
                )
            }
            "place" => {
                let on = match n.arg("on") {
                    Some(kiln_ir::GeoArg::Text(t)) => (self.env.object)(t),
                    _ => self.env.host.clone().map(|m| (m, self.env.host_world)),
                };
                let Some((m, w)) = on else {
                    return err(&n.name, "on= needs an object with a mesh".to_string());
                };
                let ground = crate::place::Ground {
                    mesh: m,
                    world: w,
                    host: self.env.host_world,
                    object: self.env.object,
                    picture: self.env.picture,
                    eyes: self.env.eyes,
                };
                let inst = crate::place::place(n, &ground).or_else(|e| err(&n.name, e))?;
                // a host that is its own ground keeps its mesh
                let own = n
                    .arg("on")
                    .is_none()
                    .then_some(self.env.host.as_deref())
                    .flatten();
                vec![g(Geometry {
                    inst: Some(inst),
                    mesh: own.cloned(),
                    ..Default::default()
                })]
            }
            "scatter" => {
                let src = self.geo(n, sp, "mesh")?;
                let density = self.field(n, sp, "density")?;
                // node_geo_exec: `Seed * 5383843`
                let seed = self.i1(n, sp, "seed")?.wrapping_mul(5383843);
                let sel = self.field(n, sp, "sel")?;
                let pts = match &src.mesh {
                    Some(m) => scatter(m, &density, seed, &sel, &n.name),
                    None => Points::default(),
                };
                vec![
                    g(Geometry {
                        points: Some(pts),
                        ..Default::default()
                    }),
                    Val::Field(Field::Attr(format!("{}.normal", n.name))),
                    Val::Field(Field::Attr(format!("{}.rotation", n.name))),
                ]
            }
            "instance" => {
                let pg = self.geo(n, sp, "points")?;
                let ig = self.geo(n, sp, "inst")?;
                let sel = self.field(n, sp, "sel")?;
                let rot = self.field(n, sp, "rot")?;
                let scale = self.field(n, sp, "scale")?;
                vec![g(instance(&pg, &ig, &sel, &rot, &scale))]
            }
            "realize" => {
                let x = self.geo(n, sp, "geo")?;
                vec![g(realize(&x, self.env, 0))]
            }
            "set_pos" => {
                let mut x = (*self.geo(n, sp, "geo")?).clone();
                let sel = self.field(n, sp, "sel")?;
                let pos = self.field(n, sp, "pos")?;
                let off = self.field(n, sp, "offset")?;
                set_pos(&mut x, &sel, &pos, &off);
                vec![g(x)]
            }
            "mesh_to_points" => {
                let x = self.geo(n, sp, "mesh")?;
                let faces = self.text(n, sp, "mode")? == "faces";
                let r = self.f1(n, sp, "radius")?;
                let mut p = Points::default();
                if let Some(m) = &x.mesh {
                    if faces {
                        for f in 0..m.faces() {
                            let vs = m.face(f);
                            let mut c = [0.0f32; 3];
                            for v in vs {
                                c = add(c, m.pos[*v as usize]);
                            }
                            p.pos.push(mul(c, 1.0 / vs.len() as f32));
                        }
                    } else {
                        p.pos = m.pos.clone();
                        p.attrs = m.attrs.clone();
                    }
                    p.radius = vec![r; p.pos.len()];
                }
                vec![g(Geometry {
                    points: Some(p),
                    ..Default::default()
                })]
            }
            "resample" => {
                let x = self.geo(n, sp, "curve")?;
                let count = self.i1(n, sp, "count")?.max(1) as usize;
                let mut out = (*x).clone();
                out.object = None;
                if let Some(c) = &mut out.curves {
                    for cu in &mut c.curves {
                        cu.pts = resample(&cu.pts, cu.cyclic, count);
                    }
                }
                vec![g(out)]
            }
            "curve_to_mesh" => {
                let c = self.geo(n, sp, "curve")?;
                let p = self.geo(n, sp, "profile")?;
                let caps = as_b(self.one(n, sp, "caps")?)[0];
                let mut out = Mesh::default();
                if let Some(cs) = &c.curves {
                    let prof: Vec<Curve> = match &p.curves {
                        Some(pc) if !pc.curves.is_empty() => pc.curves.clone(),
                        _ => vec![Curve {
                            pts: vec![[0.0; 3]],
                            cyclic: false,
                        }],
                    };
                    for main in &cs.curves {
                        for pr in &prof {
                            out.join(&curve_to_mesh(main, pr, caps));
                        }
                    }
                }
                vec![mesh(out)]
            }
            "random" => {
                let ty = match self.text(n, sp, "type")?.as_str() {
                    "vector" => RandTy::Vector,
                    "int" => RandTy::Int,
                    "bool" => RandTy::Bool,
                    _ => RandTy::Float,
                };
                vec![Val::Field(Field::Random {
                    ty,
                    min: Box::new(self.field(n, sp, "min")?),
                    max: Box::new(self.field(n, sp, "max")?),
                    prob: Box::new(self.field(n, sp, "prob")?),
                    id: Box::new(self.field(n, sp, "id")?),
                    seed: Box::new(self.field(n, sp, "seed")?),
                })]
            }
            "math" => {
                let op = self.text(n, sp, "op")?;
                let a = [
                    self.field(n, sp, "a")?,
                    self.field(n, sp, "b")?,
                    self.field(n, sp, "c")?,
                ];
                vec![Val::Field(Field::Math(op, Box::new(a)))]
            }
            "vmath" => {
                let op = self.text(n, sp, "op")?;
                let a = [
                    self.field(n, sp, "a")?,
                    self.field(n, sp, "b")?,
                    self.field(n, sp, "s")?,
                ];
                vec![
                    Val::Field(Field::VMath(op.clone(), Box::new(a.clone()))),
                    Val::Field(Field::VMathF(op, Box::new(a))),
                ]
            }
            "pos" => vec![Val::Field(Field::Position)],
            "normal" => vec![Val::Field(Field::Normal)],
            "index" => vec![Val::Field(Field::Index)],
            "id" => vec![Val::Field(Field::Id)],
            "combine" => {
                let a = [
                    self.field(n, sp, "x")?,
                    self.field(n, sp, "y")?,
                    self.field(n, sp, "z")?,
                ];
                vec![Val::Field(Field::Combine(Box::new(a)))]
            }
            "separate" => {
                let v = self.field(n, sp, "v")?;
                (0..3u8)
                    .map(|k| Val::Field(Field::Separate(Box::new(v.clone()), k)))
                    .collect()
            }
            "map" => {
                let op = Op::Map(self.text(n, sp, "mode")?, self.text(n, sp, "clamp")? == "1");
                let keys = ["v", "from_min", "from_max", "to_min", "to_max", "steps"];
                vec![self.call(n, sp, op, &keys)?]
            }
            "mix" => vec![self.call(n, sp, Op::Mix, &["a", "b", "t"])?],
            "switch" => {
                let ends = ["a", "b"].map(|k| self.input(n, sp.input(k).expect("spec input")));
                if ends.iter().any(|e| matches!(e, Ok(Val::Geo(_)))) {
                    let on = as_b(self.one(n, sp, "on")?)[0];
                    let [a, b] = ends;
                    match if on { b? } else { a? } {
                        Val::Geo(x) => vec![Val::Geo(x)],
                        // the side that was left out
                        _ => vec![g(Geometry::default())],
                    }
                } else {
                    vec![self.call(n, sp, Op::Switch, &["a", "b", "on"])?]
                }
            }
            "compare" => {
                let op = Op::Compare(self.text(n, sp, "op")?);
                vec![self.call(n, sp, op, &["a", "b", "eps"])?]
            }
            "bool" => {
                let op = Op::Bool(self.text(n, sp, "op")?);
                vec![self.call(n, sp, op, &["a", "b"])?]
            }
            "clamp" => {
                let a = [
                    self.field(n, sp, "v")?,
                    self.field(n, sp, "min")?,
                    self.field(n, sp, "max")?,
                ];
                vec![Val::Field(Field::Math("clamp".into(), Box::new(a)))]
            }
            "noise" => {
                let keys = ["at", "scale", "detail", "rough", "lac", "distort"];
                vec![
                    self.call(n, sp, Op::Noise(false), &keys)?,
                    self.call(n, sp, Op::Noise(true), &keys)?,
                ]
            }
            "near" => {
                let x = self.geo(n, sp, "geo")?;
                let near = Arc::new(more::Near::new(&x, self.text(n, sp, "to")? == "faces"));
                vec![
                    self.call(n, sp, Op::Near(near.clone(), false), &["at"])?,
                    self.call(n, sp, Op::Near(near, true), &["at"])?,
                ]
            }
            "voronoi" => {
                let keys = [
                    "at", "scale", "detail", "rough", "lac", "smooth", "exp", "random",
                ];
                let of = |list: &[&str], t: String| {
                    list.iter().position(|a| *a == t).unwrap_or(0) as u32
                };
                let feature = of(more::FEATURE, self.text(n, sp, "feature")?);
                let metric = of(more::METRIC, self.text(n, sp, "metric")?);
                (0..3)
                    .map(|k| self.call(n, sp, Op::Voronoi(feature, metric, k), &keys))
                    .collect::<R<Vec<_>>>()?
            }
            "raycast" => {
                let s = self.sampled(n, sp, "geo")?;
                (0..5)
                    .map(|k| self.call(n, sp, Op::Ray(s.clone(), k), &["at", "dir", "length"]))
                    .collect::<R<Vec<_>>>()?
            }
            "sample_index" => {
                let x = self.geo(n, sp, "geo")?;
                let dom = match (
                    self.text(n, sp, "domain")?.as_str(),
                    &x.mesh,
                    &x.points,
                    &x.inst,
                ) {
                    ("faces", Some(m), ..) => Some(more::Dom::faces(m)),
                    ("points", Some(m), ..) => Some(more::Dom::verts(m)),
                    ("points", _, Some(p), _) => Some(more::Dom::points(p)),
                    ("instances", .., Some(i)) => Some(more::Dom::instances(i)),
                    _ => None,
                };
                let v = self.field(n, sp, "value")?;
                let c = dom.map_or(Col::F(vec![]), |d| d.eval(&v));
                let hold = as_b(self.one(n, sp, "clamp")?)[0];
                vec![self.call(n, sp, Op::Pick(Arc::new(c), hold), &["index"])?]
            }
            "sample_nearest" => {
                let x = self.geo(n, sp, "geo")?;
                let face = self.text(n, sp, "domain")? == "faces";
                let near = Arc::new(more::Near::new(&x, face));
                vec![self.call(n, sp, Op::Nearest(near, face), &["at"])?]
            }
            "sample_surface" => {
                let s = self.sampled(n, sp, "geo")?;
                vec![
                    self.call(n, sp, Op::Surface(s.clone(), true), &["at"])?,
                    self.call(n, sp, Op::Surface(s, false), &["at"])?,
                ]
            }
            "align" => {
                let at = |t: String| more::AXIS.iter().position(|a| *a == t);
                let axis = at(self.text(n, sp, "axis")?).unwrap_or(2);
                let op = Op::Align(axis, at(self.text(n, sp, "pivot")?));
                vec![self.call(n, sp, op, &["rot", "t", "to"])?]
            }
            "attr" => vec![Val::Field(Field::Attr(self.text(n, sp, "name")?))],
            "store" => {
                let mut x = (*self.geo(n, sp, "geo")?).clone();
                let name = self.text(n, sp, "name")?;
                if name.is_empty() {
                    return err(&n.name, "store needs a name, e.g. name=color");
                }
                let (val, sel) = (self.field(n, sp, "value")?, self.field(n, sp, "sel")?);
                more::store(&mut x, &self.text(n, sp, "domain")?, &name, &val, &sel);
                vec![g(x)]
            }
            "extrude" => {
                let x = self.geo(n, sp, "mesh")?;
                let (sel, off) = (self.field(n, sp, "sel")?, self.field(n, sp, "offset")?);
                let scale = self.field(n, sp, "scale")?;
                let each = as_b(self.one(n, sp, "each")?)[0];
                let m = x.mesh.clone().unwrap_or_default();
                vec![
                    mesh(more::extrude(&m, &sel, &off, &scale, each, &n.name)),
                    Val::Field(Field::Attr(format!("{}.top", n.name))),
                    Val::Field(Field::Attr(format!("{}.side", n.name))),
                ]
            }
            "scale_faces" => {
                let mut x = (*self.geo(n, sp, "geo")?).clone();
                let (sel, scale) = (self.field(n, sp, "sel")?, self.field(n, sp, "scale")?);
                let center = self.field(n, sp, "center")?;
                x.object = None;
                if let Some(m) = &mut x.mesh {
                    more::scale_faces(m, &sel, &scale, &center);
                }
                vec![g(x)]
            }
            "subdivide" => {
                let mut x = (*self.geo(n, sp, "mesh")?).clone();
                for _ in 0..self.i1(n, sp, "level")?.clamp(0, 6) {
                    x.object = None;
                    x.mesh = x.mesh.as_ref().map(more::subdivide);
                }
                vec![g(x)]
            }
            "delete" | "split" => {
                let x = self.geo(n, sp, "geo")?;
                let sel = self.field(n, sp, "sel")?;
                let dom = self.text(n, sp, "domain")?;
                let rest = g(more::part(&x, &sel, &dom, false));
                if sp.kind == "delete" {
                    vec![rest]
                } else {
                    vec![g(more::part(&x, &sel, &dom, true)), rest]
                }
            }
            "weld" => {
                let mut x = (*self.geo(n, sp, "geo")?).clone();
                more::weld(&mut x, &self.field(n, sp, "sel")?, self.f1(n, sp, "dist")?);
                vec![g(x)]
            }
            "shade" | "flip" => {
                let mut x = (*self.geo(n, sp, "mesh")?).clone();
                let sel = self.field(n, sp, "sel")?;
                x.object = None;
                if let Some(m) = &mut x.mesh {
                    if sp.kind == "flip" {
                        more::flip(m, &sel);
                    } else {
                        let on = self.field(n, sp, "smooth")?;
                        more::shade(m, &sel, &on, self.f1(n, sp, "angle")?);
                    }
                }
                vec![g(x)]
            }
            "bounds" => {
                let x = self.geo(n, sp, "geo")?;
                let (b, [lo, hi]) = more::bounds(&x, &|r| resolve(r, self.env));
                vec![g(b), Val::Field(Field::V(lo)), Val::Field(Field::V(hi))]
            }
            "move_inst" | "turn_inst" | "scale_inst" => {
                let mut x = (*self.geo(n, sp, "inst")?).clone();
                let (sel, by) = (self.field(n, sp, "sel")?, self.field(n, sp, "by")?);
                let pivot = match sp.input("pivot") {
                    Some(_) => self.field(n, sp, "pivot")?,
                    None => Field::V([0.0; 3]),
                };
                let own = self.field(n, sp, "own")?;
                more::instances(&mut x, sp.kind, &sel, &by, &pivot, &own);
                vec![g(x)]
            }
            "points" => {
                let count = self.i1(n, sp, "count")?.clamp(0, 10_000_000) as usize;
                let (pos, r) = (self.field(n, sp, "pos")?, self.f1(n, sp, "radius")?);
                vec![g(Geometry {
                    points: Some(more::points(count, &pos, r)),
                    ..Default::default()
                })]
            }
            "ico" => vec![mesh(more::ico(
                self.f1(n, sp, "r")?,
                self.i1(n, sp, "sub")?,
            ))],
            "spiral" => {
                let turns = self.f1(n, sp, "turns")?;
                let steps = ((self.i1(n, sp, "res")? as f32 * turns) as usize).clamp(1, 1_000_000);
                let (r1, r2) = (self.f1(n, sp, "r1")?, self.f1(n, sp, "r2")?);
                let h = self.f1(n, sp, "height")?;
                let way = if as_b(self.one(n, sp, "reverse")?)[0] {
                    1.0
                } else {
                    -1.0
                };
                vec![g(more::curve(steps + 1, false, |k| {
                    let t = k as f32 / steps as f32;
                    let (s, c) = (way * TAU * turns * t).sin_cos();
                    let r = r1 + (r2 - r1) * t;
                    [r * c, r * s, h * t]
                }))]
            }
            "star" => {
                let count = self.i1(n, sp, "points")?.clamp(3, 100_000) as usize;
                let (r1, r2) = (self.f1(n, sp, "r1")?, self.f1(n, sp, "r2")?);
                let twist = self.f1(n, sp, "twist")?;
                vec![g(more::curve(count * 2, true, |k| {
                    let (r, by) = if k % 2 == 0 { (r2, 0.0) } else { (r1, twist) };
                    let (s, c) = (TAU * k as f32 / (count * 2) as f32 + by).sin_cos();
                    [r * c, r * s, 0.0]
                }))]
            }
            "rect" => {
                let (x, y) = (self.f1(n, sp, "x")? * 0.5, self.f1(n, sp, "y")? * 0.5);
                let at = [[x, y, 0.0], [-x, y, 0.0], [-x, -y, 0.0], [x, -y, 0.0]];
                vec![g(more::curve(4, true, |k| at[k]))]
            }
            "arc" => {
                let res = self.i1(n, sp, "res")?.clamp(2, 1_000_000) as usize;
                let (r, start) = (self.f1(n, sp, "r")?, self.f1(n, sp, "start")?);
                let sweep = self.f1(n, sp, "sweep")?;
                vec![g(more::curve(res, false, |k| {
                    let (s, c) = (start + sweep * k as f32 / (res - 1) as f32).sin_cos();
                    [r * c, r * s, 0.0]
                }))]
            }
            "bezier" => {
                let res = self.i1(n, sp, "res")?.clamp(1, 1_000_000) as usize;
                let p = [
                    self.v1(n, sp, "start")?,
                    self.v1(n, sp, "h1")?,
                    self.v1(n, sp, "h2")?,
                    self.v1(n, sp, "end")?,
                ];
                vec![g(more::curve(res + 1, false, |k| {
                    let t = k as f32 / res as f32;
                    let u = 1.0 - t;
                    let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
                    (0..4).fold([0.0; 3], |s, i| add(s, mul(p[i], w[i])))
                }))]
            }
            "trim" => {
                let x = self.geo(n, sp, "curve")?;
                let (a, b) = (self.f1(n, sp, "start")?, self.f1(n, sp, "end")?);
                let of = |c: &Curves| Curves {
                    curves: c.curves.iter().map(|c| more::trim(c, a, b)).collect(),
                };
                vec![g(Geometry {
                    curves: x.curves.as_ref().map(of),
                    ..Default::default()
                })]
            }
            "to_points" => {
                let x = self.geo(n, sp, "curve")?;
                let count = self.i1(n, sp, "count")?.clamp(1, 1_000_000) as usize;
                let cs = x.curves.clone().unwrap_or_default();
                let mut out = vec![g(Geometry {
                    points: Some(more::to_points(&cs, count, &n.name)),
                    ..Default::default()
                })];
                for k in ["tangent", "normal", "rot"] {
                    out.push(Val::Field(Field::Attr(format!("{}.{k}", n.name))));
                }
                out
            }
            "fill" => {
                let x = self.geo(n, sp, "curve")?;
                let cs = x.curves.clone().unwrap_or_default();
                vec![mesh(more::fill(&cs).or_else(|e| err(&n.name, e))?)]
            }
            "delaunay" => {
                let x = self.geo(n, sp, "geo")?;
                let rule = self.text(n, sp, "rule")?;
                let keep = match self.text(n, sp, "mode")?.as_str() {
                    "full" => Keep::Full,
                    "inside" => Keep::Inside,
                    _ if rule == "nonzero" => Keep::NonZero,
                    _ => Keep::EvenOdd,
                };
                let (mut m, new) = delaunay(&x, keep).or_else(|e| err(&n.name, e))?;
                let name = format!("{}.crossing", n.name);
                m.attrs.insert(name.clone(), Col::B(new));
                vec![mesh(m), Val::Field(Field::Attr(name))]
            }
            k => return err(&n.name, format!("node kind '{k}' is not evaluated")),
        })
    }
}

/// `area_tri_v3` (`cross_tri_v3` order).
fn area_tri(a: V3, b: V3, c: V3) -> f32 {
    len(cross(sub(a, b), sub(b, c))) * 0.5
}

/// `mix3`.
fn mix3(w: V3, a: V3, b: V3, c: V3) -> V3 {
    [0, 1, 2].map(|k| a[k] * w[0] + b[k] * w[1] + c[k] * w[2])
}

/// Distribute Points on Faces, random mode.
pub fn scatter(m: &Mesh, density: &Field, seed: i32, sel: &Field, node: &str) -> Points {
    let tris = m.corner_tris();
    let simple = density.is_const() && matches!(sel, Field::B(true));
    let corner_d: Vec<f32> = if simple {
        vec![]
    } else if !m.face_attrs.is_empty() {
        let at = Dom::corners(m);
        let d = as_f(at.eval(density)).into_iter().zip(at.sel(sel));
        d.map(|(d, s)| if s { d.max(0.0) } else { 0.0 }).collect()
    } else {
        let vn = m.vert_normals();
        let cx = Ctx {
            n: m.pos.len(),
            pos: &m.pos,
            normal: Some(&vn),
            attrs: &m.attrs,
        };
        let d: Vec<f32> = as_f(density.eval(&cx))
            .into_iter()
            .map(|x| x.max(0.0))
            .collect();
        let s = as_b(sel.eval(&cx));
        m.corner_verts
            .iter()
            .map(|v| if s[*v as usize] { d[*v as usize] } else { 0.0 })
            .collect()
    };
    let dconst = match density {
        Field::F(v) => v.max(0.0),
        Field::I(v) => (*v).max(0) as f32,
        _ => 0.0,
    };
    let p = |c: u32| m.pos[m.corner_verts[c as usize] as usize];
    let mut counts = Vec::with_capacity(tris.len());
    for (ti, t) in tris.iter().enumerate() {
        let d = if simple {
            dconst
        } else {
            (corner_d[t[0] as usize] + corner_d[t[1] as usize] + corner_d[t[2] as usize]) / 3.0
        };
        let area = area_tri(p(t[0]), p(t[1]), p(t[2]));
        let mut rng = Rng::new(hash2(ti as u32, seed as u32));
        counts.push(rng.round_probabilistic(area * d).max(0) as usize);
    }
    let total: usize = counts.iter().sum();
    let mut pos = Vec::with_capacity(total);
    let mut bary = Vec::with_capacity(total);
    let mut tri_of = Vec::with_capacity(total);
    for (ti, t) in tris.iter().enumerate() {
        if counts[ti] == 0 {
            continue;
        }
        let (a, b, c) = (p(t[0]), p(t[1]), p(t[2]));
        let mut rng = Rng::new(hash2(ti as u32, seed as u32));
        rng.skip(1);
        for _ in 0..counts[ti] {
            let w = rng.bary();
            pos.push(mix3(w, a, b, c));
            bary.push(w);
            tri_of.push(ti);
        }
    }
    let ids: Vec<i32> = bary
        .iter()
        .zip(&tri_of)
        .map(|(w, ti)| hash2(hash_float3(*w), *ti as u32) as i32)
        .collect();
    // normals by the mesh's normal domain
    let normals: Vec<V3> = if let Some(cn) = &m.corner_normals {
        bary.iter()
            .zip(&tri_of)
            .map(|(w, ti)| {
                let t = tris[*ti];
                norm(mix3(
                    *w,
                    cn[t[0] as usize],
                    cn[t[1] as usize],
                    cn[t[2] as usize],
                ))
            })
            .collect()
    } else if m.smooth {
        let vn = m.vert_normals();
        let v = |c: u32| vn[m.corner_verts[c as usize] as usize];
        bary.iter()
            .zip(&tri_of)
            .map(|(w, ti)| {
                let t = tris[*ti];
                norm(mix3(*w, v(t[0]), v(t[1]), v(t[2])))
            })
            .collect()
    } else {
        let cf = m.corner_faces();
        let fnorm: Vec<V3> = (0..m.faces()).map(|f| m.face_normal(f)).collect();
        tri_of
            .iter()
            .map(|ti| fnorm[cf[tris[*ti][0] as usize] as usize])
            .collect()
    };
    let rots: Vec<V3> = normals
        .iter()
        .map(|nr| m3_euler(&quat_m3(normal_to_rotation(*nr))))
        .collect();
    let mut attrs = Attrs::new();
    attrs.insert("id".into(), Col::I(ids));
    attrs.insert(format!("{node}.normal"), Col::V(normals));
    attrs.insert(format!("{node}.rotation"), Col::V(rots));
    Points {
        radius: vec![0.05; pos.len()],
        pos,
        attrs,
    }
}

/// Instance on Points.
pub fn instance(pg: &Geometry, ig: &Geometry, sel: &Field, rot: &Field, scale: &Field) -> Geometry {
    let mut out = Instances::default();
    if ig.is_empty() {
        return Geometry::default();
    }
    let r = match &ig.object {
        Some(name) => InstRef::Object(name.clone()),
        None => InstRef::Geo(Arc::new(ig.clone())),
    };
    out.refs.push(r);
    let mut put = |pos: &[V3], normal: Option<&[V3]>, attrs: &Attrs| {
        let cx = Ctx {
            n: pos.len(),
            pos,
            normal,
            attrs,
        };
        let s = as_b(sel.eval(&cx));
        let rv = as_v(rot.eval(&cx));
        let sv = as_v(scale.eval(&cx));
        let idx: Vec<usize> = (0..pos.len()).filter(|i| s[*i]).collect();
        let mut part = Instances {
            refs: vec![],
            refi: vec![0; idx.len()],
            xf: idx
                .iter()
                .map(|&i| loc_rot_scale(pos[i], &euler_m3(rv[i]), sv[i]))
                .collect(),
            attrs: attrs
                .iter()
                .filter(|(_, c)| c.len() == pos.len())
                .map(|(k, c)| (k.clone(), c.gather(&idx)))
                .collect(),
        };
        let (na, nb) = (out.len(), part.len());
        out.refi.append(&mut part.refi);
        out.xf.append(&mut part.xf);
        join_attrs(&mut out.attrs, na, &part.attrs, nb);
    };
    if let Some(m) = &pg.mesh {
        let vn = m.vert_normals();
        put(&m.pos, Some(&vn), &more::vert_attrs(m));
    }
    if let Some(p) = &pg.points {
        put(&p.pos, None, &p.attrs);
    }
    if let Some(c) = &pg.curves {
        let pts: Vec<V3> = c
            .curves
            .iter()
            .flat_map(|c| c.pts.iter().copied())
            .collect();
        put(&pts, None, &Attrs::new());
    }
    Geometry {
        inst: Some(out),
        ..Default::default()
    }
}

/// Geometry an instance shows.
pub fn resolve(r: &InstRef, env: &Env) -> Arc<Geometry> {
    match r {
        InstRef::Geo(g) => g.clone(),
        InstRef::Object(name) => match (env.object)(name) {
            Some((m, _)) => Arc::new(Geometry::mesh((*m).clone())),
            None => Arc::new(Geometry::default()),
        },
    }
}

/// Realize Instances (nested instances too).
pub fn realize(g: &Geometry, env: &Env, depth: usize) -> Geometry {
    let mut out = Geometry {
        mesh: g.mesh.clone(),
        points: g.points.clone(),
        curves: g.curves.clone(),
        inst: None,
        object: None,
    };
    let Some(inst) = &g.inst else {
        return out;
    };
    if depth > 16 {
        return out;
    }
    let refs: Vec<Geometry> = inst
        .refs
        .iter()
        .map(|r| realize(&resolve(r, env), env, depth + 1))
        .collect();
    for k in 0..inst.len() {
        let mut part = refs[inst.refi[k] as usize].clone();
        part.transform(&inst.xf[k]);
        // instance attributes reach every element (unless the element has its own)
        let one = [k];
        for (name, col) in &inst.attrs {
            let v = col.gather(&one);
            let spread = |n: usize| {
                let idx = vec![0usize; n];
                v.gather(&idx)
            };
            if let Some(m) = &mut part.mesh {
                let n = m.pos.len();
                m.attrs.entry(name.clone()).or_insert_with(|| spread(n));
            }
            if let Some(p) = &mut part.points {
                let n = p.pos.len();
                p.attrs.entry(name.clone()).or_insert_with(|| spread(n));
            }
        }
        out.join(&part);
    }
    out
}

/// Set Position on every component.
pub fn set_pos(g: &mut Geometry, sel: &Field, pos: &Field, off: &Field) {
    g.object = None;
    let apply = |p: &mut Vec<V3>, normal: Option<&[V3]>, attrs: &Attrs| {
        let cx = Ctx {
            n: p.len(),
            pos: p,
            normal,
            attrs,
        };
        let s = as_b(sel.eval(&cx));
        let np = as_v(pos.eval(&cx));
        let o = as_v(off.eval(&cx));
        for (i, v) in p.iter_mut().enumerate() {
            if s[i] {
                *v = add(np[i], o[i]);
            }
        }
    };
    if let Some(m) = &mut g.mesh {
        let vn = m.vert_normals();
        let attrs = more::vert_attrs(m);
        apply(&mut m.pos, Some(&vn), &attrs);
        m.corner_normals = None;
    }
    if let Some(p) = &mut g.points {
        let attrs = p.attrs.clone();
        apply(&mut p.pos, None, &attrs);
    }
    if let Some(c) = &mut g.curves {
        let mut pts: Vec<V3> = c
            .curves
            .iter()
            .flat_map(|c| c.pts.iter().copied())
            .collect();
        apply(&mut pts, None, &Attrs::new());
        let mut it = pts.into_iter();
        for cu in &mut c.curves {
            for v in &mut cu.pts {
                *v = it.next().unwrap_or(*v);
            }
        }
    }
    if let Some(i) = &mut g.inst {
        let mut t: Vec<V3> = i.xf.iter().map(|m| [m[3][0], m[3][1], m[3][2]]).collect();
        let attrs = i.attrs.clone();
        apply(&mut t, None, &attrs);
        for (m, v) in i.xf.iter_mut().zip(t) {
            m[3] = [v[0], v[1], v[2], 1.0];
        }
    }
}

/// Resample a poly curve to `count` points evenly spaced by length.
pub fn resample(pts: &[V3], cyclic: bool, count: usize) -> Vec<V3> {
    if pts.len() < 2 {
        return vec![pts.first().copied().unwrap_or([0.0; 3]); count];
    }
    let mut seg: Vec<(V3, V3, f32)> = pts
        .windows(2)
        .map(|w| (w[0], w[1], len(sub(w[1], w[0]))))
        .collect();
    if cyclic {
        let (a, b) = (pts[pts.len() - 1], pts[0]);
        seg.push((a, b, len(sub(b, a))));
    }
    let total: f32 = seg.iter().map(|s| s.2).sum();
    let steps = if cyclic {
        count
    } else {
        count.saturating_sub(1).max(1)
    };
    let step = total / steps as f32;
    let mut out = Vec::with_capacity(count);
    let (mut si, mut acc) = (0usize, 0.0f32);
    for k in 0..count {
        if !cyclic && k == count - 1 && count > 1 {
            out.push(*pts.last().unwrap());
            break;
        }
        let t = step * k as f32;
        while si + 1 < seg.len() && acc + seg[si].2 < t {
            acc += seg[si].2;
            si += 1;
        }
        let (a, b, l) = seg[si];
        let f = if l > 0.0 {
            ((t - acc) / l).clamp(0.0, 1.0)
        } else {
            0.0
        };
        out.push(add(a, mul(sub(b, a), f)));
    }
    out
}

/// `calculate_tangents` (poly).
pub fn tangents(p: &[V3], cyclic: bool) -> Vec<V3> {
    let n = p.len();
    let mut t = vec![[0.0f32, 0.0, 1.0]; n];
    if n < 2 {
        return t;
    }
    let delta_dir = |a: V3, b: V3| -> Option<V3> {
        let d = sub(b, a);
        let l = len(d);
        if l < 1e-9 {
            None
        } else {
            Some(mul(d, 1.0 / l))
        }
    };
    let Some(first) = (0..n - 1).find(|&i| delta_dir(p[i], p[i + 1]).is_some()) else {
        return t;
    };
    let fd = delta_dir(p[first], p[first + 1]).unwrap_or([0.0, 0.0, 1.0]);
    for v in t.iter_mut().take(first + 1) {
        *v = fd;
    }
    let mut prev = fd;
    let mut prev_eq = false;
    let bisect = |pos: V3, next: V3, prev: &mut V3, prev_eq: &mut bool| -> V3 {
        let was = *prev_eq;
        let nd = sub(next, pos);
        let nl = len(nd);
        *prev_eq = nl < 1e-9;
        if *prev_eq {
            return *prev;
        }
        let pd = *prev;
        *prev = mul(nd, 1.0 / nl);
        if was {
            return *prev;
        }
        let tg = add(pd, *prev);
        let l = len(tg);
        if l < 0.6627619 {
            if l < 2e-7 {
                return *prev;
            }
            let bin = cross(*prev, pd);
            let nor = sub(*prev, pd);
            return norm(cross(bin, nor));
        }
        mul(tg, 1.0 / l)
    };
    for i in first + 1..n - 1 {
        t[i] = bisect(p[i], p[i + 1], &mut prev, &mut prev_eq);
    }
    if cyclic {
        t[n - 1] = bisect(p[n - 1], p[0], &mut prev, &mut prev_eq);
        t[0] = bisect(p[0], p[1], &mut prev, &mut prev_eq);
    } else {
        t[n - 1] = delta_dir(p[n - 2], p[n - 1]).unwrap_or(prev);
    }
    t
}

/// Rotate `v` around unit `axis` by `angle` (`rotate_direction_around_axis`).
fn rotate_axis(v: V3, axis: V3, angle: f32) -> V3 {
    let (s, c) = angle.sin_cos();
    let along = mul(axis, dot(axis, v));
    let perp = sub(v, along);
    add(add(along, mul(perp, c)), mul(cross(axis, perp), s))
}

/// `calculate_normals_minimum`.
pub fn normals_min_twist(t: &[V3], cyclic: bool) -> Vec<V3> {
    let n = t.len();
    let mut nr = vec![[0.0f32; 3]; n];
    if n == 0 {
        return nr;
    }
    let f = t[0];
    nr[0] = if f[0].abs() + f[1].abs() < 1e-4 {
        [1.0, 0.0, 0.0]
    } else {
        norm([f[1], -f[0], 0.0])
    };
    let next = |ln: V3, lt: V3, ct: V3| -> V3 {
        if lt == [0.0; 3] || ct == [0.0; 3] {
            return ln;
        }
        let ang = angle_normalized(lt, ct);
        if ang != 0.0 {
            let axis = norm(cross(lt, ct));
            if axis != [0.0; 3] {
                return norm(rotate_axis(ln, axis, ang));
            }
        }
        ln
    };
    for i in 1..n {
        nr[i] = next(nr[i - 1], t[i - 1], t[i]);
    }
    if !cyclic {
        return nr;
    }
    let unc = next(nr[n - 1], t[n - 1], t[0]);
    // angle_signed_on_axis_v3v3_v3(nr[0], unc, t[0]): angle_v3v3 of the projections, the sign
    // from cross(v2, v1)
    let proj = |v: V3| sub(v, mul(t[0], dot(v, t[0])));
    let (a, b) = (proj(nr[0]), proj(unc));
    let mut corr = angle_normalized(norm(a), norm(b));
    if dot(cross(b, a), t[0]) < 0.0 {
        corr = 2.0 * std::f32::consts::PI - corr;
    }
    if corr > std::f32::consts::PI {
        corr -= 2.0 * std::f32::consts::PI;
    }
    let step = corr / n as f32;
    for i in 0..n {
        if t[i] == [0.0; 3] {
            continue;
        }
        nr[i] = rotate_axis(nr[i], t[i], step * i as f32);
    }
    nr
}

/// Curve to Mesh for one main/profile pair.
pub fn curve_to_mesh(main: &Curve, prof: &Curve, caps: bool) -> Mesh {
    let mut m = Mesh {
        smooth: true,
        ..Default::default()
    };
    let (mn, pn) = (main.pts.len(), prof.pts.len());
    if mn == 0 || pn == 0 {
        return m;
    }
    let t = tangents(&main.pts, main.cyclic);
    let nr = normals_min_twist(&t, main.cyclic);
    for i in 0..mn {
        // columns: x = normal, y = cross(tangent, normal), z = tangent
        let x = nr[i];
        let y = norm(cross(t[i], nr[i]));
        let z = t[i];
        let o = main.pts[i];
        for p in &prof.pts {
            m.pos
                .push(add(o, add(add(mul(x, p[0]), mul(y, p[1])), mul(z, p[2]))));
        }
    }
    let main_seg = if mn <= 2 {
        mn.saturating_sub(1)
    } else if main.cyclic {
        mn
    } else {
        mn - 1
    };
    if pn == 1 {
        for i in 0..main_seg {
            m.edges.push([i as u32, ((i + 1) % mn) as u32]);
        }
        return m;
    }
    let prof_seg = if prof.cyclic { pn } else { pn - 1 };
    for r in 0..main_seg {
        let nr_ = if r == mn - 1 { 0 } else { r + 1 };
        let (ro, no) = ((pn * r) as u32, (pn * nr_) as u32);
        for ip in 0..prof_seg {
            let inp = if ip == pn - 1 { 0 } else { ip + 1 } as u32;
            let ip = ip as u32;
            m.push_face(&[ro + ip, ro + inp, no + inp, no + ip]);
        }
    }
    if caps && !main.cyclic && prof.cyclic && prof_seg > 2 {
        let first: Vec<u32> = (0..prof_seg).map(|i| (prof_seg - i - 1) as u32).collect();
        let sides_only = m.clone();
        m.push_face(&first);
        let last = (pn * (mn - 1)) as u32;
        let lastf: Vec<u32> = (0..prof_seg as u32).map(|i| last + i).collect();
        // sides smooth, caps sharp (`sharp_face` on the caps): corner normals
        m.push_face(&lastf);
        let vn = sides_only.vert_normals();
        let mut cn: Vec<V3> = sides_only
            .corner_verts
            .iter()
            .map(|v| vn[*v as usize])
            .collect();
        let nf = m.faces();
        for f in [nf - 2, nf - 1] {
            let fnrm = m.face_normal(f);
            cn.extend(std::iter::repeat_n(fnrm, m.face(f).len()));
        }
        m.corner_normals = Some(cn);
    }
    m
}

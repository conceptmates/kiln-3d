//! PLY: text and both binary orders.
use crate::mesh;
use crate::model::*;
use crate::{err, tex, Error, Opts, Up};

#[derive(Clone, Copy, PartialEq)]
enum Ty {
    I8,
    U8,
    I16,
    U16,
    I32,
    U32,
    F32,
    F64,
}

impl Ty {
    fn parse(s: &str) -> Option<Ty> {
        Some(match s {
            "char" | "int8" => Ty::I8,
            "uchar" | "uint8" => Ty::U8,
            "short" | "int16" => Ty::I16,
            "ushort" | "uint16" => Ty::U16,
            "int" | "int32" => Ty::I32,
            "uint" | "uint32" => Ty::U32,
            "float" | "float32" => Ty::F32,
            "double" | "float64" => Ty::F64,
            _ => return None,
        })
    }
    fn size(self) -> usize {
        match self {
            Ty::I8 | Ty::U8 => 1,
            Ty::I16 | Ty::U16 => 2,
            Ty::I32 | Ty::U32 | Ty::F32 => 4,
            Ty::F64 => 8,
        }
    }
    /// 1.0 of a colour of this type.
    fn full(self) -> f64 {
        match self {
            Ty::U8 => 255.0,
            Ty::U16 => 65535.0,
            _ => 1.0,
        }
    }
}

struct Prop {
    name: String,
    ty: Ty,
    /// Type of the length, for a list.
    list: Option<Ty>,
}

struct Elem {
    name: String,
    n: usize,
    props: Vec<Prop>,
}

/// The body, one number after the other.
struct Body<'a> {
    b: &'a [u8],
    /// `None` = text, else little-endian?
    little: Option<bool>,
}

impl Body<'_> {
    fn next(&mut self, t: Ty) -> Result<f64, Error> {
        let short = || Error("cut off: fewer numbers than the header says".into());
        let Some(little) = self.little else {
            self.b = self.b.trim_ascii_start();
            let n = self.b.iter().position(u8::is_ascii_whitespace).unwrap_or(self.b.len());
            let (w, rest) = self.b.split_at(n);
            self.b = rest;
            if w.is_empty() {
                return Err(short());
            }
            return std::str::from_utf8(w)
                .ok()
                .and_then(|w| w.parse().ok())
                .ok_or_else(|| Error(format!("not a number: {}", String::from_utf8_lossy(&w[..n.min(20)]))));
        };
        let n = t.size();
        let (w, rest) = self.b.split_at_checked(n).ok_or_else(short)?;
        self.b = rest;
        let mut a = [0u8; 8];
        for (i, x) in w.iter().enumerate() {
            a[if little { i } else { n - 1 - i }] = *x;
        }
        let u = u64::from_le_bytes(a);
        Ok(match t {
            Ty::I8 => f64::from(u as i8),
            Ty::U8 => f64::from(u as u8),
            Ty::I16 => f64::from(u as i16),
            Ty::U16 => f64::from(u as u16),
            Ty::I32 => f64::from(u as i32),
            Ty::U32 => f64::from(u as u32),
            Ty::F32 => f64::from(f32::from_bits(u as u32)),
            Ty::F64 => f64::from_bits(u),
        })
    }
}

fn header(b: &[u8]) -> Result<(Vec<Elem>, Body<'_>), Error> {
    if !b.starts_with(b"ply") {
        return err("not a PLY file");
    }
    let mut at = 0;
    let (mut little, mut elems): (Option<Option<bool>>, Vec<Elem>) = (None, vec![]);
    loop {
        let n = b[at..].iter().position(|c| *c == b'\n').ok_or(Error("the header has no end".into()))?;
        let l = String::from_utf8_lossy(&b[at..at + n]).into_owned();
        at += n + 1;
        let w: Vec<&str> = l.split_whitespace().collect();
        let bad = || Error(format!("bad header line '{}'", l.trim().chars().take(60).collect::<String>()));
        match w.as_slice() {
            ["end_header"] => break,
            ["format", f, ..] => {
                little = Some(match *f {
                    "ascii" => None,
                    "binary_little_endian" => Some(true),
                    "binary_big_endian" => Some(false),
                    _ => return Err(bad()),
                })
            }
            ["element", name, n] => elems.push(Elem {
                name: name.to_string(),
                n: n.parse().map_err(|_| bad())?,
                props: vec![],
            }),
            ["property", "list", c, t, name] => elems.last_mut().ok_or_else(bad)?.props.push(Prop {
                name: name.to_string(),
                ty: Ty::parse(t).ok_or_else(bad)?,
                list: Some(Ty::parse(c).ok_or_else(bad)?),
            }),
            ["property", t, name] => elems.last_mut().ok_or_else(bad)?.props.push(Prop {
                name: name.to_string(),
                ty: Ty::parse(t).ok_or_else(bad)?,
                list: None,
            }),
            _ => {}
        }
    }
    let little = little.ok_or(Error("the header has no format line".into()))?;
    Ok((elems, Body { b: &b[at..], little }))
}

pub fn read(b: &[u8], o: &Opts) -> Result<Model, Error> {
    let (elems, mut body) = header(b)?;
    let up = o.up.unwrap_or(Up::Z);
    let scale = o.scale.unwrap_or(1.0) as f32;
    let mut p = Prim::default();
    let mut faces = 0usize;
    if let Some(k) = elems.iter().position(|e| e.name == "vertex" && e.props.iter().any(|q| q.name == "f_dc_0")) {
        let e = &elems[k];
        let least: usize = e.props.iter().map(|q| if body.little.is_some() { q.ty.size() } else { 2 }).sum();
        if k > 0 || e.props.iter().any(|q| q.list.is_some()) || e.n.saturating_mul(least) > body.b.len() + 1 {
            return err("a Gaussian splat that is cut off or built in an unknown way");
        }
        let names: Vec<&str> = e.props.iter().map(|q| q.name.as_str()).collect();
        let row = |v: &mut [f64]| {
            v.iter_mut().zip(&e.props).try_for_each(|(v, q)| {
                *v = body.next(q.ty)?;
                Ok(())
            })
        };
        return crate::splat::from_ply(&names, e.n, row, o);
    }
    for e in &elems {
        // an entry takes at least one byte per number (text: a digit and a space)
        let least: usize = e.props.iter().map(|q| if body.little.is_some() { q.list.unwrap_or(q.ty).size() } else { 2 }).sum();
        if e.n > 0 && (e.props.is_empty() || e.n.saturating_mul(least.max(1)) > body.b.len() + 1) {
            return err(format!("cut off: it says {} of '{}', the file is too short for that", e.n, e.name));
        }
        let col = |n: &[&str]| e.props.iter().position(|q| q.list.is_none() && n.contains(&q.name.as_str()));
        if e.name == "vertex" {
            let xyz = [col(&["x"]), col(&["y"]), col(&["z"])];
            let [Some(x), Some(y), Some(z)] = xyz else { return err("vertices without x, y, z") };
            let nor = [col(&["nx"]), col(&["ny"]), col(&["nz"])];
            let uv = [col(&["s", "u", "texture_u", "texture_s"]), col(&["t", "v", "texture_v", "texture_t"])];
            let rgb = [col(&["red", "r", "diffuse_red"]), col(&["green", "g", "diffuse_green"]), col(&["blue", "b", "diffuse_blue"])];
            let alpha = col(&["alpha", "a"]);
            let mut row = vec![0f64; e.props.len()];
            for _ in 0..e.n {
                for (q, r) in e.props.iter().zip(row.iter_mut()) {
                    match q.list {
                        Some(c) => {
                            for _ in 0..body.next(c)?.max(0.0) as u64 {
                                body.next(q.ty)?;
                            }
                        }
                        None => *r = body.next(q.ty)?,
                    }
                }
                let v = [row[x] as f32, row[y] as f32, row[z] as f32];
                if v.iter().any(|x| !x.is_finite()) {
                    return err(format!("point {} is not a number", p.pos.len()));
                }
                p.pos.push(mesh::place(v, up, scale));
                if let [Some(a), Some(b), Some(c)] = nor {
                    p.nor.push(mesh::unit(mesh::place([row[a] as f32, row[b] as f32, row[c] as f32], up, 1.0)));
                }
                if let [Some(a), Some(b)] = uv {
                    p.uv.push([row[a] as f32, 1.0 - row[b] as f32]);
                }
                if let [Some(a), Some(b), Some(c)] = rgb {
                    let g = |i: usize| (row[i] / e.props[i].ty.full()) as f32;
                    p.col.push([tex::linear(g(a)), tex::linear(g(b)), tex::linear(g(c)), alpha.map_or(1.0, g)]);
                }
            }
            continue;
        }
        let list = e.props.iter().position(|q| q.list.is_some() && q.name.starts_with("vertex_ind"));
        for i in 0..e.n {
            for (k, q) in e.props.iter().enumerate() {
                let Some(c) = q.list else {
                    body.next(q.ty)?;
                    continue;
                };
                let n = body.next(c)?.max(0.0) as usize;
                if n > body.b.len() {
                    return err(format!("{} {i}: a list of {n} does not fit in the file", e.name));
                }
                let mut ids = Vec::with_capacity(n);
                for _ in 0..n {
                    ids.push(body.next(q.ty)?);
                }
                if e.name != "face" || list != Some(k) || n < 3 {
                    continue;
                }
                let mut pts = Vec::with_capacity(n);
                for x in &ids {
                    match p.pos.get(*x as usize).filter(|_| *x >= 0.0) {
                        Some(v) => pts.push(*v),
                        None => return err(format!("face {i}: point {x} does not exist ({} points)", p.pos.len())),
                    }
                }
                faces += 1;
                p.idx.extend(mesh::triangles(&pts).into_iter().flatten().map(|t| ids[t] as u32));
                if p.idx.len() / 3 > crate::MAX_TRIS {
                    return err(format!("more than {} triangles", crate::MAX_TRIS));
                }
            }
        }
    }
    if faces == 0 {
        return err(format!("{} points without faces: there is no surface to draw", p.pos.len()));
    }
    if p.nor.is_empty() {
        mesh::normals(&mut p, 30.0);
    }
    let mut m = Model::default();
    crate::stl::one(&mut m, &o.name, p);
    Ok(m)
}

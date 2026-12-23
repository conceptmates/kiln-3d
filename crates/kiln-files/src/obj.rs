//! Wavefront OBJ and its MTL.
use crate::mesh;
use crate::model::*;
use crate::{err, tex, Error, Opts, Up};
use std::collections::HashMap;

/// Lines, with `\` at the end joined to the next; (number, text).
fn lines(b: &[u8]) -> impl Iterator<Item = (usize, String)> + '_ {
    let mut n = 0;
    let mut it = b.split(|c| *c == b'\n');
    std::iter::from_fn(move || {
        let mut out = String::new();
        loop {
            let l = it.next()?;
            n += 1;
            let l = String::from_utf8_lossy(l);
            let l = l.trim_end_matches('\r').trim_end();
            match l.strip_suffix('\\') {
                Some(l) => {
                    out.push_str(l);
                    out.push(' ');
                }
                None => {
                    out.push_str(l);
                    return Some((n, out));
                }
            }
        }
    })
}

fn nums<const N: usize>(w: &[&str], at: usize) -> Result<[f32; N], Error> {
    let mut o = [0.0; N];
    for (i, x) in o.iter_mut().enumerate() {
        *x = w
            .get(i)
            .and_then(|s| s.parse::<f32>().ok())
            .filter(|x| x.is_finite())
            .ok_or_else(|| Error(format!("line {at}: {N} numbers needed")))?;
    }
    Ok(o)
}

#[derive(Default)]
struct Part {
    prim: Prim,
    seen: HashMap<[u32; 3], u32>,
}

/// An `o`: its name, and its faces by material.
type Group = (String, Vec<(Option<usize>, Part)>);

pub fn read(b: &[u8], o: &Opts) -> Result<Model, Error> {
    let up = o.up.unwrap_or(Up::Y);
    let scale = o.scale.unwrap_or(1.0) as f32;
    let (mut v, mut vt, mut vn, mut vc) = (vec![], vec![], vec![], vec![]);
    let mut m = Model::default();
    let mut lib: Vec<Mat> = vec![];
    let mut mats: HashMap<String, usize> = HashMap::new();
    // (object name, its parts by material)
    let mut objs: Vec<Group> = vec![(o.name.clone(), vec![])];
    let (mut mat, mut tris) = (None, 0usize);
    let has_o = b.split(|c| *c == b'\n').any(|l| l.starts_with(b"o "));
    let (mut curves, mut soft) = (0, None);
    for (at, l) in lines(b) {
        let w: Vec<&str> = l.split_whitespace().collect();
        let Some((k, rest)) = w.split_first() else { continue };
        let name = || rest.join(" ");
        match *k {
            "v" => {
                v.push(mesh::place(nums::<3>(rest, at)?, up, scale));
                // `v x y z r g b`: colours of a vertex, as scanners write them
                if rest.len() >= 6 {
                    vc.resize(v.len() - 1, [1.0; 4]);
                    let c = nums::<3>(&rest[3..], at)?.map(tex::linear);
                    vc.push([c[0], c[1], c[2], 1.0]);
                }
            }
            "vt" => {
                let [a] = nums::<1>(rest, at)?;
                let t = rest.get(1).and_then(|x| x.parse::<f32>().ok()).unwrap_or(0.0);
                vt.push([a, 1.0 - t]);
            }
            "vn" => vn.push(mesh::unit(mesh::place(nums::<3>(rest, at)?, up, 1.0))),
            "f" => {
                let mut c: Vec<[u32; 3]> = Vec::with_capacity(rest.len());
                for x in rest {
                    let mut ids = [u32::MAX; 3];
                    for (i, p) in x.split('/').take(3).enumerate().filter(|(_, p)| !p.is_empty()) {
                        let n = [v.len(), vt.len(), vn.len()][i] as i64;
                        let r: i64 = p.parse().map_err(|_| Error(format!("line {at}: bad corner '{x}'")))?;
                        let r = if r < 0 { n + r } else { r - 1 };
                        if !(0..n).contains(&r) {
                            let what = ["point", "uv", "normal"][i];
                            return err(format!("line {at}: {what} {p} does not exist ({n} so far)"));
                        }
                        ids[i] = r as u32;
                    }
                    if ids[0] == u32::MAX {
                        return err(format!("line {at}: bad corner '{x}'"));
                    }
                    c.push(ids);
                }
                if c.len() < 3 {
                    continue;
                }
                tris += c.len() - 2;
                if tris > crate::MAX_TRIS {
                    return err(format!("line {at}: more than {} triangles", crate::MAX_TRIS));
                }
                let parts = &mut objs.last_mut().unwrap().1;
                let i = parts.iter().position(|p| p.0 == mat).unwrap_or_else(|| {
                    parts.push((mat, Part::default()));
                    parts.len() - 1
                });
                let part = &mut parts[i].1;
                let pts: Vec<V3> = c.iter().map(|c| v[c[0] as usize]).collect();
                let ids: Vec<u32> = c
                    .iter()
                    .map(|c| {
                        *part.seen.entry(*c).or_insert_with(|| {
                            let p = &mut part.prim;
                            p.pos.push(v[c[0] as usize]);
                            p.uv.push(vt.get(c[1] as usize).copied().unwrap_or([f32::NAN; 2]));
                            p.nor.push(vn.get(c[2] as usize).copied().unwrap_or([f32::NAN; 3]));
                            if !vc.is_empty() {
                                p.col.push(vc.get(c[0] as usize).copied().unwrap_or([1.0; 4]));
                            }
                            p.pos.len() as u32 - 1
                        })
                    })
                    .collect();
                part.prim.idx.extend(mesh::triangles(&pts).into_iter().flatten().map(|i| ids[i]));
            }
            "o" => objs.push((name(), vec![])),
            "g" if !has_o => objs.push((name(), vec![])),
            "s" => soft = soft.or(Some(rest.first().is_some_and(|x| *x != "off" && *x != "0"))),
            "usemtl" => {
                let n = name();
                let next = mats.len();
                mat = Some(*mats.entry(n).or_insert(next));
            }
            "mtllib" => {
                let f = tex::find(&o.dir, &name());
                match f.and_then(|p| std::fs::read(p).ok()) {
                    Some(t) => mtl(&t, o, &mut m, &mut lib)?,
                    None => m.notes.push(format!("{}: not found, plain grey materials", name())),
                }
            }
            "l" | "p" | "curv" | "curv2" | "surf" => curves += 1,
            _ => {}
        }
    }
    if curves > 0 {
        m.notes.push(format!("{curves} lines, points or curved surfaces left out (only faces are read)"));
    }
    let mut names: Vec<(&String, &usize)> = mats.iter().collect();
    names.sort_by_key(|n| n.1);
    m.mats = names
        .into_iter()
        .map(|(n, _)| lib.iter().find(|l| l.name == *n).cloned().unwrap_or_else(|| Mat::new(n)))
        .collect();
    for (name, parts) in objs {
        let mut prims = vec![];
        for (mat, p) in parts {
            let mut p = p.prim;
            p.mat = mat;
            if p.uv.iter().any(|t| t[0].is_nan()) {
                if p.uv.iter().all(|t| t[0].is_nan()) {
                    p.uv.clear();
                } else {
                    p.uv.iter_mut().filter(|t| t[0].is_nan()).for_each(|t| *t = [0.0; 2]);
                }
            }
            if p.nor.iter().any(|t| t[0].is_nan()) {
                p.nor.clear();
                mesh::normals(&mut p, if soft == Some(true) { 180.0 } else { 30.0 });
            }
            prims.push(p);
        }
        if !prims.is_empty() {
            let name = if name.is_empty() { o.name.clone() } else { name };
            let mut n = Node::new(&name);
            n.mesh = Some(m.meshes.len());
            m.nodes.push(n);
            m.meshes.push(Mesh { name, prims, targets: vec![] });
        }
    }
    if m.meshes.is_empty() {
        return err("no faces in it");
    }
    Ok(m)
}

fn mtl(b: &[u8], o: &Opts, m: &mut Model, out: &mut Vec<Mat>) -> Result<(), Error> {
    let mut pbr = (None, None);
    let close = |out: &mut Vec<Mat>, m: &mut Model, pbr: &mut (Option<usize>, Option<usize>)| {
        if let Some(x) = out.last_mut() {
            if pbr.0.is_some() || pbr.1.is_some() {
                x.mr_tex = tex::pack(m, pbr.0, pbr.1, x);
            }
        }
        *pbr = (None, None);
    };
    for (at, l) in lines(b) {
        let w: Vec<&str> = l.split_whitespace().collect();
        let Some((k, rest)) = w.split_first() else { continue };
        if *k == "newmtl" {
            close(out, m, &mut pbr);
            out.push(Mat::new(rest.join(" ")));
            continue;
        }
        let Some(x) = out.last_mut() else { continue };
        let one = || nums::<1>(rest, at).map(|n| n[0]);
        // options of a map (-bm 1 -s 1 1 1) come before its file name
        let map = |m: &mut Model| {
            let i = rest.iter().rposition(|w| w.starts_with('-') && w.len() > 1 && w.parse::<f32>().is_err());
            let from = i.map_or(0, |i| {
                i + 1 + rest[i + 1..].iter().take_while(|w| w.parse::<f32>().is_ok() || matches!(**w, "on" | "off")).count()
            });
            tex::file(m, &o.dir, &rest[from.min(rest.len())..].join(" "))
        };
        match k.to_ascii_lowercase().as_str() {
            "kd" => {
                let c = nums::<3>(rest, at)?;
                x.base = [c[0], c[1], c[2], x.base[3]];
            }
            "ke" => x.emit = nums::<3>(rest, at)?,
            // shininess 0..1000 to roughness, as Blender does
            "ns" => x.rough = 1.0 - (one()?.clamp(0.0, 1000.0) / 1000.0).sqrt(),
            "pr" => x.rough = one()?.clamp(0.0, 1.0),
            "pm" => x.metal = one()?.clamp(0.0, 1.0),
            "d" => x.base[3] = rest.last().and_then(|w| w.parse().ok()).unwrap_or(1.0f32).clamp(0.0, 1.0),
            "tr" => x.base[3] = 1.0 - one()?.clamp(0.0, 1.0),
            "map_kd" => {
                x.base_tex = map(m);
                if x.base_tex.is_some() {
                    x.base = [1.0, 1.0, 1.0, x.base[3]];
                }
            }
            "map_d" => x.cut = true,
            "map_ke" => {
                x.emit_tex = map(m);
                if x.emit_tex.is_some() && x.emit == [0.0; 3] {
                    x.emit = [1.0; 3];
                }
            }
            "norm" | "map_kn" => x.normal_tex = map(m),
            "bump" | "map_bump" => {
                // most programs write a normal map here; a grey height map is not one
                let t = map(m);
                match t {
                    Some(i) if tex::is_normal_map(&m.images[i]) => x.normal_tex = t,
                    Some(_) => m.notes.push(format!("{}: height map left out (normal maps are read)", x.name)),
                    None => {}
                }
            }
            "map_pr" => pbr.0 = map(m),
            "map_pm" => pbr.1 = map(m),
            _ => {}
        }
    }
    close(out, m, &mut pbr);
    Ok(())
}

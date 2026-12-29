//! What the renderer leaves out, takes differently or refuses, said by `kiln check` before a render finds out.
use kiln_io::glb::Assets;
use kiln_ir::strands::{grow_scaled, share, stretch, Skin, Strands};
use kiln_ir::{Id, Material, MeshSrc, Mode, ObjKind, Object, Prim, Scene, TexSlot};

/// Bodies of fog that are drawn (`jolteon_ir::KilnFog::MAX_BODIES`).
const FOG_BODIES: usize = 8;
/// Different `light only=` sets a scene may have.
const ONLY_SETS: usize = 24;
/// Samples the renderer takes at most.
const MOST_SPP: u32 = 1024;

/// One limit a scene meets, about the `nth` line `kw name ...` and its `key=`.
#[derive(Debug, PartialEq)]
pub struct Limit {
    pub kw: &'static str,
    pub name: String,
    pub nth: usize,
    pub key: &'static str,
    /// No render mode gets through: `kiln check` fails.
    pub fails: bool,
    pub say: String,
}

/// The limits that show in the lines themselves.
pub fn of(s: &Scene) -> Vec<Limit> {
    let mut out = vec![];
    let mut say = |kw, name: &str, nth, key, fails, say: String| {
        out.push(Limit { kw, name: name.into(), nth, key, fails, say });
    };
    if s.render.mode != Mode::Blender && !(1..=MOST_SPP).contains(&s.render.spp) {
        let m = format!("fast and pt take 1..{MOST_SPP} samples, this render stops with an error (Blender mode takes it)");
        say("render", "", 0, "spp", false, m);
    }
    let mut sets: Vec<Vec<Id>> = vec![];
    for o in &s.objects {
        let ObjKind::Light(l) = &o.kind else { continue };
        if l.only.is_empty() || s.render.mode == Mode::Blender {
            continue;
        }
        let mut set = l.only.clone();
        set.sort();
        set.dedup();
        if !sets.contains(&set) {
            sets.push(set);
            if sets.len() == ONLY_SETS + 1 {
                let t = format!("fast and pt take {ONLY_SETS} different only= sets, this is one more: the render stops with an error");
                say("light", &o.name, 0, "only", false, t);
            }
        }
        // what a block of code makes hangs there later
        if s.code.is_empty() && s.below(&l.only).is_empty() {
            say("light", &o.name, 0, "only", false, "nothing with a mesh is there or below it: this lamp lights nothing".into());
        }
        let fog = |i: &Id| s.objects.iter().find(|o| o.id == *i).filter(|o| first_mat(s, o).is_some_and(|m| m.volume.is_some()));
        if let Some(f) = l.only.iter().find_map(fog) {
            let t = format!("{} is fog: a lamp with only= never lights fog", f.name);
            say("light", &o.name, 0, "only", false, t);
        }
    }
    for m in s.materials.iter().filter(|m| m.clear_shadow && s.render.mode != Mode::Blender) {
        if m.transmission <= 0.0 {
            say("mat", &m.name, 0, "shadow", false, "clear does nothing here: only a material with transmission= lets light through".into());
        } else if m.tex.iter().any(|t| t.slot == TexSlot::Base) {
            say("mat", &m.name, 0, "shadow", false, "light through it takes the plain colour base=, not the picture".into());
        }
    }
    if s.render.mode == Mode::Fast && s.has_sea() {
        let at = s.world_matrices();
        let eye = |o: &&Object| matches!(o.kind, ObjKind::Camera(_)).then(|| at.get(&o.id).map(|m| m[2][3])).flatten();
        for o in &s.objects {
            let Some(w) = o.phys.as_ref().and_then(|p| p.water.as_ref()) else { continue };
            for c in s.objects.iter().filter(|c| eye(c).is_some_and(|z| z < f64::from(w.level))) {
                let t = format!("fast draws no view from under water, and this camera stands below {}: take mode=pt", o.name);
                say("cam", &c.name, 0, "", false, t);
            }
        }
    }
    let mut fogs = 0;
    for o in &s.objects {
        let fog = first_mat(s, o).filter(|m| m.volume.is_some());
        if let Some(m) = fog {
            fogs += 1;
            if fogs > FOG_BODIES {
                let t = format!("fog body {fogs} is not drawn: the first {FOG_BODIES} objects with mat volume= are, hidden ones count too");
                say("obj", &o.name, 0, "", false, t);
            } else if !fog_shape(s, o) {
                let t = format!("the fog of mat {} fills the box around this mesh; only cubes, spheres and cylinders keep their shape", m.name);
                say("obj", &o.name, 0, "mesh", false, t);
            }
            if !o.strands.is_empty() {
                let t = format!("its body is only fog (mat {} has volume=): the strands stand in the air", m.name);
                say("strands", &o.name, 0, "", false, t);
            }
        }
        for (i, x) in o.strands.iter().enumerate() {
            let Some(map) = &x.map else { continue };
            let file = map.file.to_lowercase();
            if ![".png", ".webp"].iter().any(|e| file.ends_with(e)) {
                say("strands", &o.name, i, "map", true, format!("{}: strands read PNG and WebP pictures only", map.file));
            }
        }
    }
    out
}

/// `--deep`: strands with `near=`, `map=` or `ground=` of which none is left. The files are known to be readable.
pub fn bald(s: &Scene, assets: &mut Assets) -> Vec<Limit> {
    let mut out = vec![];
    let at = s.world_matrices();
    for o in s.objects.iter().filter(|o| !o.strands.is_empty()) {
        let ObjKind::Mesh(i) = &o.kind else { continue };
        let md = match s.meshes.iter().find(|m| m.id == i.mesh).map(|m| &m.src) {
            Some(MeshSrc::Prim(p)) => kiln_io::prim::build(p),
            Some(MeshSrc::Inline(d)) => (**d).clone(),
            Some(MeshSrc::Ref(r)) => match kiln_io::load::mesh_data(assets, r) {
                Ok(d) => d,
                Err(_) => continue,
            },
            None => continue,
        };
        let tris: Vec<Vec<[u32; 3]>> = md
            .prims
            .iter()
            .map(|p| match p.indices.is_empty() {
                true => (0..p.positions.len() as u32 / 3).map(|t| [3 * t, 3 * t + 1, 3 * t + 2]).collect(),
                false => p.indices.as_chunks::<3>().0.to_vec(),
            })
            .collect();
        let skins: Vec<Skin> = md
            .prims
            .iter()
            .zip(&tris)
            .map(|(p, t)| Skin { positions: &p.positions, normals: &p.normals, uvs: &p.uv0, tris: t })
            .collect();
        let scale = at.get(&o.id).map_or([1.0; 3], stretch);
        for (nth, x) in o.strands.iter().enumerate() {
            let key = match x {
                _ if x.near.is_some() => "near",
                _ if x.flat_only > 0.0 => "ground",
                _ if x.map.is_some() => "map",
                _ => continue,
            };
            let map = x.map.as_ref().and_then(|r| kiln_io::mask::Mask::load(assets, r).ok());
            let grows = share(x.count, &skins).into_iter().zip(&skins).any(|(count, skin)| {
                let part = Strands { count, ..x.clone() };
                let g = grow_scaled(&part, skin, scale, &|uv| map.as_ref().map_or(1.0, |m| m.at(uv)));
                !g.roots.is_empty()
            });
            if !grows {
                let say = "no strand grows here: near= is a point and radius from the object's origin, ground= the least \
                           upward slope, black in map= grows nothing";
                out.push(Limit { kw: "strands", name: o.name.clone(), nth, key, fails: false, say: say.into() });
            }
        }
    }
    out
}

fn mesh_of<'a>(s: &'a Scene, o: &Object) -> Option<&'a kiln_ir::Mesh> {
    let ObjKind::Mesh(i) = &o.kind else { return None };
    s.meshes.iter().find(|m| m.id == i.mesh)
}

/// The material of the object's first triangles: what decides whether it is a body of fog.
fn first_mat<'a>(s: &'a Scene, o: &Object) -> Option<&'a Material> {
    let of = |v: &[Id]| v.first().copied();
    let id = of(&o.mats).or_else(|| of(&mesh_of(s, o)?.mats))?;
    s.materials.iter().find(|m| m.id == id)
}

/// Does the fog keep the shape of the mesh? Meshes from files are not judged.
fn fog_shape(s: &Scene, o: &Object) -> bool {
    match mesh_of(s, o).map(|m| &m.src) {
        Some(MeshSrc::Prim(p)) => matches!(p, Prim::Cube { .. } | Prim::Sphere { .. } | Prim::Ico { .. } | Prim::Cylinder { .. }),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(t: &str) -> Scene {
        kiln_lang::parse(&format!("kiln 1\nscene s\n{t}")).unwrap()
    }

    #[test]
    fn limits_of_the_lines() {
        let nine: String = (0..9).map(|i| format!("obj F{i} mesh=c\n")).collect();
        let l = of(&scene(&format!("mat fog volume=1\nmesh c cube mat=fog\n{nine}")));
        assert!(l.len() == 1 && l[0].name == "F8" && l[0].say.contains("fog body 9"), "{l:?}");
        let l = of(&scene("mat fog volume=1\nmesh c cone mat=fog\nobj F mesh=c\nstrands F count=9\n"));
        assert_eq!(l.iter().map(|l| (l.kw, l.key)).collect::<Vec<_>>(), [("obj", "mesh"), ("strands", "")]);
        let l = of(&scene("render mode=pt spp=4096\nmesh c cube\nobj F mesh=c\nstrands F count=9 map=a.tif\n"));
        assert_eq!(l.iter().map(|l| (l.kw, l.key, l.fails)).collect::<Vec<_>>(), [("render", "spp", false), ("strands", "map", true)]);
        assert!(of(&scene("render mode=blender spp=4096\nmesh c cube\nobj F mesh=c\nstrands F count=9 map=a.PNG\n")).is_empty());
        let sea = |mode: &str, z: f32| of(&scene(&format!("render mode={mode}\nwater Sea level=1\ncam Eye pos=0,0,{z}\n")));
        let l = sea("fast", 0.5);
        assert!(l.len() == 1 && (l[0].kw, l[0].name.as_str()) == ("cam", "Eye") && l[0].say.ends_with("mode=pt"), "{l:?}");
        assert!(sea("pt", 0.5).is_empty() && sea("fast", 1.5).is_empty());
    }

    #[test]
    fn limits_of_lamps_and_glass() {
        let t: String = (0..25).map(|i| format!("obj B{i} mesh=c\nlight L{i} point power=9 only=B{i}\n")).collect();
        let l = of(&scene(&format!("render mode=pt\nmesh c cube\n{t}light Again point power=9 only=B0\n")));
        assert!(l.len() == 1 && l[0].name == "L24" && l[0].key == "only", "{l:?}");
        let l = of(&scene("render mode=fast\nmat fog volume=1\nmat glass transmission=1 shadow=clear\nmat wall shadow=clear\nmesh c cube\n\
             obj F mesh=c mat=fog\nlight L point power=9 only=F\n"));
        assert_eq!(l.iter().map(|l| (l.kw, l.name.as_str())).collect::<Vec<_>>(), [("light", "L"), ("mat", "wall")]);
        let l = |only: &str| of(&scene(&format!("render mode=fast\nmesh c cube\nobj Rig\nobj B mesh=c parent=Rig\nobj Far\nlight L point power=9 only={only}\n")));
        assert!(l("Far")[0].say.contains("lights nothing") && l("Rig").is_empty() && l("Far,B").is_empty() && l("none").is_empty());
    }

    #[test]
    fn strands_that_grow_nowhere() {
        let s = scene(
            "mesh b sphere r=1\nobj B mesh=b\nstrands B count=900 near=0,0,1,0.5\nstrands B count=900 near=0,0,9,0.5\n\
             strands B count=900 ground=0.5\n",
        );
        let l = bald(&s, &mut Assets::new("."));
        assert!(l.len() == 1 && (l[0].nth, l[0].key) == (1, "near"), "{l:?}");
    }
}

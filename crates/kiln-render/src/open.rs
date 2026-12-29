//! How much sky the leaves of Kiln's own trees see, for the fast step.
//!
//! kiln-parts works it out when it makes a tree and leaves it in the whole part of U (`kiln-parts/src/open.rs`). The kernel reads
//! it there where the material's occlusion picture has a strength below 0 (k222), so all copies have it, whatever colour they wear.
//! It takes light of the sky alone, never of a lamp or the sun. For the path tracer the session switches it off (`Shot::set_shade`).
use jolteon_ir::{Mesh, Scene, Texture2D};
use std::collections::HashSet;

/// Whole part of U of a leaf that sees all but one step of the sky, and how many steps there are.
const FROM: f32 = 64.0;
const STEPS: f32 = 8.0;
/// Name of the black picture they share.
const SHADE: &str = "kiln_shade";
/// Strength that means: as each leaf says.
const BY_LEAF: f32 = -1.0;

/// Name of the part a mesh was made with and what it was asked for.
fn part(m: &kiln_ir::Mesh) -> Option<(&str, &str)> {
    let p = m.extras.get("part")?.as_str()?;
    Some(p.split_once('?').unwrap_or((p, ""))).filter(|p| p.0 == "tree" || p.0 == "bush")
}

/// Is there a tree or a bush of Kiln's in the scene?
pub(crate) fn any(s: &kiln_ir::Scene) -> bool {
    s.meshes.iter().any(|m| part(m).is_some())
}

/// The kind of a tree or a bush as a number, and how far its groves lie apart (`vary.rs`).
pub(crate) fn thing(m: &kiln_ir::Mesh) -> Option<(u64, f32)> {
    let (name, args) = part(m)?;
    let kind = args
        .split(['&', ' ', ','])
        .find(|a| a.starts_with("kind="))
        .unwrap_or("");
    let h = name
        .bytes()
        .chain(kind.bytes())
        .fold(7u64, |h, b| h.wrapping_mul(31).wrapping_add(u64::from(b)));
    Some((
        h,
        if name == "tree" {
            crate::vary::TREES
        } else {
            crate::vary::BUSHES
        },
    ))
}

/// Tells the fast kernel which materials leaves with a mark wear, on the mesh or on an object that shares it in a colour of its
/// own. Returns how many.
pub(crate) fn leaves(s: &mut Scene) -> usize {
    let marked = |m: &Mesh, t: &[u32; 3]| {
        let u = t.iter().filter_map(|i| m.uvs.get(*i as usize)).map(|v| v.x).sum::<f32>() / 3.0;
        (1.0..STEPS).contains(&(u.floor() - FROM))
    };
    let mut wear = HashSet::new();
    let mut trees = HashSet::new();
    for (i, m) in s.meshes.iter().enumerate() {
        if m.colors.is_empty() || m.tri_materials.len() != m.indices.len() {
            continue;
        }
        let had = wear.len();
        let on = m.indices.iter().zip(&m.tri_materials).filter(|(t, _)| marked(m, t));
        wear.extend(on.map(|(_, mat)| *mat));
        if wear.len() > had || m.indices.iter().any(|t| marked(m, t)) {
            trees.insert(i);
        }
    }
    wear.extend(s.objects.iter().filter(|o| trees.contains(&o.mesh_idx)).filter_map(|o| o.material_override));
    // a leaf with an occlusion picture of its own keeps that
    wear.retain(|m| s.materials.get(*m as usize).is_some_and(|m| m.textures.occlusion.is_none()));
    if wear.is_empty() {
        return 0;
    }
    s.textures.push(Texture2D {
        name: SHADE.into(),
        width: 1,
        height: 1,
        is_srgb: false,
        sampler: 0,
        rgba8: vec![0, 0, 0, 255].into(),
        rgba32f: vec![].into(),
    });
    for m in &wear {
        let t = &mut s.materials[*m as usize].textures;
        (t.occlusion, t.occlusion_strength) = (Some(s.textures.len() as u32 - 1), BY_LEAF);
    }
    wear.len()
}

/// The materials that `leaves` found, with their strength.
pub(crate) fn shaded(s: &Scene) -> Vec<(usize, f32)> {
    let Some(dark) = s.textures.iter().position(|t| t.name == SHADE) else {
        return vec![];
    };
    let on = |m: &jolteon_ir::Material| m.textures.occlusion == Some(dark as u32);
    s.materials.iter().enumerate().filter(|(_, m)| on(m)).map(|(i, _)| (i, BY_LEAF)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolteon_ir::{Material, SceneObject, Vec2, Vec3};
    use std::sync::Arc;

    /// The materials of marked leaves are found, also the one of a copy in another colour. Bark, and a picture of one's own, stay.
    #[test]
    fn leaves_are_found_in_every_colour_and_bark_is_not() {
        let mut s = Scene { materials: vec![Material::default(); 5], ..Scene::default() };
        let own = Texture2D { name: "own".into(), width: 1, height: 1, is_srgb: false, sampler: 0, rgba8: vec![255; 4].into(), rgba32f: vec![].into() };
        s.textures.push(own);
        s.materials[4].textures.occlusion = Some(0);
        let mesh = |us: &[[f32; 3]], mats: &[u32]| {
            let uvs: Vec<Vec2> = us.iter().flatten().map(|u| Vec2::new(*u, 0.5)).collect();
            Arc::new(Mesh {
                positions: vec![Vec3::new(0.0, 0.0, 0.0); uvs.len()],
                colors: vec![[1.0; 3]; uvs.len()],
                indices: (0..us.len() as u32).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect(),
                tri_materials: mats.to_vec(),
                uvs,
                ..Mesh::default()
            })
        };
        s.meshes = vec![
            mesh(&[[0.1, 0.9, 0.5], [66.0, 67.0, 66.5], [30.0, 31.0, 30.5]], &[0, 0, 1]),
            mesh(&[[71.0, 72.0, 71.5]], &[4]),
            mesh(&[[0.1, 0.9, 0.5]], &[3]),
        ];
        for (i, (mesh, own)) in [(0, None), (0, Some(2)), (1, None), (2, Some(3))].into_iter().enumerate() {
            let mut o = SceneObject::new(i as u32, "o", mesh);
            o.material_override = own;
            s.objects.push(o);
        }
        assert_eq!(leaves(&mut s), 2);
        assert_eq!(shaded(&s), [(0, BY_LEAF), (2, BY_LEAF)]);
        assert_eq!(s.materials.len(), 5);
    }
}

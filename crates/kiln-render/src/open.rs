//! How much sky the leaves of Kiln's own trees see, for the fast step.
//!
//! kiln-parts works it out when it makes a tree and leaves it in the whole part of U (`kiln-parts/src/open.rs`). Each step gets
//! a copy of the leaf's material with less light of the sky: the slot of the occlusion picture, which the fast kernel applies to the sky
//! alone, never to a lamp or the sun. For the path tracer the session takes it out again (`Shot::set_shade`).
use jolteon_ir::{Scene, Texture2D};
use std::collections::HashMap;
use std::sync::Arc;

/// Whole part of U of a leaf that sees all but one step of the sky, and how many steps there are.
const FROM: f32 = 64.0;
const STEPS: f32 = 8.0;
/// Name of the black picture they share.
const SHADE: &str = "kiln_shade";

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

/// Gives the marked leaves their share of the sky. Returns how many materials that took.
pub(crate) fn leaves(s: &mut Scene) -> usize {
    let mut made: HashMap<(u32, u32), u32> = HashMap::new();
    let Scene {
        meshes,
        materials,
        textures,
        ..
    } = s;
    // a leaf with an occlusion picture of its own keeps that
    let free: Vec<bool> = materials
        .iter()
        .map(|m| m.textures.occlusion.is_none())
        .collect();
    for m in meshes {
        let step = |t: &[u32; 3]| {
            let u = t
                .iter()
                .filter_map(|i| m.uvs.get(*i as usize))
                .map(|v| v.x)
                .sum::<f32>()
                / 3.0;
            let n = u.floor() - FROM;
            (1.0..STEPS).contains(&n).then_some(n)
        };
        if m.colors.is_empty()
            || m.tri_materials.len() != m.indices.len()
            || !m.indices.iter().any(|t| step(t).is_some())
        {
            continue;
        }
        let steps: Vec<Option<f32>> = m.indices.iter().map(step).collect();
        for (step, mat) in steps.into_iter().zip(&mut Arc::make_mut(m).tri_materials) {
            let Some(step) = step.filter(|_| free.get(*mat as usize) == Some(&true)) else {
                continue;
            };
            *mat = *made.entry((*mat, step as u32)).or_insert_with(|| {
                let dark = textures
                    .iter()
                    .position(|t| t.name == SHADE)
                    .unwrap_or_else(|| {
                        textures.push(Texture2D {
                            name: SHADE.into(),
                            width: 1,
                            height: 1,
                            is_srgb: false,
                            sampler: 0,
                            rgba8: vec![0, 0, 0, 255].into(),
                            rgba32f: vec![].into(),
                        });
                        textures.len() - 1
                    });
                let mut new = materials[*mat as usize].clone();
                new.textures.occlusion = Some(dark as u32);
                new.textures.occlusion_strength = step / STEPS;
                materials.push(new);
                materials.len() as u32 - 1
            });
        }
    }
    made.len()
}

/// The materials that `leaves` made, with their strength.
pub(crate) fn shaded(s: &Scene) -> Vec<(usize, f32)> {
    let Some(dark) = s.textures.iter().position(|t| t.name == SHADE) else {
        return vec![];
    };
    let of = |m: &jolteon_ir::Material| {
        (m.textures.occlusion == Some(dark as u32)).then_some(m.textures.occlusion_strength)
    };
    s.materials
        .iter()
        .enumerate()
        .filter_map(|(i, m)| Some((i, of(m)?)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolteon_ir::{Material, Mesh, Vec2, Vec3};

    #[test]
    fn a_marked_leaf_gets_less_sky_and_bark_does_not() {
        let mut s = Scene::default();
        s.materials.push(Material::default());
        let us = [
            [0.1, 0.9, 0.5],
            [66.0, 67.0, 66.5],
            [66.1, 66.9, 66.5],
            [71.0, 72.0, 71.5],
            [30.0, 31.0, 30.5],
        ];
        let uvs: Vec<Vec2> = us.iter().flatten().map(|u| Vec2::new(*u, 0.5)).collect();
        let n = uvs.len();
        s.meshes.push(Arc::new(Mesh {
            positions: vec![Vec3::new(0.0, 0.0, 0.0); n],
            colors: vec![[1.0; 3]; n],
            indices: (0..5).map(|i| [3 * i, 3 * i + 1, 3 * i + 2]).collect(),
            tri_materials: vec![0; 5],
            uvs,
            ..Mesh::default()
        }));
        let had = s.textures.len();
        assert_eq!(leaves(&mut s), 2);
        let sky = |t: usize| {
            let m = &s.materials[s.meshes[0].tri_materials[t] as usize].textures;
            1.0 - m.occlusion.map_or(0.0, |_| m.occlusion_strength)
        };
        assert_eq!([0, 1, 2, 3, 4].map(sky), [1.0, 0.75, 0.75, 0.125, 1.0]);
        assert_eq!(s.textures.len(), had + 1);
    }
}

//! `mat vary=`: one number per object for the shaders (jolteon m19). Its low byte is the size of the uneven gloss, so a
//! cup and a floor both show some; the bits above tell equal copies apart. Taken from the scene at rest, so the number does
//! not depend on the frame a render starts with.
use jolteon_ir::{Scene, Vec3};
use std::collections::HashMap;

/// Fewer equal copies than this stay the same: two of a kind are a pair (wheels, eyes, handles).
const COPIES: usize = 3;

pub(crate) fn attach(s: &mut Scene, deform: &[bool]) {
    let on: Vec<bool> = s.materials.iter().map(|m| m.detail.kiln_vary > 0.0).collect();
    if !on.contains(&true) {
        return;
    }
    let mut equal: HashMap<(usize, usize, u32, [i32; 3]), Vec<usize>> = HashMap::new();
    for oi in 0..s.objects.len() {
        let o = &s.objects[oi];
        let Some(mesh) = s.meshes.get(o.mesh_idx) else { continue };
        let own = [o.material_override.unwrap_or(0)];
        let used = if o.material_override.is_some() || mesh.tri_materials.is_empty() { &own[..] } else { &mesh.tri_materials[..] };
        let Some(&mat) = used.iter().find(|&&m| on.get(m as usize) == Some(&true)) else { continue };
        let (Some(ext), c) = (extent(&mesh.positions), &o.transform.cols) else { continue };
        let scale = [0, 1, 2].map(|i| Vec3::new(c[i][0], c[i][1], c[i][2]).len());
        let side = [ext.x * scale[0], ext.y * scale[1], ext.z * scale[2]];
        // a deforming mesh has no space of its own that stays with its surface: even gloss
        let code = if deform.get(oi) == Some(&true) { 0 } else { pattern(side, scale) };
        // 2 % apart counts as the same size
        let key = side.map(|x| (x.max(1e-6).ln() * 50.0).round() as i32);
        equal.entry((mesh.positions.len(), mesh.indices.len(), mat, key)).or_default().push(oi);
        s.objects[oi].kiln_vary = code;
    }
    for oi in equal.into_values().filter(|g| g.len() >= COPIES).flatten() {
        let o = &mut s.objects[oi];
        o.kiln_vary |= copy_number(&o.name) << 8;
    }
}

fn extent(p: &[Vec3]) -> Option<Vec3> {
    let (mut lo, mut hi) = (*p.first()?, *p.first()?);
    for q in p {
        lo = Vec3::new(lo.x.min(q.x), lo.y.min(q.y), lo.z.min(q.z));
        hi = Vec3::new(hi.x.max(q.x), hi.y.max(q.y), hi.z.max(q.z));
    }
    Some(hi - lo)
}

/// Cells of the pattern along the object's longest scaled axis, as 128 + 8 log2, 1..=255 (0 = no pattern). A cell is a
/// fifth of the object, 2 cm to 33 cm. The shader multiplies by the scale's proportions only, so the pattern grows with an
/// object whose scale is animated.
fn pattern(side: [f32; 3], scale: [f32; 3]) -> u32 {
    let max = |v: [f32; 3]| v[0].max(v[1]).max(v[2]);
    let cells = (5.0 / max(side)).clamp(3.0, 50.0) * max(scale);
    if cells.is_finite() && cells > 0.0 { (128.0 + 8.0 * cells.log2()).round().clamp(1.0, 255.0) as u32 } else { 0 }
}

/// 1..=4095 from the object's name: the same in every render of the scene, whatever else is added to it.
fn copy_number(name: &str) -> u32 {
    let h = name.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193));
    1 + (h ^ (h >> 15)) % 4095
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolteon_ir::{Mat4, Material, Mesh, SceneObject};

    /// Boxes of `sizes`, all of one uneven material.
    fn boxes(sizes: &[f32]) -> Scene {
        let mut s = Scene::default();
        let mut m = Material::default();
        m.detail.kiln_vary = 1.0;
        s.materials = vec![m];
        s.objects.clear();
        let positions = vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0)];
        s.meshes = vec![Mesh { positions, ..Mesh::default() }.into()];
        for (i, size) in sizes.iter().enumerate() {
            let mut o = SceneObject::new(i as u32, format!("Box.{i}"), 0);
            o.transform = Mat4::IDENTITY;
            for (k, c) in o.transform.cols.iter_mut().enumerate().take(3) {
                c[k] = *size;
            }
            s.objects.push(o);
        }
        s
    }

    fn numbers(sizes: &[f32], deform: &[bool]) -> Vec<(u32, u32)> {
        let mut s = boxes(sizes);
        attach(&mut s, deform);
        s.objects.iter().map(|o| (o.kiln_vary & 255, o.kiln_vary >> 8)).collect()
    }

    #[test]
    fn the_pattern_fits_the_size_of_the_object() {
        // cells along the scaled axis: a cup of 10 cm has five, a floor of 100 m one for every 33 cm
        let cells = |size: f32| ((numbers(&[size], &[false])[0].0 as f32 - 128.0) / 8.0).exp2();
        for (size, want) in [(0.1, 5.0), (1.0, 5.0), (100.0, 300.0), (0.01, 0.5)] {
            let got = cells(size);
            assert!((got / want - 1.0).abs() < 0.05, "{size} m: {got} cells, expected {want}");
        }
        assert_eq!(numbers(&[1.0], &[true])[0].0, 0, "a deforming mesh has no pattern");
    }

    #[test]
    fn three_equal_copies_get_a_number_each() {
        let three = numbers(&[1.0, 1.0, 1.0], &[false; 3]);
        assert!(three.iter().all(|n| n.1 > 0) && three[0].1 != three[1].1 && three[1].1 != three[2].1, "{three:?}");
        assert!(numbers(&[1.0, 1.0, 2.0], &[false; 3]).iter().all(|n| n.1 == 0), "a pair stays a pair");
        let four = numbers(&[1.0, 1.0, 1.0, 3.0], &[false; 4]);
        assert_eq!(four[..3], three, "another thing in the scene changes nothing");
    }
}

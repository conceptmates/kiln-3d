//! `mat vary=`: one number per object for the shaders (jolteon m19). Its low byte is the size of the uneven gloss, so a
//! cup and a floor both show some; the bits above tell equal copies apart. Taken from the scene at rest, so the number does
//! not depend on the frame a render starts with.
//!
//! The number of a copy comes from its place: a wood goes slowly from lighter to darker groves, and each tree adds a little
//! of its own. One number by chance per tree looks like confetti. Size and shape have no say, so a tree that changes from
//! cards to shapes of leaves keeps its colour.
use jolteon_ir::{Mat4, Scene, SceneObject, Vec3};
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

/// Fewer equal copies than this stay the same: two of a kind are a pair (wheels, eyes, handles).
const COPIES: usize = 3;
/// Metres from one grove to the next, for trees and for bushes. Other things: 3.5 times their size, 40 m at most.
pub(crate) const TREES: f32 = 40.0;
pub(crate) const BUSHES: f32 = 10.0;

/// What an object is a copy of, where the scene knows more than its mesh, and how far its groves lie apart.
pub(crate) type Thing = Option<(u64, f32)>;

/// What equal copies have in common: the mesh or its shape, the uneven gloss, and the size in steps of 2 %.
type Like = ([u64; 3], u32, [i32; 3]);

/// `things`: one per object, or none at all. Returns the copies that have a number, each with the metres between its groves.
pub(crate) fn attach(s: &mut Scene, deform: &[bool], things: &[Thing]) -> Vec<(usize, f32)> {
    let on: Vec<bool> = s
        .materials
        .iter()
        .map(|m| m.detail.kiln_vary > 0.0)
        .collect();
    if !on.contains(&true) {
        return vec![];
    }
    // a gloss picture has a pattern of its own
    let even: Vec<bool> = s
        .materials
        .iter()
        .map(|m| m.textures.metallic_roughness.is_some())
        .collect();
    let mut wide: HashMap<usize, Option<Vec3>> = HashMap::new();
    // the same mesh in any size, and meshes of one shape and size (2 % apart counts as the same)
    let mut equal: BTreeMap<Like, (f32, Vec<usize>)> = BTreeMap::new();
    for oi in 0..s.objects.len() {
        let o = &s.objects[oi];
        let Some(mesh) = s.meshes.get(o.mesh_idx) else {
            continue;
        };
        let own = [o.material_override.unwrap_or(0)];
        let used = if o.material_override.is_some() || mesh.tri_materials.is_empty() {
            &own[..]
        } else {
            &mesh.tri_materials[..]
        };
        let Some(&mat) = used.iter().find(|&&m| on.get(m as usize) == Some(&true)) else {
            continue;
        };
        let (Some(ext), c) = (
            *wide
                .entry(o.mesh_idx)
                .or_insert_with(|| extent(&mesh.positions)),
            &o.transform.cols,
        ) else {
            continue;
        };
        let scale = [0, 1, 2].map(|i| Vec3::new(c[i][0], c[i][1], c[i][2]).len());
        let side = [ext.x * scale[0], ext.y * scale[1], ext.z * scale[2]];
        // a deforming mesh has no space of its own that stays with its surface: even gloss
        let code = if deform.get(oi) == Some(&true) || even[mat as usize] {
            0
        } else {
            pattern(side, scale)
        };
        let far = (3.5 * side[0].max(side[1]).max(side[2])).clamp(1e-3, TREES);
        let like = side.map(|x| (x.max(1e-6).ln() * 50.0).round() as i32);
        let mut join = |key, far| equal.entry(key).or_insert_with(|| (far, vec![])).1.push(oi);
        match things.get(oi).copied().flatten() {
            Some((what, far)) => join(([2, what, 0], 0, [0; 3]), far),
            None => {
                join(([1, o.mesh_idx as u64, 0], mat, [0; 3]), far);
                join(
                    (
                        [0, mesh.positions.len() as u64, mesh.indices.len() as u64],
                        mat,
                        like,
                    ),
                    far,
                );
            }
        }
        s.objects[oi].kiln_vary = code;
    }
    let mut copies = BTreeMap::new();
    for (far, group) in equal.into_values().filter(|g| g.1.len() >= COPIES) {
        for oi in group {
            let new = code_at(&s.objects[oi], &s.objects[oi].transform, far);
            s.objects[oi].kiln_vary = new;
            copies.insert(oi, far);
        }
    }
    copies.into_iter().collect()
}

/// `kiln_vary` of a copy that stands at `m`: the number goes with the place, the pattern stays.
pub(crate) fn code_at(o: &SceneObject, m: &Mat4, far: f32) -> u32 {
    o.kiln_vary & 255 | copy_number(&o.name, [0, 1, 2].map(|i| m.cols[3][i]), far) << 8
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
    if cells.is_finite() && cells > 0.0 {
        (128.0 + 8.0 * cells.log2()).round().clamp(1.0, 255.0) as u32
    } else {
        0
    }
}

/// Squares of brightness and gloss, and the numbers 1..=4095 that the shader (`kiln_vary`) reads as one of each.
const SIDE: usize = 16;
static NUMBERS: LazyLock<Vec<Vec<u32>>> = LazyLock::new(|| {
    let mut v = vec![vec![]; SIDE * SIDE];
    for id in 1..4096u32 {
        let cell = |x: f32| ((id as f32 * x).fract() * SIDE as f32) as usize % SIDE;
        v[cell(0.618_034) * SIDE + cell(0.754_877_7)].push(id);
    }
    v
});

/// 1..=4095 from the object's place and name: the same in every render of the scene, whatever else is added to it.
fn copy_number(name: &str, at: [f32; 3], far: f32) -> u32 {
    let h = name.bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    });
    let h = mix(h);
    let want = [0, 1].map(|k| {
        let own = (h >> (8 * k) & 255) as f32 / 127.5 - 1.0;
        let x = grove(at.map(|x| x / far), k) * 1.1 + own * 0.3;
        ((x.clamp(-1.0, 1.0) * 0.5 + 0.5) * SIDE as f32).min(SIDE as f32 - 1.0) as usize
    });
    let of = &NUMBERS[want[0] * SIDE + want[1]];
    of[(h >> 16) as usize % of.len()]
}

fn mix(h: u32) -> u32 {
    let h = (h ^ h >> 16).wrapping_mul(0x7feb_352d);
    let h = (h ^ h >> 15).wrapping_mul(0x846c_a68b);
    h ^ h >> 16
}

/// A value from -1 to 1 that changes slowly from place to place, one hill or hollow about every 1.
fn grove(at: [f32; 3], k: u32) -> f32 {
    let base = at.map(f32::floor);
    let t =
        [0, 1, 2].map(|i| (at[i] - base[i]) * (at[i] - base[i]) * (3.0 - 2.0 * (at[i] - base[i])));
    let corner = |c: usize| {
        let on = |i: usize| c >> i & 1;
        let h = (0..3).fold(k.wrapping_mul(0x9e37_79b9), |h, i| {
            mix(h ^ (base[i] as i32 + on(i) as i32) as u32)
        });
        (0..3).fold(h as f32 / u32::MAX as f32 * 2.0 - 1.0, |w, i| {
            w * if on(i) == 1 { t[i] } else { 1.0 - t[i] }
        })
    };
    (0..8).map(corner).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolteon_ir::{Material, Mesh};

    /// Boxes of `sizes`, all of one uneven material.
    fn boxes(sizes: &[f32]) -> Scene {
        let mut s = Scene::default();
        let mut m = Material::default();
        m.detail.kiln_vary = 1.0;
        s.materials = vec![m];
        s.objects.clear();
        let positions = vec![Vec3::new(0.0, 0.0, 0.0), Vec3::new(1.0, 1.0, 1.0)];
        s.meshes = vec![Mesh {
            positions,
            ..Mesh::default()
        }
        .into()];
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
        attach(&mut s, deform, &[]);
        s.objects
            .iter()
            .map(|o| (o.kiln_vary & 255, o.kiln_vary >> 8))
            .collect()
    }

    #[test]
    fn the_pattern_fits_the_size_of_the_object() {
        // cells along the scaled axis: a cup of 10 cm has five, a floor of 100 m one for every 33 cm
        let cells = |size: f32| ((numbers(&[size], &[false])[0].0 as f32 - 128.0) / 8.0).exp2();
        for (size, want) in [(0.1, 5.0), (1.0, 5.0), (100.0, 300.0), (0.01, 0.5)] {
            let got = cells(size);
            assert!(
                (got / want - 1.0).abs() < 0.05,
                "{size} m: {got} cells, expected {want}"
            );
        }
        assert_eq!(
            numbers(&[1.0], &[true])[0].0,
            0,
            "a deforming mesh has no pattern"
        );
    }

    #[test]
    fn three_equal_copies_get_a_number_each() {
        let three = numbers(&[1.0, 1.0, 1.0], &[false; 3]);
        assert!(
            three.iter().all(|n| n.1 > 0) && three[0].1 != three[1].1 && three[1].1 != three[2].1,
            "{three:?}"
        );
        assert!(
            numbers(&[1.0, 1.0], &[false; 2]).iter().all(|n| n.1 == 0),
            "a pair stays a pair"
        );
        assert!(
            numbers(&[1.0, 1.0, 2.0], &[false; 3])
                .iter()
                .all(|n| n.1 > 0),
            "one mesh in any size is one thing"
        );
        let mut s = boxes(&[1.0, 1.0, 2.0]);
        s.meshes.push(s.meshes[0].clone());
        s.objects[2].mesh_idx = 1;
        attach(&mut s, &[], &[]);
        assert!(
            s.objects.iter().all(|o| o.kiln_vary >> 8 == 0),
            "another mesh in another size is another thing"
        );
        let four = numbers(&[1.0, 1.0, 1.0, 3.0], &[false; 4]);
        assert_eq!(
            four[..3],
            three,
            "another thing in the scene changes nothing"
        );
    }

    /// Brightness and gloss of a number, as the shader reads it.
    fn read(id: u32) -> [f32; 2] {
        [0.618_034, 0.754_877_7].map(|x: f32| (id as f32 * x).fract() * 2.0 - 1.0)
    }

    /// 40 x 40 trees, 8 m apart: neighbours look alike, groves differ, the shape has no say.
    #[test]
    fn a_wood_has_groves_and_no_confetti() {
        assert!(NUMBERS.iter().all(|n| n.len() > 3));
        let wood = |mesh: fn(usize) -> usize| {
            let mut s = boxes(&[1.0; 1600]);
            for k in [3, 5] {
                let positions = vec![Vec3::new(0.0, 0.0, 0.0); k];
                s.meshes.push(
                    Mesh {
                        positions,
                        ..Mesh::default()
                    }
                    .into(),
                );
            }
            for (i, o) in s.objects.iter_mut().enumerate() {
                o.mesh_idx = mesh(i);
                o.transform.cols[3][0] = (i % 40) as f32 * 8.0;
                o.transform.cols[3][1] = (i / 40) as f32 * 8.0;
            }
            let things = vec![Some((7, TREES)); 1600];
            attach(&mut s, &[], &things);
            s.objects
                .iter()
                .map(|o| o.kiln_vary >> 8)
                .collect::<Vec<_>>()
        };
        let a = wood(|_| 0);
        assert_eq!(a, wood(|i| i % 3), "near, mid or far: one colour");
        let v: Vec<f32> = a.iter().map(|n| read(*n)[0]).collect();
        let apart = |step: usize| {
            (0..1600 - step)
                .map(|i| (v[i] - v[i + step]).abs())
                .sum::<f32>()
                / (1600 - step) as f32
        };
        let mean = v.iter().sum::<f32>() / 1600.0;
        let spread = (v.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / 1600.0).sqrt();
        eprintln!(
            "mean {mean:.2} spread {spread:.2}, neighbours differ by {:.2}, 15 rows away by {:.2}",
            apart(40),
            apart(600)
        );
        assert!(mean.abs() < 0.15 && spread > 0.3, "{mean} {spread}");
        assert!(
            apart(40) > 0.05 && apart(40) < 0.65 * apart(600),
            "{} {}",
            apart(40),
            apart(600)
        );
    }
}

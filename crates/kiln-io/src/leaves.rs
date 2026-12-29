//! Painted light on leaves, grass and nets, which are cut out of a picture or let light through ([`crate::game`], `bake=light`).
//!
//! Such a picture repeats on thousands of leaves, so the light cannot go into it. Each corner has a number for it instead, in its
//! colour: what comes back from the leaves around it, looked at from both sides where one sees both, since a corner has one colour only.
use crate::bake::{area, dot, even, keep_picture, Eval, Face, Own, Pics, Sizes, Want, V3};
use crate::game::{Mats, Part};
use crate::glb::Assets;
use crate::paint::linear;
use crate::shade::{Beams, Seen};
use kiln_ir::*;
use rayon::prelude::*;
use std::array::from_fn;
use std::collections::HashMap;

/// Places a triangle is tried at until one is not cut out.
const TRIES: usize = 48;
/// Widest square of rays, in texels: every second one is used, as those beside each other share their corners.
const WIDEST: usize = 2048;
/// Of black one could not tell the light on it.
const DARK: f32 = 0.02;

/// Is this a material whose light goes into the corners?
pub(crate) fn takes(m: &Material) -> bool {
    (m.alpha == AlphaMode::Mask || (m.alpha == AlphaMode::Opaque && m.translucency > 0.0)) && m.graph.is_none() && m.transmission < 0.01 && !m.unlit
}

/// Gives the parts, all of materials that [`takes`] knows and all standing still, their light; `near` is how far before a leaf a ray
/// begins. The materials need no lamp then.
#[allow(clippy::too_many_arguments)]
pub(crate) fn lit(parts: &mut [&mut Part], near: f32, name: &str, want: &Want, whose: &[crate::bake::Whose], mats: &mut Mats, assets: &mut Assets, look: &mut dyn FnMut(&Beams, &mut Assets) -> Result<Seen, String>) -> Result<(), String> {
    let (mut had, mut evals) = (Pics::default(), HashMap::new());
    for p in parts.iter() {
        if let std::collections::hash_map::Entry::Vacant(e) = evals.entry(p.mat) {
            e.insert(Eval::new(&mats.list[p.mat], want, assets, &mut had)?);
        }
    }
    let mut owns: HashMap<u32, Own> = HashMap::new();
    for from in parts.iter().flat_map(|p| &p.from) {
        owns.entry(*from).or_insert_with(|| Own::new(&whose[*from as usize]));
    }
    // where each triangle is looked at: the rays, and the colour that is there
    let spot = |p: &Part, t: usize| -> Option<([[V3; 2]; 2], V3)> {
        let (m, tri) = (&mats.list[p.mat], p.d.indices.as_chunks::<3>().0[t]);
        let face = Face::new(&p.d, tri, &owns[&p.from[t]]);
        let up = face.up()?;
        let tries = std::iter::once([1.0 / 3.0; 3]).chain((0..TRIES).map(|k| {
            let [u, v] = even(k);
            let [u, v] = if u + v > 1.0 { [1.0 - u, 1.0 - v] } else { [u, v] };
            [1.0 - u - v, u, v]
        }));
        let there = |w: V3| {
            let s = face.spot(w);
            let c = evals[&p.mat].at(&s, &Sizes::default()).base;
            (m.alpha != AlphaMode::Mask || c[3] >= m.cutoff).then(|| (s.pos(), [c[0], c[1], c[2]]))
        };
        let (at, base) = tries.into_iter().find_map(there)?;
        let ray = |up: V3| [from_fn(|k| at[k] + up[k] * near), up.map(|x| -x)];
        // where the back is not drawn nobody sees its light
        let back = if m.cull { up } else { up.map(|x| -x) };
        Some(([ray(up), ray(back)], base))
    };
    let all: Vec<(usize, usize)> = parts.iter().enumerate().flat_map(|(i, p)| (0..p.d.indices.len() / 3).map(move |t| (i, t))).collect();
    // in a wood there may be more leaves than rays: those between have the light of the one before them
    let step = (all.len() * 2).div_ceil((WIDEST / 2).pow(2)).max(1);
    let read: &[&mut Part] = parts;
    let spots: Vec<_> = all.par_iter().step_by(step).map(|(i, t)| spot(read[*i], *t)).collect();
    let side = ((spots.len() * 2) as f64).sqrt().ceil() as usize;
    let n = (side * 2).max(2);
    let mut rays = vec![[[0.0; 3]; 2]; (n + 1) * (n + 1)];
    let at = |k: usize| [k % side * 2, k / side * 2];
    for (i, s) in spots.iter().enumerate() {
        let Some((two, _)) = s else { continue };
        for (k, ray) in two.iter().enumerate() {
            let [x, y] = at(i * 2 + k);
            [0, 1, n + 1, n + 2].iter().for_each(|c| rays[y * (n + 1) + x + c] = *ray);
        }
    }
    let seen = look(&Beams { n, rays }, assets)?;
    if seen.px.len() != n * n {
        return Err("the light of the leaves does not fit its picture".into());
    }
    // what the colour of each leaf is multiplied with to look as the scene shows it
    let by: Vec<Option<V3>> = spots.par_iter().enumerate().map(|(i, s)| {
        let base = s.as_ref()?.1;
        let [a, b] = [0, 1].map(|k| at(i * 2 + k)).map(|[x, y]| seen.px[y * n + x].0);
        let c: V3 = from_fn(|k| ((a[k] + b[k]) * 0.5).max(0.0));
        let shown = (seen.show)(c);
        c.iter().all(|c| c.is_finite()).then(|| from_fn(|k| linear(shown[k]) / base[k].max(DARK)))
    }).collect();
    let mut last = None;
    let near: Vec<Option<V3>> = by.iter().map(|v| { last = v.or(last); last }).collect();
    let mut on = all.iter().enumerate().map(|(k, _)| by[k / step].or(near[k / step]).unwrap_or([0.0; 3]));
    let mut top: HashMap<usize, f32> = HashMap::new();
    for p in parts.iter_mut() {
        let key = |i: u32| p.d.positions[i as usize].map(f32::to_bits);
        let mut sum: HashMap<[u32; 3], (V3, f32)> = HashMap::new();
        for (t, l) in p.d.indices.as_chunks::<3>().0.iter().zip(&mut on) {
            let a = area(&p.d, t).max(1e-12);
            for i in t {
                let s = sum.entry(key(*i)).or_default();
                *s = (from_fn(|k| s.0[k] + l[k] * a), s.1 + a);
            }
        }
        let m = &mats.list[p.mat];
        let was = |i: usize| p.d.colors.get(i).filter(|_| m.vertex_color).copied().unwrap_or([1.0; 4]);
        let colors: Vec<[f32; 4]> = (0..p.d.positions.len()).map(|i| {
            let (l, a) = sum.get(&key(i as u32)).copied().unwrap_or(([0.0; 3], 1.0));
            let c = was(i);
            [c[0] * l[0] / a, c[1] * l[1] / a, c[2] * l[2] / a, c[3]]
        }).collect();
        let most = colors.iter().flat_map(|c| (0..3).map(|k| c[k] * m.base[k])).fold(0.0, f32::max);
        let t = top.entry(p.mat).or_default();
        *t = t.max(most);
        p.d.colors = colors;
    }
    // no factor in a file is above 1: leaves that look brighter than their picture need a brighter picture
    let mut new = HashMap::new();
    let mut tops: Vec<(usize, f32)> = top.into_iter().collect();
    tops.sort_unstable_by_key(|t| t.0);
    for (i, top) in tops {
        let mut m = Material { unlit: true, vertex_color: true, emit: [0.0; 3], translucency: 0.0, ..mats.list[i].clone() };
        m.tex.retain(|t| t.slot == TexSlot::Base);
        let mut gain = 1.0;
        if let Some(t) = m.tex.first_mut().filter(|_| top > 1.0) {
            gain = top;
            t.src = keep_picture(assets, &mut had, &t.src, gain, &format!("{name}_{}_lit", m.name), want)?;
        }
        mats.sets.push(m.tex.iter().map(|t| t.uv).collect());
        mats.list.push(m);
        new.insert(i, (mats.list.len() - 1, gain));
    }
    for p in parts.iter_mut() {
        let (to, gain) = new[&p.mat];
        p.mat = to;
        p.d.colors.iter_mut().for_each(|c| (0..3).for_each(|k| c[k] /= gain));
    }
    Ok(())
}

/// Is `n` on the same side as `m`?
pub(crate) fn along(n: V3, m: V3) -> V3 {
    if dot(n, m) < 0.0 { n.map(|x| -x) } else { n }
}

//! Particles drawn as fog (`particles ... draw=fog`): every particle is a soft ball of fog, and all of them together
//! fill one grid of densities, which the renderers draw as one body of fog
//! (light, shadows and overlap come out right, at the price of one volume).

use kiln_phys::cloud::{unpack_look, unpack_rgb, Cloud};
use rayon::prelude::*;

/// Most cells along one side.
pub const SIDE: usize = 64;
/// Density (1/m), colour and the rest of `mat volume=` for a system whose material has none.
pub const PLAIN: [f32; 11] = [4.0, 0.8, 0.8, 0.8, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0];

/// Densities in the middles of cubic cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Grid {
    /// Corner of the first cell and the size of a cell (m, world space).
    pub lo: [f32; 3],
    pub cell: f32,
    pub dims: [usize; 3],
    /// The largest density, as a share of the material's; `values` are shares of this one, x fastest.
    pub peak: f32,
    /// Mean colour of the particles, by how much fog they add.
    pub rgb: [f32; 3],
    pub values: Vec<f32>,
}

/// The fog of a system at time `f` (frames), or nothing when no particle shows.
pub fn grid(cloud: &Cloud, f: f64) -> Result<Option<Grid>, String> {
    let p = cloud.at(f)?;
    let balls: Vec<([f32; 3], f32, f32, [f32; 3])> = (0..p.len())
        .map(|i| ([p.pos[0][i], p.pos[1][i], p.pos[2][i]], 0.5 * p.size[i], unpack_look(p.look[i])[0], unpack_rgb(p.rgb[i])))
        .filter(|(x, r, o, _)| x.iter().all(|v| v.is_finite()) && *r > 1e-5 && *o > 1e-4)
        .collect();
    Ok(splat(&balls))
}

/// Balls (centre, radius, density in the middle, colour) with the density falling as (1 - d²/r²)² to their rim.
pub fn splat(balls: &[([f32; 3], f32, f32, [f32; 3])]) -> Option<Grid> {
    if balls.is_empty() {
        return None;
    }
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for (x, r, ..) in balls {
        for a in 0..3 {
            lo[a] = lo[a].min(x[a] - r);
            hi[a] = hi[a].max(x[a] + r);
        }
    }
    let mut radii: Vec<f32> = balls.iter().map(|b| b.1).collect();
    let mid = radii.len() / 2;
    let median = *radii.select_nth_unstable_by(mid, f32::total_cmp).1;
    let long = (0..3).map(|a| hi[a] - lo[a]).fold(0.0, f32::max);
    // four cells to a radius are enough
    let cell = (long / (SIDE - 1) as f32).max(median / 4.0);
    let dims: [usize; 3] = std::array::from_fn(|a| (((hi[a] - lo[a]) / cell).ceil() as usize).clamp(2, SIDE));
    // the grid's middle is the middle of the balls
    let lo: [f32; 3] = std::array::from_fn(|a| 0.5 * (lo[a] + hi[a] - dims[a] as f32 * cell));
    // balls smaller than the cells are spread over them with the same amount of fog
    let balls: Vec<_> = balls
        .iter()
        .map(|&(x, r, o, c)| {
            let wide = r.max(1.5 * cell);
            (x, wide, o * (r / wide).powi(3), c)
        })
        .collect();
    let mut values = vec![0.0f32; dims[0] * dims[1] * dims[2]];
    values.par_chunks_mut(dims[0] * dims[1]).enumerate().for_each(|(k, layer)| {
        let at = |a: usize, i: usize| lo[a] + (i as f32 + 0.5) * cell;
        let z = at(2, k);
        for (x, r, o, _) in &balls {
            let dz = (z - x[2]).powi(2);
            let r2 = r * r;
            if dz >= r2 {
                continue;
            }
            let half = (r2 - dz).sqrt();
            let span = |a: usize| {
                let i = |v: f32| ((v - lo[a]) / cell - 0.5).max(0.0);
                (i(x[a] - half).ceil() as usize, (i(x[a] + half).floor() as usize + 1).min(dims[a]))
            };
            let ((x0, x1), (y0, y1)) = (span(0), span(1));
            for j in y0..y1 {
                let dy = dz + (at(1, j) - x[1]).powi(2);
                for i in x0..x1 {
                    let s = 1.0 - (dy + (at(0, i) - x[0]).powi(2)) / r2;
                    if s > 0.0 {
                        layer[j * dims[0] + i] += o * s * s;
                    }
                }
            }
        }
    });
    let peak = values.par_iter().copied().reduce(|| 0.0, f32::max);
    if peak <= 1e-6 {
        return None;
    }
    values.par_iter_mut().for_each(|v| *v /= peak);
    let (mut rgb, mut sum) = ([0.0f32; 3], 0.0f32);
    for (_, r, o, c) in &balls {
        let w = o * r * r * r;
        sum += w;
        (0..3).for_each(|k| rgb[k] += w * c[k]);
    }
    Some(Grid { lo, cell, dims, peak, rgb: rgb.map(|v| v / sum), values })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn amount(g: &Grid) -> f32 {
        g.values.iter().sum::<f32>() * g.peak * g.cell.powi(3)
    }

    /// The amount of fog in a ball is 32 pi / 105 r³, whether it is larger or smaller than a cell.
    #[test]
    fn the_grid_holds_all_the_fog() {
        let ball = |r: f32| 32.0 * std::f32::consts::PI / 105.0 * r.powi(3);
        let one = splat(&[([1.0, 2.0, 3.0], 0.5, 2.0, [1.0, 0.5, 0.0])]).unwrap();
        assert!((amount(&one) / (2.0 * ball(0.5)) - 1.0).abs() < 0.03, "{}", amount(&one));
        assert_eq!(one.rgb, [1.0, 0.5, 0.0]);
        assert!((one.peak - 2.0).abs() < 0.3, "{}", one.peak);
        // two far apart: tiny balls, large cells
        let far = splat(&[([0.0; 3], 0.02, 1.0, [1.0; 3]), ([10.0, 0.0, 0.0], 0.02, 1.0, [1.0; 3])]).unwrap();
        assert!(far.cell > 0.1 && far.dims[0] == SIDE);
        assert!((amount(&far) / (2.0 * ball(0.02)) - 1.0).abs() < 0.35, "{}", amount(&far) / (2.0 * ball(0.02)));
        assert!(splat(&[]).is_none());
    }
}

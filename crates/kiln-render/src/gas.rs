//! Smoke and fire (`smoke` lines, s03): the cells of the current frame, in the body of fog that stands for them.
use jolteon_ir::{KilnGrid, LightKind, Scene};
use kiln_io::gas::Gas;

/// A body of smoke and the renderer's objects that stand for it.
pub(crate) struct Bound {
    pub gas: Gas,
    pub objects: Vec<usize>,
}

fn grid(g: &Gas, body: usize, frame: f64) -> KilnGrid {
    let f = g.at(frame);
    let lo: [f32; 3] = std::array::from_fn(|a| g.lo[a] + f.lo[a] as f32 * g.cell[a]);
    KilnGrid {
        body,
        lo,
        hi: std::array::from_fn(|a| lo[a] + f.n[a] as f32 * g.cell[a]),
        n: f.n,
        peak: [f.peak[0] * g.density, f.peak[1]],
        flame: g.flame,
        ramp: g.ramp,
        cells: f.cells.clone(),
    }
}

/// After [`crate::fog::take`]: give the bodies their cells, and the GPU room for the largest frame of each.
pub(crate) fn prepare(all: &[Bound], scene: &mut Scene, frame: f64) {
    // the lamps stand for flames as wide as they are: smoke and logs inside them get no more light than at their edge
    for b in all {
        let name = format!("{}.light", b.gas.name);
        for l in scene.lights.iter_mut().filter(|l| l.name.starts_with(&name)) {
            if let LightKind::Point { radius } = l.kind {
                l.falloff_smooth = radius * radius;
            }
        }
    }
    let fog = &mut scene.kiln_fog;
    for b in all {
        if let Some(body) = fog.bodies.iter().position(|x| b.objects.contains(&x.object)) {
            fog.gas.push(grid(&b.gas, body, frame));
            fog.room += KilnGrid::words(b.gas.frames.iter().map(|f| f.cells.len()).max().unwrap_or(0));
        }
    }
}

/// The cells of another frame. False when it is the same one.
pub(crate) fn show(all: &[Bound], scene: &mut Scene, last: &mut Option<i64>, frame: f64) -> bool {
    let now = frame.round() as i64;
    if all.is_empty() || last.replace(now) == Some(now) {
        return false;
    }
    let fog = &mut scene.kiln_fog;
    fog.gas.clear();
    for b in all {
        if let Some(body) = fog.bodies.iter().position(|x| b.objects.contains(&x.object)) {
            fog.gas.push(grid(&b.gas, body, frame));
        }
    }
    true
}

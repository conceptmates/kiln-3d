//! Baked particle systems in Blender: for every frame Blender says where its camera is, `kiln-phys` turns the
//! particles into quads (sorted back to front, as EEVEE draws them) or mesh copies, and `py/kiln_particles.py` shows
//! them. A mesh per system and frame, never an object per particle. `draw=fog` is a volume: the grid of densities the
//! native renderers draw (`kiln_io::smoke`).
use crate::BridgeError;
use kiln_io::cloud::{unpack_look, unpack_rgb, Cloud, Vert, View};
use kiln_io::smoke;
use kiln_ir::particles::Draw;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

pub(crate) const PY: &str = include_str!("../py/kiln_particles.py");

/// Bytes of particle files kept on disk at a time.
pub(crate) const BATCH_BYTES: u64 = 2 << 30;

/// Upper bound of the bytes [`write`] makes for one frame.
pub(crate) fn frame_bytes(clouds: &[Cloud]) -> u64 {
    clouds
        .iter()
        .map(|c| match c.protos.is_empty() {
            _ if c.p.draw == Draw::Fog => 4 * smoke::SIDE.pow(3) as u64,
            true => 208 * (c.quads_each() * c.peak()) as u64,
            false => 84 * c.peak() as u64,
        })
        .sum()
}

/// One entry of Blender's `particle_views`.
pub(crate) fn view(v: &Value) -> Option<View> {
    let a = |i: usize| -> Option<[f32; 3]> {
        let x = v.get(i)?.as_array()?;
        Some([x.first()?, x.get(1)?, x.get(2)?].map(|n| n.as_f64().unwrap_or(0.0) as f32))
    };
    let (mut pos, right, up, fwd) = (a(0)?, a(1)?, a(2)?, a(3)?);
    if v.get(4)?.as_i64() == Some(1) {
        // parallel rays: seen from very far away
        pos = std::array::from_fn(|k| pos[k] - fwd[k] * 1e5);
    }
    Some(View {
        pos,
        right,
        up,
        fwd,
    })
}

/// Write the particles of `frame` as `view` sees them into `dir`; returns what `particle_frames` takes for it.
pub(crate) fn write(
    s: &kiln_ir::Scene,
    clouds: &[Cloud],
    frame: i32,
    view: &View,
    dir: &Path,
    files: &mut Vec<PathBuf>,
) -> Result<Vec<Value>, BridgeError> {
    let bad = |c: &Cloud, e: String| BridgeError::Io {
        msg: format!("particles '{}': {e}", c.name),
    };
    let mut out = vec![];
    let mut save = |name: String, parts: &[Vec<f32>]| -> Result<PathBuf, String> {
        let p = dir.join(name);
        let mut f = std::io::BufWriter::new(std::fs::File::create(&p).map_err(|e| e.to_string())?);
        for v in parts.iter().flatten() {
            f.write_all(&v.to_le_bytes()).map_err(|e| e.to_string())?;
        }
        f.flush().map_err(|e| e.to_string())?;
        files.push(p.clone());
        Ok(p)
    };
    let name = |id: kiln_ir::Id| s.object(id).map(|o| o.name.clone());
    for (i, c) in clouds.iter().enumerate() {
        let tag = format!("{}-{frame}-{i}", std::process::id());
        if c.p.draw == Draw::Fog {
            let Some(host) = name(c.host) else { continue };
            let volume = c.p.mat.and_then(|m| s.material(m)?.volume.clone());
            let (density, color, aniso, noise) = match &volume {
                Some(v) => (v.density, v.color, v.anisotropy, crate::compile::fog_noise(&v.noise)),
                None => (smoke::PLAIN[0], [smoke::PLAIN[1]; 3], 0.0, Value::Null),
            };
            let g = smoke::grid(c, frame as f64).map_err(|e| bad(c, e))?;
            let file = save(format!("{tag}.prt"), &[g.as_ref().map(|g| g.values.clone()).unwrap_or_default()]).map_err(|e| bad(c, e))?;
            out.push(match g {
                Some(g) => json!({"host": host, "smoke": true, "file": file, "lo": g.lo, "cell": g.cell, "dims": g.dims,
                    "density": density * g.peak, "aniso": aniso, "noise": noise,
                    "color": [color[0] * g.rgb[0], color[1] * g.rgb[1], color[2] * g.rgb[2]]}),
                None => json!({"host": host, "smoke": true, "file": file, "dims": [0, 0, 0]}),
            });
        } else if c.protos.is_empty() {
            let Some(host) = name(c.host) else { continue };
            let mut q = vec![Vert::default(); 4 * c.quads_each() * c.peak()];
            let n = c
                .quads(frame as f64, view, &mut q, |v| *v)
                .map_err(|e| bad(c, e))?;
            // farthest first
            let mut order: Vec<(f32, u32)> = q[..4 * n]
                .as_chunks::<4>()
                .0
                .iter()
                .enumerate()
                .map(|(k, v)| {
                    let d: f32 = (0..3)
                        .map(|a| (0.5 * (v[0].pos[a] + v[2].pos[a]) - view.pos[a]).powi(2))
                        .sum();
                    (d, k as u32)
                })
                .collect();
            order.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
            let all = || {
                order
                    .iter()
                    .flat_map(|(_, k)| &q[4 * *k as usize..4 * *k as usize + 4])
            };
            let parts = [
                all().flat_map(|v| v.pos).collect(),
                all().flat_map(|v| v.normal).collect(),
                // Blender's v goes up
                all().flat_map(|v| [v.uv[0], 1.0 - v.uv[1]]).collect(),
                all().flat_map(|v| unpack_rgb(v.rgb)).collect(),
                all()
                    .flat_map(|v| unpack_look(v.look))
                    .collect::<Vec<f32>>(),
            ];
            let file = save(format!("{tag}.prt"), &parts).map_err(|e| bad(c, e))?;
            out.push(json!({"host": host, "copies": false, "n": n, "file": file,
                "round": c.round(), "soft": c.p.soft, "lit": c.lit}));
        } else {
            let all = c.instances(frame as f64).map_err(|e| bad(c, e))?;
            for (k, p) in c.protos.iter().enumerate() {
                let Some(host) = name(*p) else { continue };
                let mine = || all.iter().filter(|x| x.which as usize == k);
                let parts = [
                    // column by column, as Blender stores it
                    mine()
                        .flat_map(|x| {
                            (0..16).map(move |j| match (j % 4, j / 4) {
                                (3, 3) => 1.0,
                                (3, _) => 0.0,
                                (r, c) => x.mat[r][c],
                            })
                        })
                        .collect(),
                    mine().flat_map(|x| unpack_rgb(x.rgb)).collect(),
                    mine()
                        .flat_map(|x| unpack_look(x.look))
                        .collect::<Vec<f32>>(),
                ];
                let file = save(format!("{tag}-{k}.prt"), &parts).map_err(|e| bad(c, e))?;
                out.push(
                    json!({"host": host, "copies": true, "n": mine().count(), "file": file,
                    "round": false, "soft": c.p.soft}),
                );
            }
        }
    }
    Ok(out)
}

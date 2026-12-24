//! Smoke and fire (`smoke` lines): simulated by kiln-fluid, kept in the project's cache, and handed to the renderer
//! beside the scene as one box of cells per frame ([`Gas`]). The scene itself gets a box of even fog in its place, and
//! lamps for the light of the flames.
use crate::glb::Assets;
use crate::{load, Error};
use kiln_fluid::{Frame, Sim, Source};
use kiln_ir::math::{mat4_affine_inverse, mat4_mul, Mat4, IDENTITY};
use kiln_ir::smoke::{From, Smoke};
use kiln_ir::*;
use kiln_phys::cache::Hash;
use rayon::prelude::*;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::Arc;

/// Steps of the flame's colour from cold to hot.
pub const RAMP: usize = 16;
/// Extinction of the flames themselves at full heat, 1/m: hardly any, they are nearly clear.
const FLAME: f32 = 0.8;
/// Light of a flame 1 m thick at full heat and `glow=1`: a camp fire's then keep their colour in a picture exposed for
/// the night around them. Real ones are far brighter, and white there.
const GLOW: f32 = 18.0;
/// Bakes kept per project.
const KEEP: usize = 8;

/// One body of smoke over the frames.
#[derive(Clone, Debug, PartialEq)]
pub struct Gas {
    /// The box that stands for it in the scene.
    pub object: Id,
    pub name: String,
    /// Timeline frame of the first box of cells; before and after, the first and the last one hold.
    pub start: i32,
    /// Corner of the grid in the object's space, and the size of a cell, m.
    pub lo: [f32; 3],
    pub cell: [f32; 3],
    pub frames: Vec<Arc<Frame>>,
    /// Extinction of the smoke per unit of soot, 1/m.
    pub density: f32,
    /// Extinction of the flames per unit of heat, 1/m.
    pub flame: f32,
    /// Light per metre at heat 0 to 1, as a picture shows it.
    pub ramp: [[f32; 3]; RAMP],
    /// The same as it falls on things.
    pub rays: [[f32; 3]; RAMP],
}

impl Gas {
    /// The cells at a time in frames.
    pub fn at(&self, frame: f64) -> &Arc<Frame> {
        let i = (frame.round() as i64 - i64::from(self.start)).clamp(0, self.frames.len() as i64 - 1);
        &self.frames[i as usize]
    }
}

/// For what cannot draw the cells: their box would be a block of even fog there. The fire's lamps stay.
pub fn hide(gas: &[Gas], s: &mut Scene) {
    let is = |o: &&mut kiln_ir::Object| gas.iter().any(|g| g.object == o.id);
    s.objects.iter_mut().filter(is).for_each(|o| o.visible = false);
}

/// Colour and brightness of flames: dark red at the tips to the colour of `temp` in the middle, brighter with the heat.
/// `film`: hot ones lean to yellow, as in a photo, where red is full first; the light they cast stays orange.
///
/// ```
/// let r = kiln_io::gas::ramp(1900.0, 1.0, true);
/// assert_eq!(r[0], [0.0; 3]);
/// assert!(r[15][0] > 3.0 * r[8][0] && r[8][1] / r[8][0] < r[15][1] / r[15][0]);
/// ```
pub fn ramp(temp: f32, glow: f32, film: bool) -> [[f32; 3]; RAMP] {
    std::array::from_fn(|i| {
        let h = i as f32 / (RAMP - 1) as f32;
        // warm air does not glow
        let b = ((h - 0.3).max(0.0) / 0.7).powf(1.6);
        let mut c = kelvin_rgb(temp * (0.62 + 0.38 * h));
        if film {
            c[1] = (c[1] * (1.0 + 2.0 * h.powi(3))).min(c[1].max(0.75));
            c[2] = c[2].max(0.1 * c[1] * h);
        }
        c.map(|c| c * b * glow * GLOW)
    })
}

/// Cells inside a closed shape or touched by its surface. `tris`: corners in cells from the corner of the grid.
fn fill(tris: &[[[f32; 3]; 3]], n: [usize; 3]) -> Vec<bool> {
    let mut on = vec![false; n[0] * n[1] * n[2]];
    let mut mark = |p: [f32; 3]| {
        if (0..3).all(|a| p[a] >= 0.0 && p[a] < n[a] as f32) {
            on[(p[2] as usize * n[1] + p[1] as usize) * n[0] + p[0] as usize] = true;
        }
    };
    let mut hits: Vec<Vec<f32>> = vec![vec![]; n[0] * n[1]];
    for t in tris {
        let [a, b, c] = *t;
        // the surface: points at most a cell apart
        let e = |p: [f32; 3], q: [f32; 3]| (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f32>().sqrt();
        let m = (e(a, b).max(e(b, c)).max(e(a, c)) * 1.3).ceil().clamp(1.0, 600.0) as usize;
        for i in 0..=m {
            for j in 0..=m - i {
                let (u, v) = (i as f32 / m as f32, j as f32 / m as f32);
                mark(std::array::from_fn(|k| a[k] + (b[k] - a[k]) * u + (c[k] - a[k]) * v));
            }
        }
        // where upright lines through the middles of the cells pass it
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-9 {
            continue;
        }
        let span = |k: usize| {
            let lo = a[k].min(b[k]).min(c[k]);
            let hi = a[k].max(b[k]).max(c[k]);
            ((lo - 0.5).ceil().max(0.0) as usize, ((hi - 0.5).floor() + 1.0).clamp(0.0, n[k] as f32) as usize)
        };
        for y in span(1).0..span(1).1 {
            for x in span(0).0..span(0).1 {
                // a hair off the middle, so that edges on it count once
                let p = [x as f32 + 0.500_13, y as f32 + 0.500_07];
                let w = |p0: [f32; 3], p1: [f32; 3]| ((p1[0] - p0[0]) * (p[1] - p0[1]) - (p1[1] - p0[1]) * (p[0] - p0[0])) / area;
                let (wa, wb, wc) = (w(b, c), w(c, a), w(a, b));
                if wa >= 0.0 && wb >= 0.0 && wc >= 0.0 {
                    hits[y * n[0] + x].push(wa * a[2] + wb * b[2] + wc * c[2]);
                }
            }
        }
    }
    for (i, h) in hits.iter_mut().enumerate() {
        h.sort_by(f32::total_cmp);
        for p in h.as_chunks::<2>().0 {
            for z in (p[0] - 0.5).ceil().max(0.0) as usize..((p[1] - 0.5).floor() + 1.0).clamp(0.0, n[2] as f32) as usize {
                on[z * n[0] * n[1] + i] = true;
            }
        }
    }
    on
}

/// `on` and the cells next to it.
fn grown(on: &[bool], n: [usize; 3]) -> Vec<bool> {
    let step = [1, n[0], n[0] * n[1]];
    (0..on.len())
        .map(|c| {
            let x = [c % n[0], c / n[0] % n[1], c / n[0] / n[1]];
            on[c] || (0..3).any(|a| (x[a] > 0 && on[c - step[a]]) || (x[a] + 1 < n[a] && on[c + step[a]]))
        })
        .collect()
}

pub(crate) struct Shape {
    id: Id,
    pub pos: Vec<[f32; 3]>,
    pub tris: Vec<[u32; 3]>,
}

/// The surface of an object that a line (`what`) names.
pub(crate) fn shape(what: &str, s: &Scene, id: Id, assets: &mut Assets) -> Result<Shape, Error> {
    let none = || Error::Phys(format!("{what}: '{}' has no shape", s.object(id).map_or("?", |o| &o.name)));
    let Some(ObjKind::Mesh(mi)) = s.object(id).map(|o| &o.kind) else { return Err(none()) };
    shape_of(id, s.meshes.iter().find(|m| m.id == mi.mesh).ok_or_else(none)?, assets)
}

/// The surface of `m` for the object `id`.
pub(crate) fn shape_of(id: Id, m: &Mesh, assets: &mut Assets) -> Result<Shape, Error> {
    let d = match &m.src {
        MeshSrc::Ref(r) => load::mesh_data(assets, r)?,
        MeshSrc::Prim(p) => crate::prim::build(p),
        MeshSrc::Inline(d) => (**d).clone(),
    };
    let (mut pos, mut tris) = (vec![], vec![]);
    for p in &d.prims {
        let o = pos.len() as u32;
        pos.extend_from_slice(&p.positions);
        tris.extend(p.indices.as_chunks::<3>().0.iter().map(|t| t.map(|i| i + o)));
    }
    Ok(Shape { id, pos, tris })
}

/// The grid of a line: cells and the corner in the object's space.
fn plan(x: &Smoke) -> ([usize; 3], f32, [f32; 3]) {
    let cell = x.size.iter().copied().fold(0.0, f32::max) / x.detail as f32;
    let n = kiln_fluid::fit(x.size.map(|v| (v / cell - 1e-3).ceil().max(1.0) as usize));
    (n, cell, [-0.5 * n[0] as f32 * cell, -0.5 * n[1] as f32 * cell, 0.0])
}

/// The flat bed or ball it comes from.
fn bed(x: &Smoke, n: [usize; 3], cell: f32, lo: [f32; 3]) -> Vec<(u32, f32)> {
    let ball = x.from == From::Ball;
    let r = x.radius.max(1.5 * cell);
    let all = 0..n[0] * n[1] * n[2];
    all.filter_map(|c| {
        let i = [c % n[0], c / n[0] % n[1], c / n[0] / n[1]];
        let p: [f32; 3] = std::array::from_fn(|a| lo[a] + (i[a] as f32 + 0.5) * cell);
        // a ball lies a little deep, so that a fire has its root on the ground
        let z = if ball { p[2] - 0.67 * r } else { 0.0 };
        if !ball && i[2] > 1 {
            return None;
        }
        let d = (p[0] * p[0] + p[1] * p[1] + z * z).sqrt();
        // a fire is richest in the middle, so its flames run together into a point
        let w = ((r - d) / (if x.fire > 0.0 { r } else { 0.35 * r })).clamp(0.0, 1.0);
        (w > 0.0).then_some((c as u32, w))
    })
    .collect()
}

/// Cells from side to side.
fn wide(cells: &[(u32, f32)], nx: usize) -> f32 {
    let x = cells.iter().map(|c| c.0 as usize % nx);
    x.clone().max().zip(x.min()).map_or(0.0, |(a, b)| (a - b + 1) as f32)
}

/// The cells of a line, simulated or read.
struct Grid {
    n: [usize; 3],
    cell: [f32; 3],
    lo: [f32; 3],
    frames: Vec<Arc<Frame>>,
    /// There are flames.
    hot: bool,
}

/// Most cells of a file's grid along a side; larger ones are drawn coarser.
const MOST: i64 = 254;

/// The name of the file of a frame: `fire_####.vdb` with the frame's digits, or one file for all frames.
pub(crate) fn of_frame(name: &str, f: i32) -> String {
    let Some(a) = name.find('#') else { return name.into() };
    let n = name[a..].bytes().take_while(|b| *b == b'#').count();
    format!("{}{f:0n$}{}", &name[..a], &name[a + n..])
}

/// Smoke from `.vdb` files: their `density` (or `smoke`, `soot`), and heat from `flame` or `temperature`.
fn from_files(name: &str, t: &Timeline, assets: &Assets) -> Result<Grid, String> {
    use kiln_files::vdb;
    let last = if name.contains('#') { t.end.max(t.start) } else { t.start };
    let load = |f: i32| -> Result<[Option<vdb::Grid>; 2], String> {
        let file = of_frame(name, f);
        let b = std::fs::read(assets.path(&file)).map_err(|e| format!("{file}: {e}"))?;
        let mut all = vdb::read(&b).map_err(|e| format!("{file}: {e}"))?;
        let mut take = |names: &[&str]| {
            let i = names.iter().find_map(|n| all.iter().position(|g| g.name.eq_ignore_ascii_case(n)))?;
            Some(all.swap_remove(i))
        };
        let g = [take(&["density", "smoke", "soot"]), take(&["flame", "flames", "fire", "burn", "temperature", "heat"])];
        if g[0].is_none() && g[1].is_none() {
            let names: Vec<_> = all.iter().map(|g| g.name.clone()).collect();
            return Err(format!("{file} has no density, flame or temperature grid (its number grids: {})", if names.is_empty() { "none".into() } else { names.join(", ") }));
        }
        Ok(g)
    };
    // of several bad files the first is named, not the one that was read first
    let all: Vec<Result<_, String>> = (t.start..=last).into_par_iter().map(load).collect();
    let all: Vec<[Option<vdb::Grid>; 2]> = all.into_iter().collect::<Result<_, _>>()?;
    let m = all[0].iter().flatten().next().map(|g| g.map).ok_or("no grid")?;
    if (0..3).any(|a| (0..3).any(|b| (m[a][b] != 0.0) != (a == b)) || m[a][a] < 0.0) {
        return Err("its grid is turned or mirrored in the file; turn the object instead (rot= on its obj line)".into());
    }
    if all.iter().flatten().flatten().any(|g| (0..4).any(|a| (0..3).any(|b| (g.map[a][b] - m[a][b]).abs() > 1e-4 * m[0][0]))) {
        return Err("its grids have cells of different size or place".into());
    }
    let bounds: Vec<Option<([i32; 3], [i32; 3])>> = all
        .iter()
        .map(|g| {
            g.iter().flatten().filter_map(|g| g.bounds()).reduce(|a, b| (std::array::from_fn(|k| a.0[k].min(b.0[k])), std::array::from_fn(|k| a.1[k].max(b.1[k]))))
        })
        .collect();
    let (lo, hi) = bounds.iter().flatten().copied().reduce(|a, b| (std::array::from_fn(|k| a.0[k].min(b.0[k])), std::array::from_fn(|k| a.1[k].max(b.1[k])))).ok_or("it is empty")?;
    let long = |lo: [i32; 3], hi: [i32; 3]| (0..3).map(|k| i64::from(hi[k]) - i64::from(lo[k])).max().unwrap_or(1);
    let step = bounds.iter().flatten().map(|b| (long(b.0, b.1) + MOST - 1) / MOST).max().unwrap_or(1) as i32;
    let up = |a: i32, b: i32| ((i64::from(b) - i64::from(a)) as u64).div_ceil(step as u64) as usize;
    // heat is a share of the hottest of all frames
    let top = all.iter().filter_map(|g| g[1].as_ref()).map(|g| {
        let v = g.leaves.iter().flat_map(|l| &l.1).chain(g.tiles.iter().map(|t| &t.2));
        v.copied().fold(0.0, f32::max)
    });
    let top = top.fold(0.0, f32::max);
    let frames = all
        .par_iter()
        .zip(&bounds)
        .map(|(g, b)| {
            let Some((a, b)) = b else { return Arc::new(Frame::default()) };
            // the same cells in every frame: the corner on a multiple of the step from the common one
            let at: [i32; 3] = std::array::from_fn(|k| (a[k] - lo[k]) / step);
            let a: [i32; 3] = std::array::from_fn(|k| lo[k] + at[k] * step);
            let n: [usize; 3] = std::array::from_fn(|k| up(a[k], b[k]));
            let get = |g: &Option<vdb::Grid>, by: f32| g.as_ref().map_or_else(|| vec![0.0; n[0] * n[1] * n[2]], |g| g.cells(a, n, step).into_iter().map(|v| (v * by).max(0.0)).collect());
            let mut f = Frame::pack(n, &get(&g[0], 1.0), &get(&g[1], if top > 0.0 { 1.0 / top } else { 0.0 }));
            (0..3).for_each(|k| f.lo[k] += at[k] as u32);
            Arc::new(f)
        })
        .collect();
    let cell = [0, 1, 2].map(|k| m[k][k] * f64::from(step));
    Ok(Grid {
        n: std::array::from_fn(|k| up(lo[k], hi[k])),
        cell: cell.map(|c| c as f32),
        // an index is the middle of its cell
        lo: [0, 1, 2].map(|k| (m[3][k] + (f64::from(lo[k]) - 0.5) * m[k][k]) as f32),
        frames,
        hot: top > 0.0,
    })
}

const MAGIC: &[u8; 8] = b"KILNGAS1";

fn write(path: &Path, frames: &[Arc<Frame>]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    let mut w = flate2::write::ZlibEncoder::new(std::io::BufWriter::new(std::fs::File::create(&tmp)?), flate2::Compression::fast());
    w.write_all(MAGIC)?;
    w.write_all(&(frames.len() as u32).to_le_bytes())?;
    for f in frames {
        for v in f.lo.iter().chain(&f.n) {
            w.write_all(&v.to_le_bytes())?;
        }
        for v in f.peak {
            w.write_all(&v.to_le_bytes())?;
        }
        w.write_all(f.cells.as_flattened())?;
    }
    w.finish()?.flush()?;
    std::fs::rename(&tmp, path)?;
    // the oldest ones go
    let mut old: Vec<_> = std::fs::read_dir(dir)?
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("gas-"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    old.sort();
    for (_, p) in old.iter().rev().skip(KEEP) {
        let _ = std::fs::remove_file(p);
    }
    Ok(())
}

fn read(path: &Path, frames: usize) -> Option<Vec<Arc<Frame>>> {
    let mut r = flate2::read::ZlibDecoder::new(std::io::BufReader::new(std::fs::File::open(path).ok()?));
    let mut m = [0; 8];
    r.read_exact(&mut m).ok()?;
    let mut word = [0; 4];
    r.read_exact(&mut word).ok()?;
    if &m != MAGIC || u32::from_le_bytes(word) as usize != frames {
        return None;
    }
    (0..frames)
        .map(|_| {
            let mut v = [0u32; 8];
            for x in &mut v {
                r.read_exact(&mut word).ok()?;
                *x = u32::from_le_bytes(word);
            }
            let n = [v[3], v[4], v[5]];
            let count = n.iter().try_fold(1usize, |p, x| p.checked_mul(*x as usize)).filter(|c| *c <= 1 << 28)?;
            let mut cells = vec![[0u8; 2]; count];
            r.read_exact(cells.as_flattened_mut()).ok()?;
            Some(Arc::new(Frame { lo: [v[0], v[1], v[2]], n, peak: [f32::from_bits(v[6]), f32::from_bits(v[7])], cells }))
        })
        .collect()
}

/// Simulate the smoke of `x` on object `id`, or read what was simulated before.
fn simulate(s: &Scene, wind: [f32; 3], tracks: &[Track], id: Id, x: &Smoke, assets: &mut Assets, cache: Option<&Path>) -> Result<Vec<Arc<Frame>>, Error> {
    let (n, cell, lo) = plan(x);
    let (start, end) = (s.timeline.start, s.timeline.end.max(s.timeline.start));
    let fps = s.timeline.fps.max(1.0);
    let wind = wind.map(|w| w * x.wind);
    let gas = kiln_fluid::Gas {
        n,
        cell,
        floor: true,
        lift: x.lift,
        fade: x.fade,
        swirl: x.swirl,
        soot: 0.6 * x.soot,
        wind,
        ..Default::default()
    };
    let shapes = x.of().map(|i| shape("smoke", s, i, assets)).collect::<Result<Vec<_>, _>>()?;
    // how each shape lies in the box, frame by frame, in cells
    let place = |i: Id, f: i32| -> Mat4 {
        let back = mat4_affine_inverse(&crate::geo::world(s, tracks, id, f as f32)).unwrap_or(IDENTITY);
        mat4_mul(&back, &crate::geo::world(s, tracks, i, f as f32))
    };
    let places: Vec<Vec<Mat4>> = (start..=end).map(|f| shapes.iter().map(|q| place(q.id, f)).collect()).collect();
    let mut h = Hash::default();
    h.u64(u64::from(kiln_fluid::VERSION));
    h.text(&format!("{gas:?} {fps} {start} {end} {:?} {:?} {:?} {:?} {:?}", x.radius, x.fire, x.flicker, (x.speed, x.warm), (matches!(x.from, From::Ball), matches!(x.from, From::Mesh(_)), x.around.len())));
    for q in &shapes {
        q.pos.iter().flatten().for_each(|v| h.u64(u64::from(v.to_bits())));
        q.tris.iter().flatten().for_each(|v| h.u64(u64::from(*v)));
    }
    places.iter().flatten().flatten().flatten().for_each(|v| h.u64(((v * 1e6).round() as i64) as u64));
    let path = cache.map(|d| d.join(format!("gas-{}.bin", h.hex())));
    let count = (end - start + 1) as usize;
    if let Some(f) = path.as_ref().and_then(|p| read(p, count)) {
        return Ok(f);
    }
    let hot = x.fire > 0.0;
    let source = |cells: Vec<(u32, f32)>| Source {
        patch: 0.6 * wide(&cells, n[0]),
        cells,
        fuel: 2.0 * x.fire,
        heat: if hot { 1.0 } else { 0.28 },
        soot: if hot { 0.0 } else { x.soot },
        speed: x.speed,
        flicker: x.flicker,
    };
    let set = |sim: &mut Sim, at: &[Mat4]| -> Source {
        let cells = |k: usize| {
            let m = &at[k];
            let p = |v: [f32; 3]| -> [f32; 3] {
                let v = v.map(f64::from);
                std::array::from_fn(|a| ((m[a][0] * v[0] + m[a][1] * v[1] + m[a][2] * v[2] + m[a][3]) as f32 - lo[a]) / cell)
            };
            let pos: Vec<[f32; 3]> = shapes[k].pos.iter().map(|v| p(*v)).collect();
            let tris: Vec<[[f32; 3]; 3]> = shapes[k].tris.iter().map(|t| t.map(|i| pos.get(i as usize).copied().unwrap_or([0.0; 3]))).collect();
            fill(&tris, n)
        };
        let first = matches!(x.from, From::Mesh(_)) as usize;
        let mut solid = vec![];
        for k in first..shapes.len() {
            let c = cells(k);
            if solid.is_empty() {
                solid = c;
            } else {
                solid.iter_mut().zip(c).for_each(|(a, b)| *a |= b);
            }
        }
        let mut from = if first == 1 {
            let on = grown(&cells(0), n);
            on.iter().enumerate().filter(|(_, o)| **o).map(|(c, _)| (c as u32, 1.0)).collect()
        } else {
            bed(x, n, cell, lo)
        };
        from.retain(|(c, _)| solid.get(*c as usize) != Some(&true));
        sim.solids(solid);
        source(from)
    };
    let mut sim = Sim::new(gas.clone());
    let mut src = set(&mut sim, &places[0]);
    for _ in 0..(x.warm * fps).round() as usize {
        sim.frame(1.0 / fps, std::slice::from_ref(&src));
    }
    let mut out = Vec::with_capacity(count);
    for f in 0..count {
        if f > 0 {
            if places[f] != places[f - 1] {
                src = set(&mut sim, &places[f]);
            }
            sim.frame(1.0 / fps, std::slice::from_ref(&src));
        }
        out.push(Arc::new(sim.pack()));
    }
    if let Some(p) = &path {
        if let Err(e) = write(p, &out) {
            eprintln!("note: smoke not kept: {}: {e}", p.display());
        }
    }
    Ok(out)
}

/// Lamps that stand for the flames of one line, from the lowest to the highest: one alone sits between the logs, which
/// then keep the light of the whole fire to themselves.
const LAMPS: usize = 4;

/// A lamp in one frame: place, power in W, colour, and how wide the flames spread there.
#[derive(Clone, Copy, Debug, Default)]
struct Lamp {
    at: [f32; 3],
    power: f32,
    color: [f32; 3],
    wide: f32,
}

/// The flames of a frame in layers of the same light.
fn lamps(g: &Gas, f: &Frame, last: &mut [[f32; 3]; LAMPS]) -> [Lamp; LAMPS] {
    // per layer of cells: light in r, g, b, then x, y, z and x² + y² times the light
    let mut rows = vec![[0.0f64; 7]; f.n[2] as usize];
    let n = f.n.map(|v| v as usize);
    for i in 0..f.cells.len() {
        let c = g.rays[(f.at(i)[1].min(1.0) * (RAMP - 1) as f32).round() as usize].map(f64::from);
        let w = c.iter().sum::<f64>();
        if w > 0.0 {
            let x = [i % n[0], i / n[0] % n[1], i / n[0] / n[1]];
            let p: [f64; 3] = std::array::from_fn(|a| f64::from(g.lo[a]) + f64::from(g.cell[a]) * (x[a] as f64 + f64::from(f.lo[a]) + 0.5));
            let v = [c[0], c[1], c[2], w * p[0], w * p[1], w * p[2], w * (p[0] * p[0] + p[1] * p[1])];
            rows[x[2]].iter_mut().zip(v).for_each(|(s, v)| *s += v);
        }
    }
    let light = |r: &[f64; 7]| r[0] + r[1] + r[2];
    let share = rows.iter().map(light).sum::<f64>() / LAMPS as f64;
    let mut part = [[0.0f64; 7]; LAMPS];
    let mut below = 0.0;
    for r in rows.iter().filter(|r| light(r) > 0.0) {
        // a layer of cells can belong to two lamps
        let (from, to) = (below / share, (below + light(r)) / share);
        for (k, p) in part.iter_mut().enumerate() {
            let q = ((to.min(k as f64 + 1.0) - from.max(k as f64)) / (to - from)).max(0.0);
            p.iter_mut().zip(r).for_each(|(p, r)| *p += q * r);
        }
        below += light(r);
    }
    // a clear glowing body sends its light per metre times its volume in every direction
    let ball = 4.0 * std::f64::consts::PI * f64::from(g.cell[0] * g.cell[1] * g.cell[2]);
    std::array::from_fn(|k| {
        let (p, w) = (part[k], light(&part[k]));
        if w <= 0.0 {
            return Lamp { at: last[k], color: [1.0; 3], ..Default::default() };
        }
        let at = [p[3] / w, p[4] / w, p[5] / w];
        last[k] = at.map(|v| v as f32);
        let top = p[0].max(p[1]).max(p[2]);
        let wide = (p[6] / w - at[0] * at[0] - at[1] * at[1]).max(0.0).sqrt();
        Lamp { at: last[k], power: (ball * top) as f32, color: [p[0], p[1], p[2]].map(|v| (v / top) as f32), wide: wide as f32 }
    })
}

fn light(out: &mut Scene, g: &Gas, on: Id, x: &Smoke) {
    let mut last = [[0.0; 3]; LAMPS];
    let all: Vec<_> = g.frames.iter().map(|f| lamps(g, f, &mut last)).collect();
    if x.lamp <= 0.0 || all.iter().flatten().all(|l| l.power <= 1e-3) {
        return;
    }
    let times: Vec<f32> = (0..all.len()).map(|f| (g.start + f as i32) as f32).collect();
    for k in 0..LAMPS {
        let id = out.alloc_id();
        let first = all[0][k];
        let mut o = Object::new(id, &format!("{}.light{k}", g.name));
        let mut light = Light::new(LightKind::Point);
        // the ball that is as wide as the flames there, but not down into the ground
        let mean = |of: fn(&Lamp) -> f32| all.iter().map(|l| of(&l[k])).sum::<f32>() / all.len() as f32;
        light.radius = (1.3 * mean(|l| l.wide)).min(0.8 * (mean(|l| l.at[2]) - g.lo[2])).max(0.005);
        (light.power, light.color) = (first.power * x.lamp, first.color);
        o.xf.pos = first.at;
        o.parent = Some(on);
        o.kind = ObjKind::Light(light);
        out.objects.push(o);
        if all.len() > 1 {
            let of = |v: &dyn Fn(&Lamp) -> Vec<f32>| all.iter().flat_map(|l| v(&l[k])).collect::<Vec<f32>>();
            let tracks = [(Prop::Pos, of(&|l| l.at.to_vec())), (Prop::Power, of(&|l| vec![l.power * x.lamp])), (Prop::Color, of(&|l| l.color.to_vec()))]
                .into_iter()
                .map(|(prop, values)| Track { target: id, prop, interp: Interp::Linear, times: times.clone(), values })
                .collect();
            kiln_phys::bake::add_tracks(out, tracks);
        }
    }
}

/// Fill in the `smoke` lines of `s` in `out`, the same scene after its physics.
pub(crate) fn lower(s: &Scene, out: &mut Scene, assets: &mut Assets) -> Result<Vec<Gas>, Error> {
    let mut all = vec![];
    let lines: Vec<(Id, Smoke)> = s.objects.iter().filter_map(|o| Some((o.id, (**o.phys.as_ref()?.smoke.as_ref()?).clone()))).collect();
    if lines.is_empty() {
        return Ok(all);
    }
    let wind = s.physics.as_ref().map_or([0.0; 3], |p| p.wind);
    let mut tracks = vec![];
    for c in &out.clips {
        tracks.extend(load::clip_tracks(out, c, assets)?.0);
    }
    let dir = crate::phys::cache_dir(&assets.base);
    for (id, x) in lines {
        let Some(name) = out.object(id).map(|o| o.name.clone()) else { continue };
        let Grid { n, cell, lo, frames, hot } = match &x.file {
            Some(f) => from_files(f, &s.timeline, assets).map_err(|e| Error::Phys(format!("smoke '{name}' file=\"{f}\": {e}")))?,
            None => {
                let (n, cell, lo) = plan(&x);
                Grid { n, cell: [cell; 3], lo, frames: simulate(out, wind, &tracks, id, &x, assets, Some(&dir))?, hot: x.fire > 0.0 }
            }
        };
        let shine = if hot { x.glow } else { 0.0 };
        let g = Gas { object: id, name: name.clone(), start: s.timeline.start, lo, cell, frames, density: x.density, flame: if hot { FLAME } else { 0.0 }, ramp: ramp(x.temp, shine, true), rays: ramp(x.temp, shine, false) };
        light(out, &g, id, &x);
        // the box in the scene: renderers without cells see even fog of its size
        let hi: [f32; 3] = std::array::from_fn(|a| lo[a] + n[a] as f32 * cell[a]);
        let mut p = PrimData::default();
        for i in 0..8 {
            p.positions.push(std::array::from_fn(|a| if i >> a & 1 == 1 { hi[a] } else { lo[a] }));
            p.normals.push([0.0, 0.0, 1.0]);
            p.uv0.push([0.0; 2]);
        }
        for q in [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]] {
            p.indices.extend([q[0], q[1], q[2], q[0], q[2], q[3]]);
        }
        let mat = out.alloc_id();
        let mut m = Material::new(mat, &format!("{name}.smoke"));
        m.volume = Some(Volume { density: x.density.max(1e-3), color: x.color, ..Default::default() });
        out.materials.push(m);
        let mesh = out.alloc_id();
        let src = MeshSrc::Inline(Box::new(MeshData { prims: vec![p] }));
        out.meshes.push(Mesh { id: mesh, name: format!("{name}.box"), src, mats: vec![mat], targets: vec![], extras: Default::default() });
        if let Some(o) = out.object_mut(id) {
            o.kind = ObjKind::Mesh(MeshInst { mesh, skin: None, morph: vec![], outline: None });
            o.phys = None;
        }
        all.push(g);
    }
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shapes_fill_their_cells() {
        // a box from 2 to 6 on each axis
        let c = |i: usize| -> [f32; 3] { std::array::from_fn(|a| if i >> a & 1 == 1 { 6.0 } else { 2.0 }) };
        let quads = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
        let tris: Vec<_> = quads.iter().flat_map(|q| [[c(q[0]), c(q[1]), c(q[2])], [c(q[0]), c(q[2]), c(q[3])]]).collect();
        let n = [8, 8, 8];
        let on = fill(&tris, n);
        let is = |x: usize, y: usize, z: usize| on[(z * 8 + y) * 8 + x];
        assert!(is(2, 2, 2) && is(3, 4, 4) && is(5, 5, 5) && !is(1, 3, 3) && !is(3, 3, 7) && !is(0, 0, 0));
        assert!(grown(&on, n)[(3 * 8 + 3) * 8 + 1]);
    }

    #[test]
    fn smoke_from_files() {
        assert_eq!([of_frame("a/f_####.vdb", 7), of_frame("one.vdb", 7)], ["a/f_0007.vdb", "one.vdb"]);
        let a = Assets::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../kiln-files/tests/data"));
        let t = Timeline { start: 1, end: 3, ..Default::default() };
        let g = from_files("blosc.vdb", &t, &a).unwrap();
        // a ball of 23 cells around index 0 at 1, 2, 3
        assert_eq!((g.n, g.frames.len(), g.hot), ([23; 3], 1, true));
        assert!((g.lo[0] - (1.0 - 1.15)).abs() < 1e-5 && (g.cell[2] - 0.1).abs() < 1e-6, "{:?}", g.lo);
        assert!((g.frames[0].peak[0] - 1.0).abs() < 1e-6 && g.frames[0].n == [23; 3]);
        assert!(from_files("none_##.vdb", &t, &a).err().unwrap().contains("none_01.vdb"));
    }

    #[test]
    fn a_fire_line_becomes_cells_and_lamps() {
        let src = "kiln 1\nscene s\nrender res=64x64\ntimeline fps=24 frames=1..3\nsmoke Fire pos=1,2,0 fire=1 detail=24 size=1,1,1.5 warm=0.5\n";
        let s = kiln_lang::parse(src).unwrap();
        let dir = std::env::temp_dir().join(format!("kiln-gas-{}", std::process::id()));
        let mut a = Assets::new(&dir);
        let run = |a: &mut Assets| {
            let (low, _) = crate::phys::lowered_all(&s, a).unwrap();
            (low.into_owned(), std::mem::take(&mut a.gas))
        };
        let (low, gas) = run(&mut a);
        let g = &gas[0];
        assert!(gas.len() == 1 && g.frames.len() == 3 && g.at(99.0).cells.len() > 100);
        assert!(!low.has_phys() && matches!(low.object(g.object).unwrap().kind, ObjKind::Mesh(_)));
        let lamp = |k: usize| {
            let o = low.objects.iter().find(|o| o.name == format!("Fire.light{k}")).unwrap();
            let ObjKind::Light(l) = &o.kind else { panic!() };
            assert!(l.power > 0.01 && l.color[2] < 0.3 && o.xf.pos[2] > 0.02 && l.radius < o.xf.pos[2], "{l:?} {:?}", o.xf.pos);
            (o.xf.pos[2], l.power)
        };
        let all: Vec<_> = (0..LAMPS).map(lamp).collect();
        assert!(all.windows(2).all(|l| l[0].0 < l[1].0), "from the ground up: {all:?}");
        // together they give the light of the cells
        let f = &g.frames[0];
        let red: f32 = (0..f.cells.len()).map(|i| g.rays[(f.at(i)[1].min(1.0) * (RAMP - 1) as f32).round() as usize][0]).sum();
        let want = 4.0 * std::f32::consts::PI * red * g.cell.iter().product::<f32>();
        let got: f32 = all.iter().map(|l| l.1).sum();
        assert!((got / want - 1.0).abs() < 1e-3, "{got} {want}");
        // from the disk the second time
        assert!(std::fs::read_dir(crate::phys::cache_dir(&dir)).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("gas-")));
        assert_eq!(run(&mut a).1[0].frames, g.frames);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

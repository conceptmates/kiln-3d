//! `render far=auto|<metres>`: the far world as one picture for a whole shot ([`kiln_io::far`]). Before the first frame the
//! picture is taken from the middle of the camera's way, with twice the usual look at the fog: once for what is behind it, once
//! for what is in front.
use crate::backend::{BackendError, FrameReq, RenderBackend};
use crate::layerfile::Ask;
use kiln_io::far::{self, Fill, Light, Sheet, SLIDE};
use kiln_io::glb::Assets;
use kiln_ir::Scene;
use kiln_oracle::report::num;
use kiln_oracle::Image;
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

/// Folder of the pictures, in the project.
const DIR: &str = ".kiln-cache/far";

/// Fog that differs by less than this part along the way is the same.
const ALIKE: f32 = 0.03;

/// What the frames are drawn from, and what to say about it.
pub struct Done {
    pub scene: Arc<Scene>,
    pub said: String,
}

/// Take the picture for `frames` of `s` and put it in; `ok` is asked between the pictures.
pub fn run(
    b: &mut dyn RenderBackend,
    s: &Arc<Scene>,
    dir: &Path,
    frames: &[i32],
    req: &FrameReq,
    layers: bool,
    ok: &mut dyn FnMut() -> Result<(), BackendError>,
) -> Result<Option<Done>, BackendError> {
    let Some(want) = s.render.far else { return Ok(None) };
    if frames.is_empty() {
        return Ok(None);
    }
    let t = Instant::now();
    let as_usual = |why: String| Ok(Some(Done { scene: s.clone(), said: format!("\n! far=: {why}; every frame is drawn whole") }));
    if layers || s.render.transparent {
        return as_usual("layers= and transparent=true need the far things themselves".into());
    }
    if s.code.iter().any(|c| c.kind == kiln_ir::code::CodeKind::Verts) {
        return as_usual("code that moves corners is made frame by frame".into());
    }
    let low = crate::geolower::lowered(s, dir).0;
    if low.has_sea() {
        return as_usual("a sea goes on to the horizon and moves".into());
    }
    let mut assets = Assets::new(dir);
    let moves = far::Moves::new(&low, &mut assets);
    let mut f = match far::plan(&low, &moves, frames, [req.w, req.h], want, &mut assets) {
        Ok(f) => f,
        Err(e) => return as_usual(e),
    };
    let cut = far::cut(&low, &moves, &f, &mut assets);
    if cut.count == 0 {
        return as_usual(format!("nothing is deeper than {} m", num(f.cut, 0)));
    }
    // a renderer without layers shows its picture as it is: good enough to test with
    let _ = b.layers(Some(&Ask { names: vec!["picture".into()], exr: false, png: false }));
    let mut shot = |b: &mut dyn RenderBackend, f: &Sheet, fill: Fill, [w, h]: [u32; 2]| {
        ok()?;
        b.sync(&cut.view(f, fill), dir)?;
        let seen = b.frame(f.frame, &FrameReq { w, h, ..*req })?;
        Ok::<_, BackendError>(b.light().unwrap_or_else(|| light_of(&seen)))
    };
    let [w, h] = f.res;
    let open = shot(b, &f, Fill::Open, f.res)?;
    // fog is smooth: a quarter of the size
    let small = f.res.map(|x| (x / 4).max(16));
    let foggy = far::foggy(&low);
    let mut air = String::new();
    if foggy {
        let why = match (s.render.far_fog, far::alive(&low)) {
            (Some(true), _) => None,
            (Some(false), _) => Some("as asked".to_string()),
            (None, Some(what)) => Some(format!("{what} is before it")),
            (None, None) => {
                // the fog alone, before an even sheet, from a few places of the way: does it look the same?
                let usual = far::usual(&of(&open, f.res));
                let mut looks: Vec<Vec<[f32; 4]>> = vec![];
                for at in &f.way {
                    looks.push(shot(b, &f.from(*at), Fill::Flat(usual), small)?);
                }
                let pairs = (0..looks.len()).flat_map(|i| (0..i).map(move |j| (i, j)));
                let most = pairs.map(|(i, j)| far::apart(&of(&looks[i], small), &of(&looks[j], small), usual)).fold(0.0, f32::max);
                (most > ALIKE).then(|| format!("it changes by up to {} % on the way", num(f64::from(most) * 100.0, 0)))
            }
        };
        f.fog_in = why.is_none();
        air = match why {
            None => "; the fog before it is in the picture (far_fog=live draws it in every frame)".to_string()
                + &far::alive(&low).map_or(String::new(), |w| format!("\n! far_fog=still: {w} before it comes out wrong, take far_fog=live")),
            Some(w) => format!("; the fog before it is drawn in every frame, {w} (far_fog=still: once, faster)"),
        };
    }
    let fog = match foggy && !f.fog_in {
        true => Some((shot(b, &f, Fill::Flat(0.0), small)?, shot(b, &f, Fill::Flat(1.0), small)?)),
        false => None,
    };
    let fog = fog.as_ref().map(|(b, t)| (of(b, small), of(t, small)));
    let (rgb, times) = far::paint(&of(&open, f.res), fog.as_ref().map(|(b, t)| (b, t)));
    let rgba = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .flat_map(|p| [p[0], p[1], p[2], 255])
        .collect();
    let png = b.png(&Image { w, h, rgba });
    let file = format!("{DIR}/{:016x}.png", png.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, x| (h ^ u64::from(*x)).wrapping_mul(0x0100_0000_01b3)));
    crate::backend::write_file(&dir.join(&file), &png)?;
    let said = says(&f, cut.count, &air, &cut.lost, &moves.lamps, t.elapsed().as_secs_f64());
    Ok(Some(Done { scene: Arc::new(cut.film(&f, &file, times)), said }))
}

/// Frames from which the picture of the far world is worth its line.
const FRAMES: usize = 24;
/// The share of the camera's picture that far things must fill.
const SHARE: f64 = 0.4;

/// For a film that was drawn without `far=`: one line when its far world stands still and fills much of the picture, so that
/// `far=auto` would have been clearly faster. Only in `pt`: `fast` draws a far world without haze as quickly as its picture.
pub fn hint(s: &Scene, dir: &Path, frames: &[i32], req: &FrameReq, layers: bool) -> String {
    pays(s, dir, frames, req, layers).map_or(String::new(), |()| "\n+ faster: render far=auto (far world stands still here)".into())
}

fn pays(s: &Scene, dir: &Path, frames: &[i32], req: &FrameReq, layers: bool) -> Option<()> {
    let r = &s.render;
    if r.far.is_some() || r.transparent || layers || req.mode != crate::backend::NativeMode::Pt || frames.len() < FRAMES {
        return None;
    }
    // what changes by itself would stand still in the picture: clouds, a film all round, code that knows the time
    let clouds = s.world.sky.is_some_and(|k| k.clouds.is_some());
    let runs = |t: &str| t.split(|c: char| !c.is_alphanumeric() && c != '_').any(|w| matches!(w, "time" | "frame"));
    if clouds || s.world.pano.as_ref().is_some_and(|p| kiln_io::pano::film(&p.file)) || s.code.iter().any(|c| c.kind == kiln_ir::code::CodeKind::Verts || c.file.is_some() || runs(&c.text)) {
        return None;
    }
    let low = crate::geolower::lowered(s, dir).0;
    let mut cache = kiln_oracle::geo::MeshCache::new(dir);
    let moves = far::Moves::new(&low, &mut cache.assets);
    if moves.looks || !moves.lamps.is_empty() || low.has_sea() || low.objects.iter().any(|o| o.phys.as_ref().is_some_and(|p| p.smoke.is_some())) {
        return None;
    }
    let f = far::plan(&low, &moves, frames, [req.w, req.h], 0.0, &mut cache.assets).ok()?;
    let cut = far::cut(&low, &moves, &f, &mut cache.assets);
    if cut.count == 0 || !cut.lost.is_empty() {
        return None;
    }
    let anim = kiln_oracle::Anim::load(&low, &mut cache.assets);
    let geo = kiln_oracle::Geo::build(&low, &anim, &mut cache, f.frame);
    let cam = kiln_oracle::CamView::active(&low, &anim, &geo.world, f.frame)?;
    // the sky costs nothing, and a photo of what is far is a picture already
    let see = kiln_oracle::geo::RayOpts { seen_only: true, ..Default::default() };
    const GRID: [usize; 2] = [32, 18];
    let far = (0..GRID[0] * GRID[1])
        .filter(|i| {
            let at = |k: usize, n: usize| (k as f64 + 0.5) / n as f64;
            let (o, d) = cam.ray(at(i % GRID[0], GRID[0]), at(i / GRID[0], GRID[1]));
            let Some((_, t)) = geo.ray(o, d, 1e6, see).filter(|h| !moves.live(geo.insts[h.0].id)) else { return false };
            (0..3).map(|k| (f64::from(o[k]) + f64::from(d[k]) * f64::from(t) - f.eye[k]) * f.fwd[k]).sum::<f64>() > f.cut
        })
        .count();
    (far as f64 >= SHARE * (GRID[0] * GRID[1]) as f64).then_some(())
}

fn of(px: &[[f32; 4]], [w, h]: [u32; 2]) -> Light<'_> {
    Light { w: w as usize, h: h as usize, px }
}

fn light_of(i: &Image) -> Vec<[f32; 4]> {
    i.rgba
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| std::array::from_fn(|k| f32::from(p[k]) / 255.0))
        .collect()
}

/// The reply: what is in the picture, how much it slides, and the distance that would be right.
fn says(f: &Sheet, count: usize, air: &str, lost: &[String], lamps: &[String], secs: f64) -> String {
    let [w, h] = f.res;
    let things = if count == 1 { "1 thing beyond it is".to_string() } else { format!("{count} things beyond it are") };
    let slide = format!("it slides {} px over the shot, {} px a frame", num(f.over, 1), num(f.step, 2));
    let mut t = match f.over > SLIDE * 1.01 || f.step > SLIDE {
        true => format!("\n! far={}: {slide}, though what is far stands still: far={} or more is right", num(f.cut, 0), num(f.need.ceil(), 0)),
        false => format!("\nfar={}: {slide} ({SLIDE} are not seen, that is far={})", num(f.cut, 0), num(f.need.ceil().max(1.0), 0)),
    };
    t += &format!("; {things} one picture of {w}x{h}, made in {} s{air}", num(secs, 1));
    let names = |v: &[String]| {
        let n = v.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
        if v.len() > 3 { format!("{n} and {} more", v.len() - 3) } else { n }
    };
    if !lost.is_empty() {
        t += &format!("\n! far=: {} moves behind the picture and is not seen: a larger far=, or far=auto", names(lost));
    }
    if !lamps.is_empty() {
        t += &format!("\n! far=: the light of {} changes, in the picture it stays that of f{}", names(lamps), f.frame);
    }
    t
}

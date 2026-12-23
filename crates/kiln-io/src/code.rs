//! `code` blocks for every consumer: [`lowered`] runs them with `kiln-code` and gives plain objects, meshes, materials
//! and tracks, the `move` lines of things as keys too. [`crate::phys::lowered`] (so [`crate::export::export`] too) calls it first; tools that look at a scene
//! before that call it themselves.
use crate::glb::Assets;
use crate::{load, prim};
use kiln_code::{Picture, Stat};
use kiln_ir::{MeshSrc, Scene};
use kiln_lang::Error;
use std::borrow::Cow;
use std::path::Path;

/// `s` with its `code` blocks run, and what each did; borrowed when it has none. With `assets.frames` only those
/// frames are baked (all of them when the scene has physics, which needs every frame before).
///
/// ```
/// let mut a = kiln_io::glb::Assets::new(".");
/// let s = kiln_lang::parse("code Row { for i in 0..3 { box(pos=[i*2, 0, 0]) } }").unwrap();
/// let (low, stats) = kiln_io::code::lowered(&s, &mut a).unwrap();
/// assert_eq!((low.objects.len(), stats[0].objects), (3, 3));
/// ```
pub fn lowered<'a>(
    s: &'a Scene,
    assets: &mut Assets,
) -> Result<(Cow<'a, Scene>, Vec<Stat>), Vec<Error>> {
    ran(s, assets).map(|(s, st)| (crate::moves::things(s, assets), st))
}

/// [`lowered`], and what its figures do on their way: `Hero walk: 6 m f1..122, ..`, a line that starts with `!` for what
/// cannot be done.
pub fn walked<'a>(s: &'a Scene, assets: &mut Assets) -> (Cow<'a, Scene>, Vec<String>) {
    match ran(s, assets) {
        Ok((s, _)) => crate::moves::things_told(s, assets),
        Err(_) => (Cow::Borrowed(s), vec![]),
    }
}

/// `s` with its `code` blocks run; its `move` lines are still lines.
fn ran<'a>(s: &'a Scene, assets: &mut Assets) -> Result<(Cow<'a, Scene>, Vec<Stat>), Vec<Error>> {
    if s.code.is_empty() {
        return Ok((Cow::Borrowed(s), vec![]));
    }
    let mut tracks = vec![];
    for c in &s.clips {
        // a clip that cannot be read is reported by the export
        tracks.extend(
            load::clip_tracks(s, c, assets)
                .map(|t| t.0)
                .unwrap_or_default(),
        );
    }
    let dir = assets.base.clone();
    let frames = assets.frames.filter(|_| !s.has_phys());
    let mut mesh = |m: &kiln_ir::Mesh| match &m.src {
        MeshSrc::Ref(r) => load::mesh_data(assets, r).map_err(|e| e.to_string()),
        MeshSrc::Prim(p) => Ok(prim::build(p)),
        MeshSrc::Inline(d) => Ok((**d).clone()),
    };
    let draw = |w: usize, px: &[[f32; 3]], p| picture(&dir, w, px, p);
    let (out, st) = kiln_code::lower(
        s,
        &mut kiln_code::Host {
            mesh: &mut mesh,
            tracks,
            sample: &crate::extras::sample,
            cache: Some(dir.join(".kiln-cache").join("code")),
            dir: Some(dir.clone()),
            draw: Some(&draw),
            frames,
        },
    )?;
    Ok((Cow::Owned(out), st))
}

/// Write a picture made by code under `.kiln-cache/code`, named by its content; the path from `dir`.
fn picture(dir: &Path, w: usize, px: &[[f32; 3]], what: Picture) -> Result<String, String> {
    let h = px.len() / w;
    let mut id = 0xcbf2_9ce4_8422_2325_u64 ^ (w as u64);
    let mut eat = |b: &[u8]| {
        b.iter()
            .for_each(|b| id = (id ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3))
    };
    let (ext, bytes) = if what == Picture::Light {
        ("hdr", hdr(w, h, px))
    } else {
        ("png", png(w, h, px, what == Picture::Color)?)
    };
    eat(&bytes);
    kept(dir, &format!("{id:016x}"), ext, || bytes)
}

/// A file under `.kiln-cache/code`, made by `make` when it is not there yet; the path from `dir`. `key` is all it depends on.
pub(crate) fn kept(dir: &Path, key: &str, ext: &str, make: impl FnOnce() -> Vec<u8>) -> Result<String, String> {
    let id = key.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |id, b| (id ^ u64::from(b)).wrapping_mul(0x100_0000_01b3));
    let name = if key.len() == 16 { key.to_string() } else { format!("{id:016x}") };
    let rel = format!(".kiln-cache/code/{name}.{ext}");
    let path = dir.join(&rel);
    if !path.exists() {
        let bytes = make();
        let e = |e: std::io::Error| format!("{}: {e}", path.display());
        std::fs::create_dir_all(dir.join(".kiln-cache/code")).map_err(e)?;
        // written aside: another process may read it
        let tmp = path.with_extension(format!(
            "{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::write(&tmp, bytes).map_err(e)?;
        std::fs::rename(&tmp, &path).map_err(e)?;
    }
    Ok(rel)
}

fn png(w: usize, h: usize, px: &[[f32; 3]], srgb: bool) -> Result<Vec<u8>, String> {
    let to = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        let y = match (srgb, x <= 0.003_130_8) {
            (false, _) => x,
            (_, true) => 12.92 * x,
            _ => 1.055 * x.powf(1.0 / 2.4) - 0.055,
        };
        (y * 255.0 + 0.5) as u8
    };
    let data: Vec<u8> = px.iter().flatten().map(|x| to(*x)).collect();
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, w as u32, h as u32);
    e.set_color(png::ColorType::Rgb);
    e.set_depth(png::BitDepth::Eight);
    if srgb {
        e.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
    }
    let mut wr = e.write_header().map_err(|e| e.to_string())?;
    wr.write_image_data(&data).map_err(|e| e.to_string())?;
    wr.finish().map_err(|e| e.to_string())?;
    Ok(out)
}

/// Radiance `.hdr`, without run lengths.
pub(crate) fn hdr(w: usize, h: usize, px: &[[f32; 3]]) -> Vec<u8> {
    let mut o = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {h} +X {w}\n").into_bytes();
    for p in px {
        let p = p.map(|x| x.clamp(0.0, 1e30));
        let m = p[0].max(p[1]).max(p[2]);
        if m < 1e-32 {
            o.extend([0; 4]);
            continue;
        }
        // m = f * 2^e, f in 0.5..1
        let e = m.log2().floor() as i32 + 1;
        let k = 256.0 / 2f32.powi(e);
        o.extend(p.map(|x| (x * k).min(255.0) as u8));
        o.push((e + 128) as u8);
    }
    o
}

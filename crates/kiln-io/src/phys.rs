//! Physics baking for every consumer: [`lowered`] turns `body` / `cloth` / `joint` lines into ordinary tracks and
//! morph targets with `kiln-phys`. [`crate::export::export`] calls it itself, so fast, pt, the viewer and glTF
//! export cannot show an unsimulated scene; kiln-bridge calls it before it builds a Blender scene. Clothes on a skeleton stay
//! on their bones and get [`kiln_ir::Object::worn`] beside that: [`crate::rig::lowered`] shows it, an export bends them with
//! the bones.
use crate::glb::Assets;
use crate::{load, Error};
use kiln_ir::{Id, MeshData, MeshSrc, ObjKind, Scene};
use kiln_phys::{Baked, Host};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Where the bakes of a scene in `dir` go: `<dir>/.kiln-cache/phys`.
///
/// ```
/// let d = kiln_io::phys::cache_dir(std::path::Path::new("proj"));
/// assert!(d.ends_with(".kiln-cache/phys"));
/// ```
pub fn cache_dir(dir: &Path) -> PathBuf {
    dir.join(".kiln-cache").join("phys")
}

/// What [`bake`] does with the bakes on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cache {
    /// Read the bake if it is there, else simulate and keep it.
    Use,
    /// Simulate and replace the bake.
    Fresh,
    /// Leave the disk alone.
    Off,
}

/// Simulate `s`, or read its bake.
pub fn bake(s: &Scene, assets: &mut Assets, cache: Cache) -> Result<Baked, Error> {
    hosted(s, assets, cache, &mut |h| kiln_phys::lower(s, h))
}

/// Is [`bake`] done in a moment ([`kiln_phys::soon`])?
pub fn soon(s: &Scene, assets: &mut Assets) -> Result<bool, Error> {
    hosted(s, assets, Cache::Use, &mut |h| kiln_phys::soon(s, h))
}

/// Can `s` be simulated? Its bodies, joints and cloth are set up as [`bake`] does it, and nothing runs.
///
/// ```
/// let s = kiln_lang::parse("scene x\nobj Empty\nbody Empty passive").unwrap();
/// let e = kiln_io::phys::check(&s, &mut kiln_io::glb::Assets::new(".")).unwrap_err();
/// assert!(e.to_string().contains("has no visible mesh"));
/// ```
pub fn check(s: &Scene, assets: &mut Assets) -> Result<(), Error> {
    let (s, _) = crate::code::lowered(s, assets).map_err(|e| Error::Code(e[0].to_string()))?;
    if !s.has_phys() {
        return Ok(());
    }
    hosted(&s, assets, Cache::Off, &mut |h| kiln_phys::setup::prepare(&s, h).map(|_| ()))
}

/// `s` with the clothes on its skeletons simulated ([`kiln_ir::Object::worn`]) and all other physics still to do. For who bends
/// the meshes for each frame before [`lowered_all`]: a mesh that is bent has no skeleton any more, and would fall as a flag does.
///
/// ```
/// let s = kiln_ir::Scene::new("x");
/// let r = kiln_io::phys::dressed(&s, &mut kiln_io::glb::Assets::new(".")).unwrap();
/// assert!(matches!(r, std::borrow::Cow::Borrowed(_)));
/// ```
pub fn dressed<'a>(s: &'a Scene, assets: &mut Assets) -> Result<Cow<'a, Scene>, Error> {
    let worn = kiln_phys::setup::worn;
    if !s.objects.iter().any(worn) {
        return Ok(Cow::Borrowed(s));
    }
    // clothes meet nothing but the body they are on
    let mut only = s.clone();
    only.objects.iter_mut().filter(|o| !worn(o)).for_each(|o| o.phys = None);
    let baked = bake(&only, assets, Cache::Use)?.scene;
    let mut out = s.clone();
    for o in out.objects.iter_mut().filter(|o| worn(o)) {
        o.worn = baked.object(o.id).and_then(|b| b.worn.clone());
        o.phys = o.phys.take().map(|p| Box::new(kiln_ir::phys::Phys { cloth: None, ..*p })).filter(|p| **p != Default::default());
    }
    Ok(Cow::Owned(out))
}

fn hosted<T>(s: &Scene, assets: &mut Assets, cache: Cache, run: &mut dyn FnMut(&mut Host) -> Result<T, kiln_phys::PhysError>) -> Result<T, Error> {
    let mut tracks = vec![];
    for c in &s.clips {
        tracks.extend(load::clip_tracks(s, c, assets)?.0);
    }
    let dir = (cache != Cache::Off).then(|| cache_dir(&assets.base));
    let assets_base = assets.base.clone();
    let cards = |o: &kiln_ir::Object| {
        let p = o.phys.as_ref().and_then(|p| p.particles.as_ref());
        p.is_some_and(|p| kiln_phys::cloud::plain(p))
    };
    let puff = match &dir {
        Some(d) if s.objects.iter().any(cards) => puffs(d),
        _ => None,
    };
    let (figures, dress) = crate::worn::dressed(s, &tracks, assets)?;
    let mut mesh = |m: &kiln_ir::Mesh| -> Result<MeshData, String> {
        match &m.src {
            MeshSrc::Ref(r) => load::mesh_data(assets, r).map_err(|e| e.to_string()),
            MeshSrc::Prim(p) => Ok(crate::prim::build(p)),
            MeshSrc::Inline(d) => Ok((**d).clone()),
        }
    };
    let mut host = Host {
        mesh: &mut mesh,
        tracks,
        sample: &|t, f| crate::extras::sample_at(t, f, s.timeline.fps),
        cache: dir,
        dir: assets_base,
        puff,
        fresh: cache == Cache::Fresh,
        figures,
        dress,
    };
    run(&mut host).map_err(|e| Error::Phys(e.to_string()))
}

/// Write the picture of the built-in smoke puffs once per project; its place relative to the scene.
fn puffs(dir: &Path) -> Option<String> {
    let name = "puffs-1.png";
    let f = dir.join(name);
    if !f.exists() {
        let new = dir.join(format!("{name}.{}", std::process::id()));
        let w = std::fs::create_dir_all(dir)
            .and_then(|_| crate::tex2d::puffs(256).map_err(std::io::Error::other))
            .and_then(|b| std::fs::write(&new, b))
            .and_then(|_| std::fs::rename(&new, &f));
        if let Err(e) = w {
            eprintln!("note: smoke puffs not written: {}: {e}", f.display());
            return None;
        }
    }
    Some(format!(".kiln-cache/phys/{name}"))
}

/// `s` as plain IR, its `code` blocks run first; borrowed when it has nothing to run or simulate.
///
/// ```
/// let s = kiln_ir::Scene::new("x");
/// let r = kiln_io::phys::lowered(&s, &mut kiln_io::glb::Assets::new(".")).unwrap();
/// assert!(matches!(r, std::borrow::Cow::Borrowed(_)));
/// ```
pub fn lowered<'a>(s: &'a Scene, assets: &mut Assets) -> Result<Cow<'a, Scene>, Error> {
    Ok(lowered_all(s, assets)?.0)
}

/// [`lowered`], with the baked particle systems (the scene only holds a placeholder object for each).
pub fn lowered_all<'a>(
    s: &'a Scene,
    assets: &mut Assets,
) -> Result<(Cow<'a, Scene>, Vec<kiln_phys::cloud::Cloud>), Error> {
    let (s, _) = crate::code::lowered(s, assets).map_err(|e| Error::Code(e[0].to_string()))?;
    assets.gas.clear();
    assets.liquid.clear();
    // each sea becomes a speck, and what floats on it gets its keys
    let (s, seas) = match crate::water::lowered(&s) {
        (Cow::Owned(o), w) => (Cow::Owned(o), w),
        _ => (s, vec![]),
    };
    assets.seas = seas;
    let show = |s: &mut Cow<Scene>, on: &[Id], to: bool| {
        if !on.is_empty() {
            s.to_mut().objects.iter_mut().filter(|o| on.contains(&o.id)).for_each(|o| o.visible = to);
        }
    };
    let seen = |s: &Scene, of: Vec<Id>| -> Vec<Id> {
        of.into_iter().filter(|i| s.object(*i).is_some_and(|o| o.visible)).collect()
    };
    // nothing falls on the speck of a sea, no liquid flows round it, and no shot goes round it either
    let mut s = s;
    let mut hidden = seen(&s, assets.seas.iter().flat_map(|w| [Some(w.host), w.spray]).flatten().collect());
    show(&mut s, &hidden, false);
    let (mut s, clouds) = if s.has_phys() {
        let mut b = bake(&s, assets, Cache::Use)?;
        assets.gas = crate::gas::lower(&s, &mut b.scene, assets)?;
        assets.liquid = crate::liquid::lower(&s, &mut b.scene, assets)?;
        (Cow::Owned(b.scene), b.clouds)
    } else {
        (s, vec![])
    };
    // after the physics: a camera can follow what was simulated
    // a shot goes round no box that stands for a liquid: `cam` and `check` know none either
    let boxes = seen(&s, assets.liquid.iter().map(|f| f.object).collect());
    show(&mut s, &boxes, false);
    hidden.extend(boxes);
    let mut s = crate::stage::cameras(s, assets)?;
    show(&mut s, &hidden, true);
    Ok((crate::pano::lit(crate::sky::lit(s, assets)?, assets)?, clouds))
}

/// Middles of meshes, in their own axes.
type Mids = HashMap<Id, [f64; 3]>;

/// The middles (in their own axes) of the meshes the moves of `s` are about.
pub(crate) fn mids(s: &Scene, assets: &mut Assets) -> Result<Mids, Error> {
    let mut mids = HashMap::new();
    for id in s.objects.iter().flat_map(|o| &o.moves).flat_map(|m| m.names()) {
        let Some(ObjKind::Mesh(mi)) = s.object(id).map(|o| &o.kind) else { continue };
        let Some(m) = s.mesh(mi.mesh) else { continue };
        let d = match &m.src {
            MeshSrc::Ref(r) => load::mesh_data(assets, r)?,
            MeshSrc::Prim(p) => crate::prim::build(p),
            MeshSrc::Inline(d) => (**d).clone(),
        };
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in d.prims.iter().flat_map(|p| &p.positions) {
            for i in 0..3 {
                lo[i] = lo[i].min(p[i]);
                hi[i] = hi[i].max(p[i]);
            }
        }
        if lo[0] <= hi[0] {
            mids.insert(id, std::array::from_fn(|i| 0.5 * (f64::from(lo[i]) + f64::from(hi[i]))));
        }
    }
    Ok(mids)
}

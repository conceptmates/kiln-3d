//! The parts catalog: 9 primitives and 20 parametric parts.
//!
//! Every part: metres, Z-up, front faces -Y, origin at the bottom centre (sits on z=0), deterministic.
use crate::build::*;
use crate::params::*;
use crate::PartError;
use sculta_core::math::Vec3;
use sculta_core::primitives as pr;
use sculta_core::PolyMesh;

type R = Result<(), String>;

/// Primitive or parametric part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Primitive,
    Part,
}

/// One catalog entry.
pub struct PartDef {
    /// Stable name (`table`).
    pub name: &'static str,
    /// One-line description.
    pub desc: &'static str,
    pub kind: Kind,
    pub params: &'static [ParamSpec],
    /// Material slots, in the order they appear in the GLB (unused slots are dropped per instance).
    pub slots: &'static [Slot],
    /// Auto-smooth angle in degrees (edges sharper than this stay flat-shaded).
    pub smooth: f64,
    /// Closed (watertight) by design.
    pub solid: bool,
    pub build: fn(&Params, &mut B) -> R,
}

impl std::fmt::Debug for PartDef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PartDef({})", self.name)
    }
}

/// Every part, primitives first.
///
/// ```
/// assert!(kiln_parts::catalog().len() >= 29);
/// ```
pub fn catalog() -> &'static [PartDef] {
    CATALOG
}

/// Look a part up by name or alias (`box` = `cube`, `lamp` = `desk_lamp`, ...).
///
/// ```
/// assert_eq!(kiln_parts::find("lamp").unwrap().name, "desk_lamp");
/// assert_eq!(kiln_parts::find("couch").unwrap().name, "sofa");
/// assert_eq!(kiln_parts::find("ottoman").unwrap_err().code, "unknown_part");
/// ```
pub fn find(name: &str) -> Result<&'static PartDef, PartError> {
    let n = name.trim().to_ascii_lowercase().replace('-', "_");
    let n = ALIASES
        .iter()
        .find(|(a, _)| *a == n)
        .map(|(_, t)| t.to_string())
        .unwrap_or(n);
    CATALOG.iter().find(|p| p.name == n).ok_or_else(|| {
        PartError::new(
            "unknown_part",
            format!("no part named '{name}'"),
            format!(
                "parts: {}",
                CATALOG.iter().map(|p| p.name).collect::<Vec<_>>().join(" ")
            ),
        )
    })
}

const ALIASES: &[(&str, &str)] = &[
    ("box", "cube"),
    ("uv_sphere", "sphere"),
    ("ico_sphere", "ico"),
    ("icosphere", "ico"),
    ("text", "text3d"),
    ("lamp", "desk_lamp"),
    ("glass", "drinking_glass"),
    ("tumbler", "drinking_glass"),
    ("frame", "picture_frame"),
    ("window", "window_frame"),
    ("elbow", "pipe_elbow"),
    ("pipe", "pipe_elbow"),
    ("pedestal", "podium"),
    ("smartphone", "phone"),
    ("billboard", "sign"),
    ("bookshelf", "shelf"),
    ("giftbox", "box_lid"),
    ("couch", "sofa"),
    ("settee", "sofa"),
    ("plant", "potted_plant"),
    ("houseplant", "potted_plant"),
    ("standing_lamp", "floor_lamp"),
    ("book", "books"),
    ("drapes", "curtain"),
    ("curtains", "curtain"),
    ("television", "tv"),
    ("grass", "tuft"),
    ("rock", "stone"),
    ("boulder", "stone"),
    ("shrub", "bush"),
    ("pine", "tree"),
    ("eyeball", "eye"),
];

// ------------------------------------------------------------------ colours (display sRGB)

const WHITE: [f32; 3] = [0.92, 0.92, 0.9];
const OAK: [f32; 3] = [0.76, 0.58, 0.4];
const WALNUT: [f32; 3] = [0.36, 0.24, 0.16];
const STEEL: [f32; 3] = [0.66, 0.67, 0.7];
const GRAPHITE: [f32; 3] = [0.17, 0.17, 0.19];
const BLACK_GLASS: [f32; 3] = [0.02, 0.02, 0.03];
const CLEAR: [f32; 3] = [0.9, 0.95, 0.97];

const BODY: &[Slot] = &[Slot::new("body", [0.8, 0.8, 0.8], 0.5)];
const BODY_CYL: &[Slot] = &[Slot::new("body", [0.8, 0.8, 0.8], 0.5).uv(Uv::Cyl)];
const BODY_SPH: &[Slot] = &[Slot::new("body", [0.8, 0.8, 0.8], 0.5).uv(Uv::Sphere)];
const BODY_TOP: &[Slot] = &[Slot::new("body", [0.8, 0.8, 0.8], 0.5).uv(Uv::Top)];

const SEG: ParamSpec = int("seg", 32, 3, 128, "segments around");

// ------------------------------------------------------------------ primitives

const P_PLANE: &[ParamSpec] = &[
    len("w", 2.0, 0.01, 100.0, "size along X"),
    len("d", 2.0, 0.01, 100.0, "size along Y"),
];
fn plane(p: &Params, b: &mut B) -> R {
    let (hw, hd) = (p.f("w") * 0.5, p.f("d") * 0.5);
    let mut m = PolyMesh::new();
    let v = [
        m.add_vert(Vec3::new(-hw, -hd, 0.0)),
        m.add_vert(Vec3::new(hw, -hd, 0.0)),
        m.add_vert(Vec3::new(hw, hd, 0.0)),
        m.add_vert(Vec3::new(-hw, hd, 0.0)),
    ];
    m.add_face(v, 1, Some("top"));
    b.add(0, m);
    Ok(())
}

const P_CUBE: &[ParamSpec] = &[
    len("w", 1.0, 0.001, 100.0, "size along X"),
    len("d", 1.0, 0.001, 100.0, "size along Y"),
    len("h", 1.0, 0.001, 100.0, "height"),
    len("bevel", 0.0, 0.0, 10.0, "edge bevel width (0 = sharp)"),
    int("bseg", 3, 1, 8, "bevel segments"),
];
fn cube(p: &Params, b: &mut B) -> R {
    let (w, d, h) = (p.f("w"), p.f("d"), p.f("h"));
    let bw = p.f("bevel").min(w.min(d).min(h) * 0.5 - 1e-4);
    let m = bevel_all(pr::make_box(w, d, h, 1), bw, p.u("bseg"));
    b.add(0, place(m, 0.0, 0.0, 0.0));
    Ok(())
}

const P_SPHERE: &[ParamSpec] = &[
    len("r", 0.5, 0.001, 100.0, "radius"),
    SEG,
    int("rings", 16, 2, 64, "rings"),
];
fn sphere(p: &Params, b: &mut B) -> R {
    let m = pr::make_sphere(p.f("r"), p.u("seg"), p.u("rings"), 1);
    b.add(0, place(m, 0.0, 0.0, 0.0));
    Ok(())
}

const P_ICO: &[ParamSpec] = &[
    len("r", 0.5, 0.001, 100.0, "radius"),
    int("subdiv", 2, 0, 5, "subdivisions (0 = icosahedron)"),
];
fn ico(p: &Params, b: &mut B) -> R {
    let m = pr::make_icosphere(p.f("r"), p.u("subdiv"), 1);
    b.add(0, place(m, 0.0, 0.0, 0.0));
    Ok(())
}

const P_CYL: &[ParamSpec] = &[
    len("r", 0.5, 0.001, 100.0, "radius"),
    len("h", 1.0, 0.001, 100.0, "height"),
    SEG,
];
fn cylinder(p: &Params, b: &mut B) -> R {
    b.add(0, cyl(p.f("r"), p.f("h"), p.u("seg"), 0.0, 0.0, 0.0));
    Ok(())
}

const P_CONE: &[ParamSpec] = &[
    len("r1", 0.5, 0.001, 100.0, "bottom radius"),
    len("r2", 0.0, 0.0, 100.0, "top radius (0 = point)"),
    len("h", 1.0, 0.001, 100.0, "height"),
    SEG,
];
fn cone_p(p: &Params, b: &mut B) -> R {
    b.add(
        0,
        cone(p.f("r1"), p.f("r2"), p.f("h"), p.u("seg"), 0.0, 0.0, 0.0),
    );
    Ok(())
}

const P_TORUS: &[ParamSpec] = &[
    len("r", 0.5, 0.002, 100.0, "major radius (ring centre)"),
    len("minor", 0.125, 0.001, 50.0, "tube radius (< r)"),
    int("seg", 48, 3, 96, "segments around the ring"),
    int(
        "rings",
        12,
        3,
        48,
        "segments around the tube (Blender default 12)",
    ),
];
fn torus(p: &Params, b: &mut B) -> R {
    pr::validate_torus_radii(p.f("r"), p.f("minor"))?;
    let m = pr::make_torus(p.f("r"), p.f("minor"), p.u("seg"), p.u("rings"), 1);
    b.add(0, place(m, 0.0, 0.0, 0.0));
    Ok(())
}

const P_CAPSULE: &[ParamSpec] = &[
    len("r", 0.25, 0.001, 50.0, "radius"),
    len("h", 1.0, 0.002, 100.0, "total height (>= 2r)"),
    SEG,
];
fn capsule(p: &Params, b: &mut B) -> R {
    let (r, h) = (p.f("r"), p.f("h"));
    if h < 2.0 * r {
        return Err(format!("capsule needs h >= 2r (h={h}, r={r})"));
    }
    let n = (p.u("seg") / 4).max(4);
    let mut prof = Vec::with_capacity(2 * n + 2);
    for i in 0..=n {
        let a = -std::f64::consts::FRAC_PI_2 + std::f64::consts::FRAC_PI_2 * i as f64 / n as f64;
        prof.push((r * a.cos(), r + r * a.sin()));
    }
    for i in 0..=n {
        let a = std::f64::consts::FRAC_PI_2 * i as f64 / n as f64;
        let pt = (r * a.cos(), h - r + r * a.sin());
        if prof.last() != Some(&pt) {
            prof.push(pt);
        }
    }
    let m = revolve(&clean(prof), p.u("seg"))?;
    b.add(0, place(m, 0.0, 0.0, 0.0));
    Ok(())
}

/// Drop repeated points and snap near-zero radii to the axis.
fn clean(prof: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::with_capacity(prof.len());
    for (r, z) in prof {
        let r = if r.abs() < 1e-9 { 0.0 } else { r };
        if out
            .last()
            .is_none_or(|l| (l.0 - r).abs() > 1e-9 || (l.1 - z).abs() > 1e-9)
        {
            out.push((r, z));
        }
    }
    out
}

const P_TEXT: &[ParamSpec] = &[
    text(
        "text",
        "KILN",
        64,
        "A-Z 0-9 - . _ : and spaces (lowercase is uppercased)",
    ),
    len("size", 0.2, 0.005, 10.0, "letter height"),
    len("depth", 0.04, 0.001, 5.0, "extrusion depth (toward -Y)"),
];
fn text3d(p: &Params, b: &mut B) -> R {
    let t = p.s("text");
    if let Some(c) = t
        .chars()
        .find(|c| !(c.is_ascii_alphanumeric() || " -._:".contains(*c)))
    {
        return Err(format!(
            "text3d: unsupported character {c:?} (use A-Z 0-9 - . _ : space)"
        ));
    }
    let m = pr::make_text_3d(t, p.f("size"), p.f("depth"), 1)?;
    // Glyphs lie in XY extruded +Z; stand them up facing -Y.
    b.add(0, place(rot(m, 90.0, 0.0, 0.0), 0.0, 0.0, 0.0));
    Ok(())
}

// ------------------------------------------------------------------ furniture

const S_TABLE: &[Slot] = &[Slot::new("top", OAK, 0.55), Slot::new("legs", WALNUT, 0.6)];
const P_TABLE: &[ParamSpec] = &[
    len("w", 1.2, 0.3, 4.0, "width (X)"),
    len("d", 0.6, 0.3, 3.0, "depth (Y)"),
    len("h", 0.75, 0.3, 1.5, "height"),
    len("top", 0.03, 0.01, 0.15, "top thickness"),
    len("leg", 0.05, 0.02, 0.2, "leg width"),
    len("inset", 0.03, 0.005, 0.4, "leg inset from the edge"),
    len("round", 0.0, 0.0, 0.5, "top corner radius"),
    choice(
        "shape",
        "rect",
        &["rect", "round"],
        "rect or round (round: diameter = w)",
    ),
];
fn table(p: &Params, b: &mut B) -> R {
    let (w, d, h, t, leg, inset) = (
        p.f("w"),
        p.f("d"),
        p.f("h"),
        p.f("top"),
        p.f("leg"),
        p.f("inset"),
    );
    let round = p.s("shape") == "round";
    let (lx, ly) = if round {
        let k = ((w * 0.5 - inset - leg * 0.5) / std::f64::consts::SQRT_2).max(leg);
        (k, k)
    } else {
        (
            (w * 0.5 - inset - leg * 0.5).max(leg),
            (d * 0.5 - inset - leg * 0.5).max(leg),
        )
    };
    let top = if round {
        cyl(w * 0.5, t, 64, 0.0, 0.0, h - t)
    } else {
        place(rbox(w, d, t, p.f("round"), 8)?, 0.0, 0.0, h - t)
    };
    b.add(0, top);
    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        b.add(1, cuboid(leg, leg, h - t + 0.002, sx * lx, sy * ly, 0.0));
    }
    Ok(())
}

const S_CHAIR: &[Slot] = &[
    Slot::new("seat", [0.55, 0.36, 0.24], 0.6),
    Slot::new("frame", WALNUT, 0.6),
];
const P_CHAIR: &[ParamSpec] = &[
    len("w", 0.45, 0.25, 1.2, "width (X)"),
    len("d", 0.45, 0.25, 1.2, "depth (Y)"),
    len("seat", 0.45, 0.2, 1.0, "seat height"),
    len("h", 0.9, 0.3, 1.6, "back height (<= seat = stool)"),
    len("t", 0.04, 0.01, 0.12, "seat thickness"),
    len("leg", 0.035, 0.015, 0.1, "leg width"),
];
fn chair(p: &Params, b: &mut B) -> R {
    let (w, d, seat, h, t, leg) = (
        p.f("w"),
        p.f("d"),
        p.f("seat"),
        p.f("h"),
        p.f("t"),
        p.f("leg"),
    );
    if seat <= t + 0.01 {
        return Err("chair: seat height must exceed the seat thickness".into());
    }
    b.add(0, place(rbox(w, d, t, 0.012, 4)?, 0.0, 0.0, seat - t));
    let lx = w * 0.5 - leg * 0.5 - 0.01;
    let ly = d * 0.5 - leg * 0.5 - 0.01;
    let back = h > seat + 0.12;
    for sx in [-1.0, 1.0] {
        b.add(1, cuboid(leg, leg, seat - t + 0.002, sx * lx, -ly, 0.0));
        let rear_h = if back { h } else { seat - t + 0.002 };
        b.add(1, cuboid(leg, leg, rear_h, sx * lx, ly, 0.0));
    }
    if back {
        let bh = ((h - seat) * 0.45).min(0.22);
        b.add(
            0,
            cuboid(
                2.0 * lx - leg + 0.004,
                leg * 0.55,
                bh,
                0.0,
                ly,
                h - 0.02 - bh,
            ),
        );
    }
    Ok(())
}

const S_SHELF: &[Slot] = &[
    Slot::new("body", [0.86, 0.8, 0.7], 0.6),
    Slot::new("back", [0.7, 0.65, 0.58], 0.7),
];
const P_SHELF: &[ParamSpec] = &[
    len("w", 0.8, 0.2, 3.0, "width (X)"),
    len("d", 0.3, 0.1, 1.0, "depth (Y)"),
    len("h", 1.8, 0.3, 3.0, "height"),
    int("n", 5, 2, 12, "boards including the top"),
    len("t", 0.018, 0.008, 0.06, "board thickness"),
    flag("back", true, "back panel"),
];
fn shelf(p: &Params, b: &mut B) -> R {
    let (w, d, h, t) = (p.f("w"), p.f("d"), p.f("h"), p.f("t"));
    let n = p.u("n");
    let back = p.b("back");
    let sx = w * 0.5 - 0.002 - t * 0.5;
    for s in [-1.0, 1.0] {
        b.add(0, cuboid(t, d - 0.004, h - t + 0.001, s * sx, 0.0, 0.0));
    }
    b.add(0, cuboid(w, d, t, 0.0, 0.0, h - t));
    let inner = 2.0 * (sx - t * 0.5) + 0.002;
    let (y0, y1) = (-d * 0.5 + 0.004, d * 0.5 - if back { 0.009 } else { 0.004 });
    let plinth = 0.06f64.min(h * 0.1);
    for i in 0..n - 1 {
        let z = plinth + i as f64 * (h - t - plinth) / (n - 1) as f64;
        b.add(0, cuboid(inner, y1 - y0, t, 0.0, (y0 + y1) * 0.5, z));
    }
    if back {
        b.add(
            1,
            cuboid(
                inner,
                0.006,
                h - t + 0.001 - 0.002,
                0.0,
                d * 0.5 - 0.007,
                0.002,
            ),
        );
    }
    Ok(())
}

const S_BOX: &[Slot] = &[
    Slot::new("body", [0.93, 0.92, 0.88], 0.7),
    Slot::new("lid", [0.2, 0.36, 0.62], 0.6),
];
const P_BOX: &[ParamSpec] = &[
    len("w", 0.3, 0.03, 3.0, "width (X)"),
    len("d", 0.2, 0.03, 3.0, "depth (Y)"),
    len("h", 0.15, 0.03, 3.0, "height with the lid on"),
    len("lid", 0.035, 0.005, 1.0, "lid height"),
    len("wall", 0.004, 0.001, 0.05, "wall thickness"),
    choice(
        "state",
        "on",
        &["on", "off", "beside"],
        "lid on, off, or beside the box",
    ),
];
fn box_lid(p: &Params, b: &mut B) -> R {
    let (w, d, h, lid, wall) = (p.f("w"), p.f("d"), p.f("h"), p.f("lid"), p.f("wall"));
    if lid >= h - 2.0 * wall || 4.0 * wall + 0.004 >= w.min(d) {
        return Err("box_lid: lid or wall too large for the box".into());
    }
    let clr = 0.001;
    let (bw, bd, bh) = (
        w - 2.0 * wall - 2.0 * clr,
        d - 2.0 * wall - 2.0 * clr,
        h - wall - clr,
    );
    let body = diff(
        cuboid(bw, bd, bh, 0.0, 0.0, 0.0),
        cuboid(bw - 2.0 * wall, bd - 2.0 * wall, bh, 0.0, 0.0, wall),
    )?;
    b.add(0, body);
    let state = p.s("state");
    if state != "off" {
        let shell = diff(
            cuboid(w, d, lid, 0.0, 0.0, 0.0),
            cuboid(w - 2.0 * wall, d - 2.0 * wall, lid, 0.0, 0.0, -wall),
        )?;
        let shell = if state == "on" {
            mv(shell, 0.0, 0.0, h - lid)
        } else {
            mv(shell, w + 0.03, 0.0, 0.0)
        };
        b.add_sep(1, shell);
    }
    Ok(())
}

// ------------------------------------------------------------------ tableware

const S_BOTTLE: &[Slot] = &[
    Slot::new("body", [0.3, 0.55, 0.36], 0.08).glass(),
    Slot::new("cap", [0.75, 0.16, 0.12], 0.4),
    Slot::new("label", [0.95, 0.93, 0.86], 0.6).uv(Uv::Cyl),
];
const P_BOTTLE: &[ParamSpec] = &[
    len("r", 0.035, 0.005, 0.5, "body radius"),
    len("h", 0.25, 0.04, 2.0, "total height"),
    len("neck", 0.013, 0.003, 0.2, "neck radius"),
    len("shoulder", 0.05, 0.005, 0.5, "shoulder height"),
    len("cap", 0.02, 0.0, 0.2, "cap height (0 = none)"),
    flag("label", true, "label band (cylindrical UVs)"),
    int("seg", 48, 8, 128, "segments around"),
];
fn bottle(p: &Params, b: &mut B) -> R {
    let (r, h, neck, sh, cap) = (p.f("r"), p.f("h"), p.f("neck"), p.f("shoulder"), p.f("cap"));
    let seg = p.u("seg");
    if neck >= r {
        return Err("bottle: neck must be narrower than the body".into());
    }
    let nl = (h * 0.14).max(0.01);
    let body_h = h - sh - nl;
    if body_h < 0.01 {
        return Err("bottle: shoulder + neck leave no body; raise h".into());
    }
    let bev = (r * 0.1).min(0.004);
    let mut prof = vec![(0.0, 0.0), (r - bev, 0.0), (r, bev), (r, body_h)];
    for i in 1..=8 {
        let t = i as f64 / 8.0;
        let rr = neck + (r - neck) * (1.0 + (std::f64::consts::PI * t).cos()) * 0.5;
        prof.push((rr, body_h + sh * t));
    }
    let top = if cap > 0.0 { h - cap + 0.002 } else { h };
    prof.push((neck, top));
    prof.push((0.0, top));
    b.add(0, revolve(&clean(prof), seg)?);
    if cap > 0.0 {
        b.add(1, cyl(neck + 0.0025, cap, seg, 0.0, 0.0, h - cap));
    }
    if p.b("label") {
        b.add(
            2,
            cyl(r + r * 0.02, body_h * 0.5, seg, 0.0, 0.0, body_h * 0.22),
        );
    }
    Ok(())
}

const S_GLASS: &[Slot] = &[Slot::new("glass", CLEAR, 0.04).glass()];
const P_GLASS: &[ParamSpec] = &[
    len("r", 0.04, 0.01, 0.5, "rim radius"),
    len("rb", 0.032, 0.005, 0.5, "bottom radius"),
    len("h", 0.12, 0.02, 1.0, "height"),
    len("wall", 0.0025, 0.0005, 0.02, "wall thickness"),
    len("base", 0.01, 0.001, 0.1, "bottom thickness"),
    int("seg", 48, 8, 128, "segments around"),
];
fn drinking_glass(p: &Params, b: &mut B) -> R {
    let (r, rb, h, wall, base) = (p.f("r"), p.f("rb"), p.f("h"), p.f("wall"), p.f("base"));
    if wall * 2.0 >= rb.min(r) || base >= h * 0.8 {
        return Err("drinking_glass: wall/base too thick for the size".into());
    }
    let rb_in = rb + (r - rb) * (base / h) - wall;
    let prof = vec![
        (0.0, 0.0),
        (rb, 0.0),
        (r, h),
        (r - wall, h),
        (rb_in, base),
        (0.0, base),
    ];
    b.add(0, revolve(&prof, p.u("seg"))?);
    Ok(())
}

const S_MUG: &[Slot] = &[
    Slot::new("body", WHITE, 0.3).uv(Uv::Cyl),
    Slot::new("handle", WHITE, 0.3),
];
const P_MUG: &[ParamSpec] = &[
    len("r", 0.042, 0.015, 0.3, "outer radius"),
    len("h", 0.095, 0.03, 0.5, "height"),
    len("wall", 0.004, 0.001, 0.03, "wall thickness"),
    flag("handle", true, "handle on +X"),
    int("seg", 48, 8, 128, "segments around"),
];
fn mug(p: &Params, b: &mut B) -> R {
    let (r, h, wall) = (p.f("r"), p.f("h"), p.f("wall"));
    if wall * 3.0 >= r {
        return Err("mug: wall too thick for the radius".into());
    }
    let base = (wall * 1.5).max(0.004);
    let bev = (r * 0.06).min(0.003);
    let prof = vec![
        (0.0, 0.0),
        (r - bev, 0.0),
        (r, bev),
        (r, h),
        (r - wall, h),
        (r - wall, base),
        (0.0, base),
    ];
    b.add(0, revolve(&prof, p.u("seg"))?);
    if p.b("handle") {
        let tr = (h * 0.07).min(wall * 1.6).max(0.002);
        let hm = pr::make_arc_tube(
            Vec3::new(r - wall * 0.5, 0.0, h * 0.52),
            (h * 0.33).max(r * 0.5),
            h * 0.3,
            -90.0,
            90.0,
            tr,
            20,
            12,
            1,
        )?;
        b.add(1, hm);
    }
    Ok(())
}

const S_PLATE: &[Slot] = &[Slot::new("body", [0.95, 0.95, 0.93], 0.2).uv(Uv::Top)];
const P_PLATE: &[ParamSpec] = &[
    len("r", 0.13, 0.03, 1.0, "radius"),
    len("h", 0.022, 0.008, 0.2, "height"),
    int("seg", 64, 8, 128, "segments around"),
];
fn plate(p: &Params, b: &mut B) -> R {
    let (r, h) = (p.f("r"), p.f("h"));
    let k = h / 0.022;
    let prof = vec![
        (0.0, 0.003 * k),
        (0.56 * r, 0.003 * k),
        (0.6 * r, 0.0),
        (0.64 * r, 0.0),
        (r, h - 0.003 * k),
        (r - 0.003 * k, h),
        (r - 0.005 * k, h),
        (0.6 * r, 0.007 * k),
        (0.0, 0.007 * k),
    ];
    b.add(0, revolve(&prof, p.u("seg"))?);
    Ok(())
}

// ------------------------------------------------------------------ props

const S_LAMP: &[Slot] = &[
    Slot::new("base", GRAPHITE, 0.4),
    Slot::new("arm", STEEL, 0.3).metal(1.0),
    Slot::new("shade", [0.86, 0.22, 0.16], 0.45),
    Slot::new("bulb", [1.0, 0.9, 0.7], 0.5).emit(8.0),
];
const P_LAMP: &[ParamSpec] = &[
    len("base", 0.08, 0.03, 0.5, "base radius"),
    len("arm", 0.3, 0.08, 1.5, "lower arm length"),
    len("reach", 0.25, 0.05, 1.5, "upper arm length (toward -Y)"),
    len("shade", 0.06, 0.02, 0.4, "shade radius"),
    deg("tilt", 35.0, 0.0, 80.0, "shade tilt toward the front"),
];
fn desk_lamp(p: &Params, b: &mut B) -> R {
    let (br, arm, reach, sr, tilt) = (
        p.f("base"),
        p.f("arm"),
        p.f("reach"),
        p.f("shade"),
        p.f("tilt"),
    );
    let bh = 0.02;
    b.add(0, cyl(br, bh, 48, 0.0, 0.0, 0.0));
    let tr = (sr * 0.15).clamp(0.005, 0.012);
    let p0 = [0.0, br * 0.4, bh * 0.5];
    let a1 = 15f64.to_radians();
    let j1 = [0.0, p0[1] + arm * a1.sin(), p0[2] + arm * a1.cos()];
    let a2 = 10f64.to_radians();
    let j2 = [0.0, j1[1] - reach * a2.cos(), j1[2] - reach * a2.sin()];
    b.add(1, tube(&[p0, j1, j2], tr, 16)?);
    b.add(
        1,
        place(
            pr::make_sphere(tr * 1.5, 16, 8, 1),
            j1[0],
            j1[1],
            j1[2] - tr * 1.5,
        ),
    );
    // Shade: open at the bottom, built along +Z, then tilted so it points down and forward.
    let (sh, rt, t) = (sr * 1.1, sr * 0.35, (sr * 0.04).max(0.0015));
    let shade = revolve(
        &[
            (0.0, sh),
            (rt, sh),
            (sr, 0.0),
            (sr - t, 0.0),
            (rt - t, sh - t),
            (0.0, sh - t),
        ],
        48,
    )?;
    let th = tilt.to_radians();
    let axis = [0.0, th.sin(), th.cos()];
    let top = [
        j2[0] + axis[0] * 0.004,
        j2[1] + axis[1] * 0.004,
        j2[2] + axis[2] * 0.004,
    ];
    // Rotating by -tilt about X maps the local top (0,0,sh) to sh·axis.
    let shade = rot(shade, -tilt, 0.0, 0.0);
    let shade = mv(
        shade,
        top[0] - sh * axis[0],
        top[1] - sh * axis[1],
        top[2] - sh * axis[2],
    );
    b.add(2, shade);
    let jr = tr * 1.3;
    b.add(
        1,
        place(pr::make_sphere(jr, 16, 8, 1), j2[0], j2[1], j2[2] - jr),
    );
    let bulb_r = (rt * 0.85).min(sr * 0.3);
    let depth = t + jr + 0.004 + bulb_r;
    let c = [
        top[0] - axis[0] * depth,
        top[1] - axis[1] * depth,
        top[2] - axis[2] * depth,
    ];
    b.add_sep(
        3,
        place(
            pr::make_sphere(bulb_r, 24, 12, 1),
            c[0],
            c[1],
            c[2] - bulb_r,
        ),
    );
    Ok(())
}

const S_FRAME: &[Slot] = &[
    Slot::new("frame", [0.16, 0.12, 0.1], 0.5),
    Slot::new("art", [0.9, 0.88, 0.8], 0.7).uv(Uv::Fit),
];
const P_FRAME: &[ParamSpec] = &[
    len("w", 0.4, 0.05, 4.0, "outer width (X)"),
    len("h", 0.5, 0.05, 4.0, "outer height (Z)"),
    len("depth", 0.025, 0.008, 0.2, "frame depth (Y)"),
    len("border", 0.04, 0.005, 0.5, "frame border width"),
];
fn picture_frame(p: &Params, b: &mut B) -> R {
    let (w, h, dp, bo) = (p.f("w"), p.f("h"), p.f("depth"), p.f("border"));
    if 2.0 * bo >= w.min(h) - 0.01 {
        return Err("picture_frame: border too wide for the frame".into());
    }
    let ring = diff(
        cuboid(w, dp, h, 0.0, 0.0, 0.0),
        cuboid(w - 2.0 * bo, dp + 0.02, h - 2.0 * bo, 0.0, 0.0, bo),
    )?;
    b.add(0, ring);
    let (aw, ah) = (w - 2.0 * bo + 0.01, h - 2.0 * bo + 0.01);
    b.add(1, cuboid(aw, 0.004, ah, 0.0, dp * 0.5 - 0.008, bo - 0.005));
    b.add(
        0,
        cuboid(aw, 0.0045, ah, 0.0, dp * 0.5 - 0.0042, bo - 0.005),
    );
    Ok(())
}

const S_STAIRS: &[Slot] = &[Slot::new("body", [0.8, 0.78, 0.74], 0.75)];
const P_STAIRS: &[ParamSpec] = &[
    len("w", 1.0, 0.2, 10.0, "width (X)"),
    int("steps", 5, 1, 40, "number of steps"),
    len("rise", 0.18, 0.02, 0.5, "step height"),
    len("run", 0.28, 0.05, 1.0, "step depth (climbs toward +Y)"),
];
fn stairs(p: &Params, b: &mut B) -> R {
    let (w, n, rise, run) = (p.f("w"), p.u("steps"), p.f("rise"), p.f("run"));
    let l = n as f64 * run;
    let mut pts = vec![(0.0, 0.0), (l, 0.0)];
    for k in (1..=n).rev() {
        let v = k as f64 * rise;
        pts.push((k as f64 * run, v));
        pts.push(((k - 1) as f64 * run, v));
    }
    let pts = clean(pts);
    let m = pr::make_extrude_2d(&pts, -w * 0.5, w * 0.5, 1)?;
    // (u, v, extrude) -> (x = extrude, y = u, z = v)
    let m = rot(rot(m, 90.0, 0.0, 0.0), 0.0, 0.0, 90.0);
    b.add(0, place(m, 0.0, 0.0, 0.0));
    Ok(())
}

const S_DOOR: &[Slot] = &[
    Slot::new("door", [0.93, 0.93, 0.91], 0.45),
    Slot::new("frame", [0.84, 0.84, 0.82], 0.5),
    Slot::new("handle", [0.78, 0.7, 0.5], 0.25).metal(1.0),
];
const P_DOOR: &[ParamSpec] = &[
    len("w", 0.9, 0.4, 3.0, "leaf width (X)"),
    len("h", 2.1, 1.0, 4.0, "leaf height"),
    len("t", 0.045, 0.02, 0.12, "leaf thickness (Y)"),
    int("panels", 2, 0, 5, "recessed panels on the front"),
    flag("frame", true, "door frame (casing) around the leaf"),
];
fn door(p: &Params, b: &mut B) -> R {
    let (w, h, t) = (p.f("w"), p.f("h"), p.f("t"));
    let n = p.u("panels");
    let gap = 0.005;
    let mut leaf = cuboid(w, t, h - gap, 0.0, 0.0, gap);
    if n > 0 {
        let (m, g) = (0.12f64.min(h * 0.08), 0.1f64.min(h * 0.05));
        let ph = (h - gap - 2.0 * m - (n - 1) as f64 * g) / n as f64;
        if ph > 0.05 && w > 2.0 * m + 0.05 {
            let tools: Vec<PolyMesh> = (0..n)
                .map(|i| {
                    let z = gap + m + i as f64 * (ph + g);
                    cuboid(w - 2.0 * m, 0.012, ph, 0.0, -t * 0.5 - 0.001, z)
                })
                .collect();
            leaf = sculta_core::boolean::boolean_batch(
                &leaf,
                &tools,
                sculta_core::boolean::BoolOp::Difference,
                None,
                1,
            )?;
        }
    }
    b.add(0, leaf);
    // Lever handle on the front, near +X.
    let (hx, hz) = (w * 0.5 - 0.07, 1.0f64.min(h * 0.48));
    let ros = rot(cyl(0.025, 0.012, 24, 0.0, 0.0, 0.0), 90.0, 0.0, 0.0);
    b.add(2, place(ros, hx, -t * 0.5 - 0.005, hz - 0.025));
    let neck = rot(cyl(0.008, 0.024, 16, 0.0, 0.0, 0.0), 90.0, 0.0, 0.0);
    b.add(2, place(neck, hx, -t * 0.5 - 0.016, hz - 0.008));
    b.add(
        2,
        cuboid(0.13, 0.016, 0.016, hx - 0.055, -t * 0.5 - 0.03, hz - 0.008),
    );
    if p.b("frame") {
        let fw = 0.06;
        let fr = diff(
            cuboid(
                w + 2.0 * fw + 0.004,
                t + 0.02,
                h + fw + 0.002,
                0.0,
                0.0,
                0.0,
            ),
            cuboid(w + 0.004, t + 0.06, h + 0.002 + 0.01, 0.0, 0.0, -0.01),
        )?;
        b.add_sep(1, fr);
    }
    Ok(())
}

const S_WINDOW: &[Slot] = &[
    Slot::new("frame", [0.95, 0.95, 0.94], 0.4),
    Slot::new("glass", [0.85, 0.92, 0.96], 0.03).pane(),
];
const P_WINDOW: &[ParamSpec] = &[
    len("w", 1.2, 0.2, 6.0, "outer width (X)"),
    len("h", 1.4, 0.2, 6.0, "outer height (Z)"),
    len("depth", 0.08, 0.02, 0.4, "frame depth (Y)"),
    len("frame", 0.06, 0.01, 0.3, "frame width"),
    int("cols", 2, 1, 8, "panes across"),
    int("rows", 2, 1, 8, "panes down"),
];
fn window_frame(p: &Params, b: &mut B) -> R {
    let (w, h, dp, f) = (p.f("w"), p.f("h"), p.f("depth"), p.f("frame"));
    let (cols, rows) = (p.u("cols"), p.u("rows"));
    if 2.0 * f >= w.min(h) - 0.02 {
        return Err("window_frame: frame too wide for the window".into());
    }
    let ring = diff(
        cuboid(w, dp, h, 0.0, 0.0, 0.0),
        cuboid(w - 2.0 * f, dp + 0.02, h - 2.0 * f, 0.0, 0.0, f),
    )?;
    b.add(0, ring);
    let mw = (f * 0.6).max(0.008);
    let md = dp * 0.7;
    let (iw, ih) = (w - 2.0 * f, h - 2.0 * f);
    for i in 1..cols {
        let x = -iw * 0.5 + i as f64 * iw / cols as f64;
        b.add(0, cuboid(mw, md, ih + 0.004, x, 0.0, f - 0.002));
    }
    for j in 1..rows {
        let z = f + j as f64 * ih / rows as f64;
        b.add(0, cuboid(iw + 0.004, md * 0.9, mw, 0.0, 0.0, z - mw * 0.5));
    }
    b.add(1, cuboid(iw + 0.01, 0.006, ih + 0.01, 0.0, 0.0, f - 0.005));
    Ok(())
}

const S_GEAR: &[Slot] = &[Slot::new("body", STEEL, 0.35).metal(1.0)];
const P_GEAR: &[ParamSpec] = &[
    int("teeth", 20, 6, 120, "tooth count"),
    len(
        "module",
        0.01,
        0.0005,
        0.1,
        "module (pitch diameter = module × teeth)",
    ),
    len("thick", 0.03, 0.001, 1.0, "thickness"),
    len("bore", 0.02, 0.0, 1.0, "bore diameter (0 = none)"),
    flag("upright", false, "stand on edge facing -Y"),
];
fn gear(p: &Params, b: &mut B) -> R {
    let m = pr::make_gear(
        p.u("teeth"),
        p.f("module"),
        p.f("thick"),
        20.0,
        p.f("bore"),
        1,
    )?;
    let m = if p.b("upright") {
        rot(m, 90.0, 0.0, 0.0)
    } else {
        m
    };
    b.add(0, place(m, 0.0, 0.0, 0.0));
    Ok(())
}

const S_PIPE: &[Slot] = &[Slot::new("body", [0.62, 0.63, 0.66], 0.3).metal(1.0)];
const P_PIPE: &[ParamSpec] = &[
    len("r", 0.05, 0.005, 1.0, "outer radius"),
    len("wall", 0.006, 0.0005, 0.2, "wall thickness"),
    deg("bend", 90.0, 0.0, 180.0, "bend angle (0 = straight pipe)"),
    len(
        "bend_r",
        0.12,
        0.01,
        5.0,
        "bend radius at the centreline (> r)",
    ),
    len("leg", 0.15, 0.0, 10.0, "straight length at each end"),
    int("seg", 32, 8, 96, "segments around"),
];
fn pipe_elbow(p: &Params, b: &mut B) -> R {
    let (r, wall, bend, br, leg) = (
        p.f("r"),
        p.f("wall"),
        p.f("bend"),
        p.f("bend_r"),
        p.f("leg"),
    );
    let seg = p.u("seg");
    if wall >= r * 0.9 {
        return Err("pipe_elbow: wall must be thinner than the radius".into());
    }
    if bend < 0.5 {
        let len = (2.0 * leg).max(r);
        let m = pr::make_pipe(r, r - wall, len, seg, 1)?;
        b.add(0, place(m, 0.0, 0.0, 0.0));
        return Ok(());
    }
    if br <= r * 1.05 {
        return Err("pipe_elbow: bend_r must exceed r".into());
    }
    let n = ((bend / 7.5).ceil() as usize).max(2);
    let mut path = vec![[0.0, 0.0, 0.0]];
    for i in 0..=n {
        let a = (bend * i as f64 / n as f64).to_radians();
        path.push([br - br * a.cos(), 0.0, leg + br * a.sin()]);
    }
    let a = bend.to_radians();
    let tan = [a.sin(), 0.0, a.cos()];
    let last = path[path.len() - 1];
    if leg > 1e-4 {
        path.push([last[0] + tan[0] * leg, 0.0, last[2] + tan[2] * leg]);
    } else {
        path.remove(0);
    }
    let path = dedup3(path);
    let outer = tube(&path, r, seg)?;
    let mut inner_path = path.clone();
    let (f0, f1) = (inner_path[0], inner_path[1]);
    let e = 0.01 + r;
    let d0 = unit([f0[0] - f1[0], f0[1] - f1[1], f0[2] - f1[2]]);
    inner_path[0] = [f0[0] + d0[0] * e, f0[1] + d0[1] * e, f0[2] + d0[2] * e];
    let k = inner_path.len();
    let (l0, l1) = (inner_path[k - 1], inner_path[k - 2]);
    let d1 = unit([l0[0] - l1[0], l0[1] - l1[1], l0[2] - l1[2]]);
    inner_path[k - 1] = [l0[0] + d1[0] * e, l0[1] + d1[1] * e, l0[2] + d1[2] * e];
    let inner = tube(&inner_path, r - wall, seg)?;
    b.add(0, diff(outer, inner)?);
    Ok(())
}

fn unit(v: [f64; 3]) -> [f64; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-12);
    [v[0] / l, v[1] / l, v[2] / l]
}

fn dedup3(pts: Vec<[f64; 3]>) -> Vec<[f64; 3]> {
    let mut out: Vec<[f64; 3]> = Vec::with_capacity(pts.len());
    for p in pts {
        if out
            .last()
            .is_none_or(|l| (l[0] - p[0]).abs() + (l[1] - p[1]).abs() + (l[2] - p[2]).abs() > 1e-9)
        {
            out.push(p);
        }
    }
    out
}

const S_COLUMN: &[Slot] = &[Slot::new("body", [0.88, 0.86, 0.8], 0.6)];
const P_COLUMN: &[ParamSpec] = &[
    len("r", 0.15, 0.02, 2.0, "shaft radius"),
    len("h", 2.5, 0.2, 20.0, "total height"),
    int("seg", 48, 8, 128, "segments around"),
];
fn column(p: &Params, b: &mut B) -> R {
    let (r, h, seg) = (p.f("r"), p.f("h"), p.u("seg"));
    let o = 0.002f64.min(h * 0.002);
    let (ph, bh, ch, ah) = (0.05 * h, 0.03 * h, 0.05 * h, 0.04 * h);
    let shaft = h - ph - bh - ch - ah;
    b.add(0, cuboid(2.6 * r, 2.6 * r, ph, 0.0, 0.0, 0.0));
    b.add(0, cyl(1.2 * r, bh + o, seg, 0.0, 0.0, ph - o));
    b.add(
        0,
        cone(r, 0.88 * r, shaft + 2.0 * o, seg, 0.0, 0.0, ph + bh - o),
    );
    b.add(
        0,
        cone(0.88 * r, 1.15 * r, ch + o, seg, 0.0, 0.0, ph + bh + shaft),
    );
    b.add(0, cuboid(2.5 * r, 2.5 * r, ah, 0.0, 0.0, h - ah));
    Ok(())
}

const S_PODIUM: &[Slot] = &[
    Slot::new("body", [0.92, 0.92, 0.91], 0.5),
    Slot::new("top", [0.95, 0.95, 0.94], 0.4),
];
const P_PODIUM: &[ParamSpec] = &[
    len("w", 0.6, 0.05, 10.0, "top tier width / diameter"),
    len("h", 0.3, 0.01, 5.0, "total height"),
    choice("shape", "round", &["round", "square", "hex"], "outline"),
    int("tiers", 1, 1, 4, "stacked tiers (each lower one 18% wider)"),
    len("round", 0.02, 0.0, 1.0, "corner radius (square)"),
];
fn podium(p: &Params, b: &mut B) -> R {
    let (w, h, n) = (p.f("w"), p.f("h"), p.u("tiers"));
    let shape = p.s("shape");
    let th = h / n as f64;
    for i in 0..n {
        let s = w * (1.0 + 0.18 * (n - 1 - i) as f64);
        let z0 = i as f64 * th - if i > 0 { 0.002f64.min(th * 0.1) } else { 0.0 };
        let hh = (i as f64 + 1.0) * th - z0;
        let m = match shape {
            "square" => place(rbox(s, s, hh, p.f("round"), 6)?, 0.0, 0.0, z0),
            "hex" => cyl(s * 0.5, hh, 6, 0.0, 0.0, z0),
            _ => cyl(s * 0.5, hh, 96, 0.0, 0.0, z0),
        };
        b.add(0, m);
    }
    b.top_faces_to(1);
    Ok(())
}

// ------------------------------------------------------------------ devices and signs

const S_PHONE: &[Slot] = &[
    Slot::new("body", GRAPHITE, 0.3).metal(0.8),
    Slot::new("screen", BLACK_GLASS, 0.08).uv(Uv::Fit),
    Slot::new("camera", [0.05, 0.05, 0.06], 0.05),
];
const P_PHONE: &[ParamSpec] = &[
    len("w", 0.072, 0.03, 0.4, "width"),
    len("h", 0.15, 0.05, 0.4, "height"),
    len("t", 0.008, 0.003, 0.03, "thickness"),
    len("r", 0.01, 0.0, 0.05, "corner radius"),
    flag(
        "upright",
        true,
        "stand up, screen facing -Y (false: lie flat, screen up)",
    ),
];
fn phone(p: &Params, b: &mut B) -> R {
    let (w, h, t, r) = (p.f("w"), p.f("h"), p.f("t"), p.f("r"));
    let up = p.b("upright");
    let bz = 0.003f64.min(w * 0.08);
    let xf = |m: PolyMesh| -> PolyMesh {
        if up {
            mv(rot(m, 90.0, 0.0, 0.0), 0.0, t * 0.5, h * 0.5)
        } else {
            m
        }
    };
    b.add(0, xf(place(rbox(w, h, t, r, 8)?, 0.0, 0.0, 0.0)));
    let scr = rbox(w - 2.0 * bz, h - 2.0 * bz, 0.0006, (r - bz).max(0.0), 8)?;
    b.add(1, xf(place(scr, 0.0, 0.0, t - 0.0003)));
    let cs = (w * 0.36).min(0.03);
    let (cx, cy) = (-w * 0.5 + 0.004 + cs * 0.5, h * 0.5 - 0.004 - cs * 0.5);
    let bump = rbox(cs, cs, 0.0015, cs * 0.22, 6)?;
    b.add(0, xf(place(bump, cx, cy, -0.0012)));
    for (dx, dy) in [(-0.25, 0.25), (0.25, -0.25)] {
        let lens = cyl(cs * 0.18, 0.0012, 24, cx + dx * cs, cy + dy * cs, -0.0022);
        b.add(2, xf(lens));
    }
    Ok(())
}

const S_LAPTOP: &[Slot] = &[
    Slot::new("body", [0.78, 0.79, 0.81], 0.35).metal(1.0),
    Slot::new("keys", [0.08, 0.08, 0.09], 0.6),
    Slot::new("screen", BLACK_GLASS, 0.08).uv(Uv::Fit),
];
const P_LAPTOP: &[ParamSpec] = &[
    len("w", 0.32, 0.15, 0.6, "width (X)"),
    len("d", 0.22, 0.1, 0.45, "depth (Y)"),
    len("t", 0.015, 0.005, 0.05, "base thickness"),
    len("lid", 0.007, 0.003, 0.03, "lid thickness"),
    deg("open", 110.0, 0.0, 135.0, "lid angle (0 = closed)"),
];
fn laptop(p: &Params, b: &mut B) -> R {
    let (w, d, t, lt, open) = (p.f("w"), p.f("d"), p.f("t"), p.f("lid"), p.f("open"));
    b.add(0, place(rbox(w, d, t, 0.01, 6)?, 0.0, 0.0, 0.0));
    let keys = rbox(w * 0.86, d * 0.42, 0.0008, 0.004, 4)?;
    b.add(1, place(keys, 0.0, d * 0.5 - 0.02 - d * 0.21, t - 0.0004));
    let pad = rbox(w * 0.36, d * 0.26, 0.0006, 0.004, 4)?;
    b.add(1, place(pad, 0.0, -d * 0.5 + 0.015 + d * 0.13, t - 0.0003));
    let (yh, zh) = (d * 0.5 - 0.004, t + 0.002);
    let hinge = rot(cyl(0.0045, w * 0.7, 24, 0.0, 0.0, 0.0), 0.0, 90.0, 0.0);
    let hinge = place(hinge, 0.0, yh, zh - 0.0045);
    b.add(0, hinge);
    let lid_xf = |m: PolyMesh| mv(rot(mv(m, 0.0, -yh, -zh), -open, 0.0, 0.0), 0.0, yh, zh);
    let lid = place(rbox(w, d, lt, 0.01, 6)?, 0.0, 0.0, t + 0.0005);
    b.add(0, lid_xf(lid));
    let scr = rbox(w - 0.02, d - 0.025, 0.0005, 0.006, 4)?;
    let scr = place(scr, 0.0, -0.002, t + 0.0005 - 0.0003);
    b.add(2, lid_xf(scr));
    Ok(())
}

const S_SIGN: &[Slot] = &[
    Slot::new("frame", [0.2, 0.2, 0.22], 0.5),
    Slot::new("face", [0.95, 0.95, 0.95], 0.4).uv(Uv::Fit),
];
const P_SIGN: &[ParamSpec] = &[
    len("w", 1.6, 0.1, 20.0, "panel width (X)"),
    len("h", 0.9, 0.1, 10.0, "panel height"),
    len("t", 0.05, 0.005, 0.5, "panel thickness"),
    len(
        "post",
        1.2,
        0.0,
        20.0,
        "panel bottom height (0 = on the ground)",
    ),
    int("posts", 2, 0, 2, "posts behind the panel"),
];
fn sign(p: &Params, b: &mut B) -> R {
    let (w, h, t, post) = (p.f("w"), p.f("h"), p.f("t"), p.f("post"));
    let posts = if post > 0.0 { p.u("posts") } else { 0 };
    let z0 = if posts > 0 { post } else { 0.0 };
    b.add(0, cuboid(w, t, h, 0.0, 0.0, z0));
    let m = (w.min(h) * 0.025).min(0.03);
    b.add(
        1,
        cuboid(
            w - 2.0 * m,
            0.002,
            h - 2.0 * m,
            0.0,
            -t * 0.5 - 0.0005,
            z0 + m,
        ),
    );
    let pw = (w * 0.05).clamp(0.02, 0.15);
    let xs: Vec<f64> = match posts {
        1 => vec![0.0],
        2 => vec![-(w * 0.5 - w * 0.18), w * 0.5 - w * 0.18],
        _ => vec![],
    };
    for x in xs {
        b.add(
            0,
            cuboid(pw, pw, post + h * 0.6, x, t * 0.5 + pw * 0.5 - 0.01, 0.0),
        );
    }
    Ok(())
}

// ------------------------------------------------------------------ the table

macro_rules! part {
    ($name:expr, $kind:expr, $desc:expr, $params:expr, $slots:expr, $smooth:expr, $solid:expr, $build:expr) => {
        PartDef {
            name: $name,
            desc: $desc,
            kind: $kind,
            params: $params,
            slots: $slots,
            smooth: $smooth,
            solid: $solid,
            build: $build,
        }
    };
}

use crate::eye as E;
use crate::feather as F;
use crate::forest as W;
use crate::gobo as C;
use crate::plant as G;
use Kind::{Part as P, Primitive as Pr};

// ------------------------------------------------------------------ room (P2 room test: the
// living-room pieces agents built from 10-40 cubes and cylinders each, one edit per piece)

/// Small deterministic generator for part variation (`seed=`).
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as f64) / ((1u64 << 31) as f64)
    }
}

const S_SOFA: &[Slot] = &[
    Slot::new("frame", [0.42, 0.45, 0.48], 0.9),
    Slot::new("cushions", [0.5, 0.53, 0.56], 0.95),
    Slot::new("legs", WALNUT, 0.6),
];
const P_SOFA: &[ParamSpec] = &[
    len("w", 2.0, 0.6, 4.0, "width (X)"),
    len("d", 0.9, 0.5, 1.6, "depth (Y)"),
    len("h", 0.85, 0.5, 1.4, "back height"),
    len("seat", 0.45, 0.25, 0.7, "seat height (cushion top)"),
    len("arm", 0.16, 0.0, 0.4, "arm width (0: no arms)"),
    int("n", 3, 1, 5, "seat cushions (and back cushions)"),
    len("leg", 0.1, 0.02, 0.3, "leg height"),
];
const P_ARMCHAIR: &[ParamSpec] = &[
    len("w", 0.9, 0.6, 4.0, "width (X)"),
    len("d", 0.85, 0.5, 1.6, "depth (Y)"),
    len("h", 0.85, 0.5, 1.4, "back height"),
    len("seat", 0.45, 0.25, 0.7, "seat height (cushion top)"),
    len("arm", 0.15, 0.0, 0.4, "arm width (0: no arms)"),
    int("n", 1, 1, 5, "seat cushions (and back cushions)"),
    len("leg", 0.1, 0.02, 0.3, "leg height"),
];
fn sofa(p: &Params, b: &mut B) -> R {
    let (w, d, h, seat, arm, leg) = (
        p.f("w"),
        p.f("d"),
        p.f("h"),
        p.f("seat"),
        p.f("arm"),
        p.f("leg"),
    );
    let n = p.u("n").max(1);
    let ct = (seat - leg) * 0.4;
    let base_h = seat - leg - ct;
    let back_t = (d * 0.2).min(0.22);
    let inner = w - 2.0 * arm;
    if base_h < 0.04 || h < seat + 0.15 || inner < 0.3 {
        return Err("sofa: seat too low for the legs, back too low, or arms too wide".into());
    }
    let r = 0.03;
    b.add(0, place(rbox(w, d, base_h, r, 3)?, 0.0, 0.0, leg));
    b.add(
        0,
        place(
            rbox(w, back_t, h - leg - base_h, r, 3)?,
            0.0,
            d * 0.5 - back_t * 0.5,
            leg + base_h,
        ),
    );
    let arm_h = seat + (h - seat) * 0.35 - leg - base_h;
    if arm > 0.0 {
        for s in [-1.0, 1.0] {
            b.add(
                0,
                place(
                    rbox(arm, d - back_t, arm_h, r.min(arm * 0.4), 3)?,
                    s * (w * 0.5 - arm * 0.5),
                    -back_t * 0.5,
                    leg + base_h,
                ),
            );
        }
    }
    let cw = inner / n as f64;
    let cd = d - back_t;
    let (bh, bt) = ((h - seat) * 0.85, back_t * 0.9);
    for i in 0..n {
        let x = -inner * 0.5 + cw * (i as f64 + 0.5);
        let c = bevel_all(pr::make_box(cw - 0.012, cd - 0.012, ct, 1), ct * 0.3, 2);
        b.add_sep(1, place(c, x, -back_t * 0.5, leg + base_h + 0.001));
        let c = bevel_all(pr::make_box(cw - 0.02, bt, bh, 1), bt * 0.3, 2);
        b.add_sep(1, place(rot(c, -8.0, 0.0, 0.0), x, d * 0.5 - back_t - bt * 0.5, seat + 0.002));
    }
    for (sx, sy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
        let (lx, ly) = (w * 0.5 - 0.06, d * 0.5 - 0.06);
        b.add_sep(2, cone(0.018, 0.025, leg + 0.002, 16, sx * lx, sy * ly, 0.0));
    }
    Ok(())
}

const S_PLANT: &[Slot] = &[
    Slot::new("pot", [0.78, 0.45, 0.32], 0.8),
    Slot::new("soil", [0.16, 0.11, 0.08], 1.0),
    Slot::new("leaves", [0.18, 0.42, 0.16], 0.55).thin(0.5),
    Slot::new("stems", [0.3, 0.38, 0.18], 0.7),
];
const P_PLANT: &[ParamSpec] = &[
    len("h", 1.0, 0.2, 3.0, "total height"),
    len("pot", 0.16, 0.04, 0.6, "pot top radius"),
    len("pot_h", 0.3, 0.05, 1.0, "pot height"),
    int("n", 24, 3, 120, "leaves"),
    len("leaf", 0.22, 0.03, 1.0, "leaf length"),
    num("spread", 1.0, 0.3, 2.5, "crown width factor"),
    int("seed", 1, 0, 9999, "variation"),
];
fn potted_plant(p: &Params, b: &mut B) -> R {
    let (h, pr_, ph, ll, spread) = (
        p.f("h"),
        p.f("pot"),
        p.f("pot_h"),
        p.f("leaf"),
        p.f("spread"),
    );
    let n = p.u("n");
    if h < ph + 0.1 {
        return Err("potted_plant: h must be at least pot_h + 0.1".into());
    }
    let mut g = Lcg(p.u("seed") as u64 * 7919 + 17);
    b.add(0, cone(pr_ * 0.72, pr_, ph, 40, 0.0, 0.0, 0.0));
    b.add_sep(1, cyl(pr_ * 0.93, 0.012, 40, 0.0, 0.0, ph - 0.008));
    let crown = h - ph;
    for i in 0..n {
        let f = (i as f64 + 0.5) / n as f64;
        let phi = i as f64 * 137.508 + g.next() * 20.0;
        let rr = crown * 0.32 * spread * (0.35 + 0.65 * f.sqrt()) * (0.8 + 0.4 * g.next());
        let z = ph + (crown - ll * 0.3) * (0.25 + 0.75 * (1.0 - f).powf(0.7)) * (0.9 + 0.1 * g.next());
        let a = phi.to_radians();
        let end = [rr * a.cos(), rr * a.sin(), z];
        let base = [end[0] * 0.15, end[1] * 0.15, ph + 0.004];
        let mid = [end[0] * 0.55, end[1] * 0.55, base[2] + (z - base[2]) * 0.8];
        b.add_sep(3, tube(&[base, mid, end], (0.0035 * ll / 0.22).max(0.0015), 6)?);
        let mut leaf = pr::make_sphere(1.0, 12, 6, 1);
        leaf.scale(Vec3::new(ll * 0.5, ll * 0.2, (ll * 0.02).max(0.002)));
        let leaf = mv(leaf, ll * 0.5, 0.0, 0.0);
        let droop = 15.0 + 35.0 * f + 10.0 * g.next();
        let leaf = rot(leaf, 0.0, droop, phi);
        b.add_sep(2, mv(leaf, end[0], end[1], end[2]));
    }
    Ok(())
}

const S_FLOOR_LAMP: &[Slot] = &[
    Slot::new("base", GRAPHITE, 0.4).metal(1.0),
    Slot::new("pole", [0.72, 0.58, 0.36], 0.3).metal(1.0),
    Slot::new("shade", [0.93, 0.88, 0.78], 0.9).thin(0.5),
    Slot::new("bulb", [1.0, 0.86, 0.66], 0.5).emit(8.0),
];
const P_FLOOR_LAMP: &[ParamSpec] = &[
    len("h", 1.6, 0.8, 2.4, "height to the shade top"),
    len("shade", 0.22, 0.08, 0.5, "shade bottom radius"),
    len("shade_h", 0.3, 0.08, 0.6, "shade height"),
    len("base", 0.15, 0.06, 0.4, "base radius"),
];
/// Open drum shade (bottom radius `rb`, top `rt`, height `sh`, bottom at z) and a bulb inside.
fn shade_and_bulb(b: &mut B, rb: f64, rt: f64, sh: f64, z: f64, shade: usize, bulb: usize) -> R {
    let t = (rb * 0.02).max(0.002);
    let s = revolve(&[(rb, 0.0), (rt, sh), (rt - t, sh), (rb - t, 0.0)], 48)?;
    b.add_sep(shade, mv(s, 0.0, 0.0, z));
    let br = (rt * 0.3).min(0.04);
    b.add_sep(bulb, place(pr::make_sphere(br, 24, 12, 1), 0.0, 0.0, z + sh * 0.35));
    Ok(())
}
fn floor_lamp(p: &Params, b: &mut B) -> R {
    let (h, rb, sh, br) = (p.f("h"), p.f("shade"), p.f("shade_h"), p.f("base"));
    if h < sh + 0.3 {
        return Err("floor_lamp: h must be at least shade_h + 0.3".into());
    }
    b.add(0, cyl(br, 0.025, 48, 0.0, 0.0, 0.0));
    let z = h - sh;
    b.add_sep(1, cyl(0.012, z + sh * 0.35 - 0.024, 16, 0.0, 0.0, 0.024));
    shade_and_bulb(b, rb, rb * 0.75, sh, z, 2, 3)
}

const S_TABLE_LAMP: &[Slot] = &[
    Slot::new("base", [0.62, 0.7, 0.64], 0.35),
    Slot::new("shade", [0.93, 0.88, 0.78], 0.9).thin(0.5),
    Slot::new("bulb", [1.0, 0.86, 0.66], 0.5).emit(8.0),
];
const P_TABLE_LAMP: &[ParamSpec] = &[
    len("h", 0.55, 0.2, 1.2, "height to the shade top"),
    len("base", 0.08, 0.03, 0.3, "base radius"),
    len("shade", 0.17, 0.05, 0.4, "shade bottom radius"),
];
fn table_lamp(p: &Params, b: &mut B) -> R {
    let (h, br, rb) = (p.f("h"), p.f("base"), p.f("shade"));
    let sh = (h * 0.4).min(rb * 1.6);
    let bz = h - sh - 0.02;
    let body = revolve(
        &[
            (0.0, 0.0),
            (br * 0.7, 0.0),
            (br, bz * 0.35),
            (br * 0.85, bz * 0.75),
            (br * 0.25, bz * 0.92),
            (br * 0.18, bz),
            (0.0, bz),
        ],
        40,
    )?;
    b.add(0, body);
    b.add_sep(0, cyl(0.008, sh * 0.35 + 0.024, 12, 0.0, 0.0, bz - 0.004));
    shade_and_bulb(b, rb, rb * 0.7, sh, h - sh, 1, 2)
}

const S_BOOKS: &[Slot] = &[
    Slot::new("a", [0.55, 0.13, 0.1], 0.7),
    Slot::new("b", [0.12, 0.2, 0.38], 0.7),
    Slot::new("c", [0.85, 0.78, 0.6], 0.75),
    Slot::new("d", [0.2, 0.34, 0.22], 0.7),
];
const P_BOOKS: &[ParamSpec] = &[
    len("w", 0.5, 0.05, 3.0, "row length (X)"),
    len("h", 0.24, 0.08, 0.5, "tallest book"),
    len("d", 0.17, 0.05, 0.4, "depth (Y)"),
    int("seed", 1, 0, 9999, "variation"),
];
fn books(p: &Params, b: &mut B) -> R {
    let (w, h, d) = (p.f("w"), p.f("h"), p.f("d"));
    let mut g = Lcg(p.u("seed") as u64 * 104729 + 3);
    let mut x = -w * 0.5;
    while x < w * 0.5 - 0.012 {
        let t = (0.018 + 0.03 * g.next()).min(w * 0.5 - x);
        let bh = h * (0.72 + 0.28 * g.next());
        let bd = d * (0.82 + 0.18 * g.next());
        let slot = (g.next() * 4.0) as usize % 4;
        b.add_sep(slot, cuboid(t - 0.001, bd, bh, x + t * 0.5, (d - bd) * 0.5, 0.0));
        x += t;
    }
    Ok(())
}

const S_CURTAIN: &[Slot] = &[Slot::new("fabric", [0.9, 0.86, 0.78], 0.95).thin(0.5)];
const P_CURTAIN: &[ParamSpec] = &[
    len("w", 1.2, 0.2, 6.0, "width (X)"),
    len("h", 2.4, 0.3, 5.0, "height"),
    int("n", 8, 2, 40, "folds"),
    len("depth", 0.07, 0.01, 0.3, "fold depth (Y)"),
];
fn curtain(p: &Params, b: &mut B) -> R {
    let (w, h, depth) = (p.f("w"), p.f("h"), p.f("depth"));
    let n = p.u("n").max(2);
    let fw = w / n as f64;
    for i in 0..n {
        let mut c = pr::make_cylinder(1.0, h, 24, 1);
        c.scale(Vec3::new(fw * 0.62, depth * 0.5, 1.0));
        b.add_sep(0, place(c, -w * 0.5 + fw * (i as f64 + 0.5), 0.0, 0.0));
    }
    Ok(())
}

const S_TV: &[Slot] = &[
    Slot::new("body", GRAPHITE, 0.4),
    Slot::new("screen", BLACK_GLASS, 0.08),
    Slot::new("stand", GRAPHITE, 0.35).metal(1.0),
];
const P_TV: &[ParamSpec] = &[
    len("w", 1.25, 0.3, 3.0, "width (X), 16:9"),
    flag("stand", true, "table stand (false: wall-mount, bottom at 0)"),
];
fn tv(p: &Params, b: &mut B) -> R {
    let w = p.f("w");
    let hh = w * 9.0 / 16.0;
    let z = if p.b("stand") { 0.07 } else { 0.0 };
    b.add(0, cuboid(w, 0.04, hh, 0.0, 0.0, z));
    b.add_sep(1, cuboid(w - 0.02, 0.002, hh - 0.02, 0.0, -0.0205, z + 0.01));
    if p.b("stand") {
        b.add_sep(2, cuboid(w * 0.35, 0.22, 0.015, 0.0, 0.0, 0.0));
        b.add_sep(2, cuboid(0.06, 0.03, z + 0.1, 0.0, 0.02, 0.014));
    }
    Ok(())
}

static CATALOG: &[PartDef] = &[
    part!(
        "plane",
        Pr,
        "flat quad, UV 0..1",
        P_PLANE,
        BODY_TOP,
        35.0,
        false,
        plane
    ),
    part!(
        "cube",
        Pr,
        "box, bevel option",
        P_CUBE,
        BODY,
        35.0,
        true,
        cube
    ),
    part!(
        "sphere",
        Pr,
        "UV sphere",
        P_SPHERE,
        BODY_SPH,
        50.0,
        true,
        sphere
    ),
    part!("ico", Pr, "icosphere", P_ICO, BODY_SPH, 35.0, true, ico),
    part!("cylinder", Pr, "cylinder", P_CYL, BODY_CYL, 35.0, true, cylinder),
    part!(
        "cone",
        Pr,
        "cone/frustum",
        P_CONE,
        BODY_CYL,
        35.0,
        true,
        cone_p
    ),
    part!(
        "torus",
        Pr,
        "ring, lying flat",
        P_TORUS,
        BODY_CYL,
        50.0,
        true,
        torus
    ),
    part!("capsule", Pr, "pill", P_CAPSULE, BODY_CYL, 50.0, true, capsule),
    part!(
        "text3d",
        Pr,
        "3D letters, upright",
        P_TEXT,
        BODY,
        30.0,
        true,
        text3d
    ),
    part!(
        "table",
        P,
        "top + 4 legs, rect/round",
        P_TABLE,
        S_TABLE,
        35.0,
        true,
        table
    ),
    part!(
        "chair",
        P,
        "seat, legs, back",
        P_CHAIR,
        S_CHAIR,
        35.0,
        true,
        chair
    ),
    part!("shelf", P, "bookshelf", P_SHELF, S_SHELF, 35.0, true, shelf),
    part!("box_lid", P, "box + lid", P_BOX, S_BOX, 35.0, true, box_lid),
    part!(
        "bottle",
        P,
        "cap + label",
        P_BOTTLE,
        S_BOTTLE,
        40.0,
        true,
        bottle
    ),
    part!(
        "drinking_glass",
        P,
        "hollow tumbler",
        P_GLASS,
        S_GLASS,
        40.0,
        true,
        drinking_glass
    ),
    part!("mug", P, "with handle", P_MUG, S_MUG, 40.0, true, mug),
    part!(
        "plate",
        P,
        "dinner plate",
        P_PLATE,
        S_PLATE,
        40.0,
        true,
        plate
    ),
    part!(
        "desk_lamp",
        P,
        "arm lamp, lit bulb",
        P_LAMP,
        S_LAMP,
        40.0,
        true,
        desk_lamp
    ),
    part!(
        "picture_frame",
        P,
        "frame + art panel",
        P_FRAME,
        S_FRAME,
        35.0,
        true,
        picture_frame
    ),
    part!(
        "stairs",
        P,
        "steps up to +Y",
        P_STAIRS,
        S_STAIRS,
        35.0,
        true,
        stairs
    ),
    part!(
        "door",
        P,
        "door, handle, frame",
        P_DOOR,
        S_DOOR,
        35.0,
        true,
        door
    ),
    part!(
        "window_frame",
        P,
        "mullions + glass",
        P_WINDOW,
        S_WINDOW,
        35.0,
        true,
        window_frame
    ),
    part!("gear", P, "spur gear", P_GEAR, S_GEAR, 35.0, true, gear),
    part!(
        "pipe_elbow",
        P,
        "hollow bent pipe",
        P_PIPE,
        S_PIPE,
        40.0,
        true,
        pipe_elbow
    ),
    part!(
        "column",
        P,
        "classical column",
        P_COLUMN,
        S_COLUMN,
        35.0,
        true,
        column
    ),
    part!(
        "podium",
        P,
        "display podium, tiers",
        P_PODIUM,
        S_PODIUM,
        35.0,
        true,
        podium
    ),
    part!(
        "phone",
        P,
        "smartphone",
        P_PHONE,
        S_PHONE,
        35.0,
        true,
        phone
    ),
    part!(
        "laptop",
        P,
        "open laptop",
        P_LAPTOP,
        S_LAPTOP,
        35.0,
        true,
        laptop
    ),
    part!(
        "sign",
        P,
        "billboard on posts",
        P_SIGN,
        S_SIGN,
        35.0,
        true,
        sign
    ),
    part!("sofa", P, "seat + back cushions", P_SOFA, S_SOFA, 35.0, false, sofa),
    part!("armchair", P, "one-seat sofa", P_ARMCHAIR, S_SOFA, 35.0, false, sofa),
    part!("potted_plant", P, "pot, soil, leaves on stems", P_PLANT, S_PLANT, 60.0, false, potted_plant),
    part!("floor_lamp", P, "pole lamp, drum shade, lit bulb", P_FLOOR_LAMP, S_FLOOR_LAMP, 35.0, false, floor_lamp),
    part!("table_lamp", P, "vase base, drum shade, lit bulb", P_TABLE_LAMP, S_TABLE_LAMP, 35.0, false, table_lamp),
    part!("books", P, "standing row, 4 colours", P_BOOKS, S_BOOKS, 35.0, false, books),
    part!("curtain", P, "pleated", P_CURTAIN, S_CURTAIN, 60.0, false, curtain),
    part!("tv", P, "flat TV, stand or wall", P_TV, S_TV, 35.0, false, tv),
    part!("feather", P, "one feather", F::P_FEATHER, F::SLOTS, 60.0, false, F::feather),
    part!("wing_fan", P, "open wing of feathers", F::P_FAN, F::SLOTS, 60.0, false, F::fan),
    part!("eye", P, "cornea, iris, lids, wet line", E::PARAMS, E::SLOTS, 50.0, false, E::eye),
    part!("tree", P, "oak birch fir", G::P_TREE, G::S_TREE, 80.0, false, G::tree),
    part!("bush", P, "bush", G::P_BUSH, G::S_TREE, 80.0, false, G::bush),
    part!("tuft", P, "grass", G::P_TUFT, G::S_TUFT, 80.0, false, G::tuft),
    part!("fern", P, "fern", G::P_FERN, G::S_FERN, 80.0, false, G::fern),
    part!("gobo", P, "card in front of a lamp: light .. pattern= makes it", C::PARAMS, C::SLOTS, 1.0, false, C::gobo),
    part!("stone", P, "stone", G::P_STONE, G::S_STONE, 40.0, false, G::stone),
    part!("trunk", P, "or log", W::P_TRUNK, W::S_TRUNK, 60.0, false, W::trunk),
    part!("litter", P, "leaves", W::P_LITTER, W::S_LITTER, 60.0, false, W::litter),
    part!("moss", P, "moss", W::P_MOSS, W::S_MOSS, 60.0, false, W::moss),
];

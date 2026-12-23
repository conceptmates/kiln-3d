//! Part builder on the vendored Sculta kernel: material slots, placement helpers, CSG union into one
//! manifold solid, and UV generation per slot.
//!
//! Conventions: metres, Z-up, front faces -Y, origin at the bottom centre (parts sit on z=0).
use sculta_core::boolean::{boolean_batch, boolean_op, BoolOp};
use sculta_core::math::Vec3;
use sculta_core::primitives as pr;
use sculta_core::{EdgeSelector, Material, PolyMesh};
use std::f64::consts::PI;

/// How a slot's faces get `TEXCOORD_0`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Uv {
    /// Box projection per face along its dominant axis, in metres (1 UV unit = 1 m; textures tile).
    Box,
    /// Planar along the slot's mean normal, fitted to 0..1 over the slot (screens, art, sign faces:
    /// an image maps upright and whole).
    Fit,
    /// Cylindrical around the slot's vertical axis, u=0.5 facing front (-Y), v 0..1 bottom to top (labels).
    Cyl,
    /// Spherical around the slot's centre.
    Sphere,
    /// Planar from above, fitted to 0..1 (plates, planes).
    Top,
}

/// A named material slot with its default look (sRGB colour) and UV mode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    pub name: &'static str,
    /// Display sRGB colour.
    pub color: [f32; 3],
    pub rough: f32,
    pub metal: f32,
    pub transmission: f32,
    /// Window glass: light goes straight through (`shadow=clear`).
    pub clear: bool,
    /// Part of the light that shines through, as in a leaf.
    pub thin: f32,
    /// How much the surface mirrors: 1 as plastic, less for earth, bark and dry leaves.
    pub shine: f32,
    /// Emission strength (colour = `color`); 0 = none.
    pub emit: f32,
    pub uv: Uv,
    /// The faces carry their own colours (`vcol=true` on the material).
    pub vcol: bool,
}

impl Slot {
    /// Dielectric slot with box UVs.
    ///
    /// ```
    /// let s = kiln_parts::Slot::new("body", [0.8, 0.8, 0.8], 0.5);
    /// assert_eq!((s.name, s.metal), ("body", 0.0));
    /// ```
    pub const fn new(name: &'static str, color: [f32; 3], rough: f32) -> Slot {
        Slot {
            name,
            color,
            rough,
            metal: 0.0,
            transmission: 0.0,
            clear: false,
            thin: 0.0,
            shine: 1.0,
            emit: 0.0,
            uv: Uv::Box,
            vcol: false,
        }
    }

    /// Coloured by its vertices: `color` multiplies them.
    ///
    /// ```
    /// assert!(kiln_parts::Slot::new("vane", [1.0; 3], 0.6).vcol().vcol);
    /// ```
    pub const fn vcol(self) -> Slot {
        Slot { vcol: true, ..self }
    }

    /// A sheet that lets this part of the light through (leaf, paper).
    ///
    /// ```
    /// assert_eq!(kiln_parts::Slot::new("leaf", [0.2, 0.5, 0.1], 0.6).thin(0.4).thin, 0.4);
    /// ```
    pub const fn thin(self, part: f32) -> Slot {
        Slot { thin: part, ..self }
    }

    /// Mirrors only this part of the light a smooth plastic does. Dark things in the sun look grey without it.
    ///
    /// ```
    /// assert_eq!(kiln_parts::Slot::new("bark", [0.2; 3], 0.9).dull(0.2).shine, 0.2);
    /// ```
    pub const fn dull(self, shine: f32) -> Slot {
        Slot { shine, ..self }
    }

    /// Metallic.
    ///
    /// ```
    /// assert_eq!(kiln_parts::Slot::new("m", [0.7; 3], 0.3).metal(1.0).metal, 1.0);
    /// ```
    pub const fn metal(self, m: f32) -> Slot {
        Slot { metal: m, ..self }
    }

    /// Clear glass (transmission 1).
    ///
    /// ```
    /// assert_eq!(kiln_parts::Slot::new("g", [1.0; 3], 0.05).glass().transmission, 1.0);
    /// ```
    pub const fn glass(self) -> Slot {
        Slot {
            transmission: 1.0,
            ..self
        }
    }

    /// The glass of a window: as [`Slot::glass`], and light goes straight through it, without a shadow.
    ///
    /// ```
    /// let p = kiln_parts::Slot::new("glass", [1.0; 3], 0.03).pane();
    /// assert_eq!((p.transmission, p.clear), (1.0, true));
    /// assert!(!kiln_parts::Slot::new("glass", [1.0; 3], 0.03).glass().clear);
    /// ```
    pub const fn pane(self) -> Slot {
        Slot {
            clear: true,
            ..self.glass()
        }
    }

    /// Emissive with this strength.
    ///
    /// ```
    /// assert_eq!(kiln_parts::Slot::new("bulb", [1.0; 3], 0.5).emit(5.0).emit, 5.0);
    /// ```
    pub const fn emit(self, s: f32) -> Slot {
        Slot { emit: s, ..self }
    }

    /// UV mode.
    ///
    /// ```
    /// use kiln_parts::{Slot, Uv};
    /// assert_eq!(Slot::new("screen", [0.0; 3], 0.1).uv(Uv::Fit).uv, Uv::Fit);
    /// ```
    pub const fn uv(self, uv: Uv) -> Slot {
        Slot { uv, ..self }
    }

    /// The Sculta (glTF) material written into the GLB for this slot.
    ///
    /// ```
    /// let m = kiln_parts::Slot::new("body", [0.5; 3], 0.4).material();
    /// assert_eq!(m.name, "body");
    /// ```
    pub fn material(&self) -> Material {
        Material {
            name: self.name.to_string(),
            color: [self.color[0], self.color[1], self.color[2], 1.0],
            metallic: self.metal,
            roughness: self.rough,
            emissive: if self.emit > 0.0 {
                self.color
            } else {
                [0.0; 3]
            },
            emissive_strength: if self.emit > 0.0 { self.emit } else { 1.0 },
            transmission: self.transmission,
            ..Material::default()
        }
    }
}

/// Accumulates the pieces of one part. Pieces added with [`B::add`] are unioned (Sculta CSG) into one
/// manifold solid; pieces added with [`B::add_sep`] are appended as their own closed shells (they must not
/// touch the rest).
pub struct B {
    palette: Vec<Material>,
    solid: Vec<PolyMesh>,
    sep: Vec<PolyMesh>,
    top_slot: Option<usize>,
    sheet: Option<PolyMesh>,
    sway: Vec<Sway>,
}

/// How a vertex of a plant hangs on it, so that wind can bend the plant and nothing tears. Written to the file as the
/// vertex attributes `_PIVOT` (three floats) and `_SWAY` (four bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sway {
    /// Where this piece (branch, twig, leaf, needles of a twig, blade) is held.
    pub pivot: [f32; 3],
    /// 0 trunk, 1 limb, stem or blade of grass, 2 twig, 3 leaf.
    pub level: u8,
    /// The piece's own random number.
    pub phase: u8,
    /// The number of the limb that carries it: the same on all that hangs on one limb.
    pub limb: u8,
    /// Way along the wood from the trunk to here, 255 = the farthest tip; 0 on the trunk. Equal on both sides of
    /// every joint, and all over one leaf.
    pub give: u8,
}

/// Result of [`B::finish`].
pub struct Finished {
    pub mesh: PolyMesh,
    /// Slot names in GLB primitive order (slots without faces are dropped).
    pub slots: Vec<&'static str>,
    pub warnings: Vec<String>,
    /// One per vertex of a plant, else empty.
    pub sway: Vec<Sway>,
}

impl B {
    /// New builder for these slots.
    ///
    /// ```
    /// use kiln_parts::build::*;
    /// let slots = [kiln_parts::Slot::new("body", [0.8; 3], 0.5)];
    /// let mut b = B::new(&slots);
    /// b.add(0, cuboid(1.0, 1.0, 1.0, 0.0, 0.0, 0.0));
    /// let f = b.finish(&slots, 35.0).unwrap();
    /// assert_eq!(f.slots, vec!["body"]);
    /// ```
    pub fn new(slots: &[Slot]) -> B {
        LOST.with(|l| l.take());
        B {
            palette: slots.iter().map(Slot::material).collect(),
            solid: Vec::new(),
            sep: Vec::new(),
            top_slot: None,
            sheet: None,
            sway: vec![],
        }
    }

    /// [`B::sheet`] of a plant: with one [`Sway`] per vertex.
    ///
    /// ```
    /// use kiln_parts::build::*;
    /// let slots = [kiln_parts::Slot::new("body", [0.8; 3], 0.5)];
    /// let mut b = B::new(&slots);
    /// b.plant(cuboid(1.0, 1.0, 1.0, 0.0, 0.0, 0.0), vec![Sway::default(); 8]);
    /// assert_eq!(b.finish(&slots, 35.0).unwrap().sway.len(), 8);
    /// ```
    pub fn plant(&mut self, m: PolyMesh, sway: Vec<Sway>) {
        debug_assert_eq!(m.verts.len(), sway.len());
        self.sheet = Some(m);
        self.sway = sway;
    }

    /// The whole part as it is: own place, UVs, colours and slot numbers (`mat_id`), nothing
    /// joined or moved.
    ///
    /// ```
    /// use kiln_parts::build::*;
    /// let slots = [kiln_parts::Slot::new("body", [0.8; 3], 0.5)];
    /// let mut b = B::new(&slots);
    /// b.sheet(cuboid(1.0, 1.0, 1.0, 0.0, 0.0, -3.0));
    /// assert_eq!(b.finish(&slots, 35.0).unwrap().mesh.aabb().min.z, -3.0);
    /// ```
    pub fn sheet(&mut self, m: PolyMesh) {
        self.sheet = Some(m);
    }

    /// After the union, faces that face straight up at the part's top height go to `slot`
    /// (e.g. a podium's top surface).
    ///
    /// ```
    /// use kiln_parts::build::*;
    /// let slots = [kiln_parts::Slot::new("body", [0.8; 3], 0.5), kiln_parts::Slot::new("top", [0.9; 3], 0.5)];
    /// let mut b = B::new(&slots);
    /// b.add(0, cuboid(1.0, 1.0, 1.0, 0.0, 0.0, 0.0));
    /// b.top_faces_to(1);
    /// assert_eq!(b.finish(&slots, 35.0).unwrap().slots, vec!["body", "top"]);
    /// ```
    pub fn top_faces_to(&mut self, slot: usize) {
        self.top_slot = Some(slot);
    }

    fn paint(&self, slot: usize, mut m: PolyMesh) -> PolyMesh {
        m.materials = self.palette.clone();
        let s = slot.min(self.palette.len().saturating_sub(1)) as u16;
        for f in &mut m.faces {
            f.mat_id = s;
        }
        m
    }

    /// Add a closed piece to the solid (unioned with every other `add`ed piece).
    ///
    /// ```
    /// use kiln_parts::build::*;
    /// let slots = [kiln_parts::Slot::new("body", [0.8; 3], 0.5)];
    /// let mut b = B::new(&slots);
    /// b.add(0, cuboid(1.0, 1.0, 0.1, 0.0, 0.0, 0.0));
    /// b.add(0, cuboid(0.1, 0.1, 1.0, 0.0, 0.0, 0.05));
    /// assert_eq!(b.finish(&slots, 35.0).unwrap().mesh.aabb().max.z, 1.05);
    /// ```
    pub fn add(&mut self, slot: usize, m: PolyMesh) {
        if !m.faces.is_empty() {
            let m = self.paint(slot, m);
            self.solid.push(m);
        }
    }

    /// Add a piece as a separate shell (no CSG). It must not intersect other pieces.
    ///
    /// ```
    /// use kiln_parts::build::*;
    /// let slots = [kiln_parts::Slot::new("body", [0.8; 3], 0.5)];
    /// let mut b = B::new(&slots);
    /// b.add(0, cuboid(1.0, 1.0, 0.1, 0.0, 0.0, 0.0));
    /// b.add_sep(0, cuboid(0.2, 0.2, 0.2, 0.0, 0.0, 0.5));
    /// assert_eq!(b.finish(&slots, 35.0).unwrap().mesh.aabb().max.z, 0.7);
    /// ```
    pub fn add_sep(&mut self, slot: usize, m: PolyMesh) {
        if !m.faces.is_empty() {
            let m = self.paint(slot, m);
            self.sep.push(m);
        }
    }

    /// Union the solid pieces, append the separate shells, put the part on z=0, normalise slot indices,
    /// write UVs, drop empty slots, set the auto-smooth angle.
    ///
    /// ```
    /// use kiln_parts::build::*;
    /// let slots = [kiln_parts::Slot::new("a", [0.8; 3], 0.5), kiln_parts::Slot::new("b", [0.2; 3], 0.5)];
    /// let mut b = B::new(&slots);
    /// b.add(1, cuboid(1.0, 1.0, 1.0, 0.0, 0.0, 0.0));
    /// let f = b.finish(&slots, 35.0).unwrap();
    /// assert_eq!(f.slots, vec!["b"]);
    /// assert!(f.mesh.faces.iter().all(|f| f.uvs.len() == f.verts.len()));
    /// ```
    pub fn finish(self, slots: &[Slot], smooth_deg: f64) -> Result<Finished, String> {
        if let Some(mut mesh) = self.sheet {
            let names = compact_slots(&mut mesh, slots);
            mesh.smooth_angle_deg = Some(smooth_deg);
            return Ok(Finished {
                mesh,
                slots: names,
                warnings: vec![],
                sway: self.sway,
            });
        }
        let mut warnings = LOST.with(|l| l.take());
        let mut solid = self.solid;
        let mut mesh = match solid.len() {
            0 => PolyMesh::new(),
            1 => solid.pop().unwrap_or_default(),
            _ => {
                let first = solid.remove(0);
                match boolean_batch(&first, &solid, BoolOp::Union, None, 1) {
                    Ok(m) => m,
                    Err(e) => {
                        warnings.push(format!("union failed ({e}); pieces appended as shells"));
                        let mut m = first;
                        for s in &solid {
                            m.append_mesh(s);
                        }
                        m
                    }
                }
            }
        };
        for s in &self.sep {
            mesh.append_mesh(s);
        }
        if mesh.faces.is_empty() {
            return Err("part produced no faces".into());
        }
        // Slot index by material name (robust to palette merges in CSG / append).
        let slot_of: Vec<u16> = mesh
            .materials
            .iter()
            .map(|m| slots.iter().position(|s| s.name == m.name).unwrap_or(0) as u16)
            .collect();
        for f in &mut mesh.faces {
            f.mat_id = slot_of.get(f.mat_id as usize).copied().unwrap_or(0);
        }
        mesh.materials = slots.iter().map(Slot::material).collect();
        // Sit on z=0.
        let bb = mesh.aabb();
        if bb.min.z != 0.0 {
            mesh.translate(Vec3::new(0.0, 0.0, -bb.min.z));
        }
        if let Some(ts) = self.top_slot {
            let top = mesh.aabb().max.z;
            for fi in 0..mesh.faces.len() {
                let up = mesh.face_normal(fi).z > 0.999;
                if up
                    && mesh.faces[fi]
                        .verts
                        .iter()
                        .all(|&v| mesh.verts[v].z > top - 1e-6)
                {
                    mesh.faces[fi].mat_id = ts as u16;
                }
            }
        }
        apply_uvs(&mut mesh, slots);
        let names = compact_slots(&mut mesh, slots);
        mesh.smooth_angle_deg = Some(smooth_deg);
        Ok(Finished {
            mesh,
            slots: names,
            warnings,
            sway: vec![],
        })
    }
}

fn compact_slots(m: &mut PolyMesh, slots: &[Slot]) -> Vec<&'static str> {
    let mut used = vec![false; slots.len()];
    for f in &m.faces {
        if let Some(u) = used.get_mut(f.mat_id as usize) {
            *u = true;
        }
    }
    let mut remap = vec![0u16; slots.len()];
    let mut names = Vec::new();
    let mut pal = Vec::new();
    for (i, u) in used.iter().enumerate() {
        if *u {
            remap[i] = pal.len() as u16;
            pal.push(slots[i].material());
            names.push(slots[i].name);
        }
    }
    for f in &mut m.faces {
        f.mat_id = remap.get(f.mat_id as usize).copied().unwrap_or(0);
    }
    m.materials = pal;
    names
}

/// Dominant axis of a direction: 0..=5 = +X, -X, +Y, -Y, +Z, -Z.
fn dominant(n: Vec3) -> usize {
    let (ax, ay, az) = (n.x.abs(), n.y.abs(), n.z.abs());
    if ax >= ay && ax >= az {
        if n.x >= 0.0 {
            0
        } else {
            1
        }
    } else if ay >= az {
        if n.y >= 0.0 {
            2
        } else {
            3
        }
    } else if n.z >= 0.0 {
        4
    } else {
        5
    }
}

/// Planar (u, v) of `p` seen along axis `a` (image upright, not mirrored, when viewed from outside).
fn plane_uv(p: Vec3, a: usize) -> (f64, f64) {
    match a {
        0 => (p.y, p.z),
        1 => (-p.y, p.z),
        2 => (-p.x, p.z),
        3 => (p.x, p.z),
        4 => (p.x, p.y),
        _ => (p.x, -p.y),
    }
}

fn fix_seam(uvs: &mut [[f32; 2]]) {
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for uv in uvs.iter() {
        lo = lo.min(uv[0]);
        hi = hi.max(uv[0]);
    }
    if hi - lo > 0.5 {
        for uv in uvs.iter_mut() {
            if uv[0] < 0.5 {
                uv[0] += 1.0;
            }
        }
    }
}

fn apply_uvs(m: &mut PolyMesh, slots: &[Slot]) {
    let n = slots.len();
    let mut lo = vec![Vec3::splat(f64::MAX); n];
    let mut hi = vec![Vec3::splat(f64::MIN); n];
    // Facing area per slot and axis (+X, -X, +Y, -Y, +Z, -Z).
    let mut facing = vec![[0.0f64; 6]; n];
    for fi in 0..m.faces.len() {
        let s = (m.faces[fi].mat_id as usize).min(n - 1);
        for &vi in &m.faces[fi].verts {
            let p = m.verts[vi];
            lo[s] = Vec3::new(lo[s].x.min(p.x), lo[s].y.min(p.y), lo[s].z.min(p.z));
            hi[s] = Vec3::new(hi[s].x.max(p.x), hi[s].y.max(p.y), hi[s].z.max(p.z));
        }
        facing[s][dominant(m.face_normal(fi))] += m.face_area(fi);
    }
    for fi in 0..m.faces.len() {
        let s = (m.faces[fi].mat_id as usize).min(n - 1);
        let (l, h) = (lo[s], hi[s]);
        let size = Vec3::new(
            (h.x - l.x).max(1e-9),
            (h.y - l.y).max(1e-9),
            (h.z - l.z).max(1e-9),
        );
        let c = Vec3::new((l.x + h.x) * 0.5, (l.y + h.y) * 0.5, (l.z + h.z) * 0.5);
        let nrm = m.face_normal(fi);
        let pts: Vec<Vec3> = m.faces[fi].verts.iter().map(|&vi| m.verts[vi]).collect();
        let mut uvs: Vec<[f32; 2]> = match slots[s].uv {
            Uv::Box => {
                let a = dominant(nrm);
                pts.iter()
                    .map(|&p| {
                        let (u, v) = plane_uv(p, a);
                        [u as f32, v as f32]
                    })
                    .collect()
            }
            Uv::Fit => {
                // The axis with the most facing area; ties prefer front (-Y), then top (+Z).
                let mut a = 3;
                for cand in [4usize, 0, 1, 2, 5] {
                    if facing[s][cand] > facing[s][a] * 1.0001 {
                        a = cand;
                    }
                }
                let (u0, v0) = plane_uv(l, a);
                let (u1, v1) = plane_uv(h, a);
                let (umin, umax) = (u0.min(u1), u0.max(u1));
                let (vmin, vmax) = (v0.min(v1), v0.max(v1));
                pts.iter()
                    .map(|&p| {
                        let (u, v) = plane_uv(p, a);
                        [
                            ((u - umin) / (umax - umin).max(1e-9)) as f32,
                            ((v - vmin) / (vmax - vmin).max(1e-9)) as f32,
                        ]
                    })
                    .collect()
            }
            Uv::Top => pts
                .iter()
                .map(|&p| [((p.x - l.x) / size.x) as f32, ((p.y - l.y) / size.y) as f32])
                .collect(),
            Uv::Cyl => pts
                .iter()
                .map(|&p| {
                    let th = (p.x - c.x).atan2(-(p.y - c.y));
                    [
                        (0.5 + th / (2.0 * PI)) as f32,
                        ((p.z - l.z) / size.z) as f32,
                    ]
                })
                .collect(),
            Uv::Sphere => pts
                .iter()
                .map(|&p| {
                    let d = p - c;
                    let r = d.len().max(1e-12);
                    let th = d.x.atan2(-d.y);
                    [
                        (0.5 + th / (2.0 * PI)) as f32,
                        (0.5 + (d.z / r).clamp(-1.0, 1.0).asin() / PI) as f32,
                    ]
                })
                .collect(),
        };
        if matches!(slots[s].uv, Uv::Cyl | Uv::Sphere) {
            fix_seam(&mut uvs);
        }
        m.faces[fi].uvs = uvs;
    }
}

// ------------------------------------------------------------------ placement helpers

/// Move `m` so its bbox is centred on (x, y) and its bottom is at z0.
///
/// ```
/// let m = kiln_parts::build::place(sculta_core::primitives::make_box(1.0, 1.0, 1.0, 1), 2.0, 0.0, 0.5);
/// assert_eq!(m.aabb().min.z, 0.5);
/// ```
pub fn place(mut m: PolyMesh, x: f64, y: f64, z0: f64) -> PolyMesh {
    let bb = m.aabb();
    m.translate(Vec3::new(
        x - (bb.min.x + bb.max.x) * 0.5,
        y - (bb.min.y + bb.max.y) * 0.5,
        z0 - bb.min.z,
    ));
    m
}

/// Translate.
///
/// ```
/// let m = kiln_parts::build::mv(kiln_parts::build::cuboid(1.0, 1.0, 1.0, 0.0, 0.0, 0.0), 0.0, 0.0, 1.0);
/// assert_eq!(m.aabb().min.z, 1.0);
/// ```
pub fn mv(mut m: PolyMesh, x: f64, y: f64, z: f64) -> PolyMesh {
    m.translate(Vec3::new(x, y, z));
    m
}

/// Rotate about the X, then Y, then Z axis through the origin (degrees, one call per axis so the order is
/// unambiguous).
///
/// ```
/// let m = kiln_parts::build::rot(kiln_parts::build::cuboid(1.0, 2.0, 3.0, 0.0, 0.0, 0.0), 90.0, 0.0, 0.0);
/// let bb = m.aabb();
/// assert!((bb.max.y - bb.min.y - 3.0).abs() < 1e-9);
/// ```
pub fn rot(mut m: PolyMesh, rx: f64, ry: f64, rz: f64) -> PolyMesh {
    if rx != 0.0 {
        m.rotate_deg(rx, 0.0, 0.0);
    }
    if ry != 0.0 {
        m.rotate_deg(0.0, ry, 0.0);
    }
    if rz != 0.0 {
        m.rotate_deg(0.0, 0.0, rz);
    }
    m
}

/// Box `sx × sy × sz` centred on (x, y), bottom at z0.
///
/// ```
/// let m = kiln_parts::build::cuboid(1.0, 2.0, 3.0, 0.0, 0.0, 0.0);
/// assert_eq!(m.aabb().max.z, 3.0);
/// ```
pub fn cuboid(sx: f64, sy: f64, sz: f64, x: f64, y: f64, z0: f64) -> PolyMesh {
    place(pr::make_box(sx, sy, sz, 1), x, y, z0)
}

/// Vertical cylinder centred on (x, y), bottom at z0.
///
/// ```
/// let m = kiln_parts::build::cyl(0.5, 2.0, 32, 0.0, 0.0, 0.0);
/// assert!((m.aabb().max.z - 2.0).abs() < 1e-9);
/// ```
pub fn cyl(r: f64, h: f64, seg: usize, x: f64, y: f64, z0: f64) -> PolyMesh {
    place(pr::make_cylinder(r, h, seg, 1), x, y, z0)
}

/// Vertical cone frustum (bottom radius r1, top r2) centred on (x, y), bottom at z0.
///
/// ```
/// let m = kiln_parts::build::cone(0.5, 0.25, 1.0, 32, 0.0, 0.0, 0.0);
/// assert!((m.aabb().max.z - 1.0).abs() < 1e-9);
/// ```
pub fn cone(r1: f64, r2: f64, h: f64, seg: usize, x: f64, y: f64, z0: f64) -> PolyMesh {
    place(pr::make_cone(r1, r2, h, seg, 1), x, y, z0)
}

/// Revolve an (r, z) profile around Z. Open profiles close to the axis.
///
/// ```
/// let m = kiln_parts::build::revolve(&[(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)], 16).unwrap();
/// assert!((m.aabb().max.z - 1.0).abs() < 1e-9);
/// ```
pub fn revolve(profile: &[(f64, f64)], seg: usize) -> Result<PolyMesh, String> {
    pr::make_revolve(profile, seg, 1)
}

/// Round tube along a polyline (capped ends, mitred joints).
///
/// ```
/// let m = kiln_parts::build::tube(&[[0.0, 0.0, 0.0], [0.0, 0.0, 1.0]], 0.1, 12).unwrap();
/// assert!(m.aabb().max.z > 0.99);
/// ```
pub fn tube(pts: &[[f64; 3]], r: f64, seg: usize) -> Result<PolyMesh, String> {
    let v: Vec<Vec3> = pts.iter().map(|p| Vec3::new(p[0], p[1], p[2])).collect();
    pr::make_tube(&v, r, seg, false, 1)
}

/// Box `sx × sy × sz` centred at the origin with its vertical edges rounded to radius `r` (`seg` segments).
///
/// ```
/// let m = kiln_parts::build::rbox(1.0, 0.5, 0.1, 0.1, 4).unwrap();
/// assert!((m.aabb().max.x - 0.5).abs() < 1e-9);
/// ```
pub fn rbox(sx: f64, sy: f64, sz: f64, r: f64, seg: usize) -> Result<PolyMesh, String> {
    let b = pr::make_box(sx, sy, sz, 1);
    let r = r.min(sx * 0.5 - 1e-4).min(sy * 0.5 - 1e-4);
    if r <= 1e-5 {
        return Ok(b);
    }
    sculta_core::ops::bevel_edges(&b, &EdgeSelector::Vertical, r, seg.max(1), 1)
}

thread_local! {
    /// What went wrong while a part was made; [`B::finish`] puts it in the warnings.
    static LOST: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(vec![]) };
}

/// Bevel every edge of `m` (width `w`, `seg` segments); `m` unchanged, and a warning on the part, if the bevel is not
/// possible.
///
/// ```
/// let m = kiln_parts::build::bevel_all(sculta_core::primitives::make_box(1.0, 1.0, 1.0, 1), 0.05, 2);
/// assert!(m.faces.len() > 6);
/// ```
pub fn bevel_all(m: PolyMesh, w: f64, seg: usize) -> PolyMesh {
    if w <= 1e-6 {
        return m;
    }
    sculta_core::ops::bevel_edges(&m, &EdgeSelector::All, w, seg.max(1), 1).unwrap_or_else(|e| {
        LOST.with(|l| l.borrow_mut().push(format!("edges stay sharp: {e}")));
        m
    })
}

/// `a − b` (Sculta CSG).
///
/// ```
/// use kiln_parts::build::*;
/// let r = diff(cuboid(1.0, 1.0, 1.0, 0.0, 0.0, 0.0), cuboid(0.5, 0.5, 2.0, 0.0, 0.0, -0.5)).unwrap();
/// assert!(r.faces.len() > 6);
/// ```
pub fn diff(a: PolyMesh, b: PolyMesh) -> Result<PolyMesh, String> {
    boolean_op(&a, &b, BoolOp::Difference, None, 1)
}

/// sRGB (display) to linear.
///
/// ```
/// assert_eq!(kiln_parts::build::srgb_to_linear(1.0), 1.0);
/// ```
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}
/// `glb` with `_PIVOT` and `_SWAY` on its one mesh; `from`: for each primitive the source vertex of each vertex.
pub(crate) fn add_sway(glb: &[u8], from: &[Vec<u32>], sway: &[Sway]) -> Result<Vec<u8>, String> {
    use serde_json::{json, Value};
    let (json, bin) = kiln_io::glb::split(glb).map_err(|e| e.to_string())?;
    let mut doc: Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let mut bin = bin.unwrap_or_default().to_vec();
    fn list<'a>(d: &'a mut Value, k: &str) -> Result<&'a mut Vec<Value>, String> {
        d[k].as_array_mut().ok_or_else(|| format!("no {k}"))
    }
    for (i, from) in from.iter().enumerate() {
        let of = || from.iter().map(|v| sway[*v as usize]);
        let pivots: Vec<u8> = of()
            .flat_map(|s| [s.pivot[0], s.pivot[2], -s.pivot[1]])
            .flat_map(f32::to_le_bytes)
            .collect();
        let rest: Vec<u8> = of()
            .flat_map(|s| [s.level, s.phase, s.limb, s.give])
            .collect();
        for (name, bytes, kind, ty) in [
            ("_PIVOT", pivots, 5126, "VEC3"),
            ("_SWAY", rest, 5121, "VEC4"),
        ] {
            bin.resize(bin.len().next_multiple_of(4), 0);
            let at = bin.len();
            let views = list(&mut doc, "bufferViews")?;
            views.push(
                json!({"buffer": 0, "byteOffset": at, "byteLength": bytes.len(), "target": 34962}),
            );
            let view = views.len() - 1;
            bin.extend(bytes);
            let acc = list(&mut doc, "accessors")?;
            acc.push(
                json!({"bufferView": view, "componentType": kind, "count": from.len(), "type": ty}),
            );
            let acc = acc.len() - 1;
            doc["meshes"][0]["primitives"][i]["attributes"][name] = json!(acc);
        }
    }
    pack(doc, bin)
}

/// Put pictures into a GLB: of each primitive in `of` its colours and its slopes, `true` when the colours cut it out.
pub(crate) fn add_pictures(
    glb: &[u8],
    of: &[(usize, [Vec<u8>; 2], bool)],
) -> Result<Vec<u8>, String> {
    use serde_json::{json, Value};
    let (json, bin) = kiln_io::glb::split(glb).map_err(|e| e.to_string())?;
    let mut doc: Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    let mut bin = bin.unwrap_or_default().to_vec();
    doc["samplers"] = json!([{"wrapS": 10497, "wrapT": 10497}]);
    let (mut images, mut textures) = (vec![], vec![]);
    for (prim, files, cut) in of {
        let first = textures.len();
        for f in files {
            bin.resize(bin.len().next_multiple_of(4), 0);
            let views = doc["bufferViews"].as_array_mut().ok_or("no bufferViews")?;
            views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": f.len()}));
            images.push(json!({"bufferView": views.len() - 1, "mimeType": "image/png"}));
            textures.push(json!({"source": images.len() - 1, "sampler": 0}));
            bin.extend(f);
        }
        let mat = doc["meshes"][0]["primitives"][*prim]["material"]
            .as_u64()
            .ok_or("no material")?;
        let m = &mut doc["materials"][mat as usize];
        m["pbrMetallicRoughness"]["baseColorFactor"] = json!([1, 1, 1, 1]);
        m["pbrMetallicRoughness"]["baseColorTexture"] = json!({"index": first});
        m["normalTexture"] = json!({"index": first + 1});
        if *cut {
            m["alphaMode"] = json!("MASK");
            m["doubleSided"] = json!(true);
        }
    }
    doc["images"] = json!(images);
    doc["textures"] = json!(textures);
    pack(doc, bin)
}

/// The bytes of a GLB.
fn pack(mut doc: serde_json::Value, mut bin: Vec<u8>) -> Result<Vec<u8>, String> {
    use serde_json::json;
    bin.resize(bin.len().next_multiple_of(4), 0);
    doc["buffers"][0]["byteLength"] = json!(bin.len());
    let mut json = doc.to_string().into_bytes();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut o = b"glTF".to_vec();
    for x in [2, 28 + json.len() + bin.len(), json.len()] {
        o.extend((x as u32).to_le_bytes());
    }
    o.extend(b"JSON");
    o.extend(json);
    o.extend((bin.len() as u32).to_le_bytes());
    o.extend(b"BIN\0");
    o.extend(bin);
    Ok(o)
}

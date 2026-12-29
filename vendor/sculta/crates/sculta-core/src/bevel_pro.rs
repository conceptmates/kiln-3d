//! Bevels with a chosen size measure and profile, on explicit edges or vertices.
//!
//! One size applies to the whole selection and can be clamped to where bevels would touch.
//! Strips and corner patches take materials from the faces they replace, and
//! [`VertexCapCharts`] samples UVs and colours for them without mixing UV islands.

use crate::analytic::{AnalyticSurface, SurfaceRef};
use crate::boolean::{check_self_intersections, OverlapCheck, SELF_INTERSECTION_BUDGET};
use crate::invariants::MeshInvariants;
use crate::math::Vec3;
use crate::mesh::{edge_key, PolyMesh};
use smallvec::{smallvec, SmallVec};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet, VecDeque};
use std::f64::consts::PI;

/// Per-coordinate tolerance for deciding whether two corner UVs belong to the same island.
const UV_SEAM_TOL: f64 = 1e-4 + 1e-7;

/// How a bevel `amount` is measured geometrically.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BevelMeasure {
    /// Distance slid along each adjacent face perpendicular to a beveled edge,
    /// or arc-length distance slid along each incident edge for a vertex bevel.
    Offset,
    /// Euclidean chord width across a bevel strip (or between adjacent vertex legs).
    Width,
    /// Perpendicular distance from the original edge or vertex to the chamfer plane.
    Depth,
    /// Percentage `(0, 100)` of each sliding leg's edge length.
    Percent,
}

/// Requested, pairwise-contact limit, and actually applied bevel size in the caller's
/// [`BevelMeasure`] units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BevelAmounts {
    /// Amount requested by the caller.
    pub requested: f64,
    /// Tightest local geometric contact limit found across the selected elements, if any.
    pub contact: Option<f64>,
    /// Uniform amount applied across every selected element.
    pub applied: f64,
}

/// Metadata describing one emitted vertex-bevel cap patch in [`VertexBevelResult::mesh`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VertexBevelPatch {
    /// Index of the first emitted cap face in [`VertexBevelResult::mesh`].
    pub first_face: usize,
    /// Source face index that donated material, color, and UV chart for each emitted cap face.
    pub donors: Vec<usize>,
}

/// Output of [`bevel_vertices_profile`], bundling the resulting solid, applied size metadata,
/// and per-vertex cap patch provenance.
#[derive(Debug, Clone)]
pub struct VertexBevelResult {
    /// Resulting closed solid mesh.
    pub mesh: PolyMesh,
    /// Requested, contact, and applied bevel sizes.
    pub amounts: BevelAmounts,
    /// One [`VertexBevelPatch`] per requested vertex, in input order.
    pub patches: Vec<VertexBevelPatch>,
}

/// Pre-merge UV and color samples for one quad of a beveled edge strip.
#[derive(Debug, Clone, PartialEq)]
pub struct StripSample {
    /// Source face index supplying the donor material and primary chart for this strip segment.
    pub face: usize,
    /// Sampled corner UVs corresponding to the four input quad corners (empty if mesh has no UVs).
    pub uvs: Vec<[f32; 2]>,
    /// Sampled corner RGBA colors corresponding to the four input quad corners (empty if mesh has no colors).
    pub colors: Vec<[f32; 4]>,
}

/// Pre-merge UV and color samples for one polygon of a multi-edge junction patch.
#[derive(Debug, Clone, PartialEq)]
pub struct JunctionSample {
    /// Source face index supplying the donor material for this junction polygon.
    pub face: usize,
    /// Sampled corner UVs corresponding to each input polygon corner (empty if mesh has no UVs).
    pub uvs: Vec<[f32; 2]>,
    /// Sampled corner RGBA colors corresponding to each input polygon corner (empty if mesh has no colors).
    pub colors: Vec<[f32; 4]>,
}

/// One corner contribution to a welded output vertex for [`VertexCapCharts::merge_corner_uvs`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BevelUvCorner {
    /// Output vertex index shared across merged corners.
    pub out_vert: usize,
    /// Original mesh vertex index from which this corner originated.
    pub src_vert: usize,
    /// Original mesh face index from which `uv` was sampled.
    pub src_face: usize,
    /// Pre-merge UV value (updated in place by [`VertexCapCharts::merge_corner_uvs`]).
    pub uv: [f32; 2],
}

/// Seam flags and connected-component independent-sampling mask returned by
/// [`VertexCapCharts::strip_layer_mask`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StripLayerMask {
    /// True for each selected edge that directly crosses a UV seam.
    pub seams: Vec<bool>,
    /// True for each selected edge whose connected selection component touches at least one seam.
    pub independent_samples: Vec<bool>,
}

/// Planar affine parameterization of one source face for projecting and sampling UVs/colors.
#[derive(Debug, Clone)]
struct FaceChart {
    origin: Vec3,
    normal: Vec3,
    e1: Vec3,
    e2: Vec3,
    /// Affine coefficients `[c0, cx, cy]` for `u` and `v`.
    uv_affine: Option<[[f64; 3]; 2]>,
    /// Affine coefficients `[c0, cx, cy]` for `r, g, b, a`.
    color_affine: Option<[[f64; 3]; 4]>,
    /// Total 2D UV area of this face (`0.0` if no UVs).
    uv_area: f64,
    /// Source triangles `(local_corners, world_pts)` for exact interior barycentric sampling.
    tris: Vec<([usize; 3], [Vec3; 3])>,
}

/// Precomputed per-face affine UV/color charts and UV-island connectivity for sampling
/// edge strips, multi-edge junctions, and vertex bevel caps without bleeding across UV seams.
#[derive(Debug, Clone)]
pub struct VertexCapCharts {
    verts: Vec<Vec3>,
    faces: Vec<FaceData>,
    charts: Vec<FaceChart>,
    edge_faces: HashMap<(usize, usize), SmallVec<[usize; 2]>>,
    face_islands: Vec<usize>,
    has_uvs: bool,
    has_colors: bool,
    scale: f64,
}

#[derive(Debug, Clone)]
struct FaceData {
    verts: SmallVec<[usize; 4]>,
    uvs: Vec<[f32; 2]>,
    colors: Vec<[f32; 4]>,
}

impl VertexCapCharts {
    /// Build affine UV/color charts and UV-island connectivity for `mesh`.
    /// Rejects incomplete or non-finite UV/color layers.
    pub fn new(mesh: &PolyMesh) -> Result<Self, String> {
        if mesh.faces.is_empty() || mesh.verts.is_empty() {
            return Err("bevel charts: empty mesh".into());
        }
        let any_uv = mesh.faces.iter().any(|f| !f.uvs.is_empty());
        let any_col = mesh.faces.iter().any(|f| !f.colors.is_empty());

        let mut faces = Vec::with_capacity(mesh.faces.len());
        let mut charts = Vec::with_capacity(mesh.faces.len());
        let mut edge_faces: HashMap<(usize, usize), SmallVec<[usize; 2]>> = HashMap::new();

        for (fi, f) in mesh.faces.iter().enumerate() {
            if f.verts.len() < 3 {
                return Err(format!("bevel charts: degenerate face {fi}"));
            }
            if any_uv {
                if f.uvs.len() != f.verts.len() {
                    return Err(format!(
                        "bevel charts: incomplete UV layer on face {fi} ({} for {} verts)",
                        f.uvs.len(),
                        f.verts.len()
                    ));
                }
                if f.uvs.iter().any(|u| !u[0].is_finite() || !u[1].is_finite()) {
                    return Err(format!("bevel charts: non-finite UV on face {fi}"));
                }
            }
            if any_col {
                if f.colors.len() != f.verts.len() {
                    return Err(format!(
                        "bevel charts: incomplete color layer on face {fi} ({} for {} verts)",
                        f.colors.len(),
                        f.verts.len()
                    ));
                }
                if f.colors
                    .iter()
                    .any(|c| c.iter().any(|&v| !v.is_finite()))
                {
                    return Err(format!("bevel charts: non-finite color on face {fi}"));
                }
            }
            for i in 0..f.verts.len() {
                let u = f.verts[i];
                let v = f.verts[(i + 1) % f.verts.len()];
                edge_faces.entry(edge_key(u, v)).or_default().push(fi);
            }
            faces.push(FaceData {
                verts: f.verts.clone(),
                uvs: f.uvs.clone(),
                colors: f.colors.clone(),
            });
            charts.push(build_face_chart(mesh, fi, any_uv, any_col));
        }

        let scale = mesh.aabb().size().len().max(1.0);
        let mut out = Self {
            verts: mesh.verts.clone(),
            faces,
            charts,
            edge_faces,
            face_islands: vec![0; mesh.faces.len()],
            has_uvs: any_uv,
            has_colors: any_col,
            scale,
        };
        out.compute_uv_islands();
        Ok(out)
    }

    fn compute_uv_islands(&mut self) {
        let nf = self.faces.len();
        let mut adj: Vec<SmallVec<[usize; 4]>> = vec![SmallVec::new(); nf];
        for (&(u, v), fs) in &self.edge_faces {
            if fs.len() == 2 && self.edge_is_uv_continuous(u, v) {
                adj[fs[0]].push(fs[1]);
                adj[fs[1]].push(fs[0]);
            }
        }
        let mut visited = vec![false; nf];
        let mut island = 0usize;
        let mut q = VecDeque::new();
        for start in 0..nf {
            if visited[start] {
                continue;
            }
            visited[start] = true;
            self.face_islands[start] = island;
            q.push_back(start);
            while let Some(cur) = q.pop_front() {
                for &nbr in &adj[cur] {
                    if !visited[nbr] {
                        visited[nbr] = true;
                        self.face_islands[nbr] = island;
                        q.push_back(nbr);
                    }
                }
            }
            island += 1;
        }
    }

    fn face_corner_uv(&self, fi: usize, vi: usize) -> Option<[f32; 2]> {
        if !self.has_uvs {
            return None;
        }
        let f = &self.faces[fi];
        let pos = f.verts.iter().position(|&v| v == vi)?;
        Some(f.uvs[pos])
    }

    fn uvs_match(a: [f32; 2], b: [f32; 2]) -> bool {
        (f64::from(a[0]) - f64::from(b[0])).abs() <= UV_SEAM_TOL
            && (f64::from(a[1]) - f64::from(b[1])).abs() <= UV_SEAM_TOL
    }

    /// True if the two faces sharing edge `(u, v)` agree in UV at both endpoints (or mesh has no UVs).
    pub(crate) fn edge_is_uv_continuous(&self, u: usize, v: usize) -> bool {
        if !self.has_uvs {
            return true;
        }
        let Some(fs) = self.edge_faces.get(&edge_key(u, v)) else {
            return false;
        };
        if fs.len() != 2 {
            return false;
        }
        let (f0, f1) = (fs[0], fs[1]);
        match (
            self.face_corner_uv(f0, u),
            self.face_corner_uv(f1, u),
            self.face_corner_uv(f0, v),
            self.face_corner_uv(f1, v),
        ) {
            (Some(u0), Some(u1), Some(v0), Some(v1)) => {
                Self::uvs_match(u0, u1) && Self::uvs_match(v0, v1)
            }
            _ => false,
        }
    }

    /// True if all `incident_faces` meeting at `vi` share a continuous UV value at `vi`.
    fn vertex_is_uv_continuous(&self, vi: usize, incident_faces: &[usize]) -> bool {
        if !self.has_uvs || incident_faces.len() <= 1 {
            return true;
        }
        let Some(uv0) = self.face_corner_uv(incident_faces[0], vi) else {
            return true;
        };
        incident_faces[1..].iter().all(|&fi| {
            self.face_corner_uv(fi, vi)
                .is_some_and(|uv| Self::uvs_match(uv0, uv))
        })
    }

    /// Rank candidate incident faces at a UV seam and pick one single-island representative face.
    /// Prefers the face with the largest non-degenerate UV chart area, breaking ties by face index.
    pub(crate) fn pick_representative_face(&self, incident_faces: &[usize]) -> usize {
        if !self.has_uvs || incident_faces.is_empty() {
            return incident_faces.first().copied().unwrap_or(0);
        }
        let mut best_fi = incident_faces[0];
        let mut best_area = self.charts[best_fi].uv_area;
        for &fi in &incident_faces[1..] {
            let area = self.charts[fi].uv_area;
            if area > best_area + 1e-9 || ((area - best_area).abs() <= 1e-9 && fi < best_fi) {
                best_fi = fi;
                best_area = area;
            }
        }
        best_fi
    }

    /// Sample face `fi`'s UV chart at world point `p` (orthogonally projected onto face `fi`).
    pub(crate) fn sample_uv(&self, fi: usize, p: Vec3) -> [f32; 2] {
        if !self.has_uvs {
            return [0.0, 0.0];
        }
        let chart = &self.charts[fi];
        let f = &self.faces[fi];
        let q = p - chart.normal * (p - chart.origin).dot(chart.normal);
        // Prefer exact barycentric sampling when `q` lies inside the source polygon.
        let inside_tol_sq = (1e-6 * self.scale).powi(2);
        let mut best: Option<(f64, [usize; 3], [f64; 3])> = None;
        for (idx, pts) in &chart.tris {
            if let Some((d2, w)) = crate::spatial::closest_barycentric_on_tri(q, pts) {
                if best.is_none_or(|(bd, _, _)| d2 < bd) {
                    best = Some((d2, *idx, w));
                }
            }
        }
        if let Some((d2, idx, w)) = best {
            if d2 <= inside_tol_sq {
                let u0 = f.uvs[idx[0]];
                let u1 = f.uvs[idx[1]];
                let u2 = f.uvs[idx[2]];
                let u = (w[0] * f64::from(u0[0])
                    + w[1] * f64::from(u1[0])
                    + w[2] * f64::from(u2[0])) as f32;
                let v = (w[0] * f64::from(u0[1])
                    + w[1] * f64::from(u1[1])
                    + w[2] * f64::from(u2[1])) as f32;
                return [u, v];
            }
        }
        if let Some(aff) = chart.uv_affine {
            let rel = q - chart.origin;
            let x = rel.dot(chart.e1);
            let y = rel.dot(chart.e2);
            let u = (aff[0][0] + aff[0][1] * x + aff[0][2] * y) as f32;
            let v = (aff[1][0] + aff[1][1] * x + aff[1][2] * y) as f32;
            return [u, v];
        }
        f.uvs.first().copied().unwrap_or([0.0, 0.0])
    }

    /// Sample face `fi`'s RGBA color chart at world point `p`.
    pub(crate) fn sample_color(&self, fi: usize, p: Vec3) -> [f32; 4] {
        if !self.has_colors {
            return [1.0; 4];
        }
        let chart = &self.charts[fi];
        let f = &self.faces[fi];
        let q = p - chart.normal * (p - chart.origin).dot(chart.normal);
        let inside_tol_sq = (1e-6 * self.scale).powi(2);
        let mut best: Option<(f64, [usize; 3], [f64; 3])> = None;
        for (idx, pts) in &chart.tris {
            if let Some((d2, w)) = crate::spatial::closest_barycentric_on_tri(q, pts) {
                if best.is_none_or(|(bd, _, _)| d2 < bd) {
                    best = Some((d2, *idx, w));
                }
            }
        }
        if let Some((d2, idx, w)) = best {
            if d2 <= inside_tol_sq {
                let c0 = f.colors[idx[0]];
                let c1 = f.colors[idx[1]];
                let c2 = f.colors[idx[2]];
                return std::array::from_fn(|k| {
                    (w[0] * f64::from(c0[k])
                        + w[1] * f64::from(c1[k])
                        + w[2] * f64::from(c2[k])) as f32
                });
            }
        }
        if let Some(aff) = chart.color_affine {
            let rel = q - chart.origin;
            let x = rel.dot(chart.e1);
            let y = rel.dot(chart.e2);
            return std::array::from_fn(|k| {
                (aff[k][0] + aff[k][1] * x + aff[k][2] * y) as f32
            });
        }
        f.colors.first().copied().unwrap_or([1.0; 4])
    }

    /// Sample UVs and colours for the quads across one bevelled edge `(u, v)`.
    ///
    /// `quads` lists them in order across the strip, from either side. Corners 0 and 3 of a quad
    /// lie on one long side and corners 1 and 2 on the other, and neighbours share a long side.
    ///
    /// The half of the strip nearer to a face takes that face as its source; the middle quad of
    /// an odd count takes the lower-numbered one. Across a continuous edge the middle quad samples
    /// each long side from the face on that side. At a UV seam every quad samples its own source
    /// only, and the long sides where the source changes sample the original edge, where both
    /// charts end.
    ///
    /// # Errors
    /// Fails if there are no quads, if the edge does not have exactly two faces, or if consecutive
    /// quads do not share a long side.
    pub fn strip_samples(
        &self,
        u: usize,
        v: usize,
        quads: &[[Vec3; 4]],
    ) -> Result<Vec<StripSample>, String> {
        let Some(&[f0, f1]) = self.edge_faces.get(&edge_key(u, v)).map(|f| f.as_slice()) else {
            return Err(format!("strip_samples: edge ({u}, {v}) does not have two faces"));
        };
        if quads.is_empty() {
            return Err("strip_samples: no quads".into());
        }
        if quads.iter().flatten().any(|p| !p.is_finite()) {
            return Err("strip_samples: a quad corner is not finite".into());
        }
        let (pu, pv) = (self.verts[u], self.verts[v]);
        let count = quads.len();

        // `near` holds the two corners of the long side where the strip enters a quad.
        let tol = 1e-6 * (pv - pu).len();
        let sides = [[0, 3], [1, 2]];
        let shared = |p: &[Vec3; 4], q: &[Vec3; 4], out: usize| {
            let ([a, b], [c, d]) = (sides[out], sides[1 - out]);
            (p[a] - q[c]).len() <= tol && (p[b] - q[d]).len() <= tol
        };
        let Some(far) = [1, 0]
            .into_iter()
            .find(|&far| quads.windows(2).all(|w| shared(&w[0], &w[1], far)))
        else {
            return Err("strip_samples: consecutive quads do not share a long side".into());
        };
        let near = 1 - far;

        // Going from the strip's start to its end leads away from the face it starts beside.
        let middle = |q: &[Vec3; 4], side: usize| (q[sides[side][0]] + q[sides[side][1]]) * 0.5;
        let along = middle(&quads[0], near) - middle(&quads[count - 1], far);
        let starts_at_f0 =
            along.dot(self.inward_from_edge(f0, u, v) - self.inward_from_edge(f1, u, v)) >= 0.0;
        let (start, end) = if starts_at_f0 { (f0, f1) } else { (f1, f0) };

        let source = |s: usize| match (2 * s + 1).cmp(&count) {
            Ordering::Less => start,
            Ordering::Equal => start.min(end),
            Ordering::Greater => end,
        };
        let seam = !self.edge_is_uv_continuous(u, v);
        let samples = quads.iter().enumerate().map(|(s, quad)| {
            let face = source(s);
            let is_middle = 2 * s + 1 == count;
            let before = if s == 0 { start } else { source(s - 1) };
            let after = if s + 1 == count { end } else { source(s + 1) };
            // Where each corner is sampled, and in which face.
            let place = |corner: usize| {
                let on_near_side = sides[near].contains(&corner);
                let beyond = if on_near_side { before } else { after };
                if seam && beyond != face {
                    (face, nearest_on_segment(quad[corner], pu, pv))
                } else if !seam && is_middle {
                    (if on_near_side { start } else { end }, quad[corner])
                } else {
                    (face, quad[corner])
                }
            };
            let (uvs, colors) = self.sample_corners((0..4).map(place));
            StripSample { face, uvs, colors }
        });
        Ok(samples.collect())
    }

    /// Direction in the plane of face `fi` that leads from its edge `(u, v)` into the face.
    fn inward_from_edge(&self, fi: usize, u: usize, v: usize) -> Vec3 {
        let ring = &self.faces[fi].verts;
        let forward = (0..ring.len()).any(|i| ring[i] == u && ring[(i + 1) % ring.len()] == v);
        let edge = (self.verts[v] - self.verts[u]).normalized();
        self.charts[fi].normal.cross(if forward { edge } else { -edge })
    }

    /// Sample UVs and colours at `(face, point)` places. A layer the mesh lacks gives an empty list.
    fn sample_corners(
        &self,
        places: impl Iterator<Item = (usize, Vec3)> + Clone,
    ) -> (Vec<[f32; 2]>, Vec<[f32; 4]>) {
        let uvs = places.clone().filter(|_| self.has_uvs);
        let colors = places.filter(|_| self.has_colors);
        (
            uvs.map(|(face, p)| self.sample_uv(face, p)).collect(),
            colors.map(|(face, p)| self.sample_color(face, p)).collect(),
        )
    }

    /// Classify each selected edge for UV seams and propagate independent sampling across
    /// vertex-connected components of the selection.
    /// Rejects missing edges and duplicate (including reversed) edges.
    pub fn strip_layer_mask(&self, edges: &[(usize, usize)]) -> Result<StripLayerMask, String> {
        let mut seen: HashSet<(usize, usize)> = HashSet::with_capacity(edges.len());
        let mut seams = Vec::with_capacity(edges.len());
        let mut vert_edges: HashMap<usize, Vec<usize>> = HashMap::new();

        for (ei, &(u, v)) in edges.iter().enumerate() {
            if u == v {
                return Err(format!("strip_layer_mask: degenerate edge ({u}, {v})"));
            }
            let key = edge_key(u, v);
            if !seen.insert(key) {
                return Err(format!("strip_layer_mask: duplicate edge ({u}, {v})"));
            }
            let Some(inc) = self.edge_faces.get(&key) else {
                return Err(format!("strip_layer_mask: missing edge ({u}, {v})"));
            };
            if inc.len() != 2 {
                return Err(format!(
                    "strip_layer_mask: non-manifold edge ({u}, {v})"
                ));
            }
            seams.push(!self.edge_is_uv_continuous(u, v));
            vert_edges.entry(u).or_default().push(ei);
            vert_edges.entry(v).or_default().push(ei);
        }

        let mut independent_samples = seams.clone();
        let mut queue: VecDeque<usize> = seams
            .iter()
            .enumerate()
            .filter_map(|(i, &s)| s.then_some(i))
            .collect();
        while let Some(ei) = queue.pop_front() {
            let (u, v) = edges[ei];
            for vert in [u, v] {
                if let Some(list) = vert_edges.get(&vert) {
                    for &nbr in list {
                        if !independent_samples[nbr] {
                            independent_samples[nbr] = true;
                            queue.push_back(nbr);
                        }
                    }
                }
            }
        }

        Ok(StripLayerMask {
            seams,
            independent_samples,
        })
    }

    /// Make the UVs of corners that share an output vertex equal where they come from one UV island.
    ///
    /// Two corners of an output vertex belong together if the original UVs of their source vertex,
    /// each in its own source face, differ by at most 0.0001 per coordinate. In input order, every
    /// corner joins the first earlier subset whose first member it matches, or starts a new one.
    /// Each subset gets its mean UV.
    ///
    /// # Errors
    /// Fails without changing anything if a UV is not finite, if a source face does not exist or
    /// does not contain the source vertex, or if one output vertex has two source vertices.
    pub fn merge_corner_uvs(&self, corners: &mut [BevelUvCorner]) -> Result<(), String> {
        struct Subset {
            original: Option<[f32; 2]>,
            members: Vec<usize>,
        }
        let mut by_vertex: HashMap<usize, (usize, Vec<Subset>)> = HashMap::new();
        for (i, corner) in corners.iter().enumerate() {
            let &BevelUvCorner { out_vert, src_vert, src_face, uv } = corner;
            if !uv.iter().all(|c| c.is_finite()) {
                return Err(format!("merge_corner_uvs: corner {i} has a non-finite UV"));
            }
            let Some(face) = self.faces.get(src_face) else {
                return Err(format!("merge_corner_uvs: source face {src_face} does not exist"));
            };
            if !face.verts.contains(&src_vert) {
                return Err(format!(
                    "merge_corner_uvs: source face {src_face} does not contain vertex {src_vert}"
                ));
            }
            let (vertex, subsets) = by_vertex.entry(out_vert).or_insert((src_vert, Vec::new()));
            if *vertex != src_vert {
                return Err(format!(
                    "merge_corner_uvs: output vertex {out_vert} comes from both vertex {vertex} and {src_vert}"
                ));
            }
            let original = self.face_corner_uv(src_face, src_vert);
            let same_island = |s: &&mut Subset| match (s.original, original) {
                (Some(a), Some(b)) => Self::uvs_match(a, b),
                _ => true,
            };
            match subsets.iter_mut().find(same_island) {
                Some(subset) => subset.members.push(i),
                None => subsets.push(Subset { original, members: vec![i] }),
            }
        }
        for subset in by_vertex.into_values().flat_map(|(_, subsets)| subsets) {
            if subset.members.len() < 2 {
                continue;
            }
            let mean = [0, 1].map(|axis| {
                let sum: f64 = subset.members.iter().map(|&i| f64::from(corners[i].uv[axis])).sum();
                (sum / subset.members.len() as f64) as f32
            });
            for i in subset.members {
                corners[i].uv = mean;
            }
        }
        Ok(())
    }

    /// Sample UVs and colours for the corner patch at vertex `v`, where every edge is bevelled.
    ///
    /// `spokes` are the neighbours of `v` in cyclic order: the face between two consecutive spokes
    /// runs from the second, through `v`, to the first. `grid` holds the patch polygons in the
    /// order the bevel emits them: sector by sector, then the central polygon of an odd `segments`.
    /// Which face each sector lies beside, and which way round the sectors run, is read off the
    /// position of each sector's first polygon.
    ///
    /// Blocks sample the face of their sector. A quad that joins two sectors samples the
    /// lower-numbered of their faces, at the edge between them if that edge is a UV seam. The
    /// central polygon takes the lowest-numbered face, or at a seam one representative face. The
    /// single polygon of a one-segment bevel samples each corner from the nearest face plane if
    /// UVs are continuous around `v`.
    ///
    /// # Errors
    /// Fails if `spokes` do not name every edge at `v` once in the direction above, or if `grid`
    /// does not have the polygons of a patch with that many sectors and segments.
    pub fn junction_samples(
        &self,
        v: usize,
        spokes: &[usize],
        segments: usize,
        grid: &[Vec<Vec3>],
    ) -> Result<Vec<JunctionSample>, String> {
        let faces = self.faces_between_spokes(v, spokes)?;
        let m = spokes.len();
        check_patch_sizes(grid, m, segments)?;

        let continuous = self.vertex_is_uv_continuous(v, &faces);
        let central_face = if continuous {
            faces.iter().copied().min().unwrap_or(faces[0])
        } else {
            self.pick_representative_face(&faces)
        };
        let sample = |face: usize, places: Vec<(usize, Vec3)>| {
            let (uvs, colors) = self.sample_corners(places.into_iter());
            JunctionSample { face, uvs, colors }
        };
        let plain = |face: usize, polygon: &[Vec3]| {
            sample(face, polygon.iter().map(|&p| (face, p)).collect())
        };
        if segments == 1 {
            if !continuous {
                return Ok(vec![plain(central_face, &grid[0])]);
            }
            let nearest_plane = |p: Vec3| {
                let height = |f: usize| {
                    let chart = &self.charts[f];
                    (p - chart.origin).dot(chart.normal).abs()
                };
                let closer = |a: usize, b: usize| if height(b) < height(a) { b } else { a };
                faces.iter().copied().reduce(closer).unwrap_or(central_face)
            };
            let places = grid[0].iter().map(|&p| (nearest_plane(p), p)).collect();
            return Ok(vec![sample(central_face, places)]);
        }

        let half = segments / 2;
        let joins = if segments % 2 == 0 { 0 } else { half };
        let per_sector = half * (half + joins.min(1));
        let first_polygons: Vec<&[Vec3]> =
            (0..m).map(|k| grid[k * per_sector].as_slice()).collect();
        // `beside[k]` is the position in `faces` of the face that sector k lies beside.
        let beside = self.match_sectors(v, &faces, spokes, &first_polygons);
        let mut out = Vec::with_capacity(grid.len());
        for k in 0..m {
            let (here, before) = (beside[k], beside[(k + m - 1) % m]);
            // Faces i and i + 1 meet at spoke i + 1.
            let spoke = spokes[if (before + 1) % m == here { here } else { before }];
            let seam = !self.edge_is_uv_continuous(v, spoke);
            let sector = &grid[k * per_sector..(k + 1) * per_sector];
            let (block, joining) = sector.split_at(half * half);
            out.extend(block.iter().map(|q| plain(faces[here], q)));
            let face = faces[here].min(faces[before]);
            out.extend(joining.iter().map(|q| {
                let place = |&p: &Vec3| {
                    let edge = (self.verts[v], self.verts[spoke]);
                    (face, if seam { nearest_on_segment(p, edge.0, edge.1) } else { p })
                };
                sample(face, q.iter().map(place).collect())
            }));
        }
        out.extend(grid[m * per_sector..].iter().map(|p| plain(central_face, p)));
        Ok(out)
    }

    /// The faces around `v`, where entry `i` lies between spokes `i` and `i + 1`.
    fn faces_between_spokes(&self, v: usize, spokes: &[usize]) -> Result<Vec<usize>, String> {
        let m = spokes.len();
        if v >= self.verts.len() {
            return Err(format!("junction_samples: vertex {v} does not exist"));
        }
        if m < 3 {
            return Err("junction_samples: at least three spokes are needed".into());
        }
        let mut seen = HashSet::with_capacity(m);
        if let Some(s) = spokes.iter().find(|&&s| s == v || !seen.insert(s)) {
            return Err(format!("junction_samples: spoke {s} is repeated or is the vertex itself"));
        }
        let mut faces = Vec::with_capacity(m);
        for (i, &spoke) in spokes.iter().enumerate() {
            let next = spokes[(i + 1) % m];
            let Some(around) = self.edge_faces.get(&edge_key(v, spoke)) else {
                return Err(format!("junction_samples: ({v}, {spoke}) is not an edge"));
            };
            let runs_through = |fi: &usize| {
                let ring = &self.faces[*fi].verts;
                let n = ring.len();
                (0..n).any(|c| {
                    ring[c] == v && ring[(c + n - 1) % n] == next && ring[(c + 1) % n] == spoke
                })
            };
            let Some(&face) = around.iter().find(|&fi| runs_through(fi)) else {
                return Err(format!(
                    "junction_samples: no face runs from {next} through {v} to {spoke}; list the spokes in the other direction"
                ));
            };
            faces.push(face);
        }
        if self.faces.iter().filter(|f| f.verts.contains(&v)).count() != m {
            return Err(format!("junction_samples: the spokes do not cover every face at {v}"));
        }
        Ok(faces)
    }

    /// Pair the sectors of a patch with the faces around `v`, both cyclic. Of all rotations in
    /// both directions, take the one where each sector's first polygon lies best in the angle its
    /// face spans at `v`; on a tie, the first one tried.
    fn match_sectors(
        &self,
        v: usize,
        faces: &[usize],
        spokes: &[usize],
        first_polygons: &[&[Vec3]],
    ) -> Vec<usize> {
        let m = faces.len();
        let origin = self.verts[v];
        let fit: Vec<Vec<f64>> = (0..m)
            .map(|i| {
                let inward = self.inward_from_edge(faces[i], v, spokes[i])
                    + self.inward_from_edge(faces[i], v, spokes[(i + 1) % m]);
                let axis = inward.normalized();
                let best = |polygon: &&[Vec3]| {
                    let cosines = polygon.iter().map(|&p| (p - origin).normalized().dot(axis));
                    cosines.fold(-1.0, f64::max)
                };
                first_polygons.iter().map(best).collect()
            })
            .collect();
        let mut best = (f64::NEG_INFINITY, Vec::new());
        for step in [1, m - 1] {
            for start in 0..m {
                let pairing: Vec<usize> = (0..m).map(|k| (start + k * step) % m).collect();
                let score: f64 = pairing.iter().enumerate().map(|(k, &i)| fit[i][k]).sum();
                if score > best.0 + 1e-9 {
                    best = (score, pairing);
                }
            }
        }
        if best.1.is_empty() {
            (0..m).collect()
        } else {
            best.1
        }
    }
}

/// Build an affine 2D parameterization chart for source face `fi`.
fn build_face_chart(mesh: &PolyMesh, fi: usize, any_uv: bool, any_col: bool) -> FaceChart {
    let f = &mesh.faces[fi];
    let origin = mesh.verts[f.verts[0]];
    let mut normal = mesh.face_normal(fi);
    if normal.len_sq() < 0.5 {
        normal = Vec3::Z;
    }
    let mut e1 = Vec3::ZERO;
    for k in 1..f.verts.len() {
        let d = mesh.verts[f.verts[k]] - origin;
        let proj = d - normal * d.dot(normal);
        if proj.len_sq() > 1e-18 {
            e1 = proj.normalized();
            break;
        }
    }
    if e1.len_sq() < 0.5 {
        let seed = if normal.x.abs() < 0.9 {
            Vec3::X
        } else {
            Vec3::Y
        };
        e1 = normal.cross(seed).normalized();
    }
    let e2 = normal.cross(e1).normalized();

    let xy: Vec<[f64; 2]> = f
        .verts
        .iter()
        .map(|&vi| {
            let rel = mesh.verts[vi] - origin;
            [rel.dot(e1), rel.dot(e2)]
        })
        .collect();

    let tris: Vec<([usize; 3], [Vec3; 3])> = mesh
        .triangulate_face_corners(fi)
        .into_iter()
        .map(|c| (c, c.map(|ci| mesh.verts[f.verts[ci]])))
        .collect();

    let uv_area = if any_uv && f.uvs.len() == f.verts.len() {
        let mut area = 0.0_f64;
        for (c, _) in &tris {
            let a = f.uvs[c[0]];
            let b = f.uvs[c[1]];
            let d = f.uvs[c[2]];
            let ux = f64::from(b[0]) - f64::from(a[0]);
            let uy = f64::from(b[1]) - f64::from(a[1]);
            let vx = f64::from(d[0]) - f64::from(a[0]);
            let vy = f64::from(d[1]) - f64::from(a[1]);
            area += 0.5 * (ux * vy - uy * vx).abs();
        }
        area
    } else {
        0.0
    };

    let uv_affine = if any_uv && f.uvs.len() == f.verts.len() {
        let vals_u: Vec<f64> = f.uvs.iter().map(|u| f64::from(u[0])).collect();
        let vals_v: Vec<f64> = f.uvs.iter().map(|u| f64::from(u[1])).collect();
        fit_affine_2d(&xy, &vals_u)
            .zip(fit_affine_2d(&xy, &vals_v))
            .map(|(cu, cv)| [cu, cv])
    } else {
        None
    };

    let color_affine = if any_col && f.colors.len() == f.verts.len() {
        let mut coeffs = [[0.0_f64; 3]; 4];
        let mut ok = true;
        for ch in 0..4 {
            let vals: Vec<f64> = f.colors.iter().map(|c| f64::from(c[ch])).collect();
            if let Some(c) = fit_affine_2d(&xy, &vals) {
                coeffs[ch] = c;
            } else {
                ok = false;
                break;
            }
        }
        ok.then_some(coeffs)
    } else {
        None
    };

    FaceChart {
        origin,
        normal,
        e1,
        e2,
        uv_affine,
        color_affine,
        uv_area,
        tris,
    }
}

/// Ordinary least-squares fit of `z(x, y) = c0 + cx * x + cy * y` over planar points.
fn fit_affine_2d(xy: &[[f64; 2]], z: &[f64]) -> Option<[f64; 3]> {
    let mut a = [[0.0_f64; 3]; 3];
    let mut b = [0.0_f64; 3];
    for (&[x, y], &zv) in xy.iter().zip(z) {
        let r = [1.0, x, y];
        for i in 0..3 {
            b[i] += r[i] * zv;
            for j in 0..3 {
                a[i][j] += r[i] * r[j];
            }
        }
    }
    solve_3x3(a, b)
}

fn solve_3x3(mut a: [[f64; 3]; 3], mut b: [f64; 3]) -> Option<[f64; 3]> {
    for col in 0..3 {
        let mut piv = col;
        let mut max_v = a[col][col].abs();
        for (row, a_row) in a.iter().enumerate().skip(col + 1) {
            let v = a_row[col].abs();
            if v > max_v {
                max_v = v;
                piv = row;
            }
        }
        if max_v <= 1e-18 {
            return None;
        }
        if piv != col {
            a.swap(col, piv);
            b.swap(col, piv);
        }
        let inv = 1.0 / a[col][col];
        for row in (col + 1)..3 {
            let f = a[row][col] * inv;
            b[row] -= f * b[col];
            for k in col..3 {
                a[row][k] -= f * a[col][k];
            }
        }
    }
    let mut x = [0.0_f64; 3];
    for col in (0..3).rev() {
        let mut s = b[col];
        for k in (col + 1)..3 {
            s -= a[col][k] * x[k];
        }
        x[col] = s / a[col][col];
        if !x[col].is_finite() {
            return None;
        }
    }
    Some(x)
}

/// The point of segment `a`-`b` nearest to `p`.
fn nearest_on_segment(p: Vec3, a: Vec3, b: Vec3) -> Vec3 {
    let along = b - a;
    let len2 = along.len_sq();
    let t = if len2 > 0.0 { ((p - a).dot(along) / len2).clamp(0.0, 1.0) } else { 0.0 };
    a + along * t
}

/// Check that `grid` has the polygons of a corner patch with `m` sectors: for an even number of
/// segments `m h^2` quads, with `h` half that number, and for an odd one `m h (h + 1)` quads and
/// one `m`-sided polygon.
fn check_patch_sizes(grid: &[Vec<Vec3>], m: usize, segments: usize) -> Result<(), String> {
    if segments == 0 {
        return Err("junction_samples: at least one segment is needed".into());
    }
    let half = segments / 2;
    let odd = segments % 2;
    let quads = half
        .checked_mul(half + odd)
        .and_then(|per_sector| per_sector.checked_mul(m))
        .filter(|&quads| grid.len().checked_sub(odd) == Some(quads));
    let Some(quads) = quads else {
        return Err(format!(
            "junction_samples: {} polygons do not make a patch of {m} sectors and {segments} segments",
            grid.len()
        ));
    };
    for (i, polygon) in grid.iter().enumerate() {
        let corners = if i < quads { 4 } else { m };
        if polygon.len() != corners {
            return Err(format!("junction_samples: polygon {i} must have {corners} corners"));
        }
        if polygon.iter().any(|p| !p.is_finite()) {
            return Err(format!("junction_samples: polygon {i} has a non-finite corner"));
        }
    }
    Ok(())
}

/// Exponent `r` of the superellipse `x^r + y^r = 1` that meets the diagonal where both coordinates
/// are `sqrt(shape)`, for `shape` strictly between 0 and 1.
///
/// From `2 * shape^(r / 2) = 1`: `r = 2 ln(1/2) / ln(shape)`.
fn superellipse_exponent(shape: f64) -> f64 {
    -2.0 * std::f64::consts::LN_2 / shape.ln()
}

/// Sample the bevel profile `x^r + y^r = 1` from `(1, 0)` to `(0, 1)` at `segments + 1` points.
///
/// `shape` in `[0, 1]` sets where the curve meets the diagonal: both coordinates are
/// `sqrt(shape)`. So 0.5 is a circular arc and 0.25 a straight line. The limits are the paths
/// through the corners `(0, 0)` for 0 and `(1, 1)` for 1.
///
/// Points are spaced evenly by arc length, which for the circle means equal angles. The second
/// half mirrors the first, so a strip looks the same from either side.
pub(crate) fn sample_superellipse_2d(segments: usize, shape: f64) -> Vec<[f64; 2]> {
    let segments = segments.max(1);
    // Fractions of the half profile, from (1, 0) to the diagonal.
    let fractions = (1..=segments / 2).map(|i| 2.0 * i as f64 / segments as f64);
    let mut points = vec![[1.0, 0.0]];
    if shape <= 0.0 {
        points.extend(fractions.map(|t| [1.0 - t, 0.0]));
    } else if shape >= 1.0 {
        points.extend(fractions.map(|t| [1.0, t]));
    } else if (shape - 0.5).abs() <= 1e-12 {
        points.extend(fractions.map(|t| {
            let (sin, cos) = (t * PI / 4.0).sin_cos();
            [cos, sin]
        }));
    } else {
        points.extend(even_half_profile(fractions, shape));
    }
    if segments % 2 == 0 {
        // The middle sample lies on the diagonal exactly.
        let diagonal = shape.clamp(0.0, 1.0).sqrt();
        points[segments / 2] = [diagonal, diagonal];
    }
    for i in (0..segments.div_ceil(2)).rev() {
        let [x, y] = points[i];
        points.push([y, x]);
    }
    points
}

/// Points at the given arc-length `fractions` of the superellipse between `(1, 0)` and the diagonal.
fn even_half_profile(
    fractions: impl Iterator<Item = f64>,
    shape: f64,
) -> impl Iterator<Item = [f64; 2]> {
    const STEPS: usize = 256;
    let r = superellipse_exponent(shape);
    let diagonal = shape.sqrt();
    // Follow the coordinate that the curve is a gentle function of on this half: y if the curve
    // starts upright (r >= 1), x if it starts along the axis (r < 1). The other coordinate comes
    // from the equation, so every point lies on the curve whatever the spacing.
    let point = move |t: f64| {
        if r >= 1.0 {
            let y = t * diagonal;
            [(1.0 - y.powf(r)).powf(1.0 / r), y]
        } else {
            let x = 1.0 - t * (1.0 - diagonal);
            [x, (-(r * x.ln()).exp_m1()).powf(1.0 / r)]
        }
    };
    let mut lengths = vec![0.0];
    let mut last = point(0.0);
    for i in 1..=STEPS {
        let next = point(i as f64 / STEPS as f64);
        let step = (next[0] - last[0]).hypot(next[1] - last[1]);
        lengths.push(lengths[i - 1] + step);
        last = next;
    }
    fractions.map(move |fraction| {
        let target = fraction * lengths[STEPS];
        let i = lengths.partition_point(|&l| l < target).clamp(1, STEPS);
        let within = (target - lengths[i - 1]) / (lengths[i] - lengths[i - 1]);
        point((i as f64 - 1.0 + within) / STEPS as f64)
    })
}

/// Walk the closed face fan around vertex `vi` in `prev -> next` order:
/// returns `(face_idx, prev_v, next_v)` around `vi`.
fn vertex_face_fan(mesh: &PolyMesh, vi: usize) -> Result<Vec<(usize, usize, usize)>, String> {
    let mut inc: Vec<(usize, usize, usize)> = Vec::new();
    for (fi, f) in mesh.faces.iter().enumerate() {
        let n = f.verts.len();
        for i in 0..n {
            if f.verts[i] == vi {
                inc.push((fi, f.verts[(i + n - 1) % n], f.verts[(i + 1) % n]));
            }
        }
    }
    if inc.len() < 3 {
        return Err(format!(
            "bevel: vertex {vi} has fewer than 3 incident faces"
        ));
    }
    let mut by_prev: HashMap<usize, (usize, usize)> = HashMap::with_capacity(inc.len());
    for &(fi, prev_v, next_v) in &inc {
        if by_prev.insert(prev_v, (fi, next_v)).is_some() {
            return Err(format!("bevel: non-manifold fan at vertex {vi}"));
        }
    }
    let mut fan = Vec::with_capacity(inc.len());
    let (start_fi, mut cur_prev, mut cur_next) = inc[0];
    let mut cur_fi = start_fi;
    for _ in 0..inc.len() {
        fan.push((cur_fi, cur_prev, cur_next));
        let Some(&(nfi, nnext)) = by_prev.get(&cur_next) else {
            return Err(format!("bevel: open boundary fan at vertex {vi}"));
        };
        cur_prev = cur_next;
        cur_fi = nfi;
        cur_next = nnext;
    }
    if cur_fi != start_fi || fan.len() != inc.len() {
        return Err(format!("bevel: pinched multi-fan vertex {vi}"));
    }
    Ok(fan)
}

/// Uniformly clamped edge bevel returning both the beveled solid and the exact applied offset.
///
/// Computes the tightest local pairwise contact distance across all selected edges, clamps all
/// selected edges uniformly to `contact * (1 - clamp_margin)` when `amount` exceeds it, and
/// rejects overlaps or invalid solids without silent local per-edge shrinking or segment fallback.
pub fn bevel_edge_pairs_clamped(
    mesh: &PolyMesh,
    edges: &[(usize, usize)],
    amount: f64,
    measure: BevelMeasure,
    segments: usize,
    clamp_margin: f64,
    op_id: u32,
) -> Result<(PolyMesh, BevelAmounts), String> {
    if !clamp_margin.is_finite() || !(0.0..1.0).contains(&clamp_margin) {
        return Err("bevel_edge_pairs_clamped: clamp_margin must be in [0, 1)".into());
    }
    bevel_edge_pairs_profiled(
        mesh,
        edges,
        amount,
        measure,
        segments,
        0.5,
        Some(clamp_margin),
        op_id,
    )
}

/// Profiled edge bevel over explicit vertex pairs with superellipse cross-section `shape`
/// (`0.5` = circular arc, `0.25` = straight chamfer), optional uniform pairwise contact clamping,
/// per-strip material inheritance across adjacent faces, and sector-colored multi-edge junctions.
#[expect(
    clippy::too_many_arguments,
    reason = "explicit profiled edge bevel API specifying edges, amount, measure, segments, shape, clamp margin, and op_id"
)]
pub fn bevel_edge_pairs_profiled(
    mesh: &PolyMesh,
    edges: &[(usize, usize)],
    amount: f64,
    measure: BevelMeasure,
    segments: usize,
    shape: f64,
    clamp_margin: Option<f64>,
    op_id: u32,
) -> Result<(PolyMesh, BevelAmounts), String> {
    if !amount.is_finite() || amount <= 0.0 {
        return Err("bevel_edge_pairs_profiled: amount must be positive and finite".into());
    }
    if segments == 0 {
        return Err("bevel_edge_pairs_profiled: segments must be >= 1".into());
    }
    if !shape.is_finite() || !(0.0..=1.0).contains(&shape) {
        return Err("bevel_edge_pairs_profiled: shape must be in [0, 1]".into());
    }
    if let Some(m) = clamp_margin {
        if !m.is_finite() || !(0.0..1.0).contains(&m) {
            return Err("bevel_edge_pairs_profiled: clamp_margin must be in [0, 1)".into());
        }
    }
    if edges.is_empty() {
        return Err("bevel_edge_pairs_profiled: empty edge list".into());
    }
    if !MeshInvariants::compute(mesh).is_valid_solid() {
        return Err("bevel_edge_pairs_profiled: input mesh must be a closed valid solid".into());
    }

    let adj = mesh.build_adjacency();
    let mut sel_set: HashSet<(usize, usize)> = HashSet::with_capacity(edges.len());
    let mut sel_order: Vec<(usize, usize)> = Vec::with_capacity(edges.len());
    for &(u, v) in edges {
        if u == v || u >= mesh.verts.len() || v >= mesh.verts.len() {
            return Err(format!("bevel_edge_pairs_profiled: invalid edge ({u}, {v})"));
        }
        let k = edge_key(u, v);
        if !sel_set.insert(k) {
            return Err(format!(
                "bevel_edge_pairs_profiled: duplicate edge ({u}, {v})"
            ));
        }
        let Some(inc) = adj.edge_faces.get(&k) else {
            return Err(format!("bevel_edge_pairs_profiled: missing edge ({u}, {v})"));
        };
        if inc.len() != 2 {
            return Err(format!(
                "bevel_edge_pairs_profiled: non-manifold edge ({u}, {v})"
            ));
        }
        sel_order.push(k);
    }

    let face_normals: Vec<Vec3> = (0..mesh.faces.len())
        .map(|fi| mesh.face_normal(fi))
        .collect();

    // Per-selected-edge scale converting 1 unit of `measure` into face-plane offset distance.
    let edge_offset_per_unit = |ek: (usize, usize)| -> Result<f64, String> {
        let fs = &adj.edge_faces[&ek];
        let n0 = face_normals[fs[0]];
        let n1 = face_normals[fs[1]];
        let cos_a = n0.dot(n1).clamp(-1.0, 1.0);
        let alpha = cos_a.acos();
        match measure {
            BevelMeasure::Offset => Ok(1.0),
            BevelMeasure::Width => {
                let c = (0.5 * alpha).cos();
                if c <= 1e-6 {
                    Err("bevel_edge_pairs_profiled: degenerate dihedral for Width".into())
                } else {
                    Ok(1.0 / (2.0 * c))
                }
            }
            BevelMeasure::Depth => {
                let s = (0.5 * alpha).sin();
                if s <= 1e-6 {
                    Err("bevel_edge_pairs_profiled: flat edge invalid for Depth".into())
                } else {
                    Ok(1.0 / s)
                }
            }
            BevelMeasure::Percent => Ok(0.01),
        }
    };

    let mut edge_rate: HashMap<(usize, usize), f64> = HashMap::with_capacity(sel_set.len());
    for &ek in &sel_set {
        edge_rate.insert(ek, edge_offset_per_unit(ek)?);
    }

    let mut affected_verts: HashSet<usize> = HashSet::new();
    for &(u, v) in &sel_set {
        affected_verts.insert(u);
        affected_verts.insert(v);
    }

    // Build per-vertex unit-rate corner displacements for every `(face, orig_vert)`.
    // Each corner gets an output vertex index before applying `applied`.
    struct JunctionSpec {
        orig_v: usize,
        /// Ordered `(face_idx, corner_out_vert, prev_spoke_v)` in fan order starting at first selected edge's `f0`.
        sectors: Vec<(usize, usize, usize)>,
    }

    let mut corner_orig: Vec<Vec3> = Vec::new();
    let mut corner_rate: Vec<Vec3> = Vec::new();
    let mut corner_nrm: Vec<Vec3> = Vec::new();
    let mut face_corner_map: HashMap<(usize, usize), SmallVec<[usize; 2]>> = HashMap::new();
    let mut linear_rails: HashSet<(usize, usize)> = HashSet::new();
    let mut junctions: Vec<JunctionSpec> = Vec::new();
    let mut cap_corner_polys: Vec<(SmallVec<[usize; 4]>, u16)> = Vec::new();

    let mut add_corner = |orig: Vec3, rate: Vec3, nrm: Vec3| -> usize {
        let id = corner_orig.len();
        corner_orig.push(orig);
        corner_rate.push(rate);
        corner_nrm.push(nrm);
        id
    };

    for vi in 0..mesh.verts.len() {
        let p = mesh.verts[vi];
        if !affected_verts.contains(&vi) {
            let cid = add_corner(p, Vec3::ZERO, Vec3::ZERO);
            for (fi, f) in mesh.faces.iter().enumerate() {
                if f.verts.contains(&vi) {
                    face_corner_map.insert((fi, vi), smallvec![cid]);
                }
            }
            continue;
        }
        let fan = vertex_face_fan(mesh, vi)?;
        let d = fan.len();
        let sel_pos: Vec<usize> = (0..d)
            .filter(|&k| sel_set.contains(&edge_key(vi, fan[k].2)))
            .collect();
        if sel_pos.is_empty() {
            let cid = add_corner(p, Vec3::ZERO, Vec3::ZERO);
            for &(fi, _, _) in &fan {
                face_corner_map.insert((fi, vi), smallvec![cid]);
            }
            continue;
        }

        if sel_pos.len() == 1 {
            let s = sel_pos[0];
            let rec_left = fan[s];
            let rec_right = fan[(s + 1) % d];
            let w_sel = rec_left.2;
            let w_left = rec_left.1;
            let w_right = rec_right.2;
            let ek = edge_key(vi, w_sel);
            let r_edge = edge_rate[&ek];

            let v_sel = mesh.verts[w_sel] - p;
            let v_left = mesh.verts[w_left] - p;
            let v_right = mesh.verts[w_right] - p;
            let l_sel = v_sel.len();
            let l_left = v_left.len();
            let l_right = v_right.len();
            if l_sel <= 1e-12 || l_left <= 1e-12 || l_right <= 1e-12 {
                return Err(format!("bevel: degenerate edge at vertex {vi}"));
            }
            let u_sel = v_sel / l_sel;
            let u_left = v_left / l_left;
            let u_right = v_right / l_right;
            let sin_left = u_left.cross(u_sel).len();
            let sin_right = u_right.cross(u_sel).len();
            if sin_left <= 1e-4 || sin_right <= 1e-4 {
                return Err(format!("bevel: collinear rail at vertex {vi}"));
            }
            let slide_left = if measure == BevelMeasure::Percent {
                r_edge * l_left
            } else {
                r_edge / sin_left
            };
            let slide_right = if measure == BevelMeasure::Percent {
                r_edge * l_right
            } else {
                r_edge / sin_right
            };
            let vl = add_corner(p, u_left * slide_left, face_normals[rec_left.0]);
            let vr = add_corner(p, u_right * slide_right, face_normals[rec_right.0]);
            face_corner_map.insert((rec_left.0, vi), smallvec![vl]);
            face_corner_map.insert((rec_right.0, vi), smallvec![vr]);
            if d == 3 {
                let f_cap = fan[(s + 2) % 3].0;
                linear_rails.insert(edge_key(vr, vl));
                face_corner_map.insert((f_cap, vi), smallvec![vr, vl]);
            } else {
                let vm = add_corner(p, Vec3::ZERO, Vec3::ZERO);
                let start_cap = (s + 2) % d;
                let end_cap = (s + d - 1) % d;
                linear_rails.insert(edge_key(vr, vm));
                linear_rails.insert(edge_key(vm, vl));
                face_corner_map.insert((fan[start_cap].0, vi), smallvec![vr, vm]);
                face_corner_map.insert((fan[end_cap].0, vi), smallvec![vm, vl]);
                let mut k = (start_cap + 1) % d;
                while k != end_cap {
                    face_corner_map.insert((fan[k].0, vi), smallvec![vm]);
                    k = (k + 1) % d;
                }
                cap_corner_polys.push((smallvec![vl, vm, vr], mesh.faces[rec_left.0].mat_id));
            }
            continue;
        }

        // >= 2 selected edges meeting at `vi`.
        let m = sel_pos.len();
        // Rotate starting sector so the sector whose `prev` spoke matches the first selected edge
        // incident to `vi` comes first (matching canonical deterministic ordering).
        let first_sel_at_v = sel_order
            .iter()
            .copied()
            .find(|&(a, b)| a == vi || b == vi);
        let start_s = first_sel_at_v
            .and_then(|ek| {
                (0..m).find(|&s| {
                    let start_k = (sel_pos[s] + 1) % d;
                    edge_key(vi, fan[start_k].1) == ek
                })
            })
            .unwrap_or(0);

        let mut sector_records: Vec<(usize, usize, usize)> = Vec::with_capacity(m);
        for off in 0..m {
            let s = (start_s + off) % m;
            let start_k = (sel_pos[s] + 1) % d;
            let end_k = sel_pos[(s + 1) % m];
            let mut sec_indices: Vec<usize> = Vec::new();
            let mut k = start_k;
            loop {
                sec_indices.push(k);
                if k == end_k {
                    break;
                }
                k = (k + 1) % d;
            }
            let first_rec = fan[start_k];
            let last_rec = fan[end_k];
            let w_in = first_rec.1;
            let w_out = last_rec.2;
            let ek_in = edge_key(vi, w_in);
            let ek_out = edge_key(vi, w_out);
            let r_in = edge_rate[&ek_in];
            let r_out = edge_rate[&ek_out];

            let v_in = mesh.verts[w_in] - p;
            let v_out = mesh.verts[w_out] - p;
            let l_in = v_in.len().max(1e-12);
            let l_out = v_out.len().max(1e-12);
            let u_in = v_in / l_in;
            let u_out = v_out / l_out;

            let n_first = face_normals[first_rec.0];
            let n_last = face_normals[last_rec.0];
            let mut n_sum = Vec3::ZERO;
            for &idx in &sec_indices {
                n_sum += face_normals[fan[idx].0];
            }
            let sec_nrm = if n_sum.len_sq() > 1e-12 {
                n_sum.normalized()
            } else {
                n_first
            };

            let all_coplanar = sec_indices
                .iter()
                .all(|&idx| face_normals[fan[idx].0].dot(n_first) > 0.995);

            let rate_vec = if all_coplanar {
                let n_s = sec_nrm;
                let m_in = u_in.cross(n_s).normalized();
                let m_out = n_s.cross(u_out).normalized();
                let d_in = if measure == BevelMeasure::Percent {
                    r_in * l_out
                } else {
                    r_in
                };
                let d_out = if measure == BevelMeasure::Percent {
                    r_out * l_in
                } else {
                    r_out
                };
                // Solve `disp · m_in = d_in` and `disp · m_out = d_out` in the plane of `n_s`.
                let c = m_in.dot(m_out);
                let det = 1.0 - c * c;
                if det.abs() > 1e-6 {
                    let a_coef = (d_in - c * d_out) / det;
                    let b_coef = (d_out - c * d_in) / det;
                    m_in * a_coef + m_out * b_coef
                } else {
                    m_in * (0.5 * (d_in + d_out))
                }
            } else {
                // Non-coplanar multi-face sector: slide along intersection line of the two outer planes.
                let m_in = u_in.cross(n_first).normalized();
                let m_out = n_last.cross(u_out).normalized();
                let mut crease = n_first.cross(n_last);
                if crease.len_sq() > 1e-10 {
                    crease = crease.normalized();
                    if crease.dot(m_in + m_out) < 0.0 {
                        crease = -crease;
                    }
                    let sin_in = crease.cross(u_in).len().max(0.25);
                    let sin_out = crease.cross(u_out).len().max(0.25);
                    let avg = 0.5 * (r_in / sin_in + r_out / sin_out);
                    crease * avg
                } else {
                    (m_in + m_out).normalized() * (0.5 * (r_in + r_out))
                }
            };

            let cid = add_corner(p, rate_vec, sec_nrm);
            sector_records.push((first_rec.0, cid, w_in));
            for &idx in &sec_indices {
                face_corner_map.insert((fan[idx].0, vi), smallvec![cid]);
            }
        }

        if m >= 3 {
            junctions.push(JunctionSpec {
                orig_v: vi,
                sectors: sector_records,
            });
        }
    }

    // Compute exact tightest local pairwise contact along every face edge.
    let mut contact: Option<f64> = None;
    let mut record_contact = |t: f64| {
        if t.is_finite() && t > 1e-12 {
            contact = Some(contact.map_or(t, |cur| cur.min(t)));
        }
    };

    for (fi, f) in mesh.faces.iter().enumerate() {
        let nf_v = f.verts.len();
        for i in 0..nf_v {
            let u = f.verts[i];
            let v = f.verts[(i + 1) % nf_v];
            let Some(cu_list) = face_corner_map.get(&(fi, u)) else {
                continue;
            };
            let Some(cv_list) = face_corner_map.get(&(fi, v)) else {
                continue;
            };
            let cu = *cu_list.last().unwrap_or(&cu_list[0]);
            let cv = cv_list[0];
            let edge_vec = mesh.verts[v] - mesh.verts[u];
            let len = edge_vec.len();
            if len <= 1e-12 {
                continue;
            }
            let e_dir = edge_vec / len;
            let approach = corner_rate[cu].dot(e_dir) - corner_rate[cv].dot(e_dir);
            if approach > 1e-12 {
                record_contact(len / approach);
            }
        }
    }

    let applied = if let Some(margin) = clamp_margin {
        if let Some(c) = contact {
            let safe = c * (1.0 - margin);
            if amount > safe { safe } else { amount }
        } else {
            amount
        }
    } else {
        if let Some(c) = contact {
            if amount >= c * (1.0 - 1e-9) {
                return Err(format!(
                    "bevel_edge_pairs_profiled: requested {amount} exceeds contact limit {c}"
                ));
            }
        }
        amount
    };

    if !applied.is_finite() || applied <= 1e-12 {
        return Err("bevel_edge_pairs_profiled: applied offset collapsed to zero".into());
    }

    // Build the output mesh with uniform `applied` displacement.
    let mut out = PolyMesh::new();
    out.materials = mesh.materials.clone();
    out.smooth_angle_deg = mesh.smooth_angle_deg;
    out.weighted_normals = mesh.weighted_normals;
    out.pivot = mesh.pivot;
    out.render_meta = mesh.render_meta.clone();

    for i in 0..corner_orig.len() {
        out.add_vert(corner_orig[i] + corner_rate[i] * applied);
    }

    // Verify no original face flipped or collapsed under `applied`.
    for (fi, &n_orig) in face_normals.iter().enumerate() {
        if n_orig.len_sq() < 0.5 {
            continue;
        }
        for [ia, ib, ic] in mesh.triangulate_face(fi) {
            let Some(mas) = face_corner_map.get(&(fi, ia)) else {
                continue;
            };
            let Some(mbs) = face_corner_map.get(&(fi, ib)) else {
                continue;
            };
            let Some(mcs) = face_corner_map.get(&(fi, ic)) else {
                continue;
            };
            let orig_2a = (mesh.verts[ib] - mesh.verts[ia])
                .cross(mesh.verts[ic] - mesh.verts[ia])
                .dot(n_orig);
            if orig_2a <= 1e-12 {
                continue;
            }
            for &ma in mas {
                for &mb in mbs {
                    for &mc in mcs {
                        let a2 = (out.verts[mb] - out.verts[ma])
                            .cross(out.verts[mc] - out.verts[ma])
                            .dot(n_orig);
                        if a2 <= 1e-12 {
                            return Err(format!(
                                "bevel_edge_pairs_profiled: face {fi} inverted or collapsed at offset {applied}"
                            ));
                        }
                    }
                }
            }
        }
    }

    // Shared superellipse cross-rail cache between pairs of offset corners.
    let profile_2d = sample_superellipse_2d(segments, shape);
    let mut rail_cache: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    let get_rail = |u0: usize,
                    u1: usize,
                    verts: &mut Vec<Vec3>,
                    cache: &mut HashMap<(usize, usize), Vec<usize>>|
     -> Vec<usize> {
        if u0 == u1 || segments == 1 {
            return vec![u0, u1];
        }
        let key = edge_key(u0, u1);
        let (lo, hi) = key;
        let is_linear = linear_rails.contains(&key);
        let chain = cache
            .entry(key)
            .or_insert_with(|| {
                let p_lo = verts[lo];
                let p_hi = verts[hi];
                let orig_mid = (corner_orig[lo] + corner_orig[hi]) * 0.5;
                // Compute the tangent corner intersection point `corner_pt` for the superellipse frame.
                let corner_pt = if is_linear {
                    (p_lo + p_hi) * 0.5
                } else {
                    compute_rail_corner(p_lo, corner_nrm[lo], p_hi, corner_nrm[hi], orig_mid)
                };
                // Basis vectors from `opp` = `p_lo + p_hi - corner_pt` to `p_lo` and `p_hi`.
                let opp = p_lo + p_hi - corner_pt;
                let e_lo = p_lo - opp;
                let e_hi = p_hi - opp;

                let mut ids = Vec::with_capacity(segments + 1);
                ids.push(lo);
                for (s, &[u, v]) in profile_2d.iter().enumerate().take(segments).skip(1) {
                    let pt = if is_linear {
                        p_lo.lerp(p_hi, (s as f64) / (segments as f64))
                    } else {
                        opp + e_lo * u + e_hi * v
                    };
                    let idx = verts.len();
                    verts.push(pt);
                    ids.push(idx);
                }
                ids.push(hi);
                ids
            })
            .clone();
        if u0 == lo {
            chain
        } else {
            chain.into_iter().rev().collect()
        }
    };

    // 1. Emit trimmed original faces (preserving original indices 0..mesh.faces.len()).
    for (fi, f) in mesh.faces.iter().enumerate() {
        let mut new_fv: SmallVec<[usize; 4]> = SmallVec::with_capacity(f.verts.len() + segments);
        for &v in &f.verts {
            if let Some(nvs) = face_corner_map.get(&(fi, v)) {
                if segments > 1 && nvs.len() == 2 && nvs[0] != nvs[1] {
                    let chain = get_rail(nvs[0], nvs[1], &mut out.verts, &mut rail_cache);
                    for nvi in chain {
                        if new_fv.last().copied() != Some(nvi) {
                            new_fv.push(nvi);
                        }
                    }
                } else {
                    for &nvi in nvs {
                        if new_fv.last().copied() != Some(nvi) {
                            new_fv.push(nvi);
                        }
                    }
                }
            }
        }
        if new_fv.len() > 1 && new_fv.first() == new_fv.last() {
            new_fv.pop();
        }
        if new_fv.len() < 3 {
            return Err(format!("bevel_edge_pairs_profiled: face {fi} collapsed"));
        }
        let out_fi = out.add_face_with_tags(new_fv, f.op_id, Some(f.lineage), &f.tags);
        out.faces[out_fi].mat_id = f.mat_id;
    }

    // 2. Emit bevel strips with per-segment material inheritance across both adjacent faces.
    for (u, v) in sel_order {
        let inc_faces = &adj.edge_faces[&(u, v)];
        let f0 = inc_faces[0];
        let f1 = inc_faces[1];
        let fv0 = &mesh.faces[f0].verts;
        let forward = (0..fv0.len()).any(|i| fv0[i] == u && fv0[(i + 1) % fv0.len()] == v);
        let (a, b) = if forward { (u, v) } else { (v, u) };
        let a0 = *face_corner_map[&(f0, a)].last().unwrap_or(&0);
        let b0 = face_corner_map[&(f0, b)][0];
        let b1 = *face_corner_map[&(f1, b)].last().unwrap_or(&0);
        let a1 = face_corner_map[&(f1, a)][0];

        let rail_a = get_rail(a0, a1, &mut out.verts, &mut rail_cache);
        let rail_b = get_rail(b0, b1, &mut out.verts, &mut rail_cache);
        let mid_face = f0.min(f1);
        for s in 0..segments {
            let donor_face = if s < segments / 2 {
                f0
            } else if s >= segments.div_ceil(2) {
                f1
            } else {
                mid_face
            };
            let quad = smallvec![rail_a[s], rail_a[s + 1], rail_b[s + 1], rail_b[s]];
            let bfi = out.add_face(quad, op_id, Some("bevel"));
            out.faces[bfi].mat_id = mesh.faces[donor_face].mat_id;
        }
    }

    // 3. Emit cap corner triangles (for isolated edges on degree >= 4 vertices).
    for (poly, mat_id) in cap_corner_polys {
        let cfi = out.add_face(poly, op_id, Some("bevel_corner"));
        out.faces[cfi].mat_id = mat_id;
    }

    // 4. Emit multi-edge junction patches as quad grids with sector materials.
    let charts = VertexCapCharts::new(mesh).ok();
    for junc in junctions {
        let m = junc.sectors.len();
        // `junc.sectors` is in `prev -> next` order; outward CCW polygon around the corner is reversed.
        // We emit faces in `junc.sectors` order while orienting each quad/ngon strictly outward!
        let sector_faces: Vec<usize> = junc.sectors.iter().map(|s| s.0).collect();
        let sector_cids: Vec<usize> = junc.sectors.iter().map(|s| s.1).collect();

        // Determine outward reference normal for the corner patch.
        let mut n_ref = Vec3::ZERO;
        for &fi in &sector_faces {
            n_ref += face_normals[fi];
        }
        if n_ref.len_sq() > 1e-12 {
            n_ref = n_ref.normalized();
        }

        if segments == 1 {
            let mut poly: SmallVec<[usize; 4]> = sector_cids.iter().copied().rev().collect();
            orient_poly_outward(&mut poly, &out.verts, n_ref);
            let donor = charts
                .as_ref()
                .map(|c| {
                    if c.vertex_is_uv_continuous(junc.orig_v, &sector_faces) {
                        *sector_faces.iter().min().unwrap_or(&sector_faces[0])
                    } else {
                        c.pick_representative_face(&sector_faces)
                    }
                })
                .unwrap_or_else(|| *sector_faces.iter().min().unwrap_or(&sector_faces[0]));
            let cfi = out.add_face(poly, op_id, Some("bevel_corner"));
            out.faces[cfi].mat_id = mesh.faces[donor].mat_id;
            continue;
        }

        // Collect boundary rail chains from sector `k` to sector `(k + 1) % m`.
        let mut rails: Vec<Vec<usize>> = Vec::with_capacity(m);
        for k in 0..m {
            let c0 = sector_cids[k];
            let c1 = sector_cids[(k + 1) % m];
            rails.push(get_rail(c0, c1, &mut out.verts, &mut rail_cache));
        }

        let center_donor = charts
            .as_ref()
            .map(|c| {
                if c.vertex_is_uv_continuous(junc.orig_v, &sector_faces) {
                    *sector_faces.iter().min().unwrap_or(&sector_faces[0])
                } else {
                    c.pick_representative_face(&sector_faces)
                }
            })
            .unwrap_or_else(|| *sector_faces.iter().min().unwrap_or(&sector_faces[0]));

        CornerPatch {
            kind: PatchKind::EdgeJunction,
            rails: &rails,
            sector_faces: &sector_faces,
            center_donor,
            outward: n_ref,
            shape,
        }
        .emit(&mut out, mesh, None, op_id)?;
    }

    let weld_eps = (mesh.aabb().size().len() * 1e-9).clamp(1e-12, 1e-8);
    out.weld_and_clean(weld_eps);
    finish_bevel(&mut out, mesh, "bevel_edge_pairs_profiled")?;

    Ok((
        out,
        BevelAmounts {
            requested: amount,
            contact,
            applied,
        },
    ))
}

/// Compute the rail tangent corner point where the two adjacent face planes meet along the edge.
fn compute_rail_corner(p0: Vec3, n0: Vec3, p1: Vec3, n1: Vec3, fallback: Vec3) -> Vec3 {
    let chord = p1 - p0;
    let mid = (p0 + p1) * 0.5;
    if n0.len_sq() < 0.5 || n1.len_sq() < 0.5 {
        return fallback;
    }
    let dir = n0.cross(n1);
    let d2 = dir.len_sq();
    if d2 <= 1e-10 {
        return mid;
    }
    // Line of intersection of planes `(p0, n0)` and `(p1, n1)` closest to `mid`.
    let rhs0 = n0.dot(p0);
    let rhs1 = n1.dot(p1);
    let n0_dot_n1 = n0.dot(n1);
    let det = 1.0 - n0_dot_n1 * n0_dot_n1;
    if det.abs() <= 1e-10 {
        return mid;
    }
    let c0 = (rhs0 - n0_dot_n1 * rhs1) / det;
    let c1 = (rhs1 - n0_dot_n1 * rhs0) / det;
    let pt_on_line = n0 * c0 + n1 * c1;
    let u = dir / d2.sqrt();
    let corner = pt_on_line + u * (mid - pt_on_line).dot(u);
    if (corner - mid).len() > chord.len() * 4.0 {
        fallback
    } else {
        corner
    }
}

/// Single-segment vertex bevel with two-ended edge contact clamping and single-UV-island caps.
pub fn bevel_vertices(
    mesh: &PolyMesh,
    verts: &[usize],
    amount: f64,
    measure: BevelMeasure,
    clamp_margin: Option<f64>,
    op_id: u32,
) -> Result<(PolyMesh, BevelAmounts), String> {
    let res = bevel_vertices_profile(mesh, verts, amount, measure, clamp_margin, 1, 0.25, op_id)?;
    Ok((res.mesh, res.amounts))
}

/// Multi-segment profiled vertex bevel over closed manifold fans with uniform two-ended contact
/// clamping, per-sector UV/color charts, single-UV-island central polygons at chart seams, and
/// superellipse profiles (`shape` in `[0.0, 1.0)`; `shape == 1.0` is rejected because it retraces
/// the original cut edges).
#[expect(
    clippy::too_many_arguments,
    reason = "explicit profiled vertex bevel API matching edge bevel parameters"
)]
pub fn bevel_vertices_profile(
    mesh: &PolyMesh,
    verts: &[usize],
    amount: f64,
    measure: BevelMeasure,
    clamp_margin: Option<f64>,
    segments: usize,
    shape: f64,
    op_id: u32,
) -> Result<VertexBevelResult, String> {
    if !amount.is_finite() || amount <= 0.0 {
        return Err("bevel_vertices_profile: amount must be positive and finite".into());
    }
    if segments == 0 {
        return Err("bevel_vertices_profile: segments must be >= 1".into());
    }
    if !shape.is_finite() || !(0.0..1.0).contains(&shape) {
        return Err(
            "bevel_vertices_profile: shape must be in [0, 1) (outward square shape=1 retraces cut edges)"
                .into(),
        );
    }
    if let Some(m) = clamp_margin {
        if !m.is_finite() || !(0.0..1.0).contains(&m) {
            return Err("bevel_vertices_profile: clamp_margin must be in [0, 1)".into());
        }
    }
    if verts.is_empty() {
        return Err("bevel_vertices_profile: empty vertex list".into());
    }
    if !MeshInvariants::compute(mesh).is_valid_solid() {
        return Err("bevel_vertices_profile: input mesh must be a closed valid solid".into());
    }

    let mut sel_set: HashSet<usize> = HashSet::with_capacity(verts.len());
    for &vi in verts {
        if vi >= mesh.verts.len() {
            return Err(format!("bevel_vertices_profile: vertex {vi} out of range"));
        }
        if !sel_set.insert(vi) {
            return Err(format!("bevel_vertices_profile: duplicate vertex {vi}"));
        }
    }

    // Validate complete UV/color layers up front.
    let charts = VertexCapCharts::new(mesh)?;
    let face_normals: Vec<Vec3> = (0..mesh.faces.len())
        .map(|fi| mesh.face_normal(fi))
        .collect();

    // Precompute closed fans for every selected vertex.
    struct VertFan {
        vi: usize,
        /// Outward CCW ordered `(face_idx, spoke_start_v, spoke_end_v)` around `vi`.
        /// Face `k` lies between `spoke_start_v` (entry) and `spoke_end_v` (exit).
        sectors: Vec<(usize, usize, usize)>,
        /// Per-sector unit-rate slide distance along `spoke_start_v` (in world length per unit `amount`).
        spoke_rates: Vec<f64>,
        rep_face: usize,
        n_avg: Vec3,
    }

    let mut vfans: Vec<VertFan> = Vec::with_capacity(verts.len());
    let mut spoke_rate_map: HashMap<(usize, usize), f64> = HashMap::new();

    for &vi in verts {
        let raw_fan = vertex_face_fan(mesh, vi)?;
        let m = raw_fan.len();
        // Reverse raw_fan (`prev -> next`) into outward CCW sector order around `vi`.
        // In face `fi`, `prev_v -> vi -> next_v`, so going CCW around `vi` outside the solid
        // steps from `next_v` to `prev_v` across face `fi`!
        let mut ccw_sectors: Vec<(usize, usize, usize)> = raw_fan
            .iter()
            .rev()
            .map(|&(fi, prev_v, next_v)| (fi, next_v, prev_v))
            .collect();

        let inc_faces: Vec<usize> = ccw_sectors.iter().map(|s| s.0).collect();
        let is_continuous = charts.vertex_is_uv_continuous(vi, &inc_faces);
        let rep_face = if is_continuous {
            inc_faces[0]
        } else {
            charts.pick_representative_face(&inc_faces)
        };

        // Rotate `ccw_sectors` so `rep_face` is sector 0 (deterministic canonical patch ordering).
        if let Some(pos) = ccw_sectors.iter().position(|s| s.0 == rep_face) {
            ccw_sectors.rotate_left(pos);
        }

        let mut n_avg = Vec3::ZERO;
        for &(fi, _, _) in &ccw_sectors {
            n_avg += face_normals[fi];
        }
        if n_avg.len_sq() > 1e-12 {
            n_avg = n_avg.normalized();
        } else {
            n_avg = Vec3::Z;
        }

        let mut spoke_rates = Vec::with_capacity(m);
        let p = mesh.verts[vi];
        for &(_, w_start, _) in &ccw_sectors {
            let edge_vec = mesh.verts[w_start] - p;
            let len = edge_vec.len();
            if len <= 1e-12 {
                return Err(format!("bevel_vertices_profile: degenerate spoke at {vi}"));
            }
            let u_dir = edge_vec / len;
            let rate = match measure {
                BevelMeasure::Offset => 1.0,
                BevelMeasure::Percent => 0.01 * len,
                BevelMeasure::Width => 1.0 / std::f64::consts::SQRT_2,
                BevelMeasure::Depth => {
                    let c = (-n_avg).dot(u_dir).max(0.25);
                    1.0 / c
                }
            };
            spoke_rates.push(rate);
            spoke_rate_map.insert((vi, w_start), rate);
        }

        vfans.push(VertFan {
            vi,
            sectors: ccw_sectors,
            spoke_rates,
            rep_face,
            n_avg,
        });
    }

    // Two-ended edge contact rule across every edge touching at least one selected vertex.
    let mut contact: Option<f64> = None;
    let mut seen_edges: HashSet<(usize, usize)> = HashSet::new();
    for vf in &vfans {
        let u = vf.vi;
        for &(_, w, _) in &vf.sectors {
            let ek = edge_key(u, w);
            if !seen_edges.insert(ek) {
                continue;
            }
            let len = (mesh.verts[w] - mesh.verts[u]).len();
            let ru = spoke_rate_map.get(&(u, w)).copied().unwrap_or(0.0);
            let rw = spoke_rate_map.get(&(w, u)).copied().unwrap_or(0.0);
            let sum = ru + rw;
            if sum > 1e-12 {
                let c = len / sum;
                contact = Some(contact.map_or(c, |cur| cur.min(c)));
            }
        }
    }

    let applied = if let Some(margin) = clamp_margin {
        if let Some(c) = contact {
            let safe = c * (1.0 - margin);
            if amount > safe { safe } else { amount }
        } else {
            amount
        }
    } else {
        if let Some(c) = contact {
            if amount >= c * (1.0 - 1e-9) {
                return Err(format!(
                    "bevel_vertices_profile: requested {amount} exceeds contact limit {c}"
                ));
            }
        }
        amount
    };

    if !applied.is_finite() || applied <= 1e-12 {
        return Err("bevel_vertices_profile: applied offset collapsed to zero".into());
    }

    // Build output mesh.
    let mut out = PolyMesh::new();
    out.materials = mesh.materials.clone();
    out.smooth_angle_deg = mesh.smooth_angle_deg;
    out.weighted_normals = mesh.weighted_normals;
    out.pivot = mesh.pivot;
    out.render_meta = mesh.render_meta.clone();

    // Map unselected original vertices 1:1.
    let mut orig_to_out: Vec<Option<usize>> = vec![None; mesh.verts.len()];
    for (vi, &p) in mesh.verts.iter().enumerate() {
        if !sel_set.contains(&vi) {
            orig_to_out[vi] = Some(out.add_vert(p));
        }
    }

    // For each selected vertex, allocate spoke cut vertices and boundary profile chains
    // inside each incident face.
    let profile_2d = sample_superellipse_2d(segments, shape);
    // Maps `(orig_face, orig_vert)` -> ordered chain of output vertices replacing `orig_vert`
    // as the face traverses `prev_v -> orig_vert -> next_v`.
    let mut face_vert_chain: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    // Per selected vertex: `rails[k]` is the `(segments + 1)` boundary vertex chain across sector `k`
    // from spoke `k` (`w_start`) to spoke `k+1` (`w_end`).
    let mut patch_rails: Vec<Vec<Vec<usize>>> = Vec::with_capacity(vfans.len());

    for vf in &vfans {
        let p = mesh.verts[vf.vi];
        let m = vf.sectors.len();
        let mut spoke_vids: Vec<usize> = Vec::with_capacity(m);
        let mut spoke_disps: Vec<Vec3> = Vec::with_capacity(m);
        for (k, &(_, w_start, _)) in vf.sectors.iter().enumerate() {
            let u_dir = (mesh.verts[w_start] - p).normalized();
            let d = u_dir * (vf.spoke_rates[k] * applied);
            spoke_disps.push(d);
            spoke_vids.push(out.add_vert(p + d));
        }

        let mut rails_for_v: Vec<Vec<usize>> = Vec::with_capacity(m);
        for (k, &(fi, _, _)) in vf.sectors.iter().enumerate() {
            let kn = (k + 1) % m;
            let d0 = spoke_disps[k];
            let d1 = spoke_disps[kn];
            let mut chain = Vec::with_capacity(segments + 1);
            chain.push(spoke_vids[k]);
            for &[u, v] in profile_2d.iter().take(segments).skip(1) {
                // `profile_2d` runs `(1, 0) -> (0, 1)` on `u^r + v^r = 1`;
                // for a vertex bevel in face plane `(d0, d1)` with corner `p`:
                // `P = p + (1 - v) * d0 + (1 - u) * d1`? Check endpoints:
                // At `s=0` (`u=1, v=0`): `(1 - v) = 1, (1 - u) = 0 -> p + d0`!
                // At `s=segments` (`u=0, v=1`): `(1 - v) = 0, (1 - u) = 1 -> p + d1`!
                // At `shape=0.5` (`r=2`), midpoint `u=v=0.7071`: `1-u = 1-v = 0.2929` (bows outward toward `p`)!
                // At `shape=0.125` (`r=2/3`), midpoint `u=v=0.3536`: `1-u = 1-v = 0.6464` (bows inward)!
                // At `shape=0.0`, midpoint `u=v=0.0`: `1-u = 1-v = 1.0 -> p + d0 + d1` (`X + Y`)!
                let pt = p + d0 * (1.0 - v) + d1 * (1.0 - u);
                chain.push(out.add_vert(pt));
            }
            chain.push(spoke_vids[kn]);

            // Inside face `fi`, the face boundary arrives along `prev_v = w_end` (spoke `kn`)
            // and leaves along `next_v = w_start` (spoke `k`), so the face loop traverses `chain` reversed.
            let rev_chain: Vec<usize> = chain.iter().copied().rev().collect();
            face_vert_chain.insert((fi, vf.vi), rev_chain);
            rails_for_v.push(chain);
        }
        patch_rails.push(rails_for_v);
    }

    // 1. Emit trimmed original faces with interpolated UVs & colors from each face's own chart.
    for (fi, f) in mesh.faces.iter().enumerate() {
        let mut new_fv: SmallVec<[usize; 4]> = SmallVec::with_capacity(f.verts.len() + segments);
        for &v in &f.verts {
            if let Some(chain) = face_vert_chain.get(&(fi, v)) {
                for &nvi in chain {
                    if new_fv.last().copied() != Some(nvi) {
                        new_fv.push(nvi);
                    }
                }
            } else if let Some(nvi) = orig_to_out[v] {
                if new_fv.last().copied() != Some(nvi) {
                    new_fv.push(nvi);
                }
            }
        }
        if new_fv.len() > 1 && new_fv.first() == new_fv.last() {
            new_fv.pop();
        }
        if new_fv.len() < 3 {
            return Err(format!("bevel_vertices_profile: trimmed face {fi} collapsed"));
        }
        let out_fi = out.add_face_with_tags(new_fv.clone(), f.op_id, Some(f.lineage), &f.tags);
        out.faces[out_fi].mat_id = f.mat_id;
        if charts.has_uvs {
            out.faces[out_fi].uvs = new_fv
                .iter()
                .map(|&vi| charts.sample_uv(fi, out.verts[vi]))
                .collect();
        }
        if charts.has_colors {
            out.faces[out_fi].colors = new_fv
                .iter()
                .map(|&vi| charts.sample_color(fi, out.verts[vi]))
                .collect();
        }
    }

    // 2. Emit vertex-bevel cap patches (recording `VertexBevelPatch` donors and sampling charts).
    let mut patches = Vec::with_capacity(vfans.len());
    for (vf, rails) in vfans.iter().zip(&patch_rails) {
        let first_face = out.faces.len();
        let sector_faces: Vec<usize> = vf.sectors.iter().map(|s| s.0).collect();

        if segments == 1 {
            let mut poly: SmallVec<[usize; 4]> = rails.iter().map(|r| r[0]).collect();
            orient_poly_outward(&mut poly, &out.verts, vf.n_avg);
            let cfi = out.add_face(poly.clone(), op_id, Some("bevel_corner"));
            out.faces[cfi].mat_id = mesh.faces[vf.rep_face].mat_id;
            if charts.has_uvs {
                out.faces[cfi].uvs = poly
                    .iter()
                    .map(|&vi| charts.sample_uv(vf.rep_face, out.verts[vi]))
                    .collect();
            }
            if charts.has_colors {
                out.faces[cfi].colors = poly
                    .iter()
                    .map(|&vi| charts.sample_color(vf.rep_face, out.verts[vi]))
                    .collect();
            }
            patches.push(VertexBevelPatch {
                first_face,
                donors: vec![vf.rep_face],
            });
            continue;
        }

        let donors = CornerPatch {
            kind: PatchKind::VertexCut,
            rails,
            sector_faces: &sector_faces,
            center_donor: vf.rep_face,
            outward: vf.n_avg,
            shape,
        }
        .emit(&mut out, mesh, Some(&charts), op_id)?;
        patches.push(VertexBevelPatch { first_face, donors });
    }

    finish_bevel(&mut out, mesh, "bevel_vertices_profile")?;
    let amounts = BevelAmounts { requested: amount, contact, applied };
    Ok(VertexBevelResult { mesh: out, amounts, patches })
}

/// Orient a finished bevel of `source`, tag its planar faces and check that it is a valid solid.
/// Self-intersection only counts if `source` was free of it. `caller` starts the error messages.
fn finish_bevel(out: &mut PolyMesh, source: &PolyMesh, caller: &str) -> Result<(), String> {
    out.ensure_outward_winding();
    tag_planar_bevel_surfaces(out);
    let overlaps = |mesh: &PolyMesh| {
        check_self_intersections(mesh, SELF_INTERSECTION_BUDGET) == OverlapCheck::Overlap
    };
    if !MeshInvariants::compute(out).is_valid_solid() {
        Err(format!("{caller}: resulting mesh failed solid invariants"))
    } else if overlaps(out) && !overlaps(source) {
        Err(format!("{caller}: self-intersection detected"))
    } else {
        Ok(())
    }
}

/// Where a corner patch sits.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PatchKind {
    /// Where the strips of beveled edges meet.
    EdgeJunction,
    /// Where a vertex was cut off.
    VertexCut,
}

/// The rounded patch that fills the hole of a [`PatchKind`].
///
/// With `n` the segments of a rail and `h` half of that, rounded down, each sector is a block of
/// `h * h` quads. For even `n` the sectors meet in one central vertex. For odd `n` each sector
/// also has `h` quads joining it to the sector before it, and one polygon fills the middle.
struct CornerPatch<'a> {
    kind: PatchKind,
    /// Chains of `n + 1` existing vertices that form a closed loop, each ending where the next
    /// begins. Sector `k` surrounds the start of rail `k`.
    rails: &'a [Vec<usize>],
    /// The source face that each sector continues.
    sector_faces: &'a [usize],
    /// The source face for the central polygon.
    center_donor: usize,
    /// Rough outward direction.
    outward: Vec3,
    shape: f64,
}

impl CornerPatch<'_> {
    /// Segments per rail, if the rails form a closed loop that a patch can fill.
    fn segments(&self) -> Option<usize> {
        let next_rails = self.rails.iter().cycle().skip(1);
        let segments = self.rails.first()?.len().checked_sub(1)?;
        let closed = self
            .rails
            .iter()
            .zip(next_rails)
            .all(|(rail, next)| rail.len() == segments + 1 && rail.last() == next.first());
        let enough = self.rails.len() >= 3 && segments >= 2;
        (closed && enough && self.sector_faces.len() == self.rails.len()).then_some(segments)
    }

    /// Add the patch to `out` and return the source face of every polygon in order.
    ///
    /// Polygons come out sector by sector, block first and joining quads second, with the central
    /// polygon last. A polygon gets its material, and through `charts` its UVs and colours, from
    /// its source face in `source`: the sector's own face for blocks; for joining quads the
    /// lower-numbered of the two sectors' faces at an edge junction, and the sector's own face at
    /// a vertex cut; `center_donor` for the central polygon.
    fn emit(
        &self,
        out: &mut PolyMesh,
        source: &PolyMesh,
        charts: Option<&VertexCapCharts>,
        op_id: u32,
    ) -> Result<Vec<usize>, String> {
        let segments = self
            .segments()
            .ok_or("bevel: the boundary of a corner patch is not a closed loop of strips")?;
        let layout = PatchLayout::new(self);
        let boundary: Vec<Vec3> = layout.boundary.iter().map(|&v| out.verts[v]).collect();
        let frame = (self.kind == PatchKind::EdgeJunction && self.rails.len() == 3)
            .then(|| TripleFrame::new(&boundary, segments, self.shape))
            .flatten();
        let interior = match frame {
            Some(frame) => frame.interior(&layout, &boundary, segments),
            None => layout.relax(&boundary),
        };

        // Mesh vertex of every node.
        let first_new = out.verts.len();
        let mut vertex_of = layout.boundary;
        vertex_of.extend(first_new..first_new + interior.len());
        out.verts.extend(interior);
        // All polygons share one winding, so the loop of sector corners decides for all of them.
        let corners: SmallVec<[usize; 4]> = self.rails.iter().map(|r| r[0]).collect();
        let mut oriented = corners.clone();
        orient_poly_outward(&mut oriented, &out.verts, self.outward);
        let flip = oriented != corners;

        let mut donors = Vec::with_capacity(layout.polygons.len());
        for (nodes, donor) in layout.polygons {
            let mut polygon: SmallVec<[usize; 4]> = nodes.iter().map(|&n| vertex_of[n]).collect();
            if flip {
                polygon.reverse();
            }
            let sampled = charts.map(|charts| {
                charts.sample_corners(polygon.iter().map(|&v| (donor, out.verts[v])))
            });
            let fi = out.add_face(polygon, op_id, Some("bevel_corner"));
            let face = &mut out.faces[fi];
            face.mat_id = source.faces[donor].mat_id;
            if let Some(samples) = sampled {
                (face.uvs, face.colors) = samples;
            }
            donors.push(donor);
        }
        Ok(donors)
    }
}

/// Topology of a corner patch. Nodes are numbered with the boundary first, in loop order starting
/// at the first rail, and then the interior.
struct PatchLayout {
    /// Mesh vertex of every boundary node.
    boundary: Vec<usize>,
    interior_count: usize,
    /// Every polygon as a list of nodes, all wound along the boundary loop, with its source face.
    polygons: Vec<(SmallVec<[usize; 4]>, usize)>,
    /// Edge neighbours of every interior node.
    neighbours: Vec<SmallVec<[usize; 4]>>,
    segments: usize,
}

impl PatchLayout {
    fn new(patch: &CornerPatch<'_>) -> Self {
        let &CornerPatch { kind, rails, sector_faces, center_donor, .. } = patch;
        let m = rails.len();
        let n = rails[0].len() - 1;
        let h = n / 2;
        let even = n % 2 == 0;
        let rim = m * n;
        let before = |k: usize| (k + m - 1) % m;

        // Position (i, j) of sector k lies i steps along its own rail and j steps back along the
        // rail before it; (0, 0) is the corner between them. For even n, the row j = h of a sector
        // is the column i = h of the sector before it, and all sectors share (h, h).
        let columns = if even { h - 1 } else { h };
        let interior_count = m * h * columns + usize::from(even);
        let node = |k: usize, i: usize, j: usize| {
            if j == 0 {
                k * n + i
            } else if i == 0 {
                (k * n + rim - j) % rim
            } else if even && i == h && j == h {
                rim + interior_count - 1
            } else if even && j == h {
                rim + (before(k) * h + h - 1) * columns + i - 1
            } else {
                rim + (k * h + i - 1) * columns + j - 1
            }
        };

        let mut polygons: Vec<(SmallVec<[usize; 4]>, usize)> = Vec::new();
        for (k, &own) in sector_faces.iter().enumerate() {
            for i in 0..h {
                for j in 0..h {
                    let quad = smallvec![
                        node(k, i, j),
                        node(k, i + 1, j),
                        node(k, i + 1, j + 1),
                        node(k, i, j + 1)
                    ];
                    polygons.push((quad, own));
                }
            }
            if !even {
                let other = before(k);
                let source = match kind {
                    PatchKind::EdgeJunction => own.min(sector_faces[other]),
                    PatchKind::VertexCut => own,
                };
                for i in 0..h {
                    let quad = smallvec![
                        node(k, i, h),
                        node(k, i + 1, h),
                        node(other, h, i + 1),
                        node(other, h, i)
                    ];
                    polygons.push((quad, source));
                }
            }
        }
        if !even {
            polygons.push(((0..m).map(|k| node(k, h, h)).collect(), center_donor));
        }

        let mut neighbours = vec![SmallVec::new(); interior_count];
        for (polygon, _) in &polygons {
            for (i, &a) in polygon.iter().enumerate() {
                let b = polygon[(i + 1) % polygon.len()];
                for (from, to) in [(a, b), (b, a)] {
                    if from >= rim && !neighbours[from - rim].contains(&to) {
                        neighbours[from - rim].push(to);
                    }
                }
            }
        }
        Self {
            boundary: rails.iter().flat_map(|r| r[..n].iter().copied()).collect(),
            interior_count,
            polygons,
            neighbours,
            segments: n,
        }
    }

    /// Interior values that each equal the mean of their neighbours, given the boundary values:
    /// the discrete Laplace equation, solved by successive over-relaxation.
    fn relax(&self, boundary: &[Vec3]) -> Vec<Vec3> {
        let rim = boundary.len();
        let mean = boundary.iter().fold(Vec3::ZERO, |sum, &p| sum + p) / rim as f64;
        let spread = boundary.iter().map(|&p| (p - mean).len()).fold(0.0, f64::max);
        let mut values = boundary.to_vec();
        values.resize(rim + self.interior_count, mean);
        // The best factor for a square grid with this many steps across.
        let factor = 2.0 / (1.0 + (PI / self.segments as f64).sin());
        for _ in 0..200 + 20 * self.segments {
            let mut change = 0.0_f64;
            for (i, around) in self.neighbours.iter().enumerate() {
                let sum = around.iter().fold(Vec3::ZERO, |sum, &node| sum + values[node]);
                let step = (sum / around.len() as f64 - values[rim + i]) * factor;
                values[rim + i] += step;
                change = change.max(step.len());
            }
            if change <= 1e-14 * spread {
                break;
            }
        }
        values.split_off(rim)
    }
}

/// Affine frame of a corner where three profiled strips meet: the rounded corner is the surface
/// `x^r + y^r + z^r = 1` in it, and its three unit points are the sector corners.
struct TripleFrame {
    center: Vec3,
    axes: [Vec3; 3],
    /// The profile that all three rails follow.
    profile: Vec<[f64; 2]>,
    shape: f64,
}

impl TripleFrame {
    /// Recover the frame from the boundary points. Each rail is an affine image of the profile
    /// and so has a centre of its own; the frame uses their mean. Returns `None` for a straight
    /// profile, which has no centre, and if the frame is flat or the centres are far apart.
    fn new(boundary: &[Vec3], segments: usize, shape: f64) -> Option<Self> {
        let profile = sample_superellipse_2d(segments, shape);
        let mid = segments / 2;
        let [u, v] = profile[mid];
        let bulge = 1.0 - u - v;
        if bulge.abs() < 1e-6 {
            return None;
        }
        let corners = [0, 1, 2].map(|k| boundary[k * segments]);
        let centers = [0, 1, 2].map(|k| {
            let on_rail = boundary[k * segments + mid];
            (on_rail - corners[k] * u - corners[(k + 1) % 3] * v) / bulge
        });
        let center = (centers[0] + centers[1] + centers[2]) / 3.0;
        let axes = corners.map(|c| c - center);
        let shortest = axes.iter().map(|a| a.len()).fold(f64::INFINITY, f64::min);
        let volume = axes[0].cross(axes[1]).dot(axes[2]).abs();
        let sizes = axes[0].len() * axes[1].len() * axes[2].len();
        let agree = centers.iter().all(|&c| (c - center).len() <= 0.5 * shortest);
        (agree && volume > 1e-3 * sizes).then_some(Self { center, axes, profile, shape })
    }

    /// Interior positions on the surface.
    ///
    /// Every node gets a direction from the centre, relaxed between the directions of the
    /// boundary, and is placed where that ray meets the surface. Seen from the centre, each node
    /// lies among its neighbours inside a triangle, so the net does not fold (Tutte's embedding).
    /// If the three centres differ, the boundary is slightly off the surface; that error is spread
    /// smoothly over the interior.
    fn interior(&self, layout: &PatchLayout, boundary: &[Vec3], segments: usize) -> Vec<Vec3> {
        let local: Vec<Vec3> = (0..boundary.len())
            .map(|i| {
                let (k, [u, v]) = (i / segments, self.profile[i % segments]);
                let mut p = [0.0; 3];
                p[k] = u;
                p[(k + 1) % 3] = v;
                Vec3::from_array(p)
            })
            .collect();
        let error: Vec<Vec3> =
            boundary.iter().zip(&local).map(|(&p, &l)| p - self.to_world(l)).collect();
        let directions: Vec<Vec3> = local.iter().map(|l| l.normalized()).collect();
        layout
            .relax(&directions)
            .into_iter()
            .zip(layout.relax(&error))
            .map(|(direction, shift)| self.to_world(self.project(direction)) + shift)
            .collect()
    }

    fn to_world(&self, p: Vec3) -> Vec3 {
        self.center + self.axes[0] * p.x + self.axes[1] * p.y + self.axes[2] * p.z
    }

    /// Where the ray along `direction`, which has no negative coordinate, meets the surface.
    /// The limits are the centre itself for shape 0 and the outer corner's three planes for 1.
    fn project(&self, direction: Vec3) -> Vec3 {
        let largest = direction.x.max(direction.y).max(direction.z);
        if self.shape <= 0.0 || largest <= 0.0 {
            return Vec3::ZERO;
        }
        let d = direction / largest;
        if self.shape >= 1.0 {
            return d;
        }
        let r = superellipse_exponent(self.shape);
        d / (d.x.powf(r) + d.y.powf(r) + d.z.powf(r)).powf(1.0 / r)
    }
}

/// Ensure polygon `poly` has positive Newell normal alignment with outward reference `n_ref`.
fn orient_poly_outward(poly: &mut SmallVec<[usize; 4]>, verts: &[Vec3], n_ref: Vec3) {
    if poly.len() < 3 || n_ref.len_sq() < 1e-12 {
        return;
    }
    let mut n = Vec3::ZERO;
    for i in 0..poly.len() {
        let a = verts[poly[i]];
        let b = verts[poly[(i + 1) % poly.len()]];
        n.x += (a.y - b.y) * (a.z + b.z);
        n.y += (a.z - b.z) * (a.x + b.x);
        n.z += (a.x - b.x) * (a.y + b.y);
    }
    if n.dot(n_ref) < 0.0 {
        poly.reverse();
    }
}

fn tag_planar_bevel_surfaces(out: &mut PolyMesh) {
    let tol = (out.aabb().size().len() * 1e-5).max(1e-7);
    for fi in 0..out.faces.len() {
        if out.faces[fi].surface.is_some() || out.faces[fi].verts.len() < 3 {
            continue;
        }
        let fnrm = out.face_normal(fi);
        if fnrm.len_sq() < 0.5 {
            continue;
        }
        let p0 = out.verts[out.faces[fi].verts[0]];
        let is_planar = out.faces[fi]
            .verts
            .iter()
            .all(|&vi| (out.verts[vi] - p0).dot(fnrm).abs() <= tol);
        if is_planar {
            let sid = out.add_surface(AnalyticSurface::plane(p0, fnrm));
            out.faces[fi].surface = Some(SurfaceRef::new(sid, true));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_lies_on_its_curve_and_is_symmetric() {
        for shape in [1e-6, 0.05, 0.125, 0.2, 0.25, 0.3, 0.5, 0.6, 0.9, 0.999] {
            for segments in 1..=13 {
                let points = sample_superellipse_2d(segments, shape);
                assert_eq!(points.len(), segments + 1);
                assert_eq!((points[0], points[segments]), ([1.0, 0.0], [0.0, 1.0]));
                let r = superellipse_exponent(shape);
                for (i, &[x, y]) in points.iter().enumerate() {
                    assert_eq!([y, x], points[segments - i]);
                    let error = (x.powf(r) + y.powf(r) - 1.0).abs();
                    assert!(error < 1e-12 * r.max(1.0), "shape {shape}, sample {i}: {error}");
                }
                assert!(points.windows(2).all(|w| w[0][0] >= w[1][0] && w[0][1] <= w[1][1]));
            }
        }
    }

    #[test]
    fn profile_special_cases() {
        let close = |a: [f64; 2], b: [f64; 2]| {
            (a[0] - b[0]).abs() < 1e-12 && (a[1] - b[1]).abs() < 1e-12
        };
        for i in 0..=5 {
            let angle = PI / 10.0 * i as f64;
            assert!(close(sample_superellipse_2d(5, 0.5)[i], [angle.cos(), angle.sin()]));
            let t = i as f64 / 5.0;
            assert!(close(sample_superellipse_2d(5, 0.25)[i], [1.0 - t, t]));
        }
        assert_eq!(sample_superellipse_2d(4, 0.0)[2], [0.0, 0.0]);
        assert_eq!(sample_superellipse_2d(4, 1.0)[2], [1.0, 1.0]);
        assert!((superellipse_exponent(0.125) - 2.0 / 3.0).abs() < 1e-15);
    }
}

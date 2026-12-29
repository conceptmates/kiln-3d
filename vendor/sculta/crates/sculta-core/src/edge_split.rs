//! Cuts a closed surface open along chosen edges by duplicating vertices.

use crate::mesh::{edge_key, PolyMesh};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Output of [`split_edge_fans`].
#[derive(Debug, Clone)]
pub struct EdgeFanSplit {
    /// The opened surface, with the same faces in the same order as the input.
    pub mesh: PolyMesh,
    /// For every output vertex, the input vertex it copies.
    pub source_vertices: Vec<usize>,
}

/// One face corner at a vertex: the face, the neighbour its loop comes from and the one it goes to.
#[derive(Clone, Copy)]
struct Corner {
    face: usize,
    from: usize,
    to: usize,
}

/// Cut a closed surface open along `edges`, without moving anything.
///
/// The ring of faces around a vertex is cut at every chosen edge that ends there. If that leaves
/// several groups of faces, the group with the lowest-numbered face keeps the vertex and every
/// other group gets a copy of it. A vertex where only one chosen edge ends stays whole. Copies
/// follow the original vertices, ordered by source vertex and then by the lowest face of the group.
///
/// Naming an edge twice, in either direction, is harmless.
///
/// # Errors
/// Fails if the input is empty, open, inconsistently wound or non-manifold, if an edge does not
/// exist, or if a chosen edge would stay closed at both ends.
pub fn split_edge_fans(mesh: &PolyMesh, edges: &[(usize, usize)]) -> Result<EdgeFanSplit, String> {
    check_closed(mesh)?;
    let mut rings: BTreeMap<usize, Vec<Corner>> = BTreeMap::new();
    let mut chosen: HashSet<(usize, usize)> = HashSet::with_capacity(edges.len());
    for &(u, v) in edges {
        if u == v || u >= mesh.verts.len() || v >= mesh.verts.len() {
            return Err(format!("split edges: ({u}, {v}) is not a valid edge"));
        }
        chosen.insert(edge_key(u, v));
        rings.entry(u).or_default();
        rings.entry(v).or_default();
    }
    let mut edge_faces: HashMap<(usize, usize), Vec<usize>> = HashMap::with_capacity(chosen.len());
    for (face, f) in mesh.faces.iter().enumerate() {
        let n = f.verts.len();
        for (i, v) in f.verts.iter().enumerate() {
            let (from, to) = (f.verts[(i + n - 1) % n], f.verts[(i + 1) % n]);
            if let Some(ring) = rings.get_mut(v) {
                ring.push(Corner { face, from, to });
            }
            let key = edge_key(*v, to);
            if chosen.contains(&key) {
                edge_faces.entry(key).or_default().push(face);
            }
        }
    }
    if let Some((u, v)) = edges
        .iter()
        .find(|&&(u, v)| !edge_faces.contains_key(&edge_key(u, v)))
    {
        return Err(format!(
            "split edges: ({u}, {v}) is not an edge of the mesh"
        ));
    }

    let mut out = mesh.clone();
    out.clear_certs();
    let mut source_vertices: Vec<usize> = (0..mesh.verts.len()).collect();
    for (&v, ring) in &rings {
        for group in groups_around(ring, |w| chosen.contains(&edge_key(v, w)))
            .iter()
            .skip(1)
        {
            let copy = out.add_vert(mesh.verts[v]);
            source_vertices.push(v);
            for &face in group {
                for corner in &mut out.faces[face].verts {
                    if *corner == v {
                        *corner = copy;
                    }
                }
            }
        }
    }

    for &(u, v) in edges {
        // The edge is open if its two faces no longer share both of its ends.
        let ends = |face: usize| {
            let end = |source: usize| {
                let corner = mesh.faces[face].verts.iter().position(|&w| w == source);
                corner.map(|c| out.faces[face].verts[c])
            };
            (end(u), end(v))
        };
        let faces = &edge_faces[&edge_key(u, v)];
        if faces.iter().all(|&f| ends(f) == ends(faces[0])) {
            return Err(format!(
                "split edges: cutting only ({u}, {v}) opens nothing; the cut must continue at one of its ends"
            ));
        }
    }
    Ok(EdgeFanSplit {
        mesh: out,
        source_vertices,
    })
}

/// Fail unless `mesh` is a closed, consistently wound 2-manifold.
fn check_closed(mesh: &PolyMesh) -> Result<(), String> {
    if mesh.faces.is_empty() {
        return Err("split edges: the mesh is empty".into());
    }
    for (fi, f) in mesh.faces.iter().enumerate() {
        let mut corners = f.verts.to_vec();
        corners.sort_unstable();
        corners.dedup();
        if corners.len() < 3 || corners.len() != f.verts.len() {
            return Err(format!("split edges: face {fi} is degenerate"));
        }
        if corners.last().is_some_and(|&v| v >= mesh.verts.len()) {
            return Err(format!(
                "split edges: face {fi} uses a vertex that does not exist"
            ));
        }
    }
    let report = mesh.build_adjacency().surface_report()?;
    if report.boundary_edges + report.inconsistent_edges + report.overused_edges > 0
        || !report.disconnected_fans.is_empty()
    {
        return Err("split edges: the mesh must be a closed, consistently wound manifold".into());
    }
    Ok(())
}

/// Groups of faces left after cutting the closed `ring` at every neighbour for which `is_cut`
/// holds, ordered by their lowest face.
fn groups_around(ring: &[Corner], is_cut: impl Fn(usize) -> bool) -> Vec<Vec<usize>> {
    let entering: HashMap<usize, Corner> = ring.iter().map(|c| (c.from, *c)).collect();
    // Start just after a cut, so that no group wraps around the end of the walk.
    let Some(start) = ring.iter().find(|c| is_cut(c.from)) else {
        return Vec::new();
    };
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut at = *start;
    for _ in 0..ring.len() {
        match groups.last_mut() {
            Some(group) if !is_cut(at.from) => group.push(at.face),
            _ => groups.push(vec![at.face]),
        }
        at = entering[&at.to];
    }
    groups.sort_by_key(|g| g.iter().copied().min());
    groups
}

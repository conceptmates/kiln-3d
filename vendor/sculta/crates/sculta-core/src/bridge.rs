//! Joins two closed vertex loops of one mesh with a band of quads.

use crate::boolean::{check_self_intersections, OverlapCheck};
use crate::invariants::MeshInvariants;
use crate::mesh::{DirectedFaceIndex, PolyMesh, SmoothSpan};
use smallvec::smallvec;
use std::collections::HashMap;

/// Work budget for the self-intersection check of a bridged mesh. A result that the check cannot
/// clear within it is refused.
const OVERLAP_BUDGET: u64 = 40_000_000;

/// Output of [`bridge_loops`].
#[derive(Debug, Clone)]
pub struct BridgeResult {
    /// The closed solid: the surviving input faces in order, then one quad per loop edge.
    pub mesh: PolyMesh,
    /// Joined vertex pairs `[first loop, second loop]`, in the order of the first loop.
    pub rails: Vec<[usize; 2]>,
}

/// Directed edge -> the face that runs along it, and the corner where the edge starts.
type EdgeOwners = HashMap<(usize, usize), (usize, usize)>;

/// Join `loop_a` and `loop_b` with a band of quads and return the resulting closed solid.
///
/// Each loop lists its vertices once, in the direction of the face that fills it, or would fill
/// it if the loop is the rim of a hole. Faces that fill the loops are removed. The loops face each
/// other and so run in opposite senses: entry `i` of `loop_a` joins entry `(twist - i) mod n` of
/// `loop_b`.
///
/// A new quad takes the material of the face next to it on `loop_a`. It takes UVs and colours
/// from the faces on both its sides when both have them.
///
/// # Errors
/// Fails if the loops are malformed, if only one of them is filled, if the surface around them is
/// open or wound the wrong way, or if the result is not a valid solid proven free of
/// self-intersection.
pub fn bridge_loops(
    mesh: &PolyMesh,
    loop_a: &[usize],
    loop_b: &[usize],
    twist: usize,
    op_id: u32,
) -> Result<BridgeResult, String> {
    check_loops(mesh, loop_a, loop_b)?;
    let n = loop_a.len();
    let rails: Vec<[usize; 2]> = (0..n)
        .map(|i| [loop_a[i], loop_b[(twist % n + n - i) % n]])
        .collect();

    let mut fillings = DirectedFaceIndex::new(mesh.faces.iter().map(|f| f.verts.as_slice()));
    let caps = match (fillings.take(loop_a), fillings.take(loop_b)) {
        (Some((a, _)), Some((b, _))) => Some([a, b]),
        (None, None) => None,
        (Some(_), None) => {
            return Err("bridge: the first loop is filled by a face but the second is not".into())
        }
        (None, Some(_)) => {
            return Err("bridge: the second loop is filled by a face but the first is not".into())
        }
    };
    let survives = |fi: usize| caps.is_none_or(|c| !c.contains(&fi));
    let owners = edge_owners(mesh, survives)?;

    let mut out = mesh.clone();
    out.clear_certs();
    out.faces.clear();
    // The input face whose smoothing policy each output face follows.
    let mut policy_from = Vec::with_capacity(mesh.faces.len() + n);
    for (fi, face) in mesh.faces.iter().enumerate() {
        if survives(fi) {
            out.faces.push(face.clone());
            policy_from.push(fi);
        }
    }

    for i in 0..n {
        let ([a0, b0], [a1, b1]) = (rails[i], rails[(i + 1) % n]);
        let (fa, ca) = facing_owner(&owners, a0, a1)?;
        let (fb, cb) = facing_owner(&owners, b1, b0)?;
        let quad = out.add_face(smallvec![a0, a1, b1, b0], op_id, Some("bridge"));
        let (side_a, side_b) = (&mesh.faces[fa], &mesh.faces[fb]);
        // Each neighbour runs along the shared edge the other way: `fa` from a1 to a0, `fb` from
        // b0 to b1.
        let (ca_end, cb_end) = ((ca + 1) % side_a.verts.len(), (cb + 1) % side_b.verts.len());
        let new_face = &mut out.faces[quad];
        new_face.mat_id = side_a.mat_id;
        if !side_a.uvs.is_empty() && !side_b.uvs.is_empty() {
            let (ua, ub) = (&side_a.uvs, &side_b.uvs);
            new_face.uvs = vec![ua[ca_end], ua[ca], ub[cb_end], ub[cb]];
        }
        if !side_a.colors.is_empty() && !side_b.colors.is_empty() {
            let (pa, pb) = (&side_a.colors, &side_b.colors);
            new_face.colors = vec![pa[ca_end], pa[ca], pb[cb_end], pb[cb]];
        }
        policy_from.push(fa);
    }
    if !mesh.smooth_spans().is_empty() {
        out.set_smooth_spans(spans_from(mesh, &policy_from));
    }

    if !MeshInvariants::compute(&out).is_valid_solid() {
        return Err("bridge: the result is not a closed, valid solid".into());
    }
    match check_self_intersections(&out, OVERLAP_BUDGET) {
        OverlapCheck::Clear => Ok(BridgeResult { mesh: out, rails }),
        OverlapCheck::Overlap => {
            Err("bridge: the band would pass through the solid or itself; try another twist".into())
        }
        OverlapCheck::Unverified => {
            Err("bridge: the mesh is too complex to prove free of self-intersection".into())
        }
    }
}

/// Validate the loops, and the corner data of every face.
fn check_loops(mesh: &PolyMesh, loop_a: &[usize], loop_b: &[usize]) -> Result<(), String> {
    if loop_a.len() != loop_b.len() {
        return Err(format!(
            "bridge: the loops have {} and {} vertices; they must have the same number",
            loop_a.len(),
            loop_b.len()
        ));
    }
    if loop_a.len() < 3 {
        return Err("bridge: a loop needs at least 3 vertices".into());
    }
    let mut on_loop = vec![false; mesh.verts.len()];
    for &v in loop_a.iter().chain(loop_b) {
        match on_loop.get_mut(v) {
            None => return Err(format!("bridge: vertex {v} does not exist")),
            Some(true) => return Err(format!("bridge: vertex {v} occurs twice in the loops")),
            Some(seen) => *seen = true,
        }
    }
    for (fi, f) in mesh.faces.iter().enumerate() {
        let n = f.verts.len();
        if f.verts.iter().any(|&v| v >= mesh.verts.len()) {
            return Err(format!(
                "bridge: face {fi} uses a vertex that does not exist"
            ));
        }
        let complete = |len: usize| len == 0 || len == n;
        if !complete(f.uvs.len()) || !complete(f.colors.len()) {
            return Err(format!(
                "bridge: face {fi} has UVs or colours on only some corners"
            ));
        }
    }
    Ok(())
}

/// Map every directed edge of the surviving faces to its only user.
fn edge_owners(mesh: &PolyMesh, survives: impl Fn(usize) -> bool) -> Result<EdgeOwners, String> {
    let mut owners = HashMap::new();
    for (fi, f) in mesh
        .faces
        .iter()
        .enumerate()
        .filter(|(fi, _)| survives(*fi))
    {
        for (corner, &from) in f.verts.iter().enumerate() {
            let to = f.verts[(corner + 1) % f.verts.len()];
            if let Some((other, _)) = owners.insert((from, to), (fi, corner)) {
                return Err(format!(
                    "bridge: faces {other} and {fi} both run from vertex {from} to {to}"
                ));
            }
        }
    }
    Ok(owners)
}

/// The surviving face that a new quad running `from -> to` will share this edge with.
fn facing_owner(owners: &EdgeOwners, from: usize, to: usize) -> Result<(usize, usize), String> {
    if owners.contains_key(&(from, to)) {
        return Err(format!(
            "bridge: a face already runs from vertex {from} to {to}; is the loop reversed?"
        ));
    }
    owners
        .get(&(to, from))
        .copied()
        .ok_or_else(|| format!("bridge: no face borders the loop edge from vertex {from} to {to}"))
}

/// Smoothing spans that give output face `i` the policy of input face `policy_from[i]`.
fn spans_from(mesh: &PolyMesh, policy_from: &[usize]) -> Vec<SmoothSpan> {
    let mut spans: Vec<SmoothSpan> = Vec::new();
    for (i, &source) in policy_from.iter().enumerate() {
        let (smooth_angle_deg, weighted_normals) = mesh.face_smooth_policy(source);
        match spans.last_mut() {
            Some(s)
                if SmoothSpan::same_policy(
                    (s.smooth_angle_deg, s.weighted_normals),
                    (smooth_angle_deg, weighted_normals),
                ) =>
            {
                s.face_end = i + 1;
            }
            _ => spans.push(SmoothSpan {
                face_end: i + 1,
                smooth_angle_deg,
                weighted_normals,
            }),
        }
    }
    spans
}

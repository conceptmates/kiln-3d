//! Guide curves for strands (`strands ... guides=bob.hair`), in the HAIR file format of Cem Yuksel's hair models:
//! 128 bytes of head (`HAIR`, curves, points, which lists follow, pieces a curve), then the lists.
use crate::glb::Assets;
use crate::mask::Mask;
use kiln_ir::strands::{Guides, Strands};

const HEAD: usize = 128;

/// The curves of a `.hair` file. Thickness and colour in it are not read: `width=` and `mat=` say them.
///
/// ```
/// let mut g = kiln_ir::strands::Guides::default();
/// g.push(&[[0.0; 3], [0.0, 0.0, 0.1], [0.0, 0.1, 0.1]]);
/// g.push(&[[1.0, 0.0, 0.0], [1.0, 0.0, 0.2]]);
/// let b = kiln_io::hair::encode(&g);
/// assert_eq!(kiln_io::hair::decode(&b).unwrap(), g);
/// assert!(kiln_io::hair::decode(&b[..150]).unwrap_err().contains("ends too early"));
/// ```
pub fn decode(b: &[u8]) -> Result<Guides, String> {
    let word = |at: usize| b.get(at..at + 4).map(|v| u32::from_le_bytes([v[0], v[1], v[2], v[3]]) as usize);
    if !b.starts_with(b"HAIR") || b.len() < HEAD {
        return Err("no HAIR file".into());
    }
    let (n, points, lists, pieces) = (word(4).unwrap_or(0), word(8).unwrap_or(0), word(12).unwrap_or(0), word(16).unwrap_or(0));
    if lists & 2 == 0 {
        return Err("a HAIR file without points".into());
    }
    let short = || "the HAIR file ends too early".to_string();
    let counts = if lists & 1 != 0 { n * 2 } else { 0 };
    let need = points.checked_mul(12).and_then(|p| p.checked_add(HEAD + counts)).ok_or_else(short)?;
    if b.len() < need {
        return Err(short());
    }
    let mut g = Guides::default();
    let mut end = 0usize;
    for i in 0..n {
        let k = if counts > 0 { usize::from(u16::from_le_bytes([b[HEAD + 2 * i], b[HEAD + 2 * i + 1]])) } else { pieces };
        end += k + 1;
        if end > points {
            return Err(short());
        }
        g.ends.push(end as u32);
    }
    let v = |c: &[u8]| f32::from_le_bytes([c[0], c[1], c[2], c[3]]);
    g.points = b[HEAD + counts..need].as_chunks::<12>().0.iter().map(|c| [v(c), v(&c[4..]), v(&c[8..])]).collect();
    if let Some(p) = g.points.iter().flatten().find(|v| !v.is_finite()) {
        return Err(format!("a point of the HAIR file is {p}"));
    }
    Ok(g)
}

/// A `.hair` file with these curves (at most 65,536 points each).
pub fn encode(g: &Guides) -> Vec<u8> {
    let mut b = b"HAIR".to_vec();
    for v in [g.ends.len() as u32, g.points.len() as u32, 3, 0] {
        b.extend(v.to_le_bytes());
    }
    b.resize(HEAD, 0);
    for c in g.curves() {
        b.extend((c.len().saturating_sub(1) as u16).to_le_bytes());
    }
    b.extend(g.points.iter().flatten().flat_map(|v| v.to_le_bytes()));
    b
}

/// `s` ready to grow: with the curves of its `guides=`, and with its `map=`.
pub fn ready(assets: &mut Assets, s: &Strands) -> Result<(Strands, Option<Mask>), String> {
    let map = s.map.as_ref().map(|r| Mask::load(assets, r)).transpose()?;
    let mut s = s.clone();
    if let Some(r) = &s.guides {
        let say = |e: String| format!("guides {r}: {e}");
        let g = crate::mask::bytes(assets, r).and_then(|b| decode(&b)).map_err(say)?;
        if !g.curves().any(|c| c.len() > 1) {
            return Err(say("no curve in it".into()));
        }
        s.comb = Some(g.into());
    }
    Ok((s, map))
}

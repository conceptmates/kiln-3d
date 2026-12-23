//! BVH: a skeleton and its motion.
use crate::model::*;
use crate::{err, Error, Opts, Up};

#[derive(Clone, Copy, PartialEq)]
enum Ch {
    Pos(usize),
    Rot(usize),
}

fn qmul(a: Quat, b: Quat) -> Quat {
    let ([x, y, z, w], [bx, by, bz, bw]) = (a, b);
    [
        w * bx + x * bw + y * bz - z * by,
        w * by - x * bz + y * bw + z * bx,
        w * bz + x * by - y * bx + z * bw,
        w * bw - x * bx - y * by - z * bz,
    ]
}

/// Taller than this in file units and the skeleton is in centimetres.
const CM: f32 = 5.0;

/// Places and turns over time.
type Track = (Vec<(f32, V3)>, Vec<(f32, Quat)>);

pub fn read(b: &[u8], o: &Opts) -> Result<Model, Error> {
    let t = String::from_utf8_lossy(b);
    let mut it = t.split_whitespace();
    let mut m = Model::default();
    let mut chans: Vec<(usize, Vec<Ch>)> = vec![];
    if it.next() != Some("HIERARCHY") {
        return err("not a BVH file (no HIERARCHY)");
    }
    let num = |x: Option<&str>| -> Result<f32, Error> {
        x.and_then(|x| x.parse::<f32>().ok())
            .filter(|x| x.is_finite())
            .ok_or_else(|| Error(format!("a number is needed, not '{}'", x.unwrap_or("the end of the file"))))
    };
    // the open joints; an End Site has no node
    let mut stack: Vec<Option<usize>> = vec![];
    let mut next = None;
    loop {
        let w = it.next().ok_or(Error("cut off: no MOTION".into()))?;
        match w {
            "ROOT" | "JOINT" => {
                let name = it.next().unwrap_or("");
                let mut n = Node::new(name);
                n.parent = stack.last().copied().flatten();
                m.nodes.push(n);
                next = Some(m.nodes.len() - 1);
                if m.nodes.len() > 10_000 {
                    return err("more than 10000 joints");
                }
            }
            "End" => {
                it.next();
                next = None;
            }
            "{" => stack.push(next),
            "}" => {
                stack.pop();
            }
            "OFFSET" => {
                let v = [num(it.next())?, num(it.next())?, num(it.next())?];
                if let Some(Some(j)) = stack.last() {
                    m.nodes[*j].t = v;
                }
            }
            "CHANNELS" => {
                let n = num(it.next())? as usize;
                let mut c = vec![];
                for _ in 0..n.min(9) {
                    let w = it.next().unwrap_or("");
                    let axis = match w.get(..1) {
                        Some("X" | "x") => 0,
                        Some("Y" | "y") => 1,
                        Some("Z" | "z") => 2,
                        _ => return err(format!("unknown channel {w}")),
                    };
                    c.push(if w[1..].eq_ignore_ascii_case("position") { Ch::Pos(axis) } else { Ch::Rot(axis) });
                }
                if let Some(Some(j)) = stack.last() {
                    chans.push((*j, c));
                }
            }
            "MOTION" => break,
            _ => {}
        }
    }
    if m.nodes.is_empty() {
        return err("no joints in it");
    }
    let (mut frames, mut dt) = (0usize, 1.0 / 30.0);
    // `Frames: N`, `Frame Time: s`
    for _ in 0..2 {
        match it.next() {
            Some("Frames:") => frames = num(it.next())? as usize,
            Some("Frame") => {
                it.next();
                dt = num(it.next())?;
            }
            w => return err(format!("MOTION: '{}' instead of Frames: and Frame Time:", w.unwrap_or(""))),
        }
    }
    let per: usize = chans.iter().map(|c| c.1.len()).sum();
    if frames.saturating_mul(per) > t.len() {
        return err(format!("cut off: {frames} frames of {per} numbers do not fit in the file"));
    }
    if dt <= 0.0 {
        return err("Frame Time must be above 0");
    }
    let tall = {
        let w: Vec<V3> = (0..m.nodes.len()).map(|i| m.world(i)).map(|w| std::array::from_fn(|k| w[k][3] as f32)).collect();
        crate::mesh::longest(&w)
    };
    let scale = match o.scale {
        Some(s) => s as f32,
        None if tall > CM => 0.01,
        None => 1.0,
    };
    for n in &mut m.nodes {
        n.t = n.t.map(|x| x * scale);
    }
    let mut keys: Vec<Track> = vec![Default::default(); chans.len()];
    for f in 0..frames {
        let at = f as f32 * dt;
        for ((j, c), k) in chans.iter().zip(&mut keys) {
            let mut p = m.nodes[*j].t;
            let (mut q, mut moved) = ([0.0, 0.0, 0.0, 1.0], false);
            for c in c {
                let x = num(it.next())?;
                match c {
                    Ch::Pos(a) => {
                        p[*a] = x * scale;
                        moved = true;
                    }
                    Ch::Rot(a) => {
                        let (s, w) = (x.to_radians() / 2.0).sin_cos();
                        let mut r = [0.0, 0.0, 0.0, w];
                        r[*a] = s;
                        q = qmul(q, r);
                    }
                }
            }
            // the short way round, so a key in between does not spin
            if k.1.last().is_some_and(|l| (0..4).map(|i| l.1[i] * q[i]).sum::<f32>() < 0.0) {
                q = q.map(|x| -x);
            }
            k.1.push((at, q));
            if moved {
                k.0.push((at, p));
            }
        }
    }
    let mut c = Clip { name: o.name.clone(), tracks: vec![] };
    for ((j, _), (p, q)) in chans.iter().zip(keys) {
        c.tracks.push((*j, Keys::Turn(q)));
        c.tracks.push((*j, Keys::Move(p)));
    }
    c.tracks.retain(|t| !matches!(&t.1, Keys::Move(v) if v.is_empty()) && !matches!(&t.1, Keys::Turn(v) if v.is_empty()));
    m.clips.push(c);
    if o.up == Some(Up::Z) {
        // stand it up with a node above the root
        let mut n = Node::new("up");
        n.r = [-std::f32::consts::FRAC_1_SQRT_2, 0.0, 0.0, std::f32::consts::FRAC_1_SQRT_2];
        m.nodes.push(n);
        let up = m.nodes.len() - 1;
        for i in 0..up {
            if m.nodes[i].parent.is_none() {
                m.nodes[i].parent = Some(up);
            }
        }
    }
    Ok(m)
}

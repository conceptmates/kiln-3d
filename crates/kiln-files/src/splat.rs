//! Gaussian splats: photo scans made of millions of soft, coloured, see-through points. The `.ply` that training tools
//! write and `.spz` (versions 1 to 4) are read here. Kiln keeps them inside its `.glb`: the mesh is a see-through box
//! around the scan, so everything that asks for a size or a place works as for any mesh, and the splats lie in a buffer
//! view that the mesh's `extras.kiln_splats` names.
use crate::model::*;
use crate::{err, Error, Opts, Up};
use std::io::Read;

/// More splats are refused.
pub const MAX_SPLATS: usize = 40_000_000;
/// Bytes of one splat without its view-dependent colour: place 12, turn 8, size 6, colour 6, opacity 2.
const HEAD: usize = 34;
/// Value of the first spherical harmonic.
const C0: f32 = 0.282_094_8;
/// Steps per unit of the kept view-dependent coefficients.
const SH_STEPS: f32 = 96.0;

/// Splats in the space of a glTF mesh (y up, z to the viewer), packed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Splats {
    /// 0 to 3: how much of the colour changes with the direction of view.
    pub degree: u32,
    data: Vec<u8>,
}

/// One splat. `rot` is x, y, z, w; `size` the standard deviation along the turned axes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Splat {
    pub pos: V3,
    pub rot: Quat,
    pub size: V3,
    /// As trained: display values (sRGB), not linear ones; may leave 0 to 1.
    pub rgb: V3,
    pub alpha: f32,
}

fn sh_len(degree: u32) -> usize {
    3 * ((degree as usize + 1).pow(2) - 1)
}

fn u16s<const N: usize>(b: &[u8]) -> [u16; N] {
    std::array::from_fn(|i| u16::from_le_bytes([b[2 * i], b[2 * i + 1]]))
}

impl Splats {
    fn stride(&self) -> usize {
        HEAD + sh_len(self.degree)
    }

    pub fn len(&self) -> usize {
        self.data.len() / self.stride()
    }

    pub fn is_empty(&self) -> bool {
        self.data.is_empty()
    }

    /// Splat `i` without what changes with the view.
    pub fn get(&self, i: usize) -> Splat {
        let b = &self.data[i * self.stride()..];
        let f = |k: usize| f32::from_le_bytes([b[k], b[k + 1], b[k + 2], b[k + 3]]);
        Splat {
            pos: [f(0), f(4), f(8)],
            rot: u16s::<4>(&b[12..]).map(|x| f32::from(x as i16) / 32767.0),
            size: u16s::<3>(&b[20..]).map(|x| (f32::from(x) / 65535.0 * 24.0 - 16.0).exp()),
            rgb: u16s::<3>(&b[26..]).map(|x| f32::from(x) / 65535.0 * 4.0 - 1.0),
            alpha: f32::from(u16s::<1>(&b[32..])[0]) / 65535.0,
        }
    }

    /// What the colour of splat `i` gains, seen along the unit direction `d` (from the camera, in the splats' space).
    pub fn view_rgb(&self, i: usize, d: V3) -> V3 {
        let at = i * self.stride() + HEAD;
        let c = &self.data[at..at + sh_len(self.degree)];
        let mut out = [0.0f32; 3];
        for (k, w) in sh(d).iter().enumerate().take(c.len() / 3) {
            for (o, q) in out.iter_mut().zip(&c[3 * k..]) {
                *o += w * f32::from(*q as i8);
            }
        }
        out.map(|v| v / SH_STEPS)
    }

    fn push(&mut self, s: &Splat, rest: &[f32]) {
        let n = s.rot.iter().map(|x| x * x).sum::<f32>().sqrt();
        let q = if n > 1e-9 { s.rot.map(|x| x / n) } else { [0.0, 0.0, 0.0, 1.0] };
        let d = &mut self.data;
        d.extend(s.pos.iter().flat_map(|x| x.to_le_bytes()));
        d.extend(q.iter().flat_map(|x| ((x * 32767.0).round() as i16).to_le_bytes()));
        let step = |v: f32| ((v.clamp(0.0, 1.0) * 65535.0).round() as u16).to_le_bytes();
        d.extend(s.size.iter().flat_map(|x| step((x.max(1e-12).ln() + 16.0) / 24.0)));
        d.extend(s.rgb.iter().flat_map(|x| step((x + 1.0) / 4.0)));
        d.extend(step(s.alpha));
        d.extend(rest.iter().map(|x| (x * SH_STEPS).round().clamp(-127.0, 127.0) as i8 as u8));
    }

    /// The box most splats are in: a scan throws a few of them far away, and a camera that frames those shows nothing.
    pub fn bounds(&self) -> (V3, V3) {
        let n = self.len();
        let step = (n / 200_000).max(1);
        let at = |a: usize| {
            let mut v: Vec<f32> = (0..n).step_by(step).map(|i| self.get(i).pos[a]).collect();
            v.sort_by(f32::total_cmp);
            let cut = v.len() / 100;
            let (lo, hi) = (v[cut], v[v.len() - 1 - cut]);
            let more = ((hi - lo) * 0.02).max(1e-4);
            (lo - more, hi + more)
        };
        let [x, y, z] = [at(0), at(1), at(2)];
        ([x.0, y.0, z.0], [x.1, y.1, z.1])
    }

    pub(crate) fn bytes(&self) -> &[u8] {
        &self.data
    }

    /// Splats that look the same from every side.
    pub fn from_list(s: &[Splat]) -> Splats {
        let mut out = Splats::default();
        s.iter().for_each(|s| out.push(s, &[]));
        out
    }

    /// The packed bytes of a buffer view, with the degree the mesh names.
    pub fn packed(degree: u32, b: &[u8]) -> Option<Splats> {
        let s = Splats { degree, data: b.to_vec() };
        (degree <= 3 && !s.is_empty() && s.data.len().is_multiple_of(s.stride())).then_some(s)
    }
}

/// The 15 view-dependent terms, in the order and with the signs of the training code.
fn sh([x, y, z]: V3) -> [f32; 15] {
    let (xx, yy, zz) = (x * x, y * y, z * z);
    [
        -0.488_602_5 * y,
        0.488_602_5 * z,
        -0.488_602_5 * x,
        1.092_548_4 * x * y,
        -1.092_548_4 * y * z,
        0.315_391_57 * (2.0 * zz - xx - yy),
        -1.092_548_4 * x * z,
        0.546_274_2 * (xx - yy),
        -0.590_043_6 * y * (3.0 * xx - yy),
        2.890_611_4 * x * y * z,
        -0.457_045_8 * y * (4.0 * zz - xx - yy),
        0.373_176_34 * z * (2.0 * zz - 3.0 * xx - 3.0 * yy),
        -0.457_045_8 * x * (4.0 * zz - xx - yy),
        1.445_305_7 * z * (xx - yy),
        -0.590_043_6 * x * (xx - 3.0 * yy),
    ]
}

/// Sign of each term when y and z point the other way.
const TURNED: [f32; 15] = [-1., -1., 1., -1., 1., 1., -1., 1., -1., 1., -1., -1., 1., -1., 1.];

/// Collects splats in the space of the file and turns them into ours.
struct Taker {
    out: Splats,
    /// y down, z ahead (the habit of `.ply`): half a turn about x.
    turned: bool,
    scale: f32,
    lost: usize,
    rest: Vec<f32>,
}

impl Taker {
    fn new(n: usize, degree: u32, turned: bool, scale: f32) -> Result<Taker, Error> {
        if n == 0 {
            return err("no splats in it");
        }
        if n > MAX_SPLATS {
            return err(format!("{n} splats are more than the {MAX_SPLATS} Kiln takes"));
        }
        let out = Splats { degree, data: Vec::with_capacity(n * (HEAD + sh_len(degree))) };
        Ok(Taker { out, turned, scale, lost: 0, rest: vec![0.0; sh_len(degree)] })
    }

    /// `rest` holds the terms one after the other, each as red, green, blue.
    fn take(&mut self, mut s: Splat) {
        let ok = s.pos.iter().chain(&s.rot).chain(&s.size).chain(&s.rgb).chain(&self.rest).all(|x| x.is_finite());
        if !ok || s.alpha.is_nan() || s.alpha < 1.0 / 512.0 {
            self.lost += 1;
            return;
        }
        s.pos = s.pos.map(|x| x * self.scale);
        s.size = s.size.map(|x| x * self.scale);
        if self.turned {
            (s.pos[1], s.pos[2]) = (-s.pos[1], -s.pos[2]);
            (s.rot[1], s.rot[2]) = (-s.rot[1], -s.rot[2]);
            for (c, k) in self.rest.as_chunks_mut::<3>().0.iter_mut().zip(TURNED) {
                c.iter_mut().for_each(|v| *v *= k);
            }
        }
        self.out.push(&s, &self.rest);
    }

    fn model(self, o: &Opts) -> Result<Model, Error> {
        if self.out.is_empty() {
            return err("none of its splats can be seen");
        }
        let (lo, hi) = self.out.bounds();
        let mut p = Prim { mat: Some(0), ..Prim::default() };
        for a in 0..3 {
            for side in [lo, hi] {
                let (b, c) = ((a + 1) % 3, (a + 2) % 3);
                let first = p.pos.len() as u32;
                for (u, v) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
                    let mut q = side;
                    q[b] = [lo, hi][u][b];
                    q[c] = [lo, hi][v][c];
                    p.pos.push(q);
                    let mut n = [0.0; 3];
                    n[a] = if side == hi { 1.0 } else { -1.0 };
                    p.nor.push(n);
                }
                let turn = if side == hi { [0, 1, 2, 0, 2, 3] } else { [0, 2, 1, 0, 3, 2] };
                p.idx.extend(turn.map(|i| first + i));
            }
        }
        let name = if o.name.is_empty() { "Scan" } else { &o.name };
        let mut n = Node::new(name);
        n.mesh = Some(0);
        if o.up == Some(Up::Z) {
            let h = std::f32::consts::FRAC_1_SQRT_2;
            n.r = [-h, 0.0, 0.0, h];
        }
        let mut mat = Mat::new(name);
        mat.base = [1.0, 1.0, 1.0, 0.0]; // the box is not seen; Blender does not draw the splats
        let mut notes = vec![];
        if self.lost > 0 {
            notes.push(format!("{} splats that are broken or too faint to see", self.lost));
        }
        Ok(Model {
            nodes: vec![n],
            meshes: vec![Mesh { name: name.into(), prims: vec![p], targets: vec![] }],
            mats: vec![mat],
            splats: Some(self.out),
            notes,
            ..Model::default()
        })
    }
}

/// Rows of numbers by name, as `ply` reads them: `row(i)` fills the values of splat `i`.
pub(crate) fn from_ply(
    names: &[&str],
    n: usize,
    mut row: impl FnMut(&mut [f64]) -> Result<(), Error>,
    o: &Opts,
) -> Result<Model, Error> {
    let at = |k: &str| names.iter().position(|x| *x == k);
    let need = |k: &str| at(k).ok_or_else(|| Error(format!("a Gaussian splat without '{k}'")));
    let three = |a: &str| -> Result<[usize; 3], Error> {
        Ok([need(&format!("{a}_0"))?, need(&format!("{a}_1"))?, need(&format!("{a}_2"))?])
    };
    let xyz = [need("x")?, need("y")?, need("z")?];
    let (size, dc, alpha) = (three("scale")?, three("f_dc")?, need("opacity")?);
    let rot = [need("rot_1")?, need("rot_2")?, need("rot_3")?, need("rot_0")?];
    let all = (0..).map_while(|i| at(&format!("f_rest_{i}"))).collect::<Vec<_>>();
    let have = all.len() / 3; // terms per colour in the file
    let degree = match have {
        0..=2 => 0,
        3..=7 => 1,
        8..=14 => 2,
        _ => 3,
    };
    let mut t = Taker::new(n, degree, o.up.is_none(), o.scale.unwrap_or(1.0) as f32)?;
    let mut v = vec![0f64; names.len()];
    for _ in 0..n {
        row(&mut v)?;
        let g = |i: usize| v[i] as f32;
        for k in 0..sh_len(degree) / 3 {
            for c in 0..3 {
                t.rest[3 * k + c] = g(all[c * have + k]);
            }
        }
        t.take(Splat {
            pos: xyz.map(g),
            rot: rot.map(g),
            size: size.map(|i| g(i).exp()),
            rgb: dc.map(|i| 0.5 + C0 * g(i)),
            alpha: 1.0 / (1.0 + (-g(alpha)).exp()),
        });
    }
    t.model(o)
}

/// The arrays of an `.spz` file, one after the other.
struct Spz<'a> {
    pos: &'a [u8],
    alpha: &'a [u8],
    rgb: &'a [u8],
    size: &'a [u8],
    rot: &'a [u8],
    sh: &'a [u8],
}

fn cut<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8], Error> {
    let (a, rest) = b.split_at_checked(n).ok_or(Error("cut off: the file is shorter than it says".into()))?;
    *b = rest;
    Ok(a)
}

/// Read `.spz`: versions 1 to 3 are one gzip stream, version 4 has one zstd frame per array.
pub(crate) fn from_spz(b: &[u8], o: &Opts) -> Result<Model, Error> {
    let plain;
    let four = b.starts_with(b"NGSP");
    let b = if four {
        b
    } else if b.starts_with(&[0x1f, 0x8b]) {
        let mut v = vec![];
        let most = 16 + MAX_SPLATS as u64 * 96; // no zip bomb: more than the largest file we take is cut off
        let r = flate2::read::MultiGzDecoder::new(b).take(most).read_to_end(&mut v);
        r.map_err(|e| Error(format!("broken gzip data: {e}")))?;
        plain = v;
        &plain[..]
    } else {
        return err("not an SPZ file");
    };
    if b.len() < if four { 20 } else { 16 } || !b.starts_with(b"NGSP") {
        return err("not an SPZ file");
    }
    let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize;
    let (version, n, deg, bits) = (word(4), word(8), u32::from(b[12]), i32::from(b[13]));
    if !(1..=4).contains(&version) || four != (version == 4) || deg > 4 || bits > 23 {
        return err(format!("SPZ version {version}, degree {deg}: Kiln reads versions 1 to 4, up to degree 4"));
    }
    if n > MAX_SPLATS {
        return err(format!("{n} splats are more than the {MAX_SPLATS} Kiln takes"));
    }
    let per = [if version == 1 { 6 } else { 9 }, 1, 3, 3, if version < 3 { 3 } else { 4 }, sh_len(deg)];
    let mut held: Vec<Vec<u8>> = vec![];
    if four {
        let mut toc = b.get(word(16)..).ok_or(Error("the table of contents is outside of the file".into()))?;
        let sizes = (0..usize::from(b[15]))
            .map(|_| {
                let e = cut(&mut toc, 16)?;
                Ok(u64::from_le_bytes(e[..8].try_into().unwrap_or_default()) as usize)
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let mut sizes = sizes.into_iter();
        for k in per {
            let mut v = vec![];
            if k * n > 0 {
                let frame = cut(&mut toc, sizes.next().ok_or(Error("an array is missing".into()))?)?;
                let d = zstd::stream::read::Decoder::with_buffer(frame).map_err(|e| Error(e.to_string()))?;
                let r = d.single_frame().take((k * n) as u64).read_to_end(&mut v);
                r.map_err(|e| Error(format!("broken zstd data: {e}")))?;
            }
            held.push(v);
        }
    }
    let mut rest = &b[16..];
    let mut part = |i: usize| -> Result<&[u8], Error> {
        match held.get(i) {
            Some(v) if v.len() == per[i] * n => Ok(&v[..]),
            Some(_) => err("cut off: an array is shorter than it should be"),
            None => cut(&mut rest, per[i] * n),
        }
    };
    let s = Spz { pos: part(0)?, alpha: part(1)?, rgb: part(2)?, size: part(3)?, rot: part(4)?, sh: part(5)? };
    let degree = deg.min(3);
    let mut t = Taker::new(n, degree, false, o.scale.unwrap_or(1.0) as f32)?;
    for i in 0..n {
        let pos = std::array::from_fn(|a| {
            if version == 1 {
                let p = &s.pos[6 * i + 2 * a..];
                return half(u16::from_le_bytes([p[0], p[1]]));
            }
            let p = &s.pos[9 * i + 3 * a..];
            (i32::from_le_bytes([0, p[0], p[1], p[2]]) >> 8) as f32 / (1u32 << bits) as f32
        });
        let q = &s.rot[per[4] * i..];
        let rot = if version < 3 {
            let v: V3 = std::array::from_fn(|a| f32::from(q[a]) / 127.5 - 1.0);
            [v[0], v[1], v[2], (1.0 - v.iter().map(|x| x * x).sum::<f32>()).max(0.0).sqrt()]
        } else {
            smallest_three(u32::from_le_bytes([q[0], q[1], q[2], q[3]]))
        };
        for (r, b) in t.rest.iter_mut().zip(&s.sh[per[5] * i..]) {
            *r = (f32::from(*b) - 128.0) / 128.0;
        }
        t.take(Splat {
            pos,
            rot,
            size: std::array::from_fn(|a| (f32::from(s.size[3 * i + a]) / 16.0 - 10.0).exp()),
            rgb: std::array::from_fn(|a| 0.5 + C0 * (f32::from(s.rgb[3 * i + a]) / 255.0 - 0.5) / 0.15),
            alpha: f32::from(s.alpha[i]) / 255.0,
        });
    }
    t.model(o)
}

/// A turn as three numbers of 10 bits and the place of the fourth, the largest one.
fn smallest_three(v: u32) -> Quat {
    let big = (v >> 30) as usize;
    let mut q = [0.0f32; 4];
    let mut left = 1.0;
    let others = (0..4).filter(|i| *i != big);
    for (k, i) in others.enumerate() {
        let f = v >> (20 - 10 * k) & 1023;
        let m = (f & 511) as f32 / 511.0 * std::f32::consts::FRAC_1_SQRT_2;
        q[i] = if f & 512 != 0 { -m } else { m };
        left -= m * m;
    }
    q[big] = left.max(0.0).sqrt();
    q
}

/// A 16-bit float.
fn half(h: u16) -> f32 {
    let (sign, e, m) = (if h >> 15 == 1 { -1.0 } else { 1.0 }, i32::from(h >> 10 & 31), f32::from(h & 1023) / 1024.0);
    sign * match e {
        0 => m * 2f32.powi(-14),
        31 => f32::INFINITY,
        _ => (1.0 + m) * 2f32.powi(e - 15),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: &[f32], b: &[f32], by: f32) {
        assert!(a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() <= by), "{a:?} {b:?}");
    }

    /// Two splats with one view-dependent degree, as a training tool writes them.
    fn ply(rot: [f32; 4]) -> Vec<u8> {
        let mut names: Vec<String> = ["x", "y", "z", "nx", "ny", "nz", "f_dc_0", "f_dc_1", "f_dc_2"].map(String::from).into();
        names.extend((0..9).map(|i| format!("f_rest_{i}")));
        names.extend(["opacity", "scale_0", "scale_1", "scale_2", "rot_0", "rot_1", "rot_2", "rot_3"].map(String::from));
        let mut b = b"ply\nformat binary_little_endian 1.0\nelement vertex 2\n".to_vec();
        names.iter().for_each(|n| b.extend(format!("property float {n}\n").bytes()));
        b.extend(b"end_header\n");
        for k in [0.0f32, 1.0] {
            let mut v = vec![1.0 + k, 2.0, 3.0, 0.0, 0.0, 0.0, 1.0, 0.0, -1.0];
            v.extend([0.1, 0.2, 0.3, 0.0, 0.0, 0.0, -0.1, 0.5, 0.0]); // red: y, z, x; green; blue
            v.extend([2.0, -2.0, -3.0, -4.0]);
            v.extend(rot);
            b.extend(v.iter().flat_map(|x: &f32| x.to_le_bytes()));
        }
        b
    }

    #[test]
    fn a_trained_ply_stands_upright_and_keeps_its_colours() {
        let m = crate::parse("ply", &ply([0.8, 0.0, 0.6, 0.0]), &Opts::default()).unwrap();
        let s = m.splats.as_ref().unwrap();
        assert_eq!((s.len(), s.degree), (2, 1));
        let g = s.get(0);
        near(&g.pos, &[1.0, -2.0, -3.0], 1e-6); // the file's y points down
        near(&g.rot, &[0.0, -0.6, 0.0, 0.8], 1e-4);
        near(&g.size, &[(-2f32).exp(), (-3f32).exp(), (-4f32).exp()], 1e-4);
        near(&g.rgb, &[0.5 + C0, 0.5, 0.5 - C0], 1e-4);
        near(&[g.alpha], &[0.880_797], 1e-4);
        // the same look from the same side: along the file's (0, .6, .8) is along our (0, -.6, -.8)
        let k = 0.488_602_5;
        let want = [k * (-0.1 * 0.6 + 0.2 * 0.8), 0.0, k * (0.1 * 0.6 + 0.5 * 0.8)];
        near(&s.view_rgb(0, [0.0, -0.6, -0.8]), &want, 0.01);
        // in the .glb
        assert_eq!(Splats::packed(1, s.bytes()).as_ref(), Some(s));
        assert!(m.glb().windows(s.bytes().len()).any(|w| w == s.bytes()));
        assert_eq!(m.triangles(), 12);
        // y up as it stands in the file, twice as large
        let m = crate::parse("ply", &ply([1.0, 0.0, 0.0, 0.0]), &Opts { up: Some(Up::Y), scale: Some(2.0), ..Opts::default() });
        near(&m.unwrap().splats.unwrap().get(1).pos, &[4.0, 4.0, 6.0], 1e-6);
    }

    /// The arrays of an SPZ file with one splat, and with the turn of its version.
    fn arrays(rot: &[u8]) -> [Vec<u8>; 6] {
        let fixed = |x: f32| ((x * 4096.0) as i32).to_le_bytes()[..3].to_vec();
        let pos = [1.5, -2.0, 0.25].into_iter().flat_map(fixed).collect();
        [pos, vec![255], vec![255, 128, 0], vec![128, 160, 96], rot.to_vec(), vec![128, 192, 64, 128, 128, 128, 128, 128, 128]]
    }

    fn head(version: u32, n: u32, more: u8) -> Vec<u8> {
        let mut b = b"NGSP".to_vec();
        b.extend(version.to_le_bytes());
        b.extend(n.to_le_bytes());
        b.extend([1, 12, 0, more]);
        b
    }

    #[test]
    fn every_spz_version_reads_the_same() {
        // half a right angle about z
        let (si, c) = std::f32::consts::FRAC_PI_8.sin_cos();
        let m = (si * std::f32::consts::SQRT_2 * 511.0).round() as u32;
        let new = (3u32 << 30 | m).to_le_bytes();
        let old = [127, 127, (127.5 * si + 127.5).round() as u8];
        let mut files = vec![];
        for (v, rot) in [(2, &old[..]), (3, &new[..])] {
            let mut b = head(v, 1, 0);
            arrays(rot).iter().for_each(|a| b.extend(a));
            let mut z = flate2::read::GzEncoder::new(&b[..], flate2::Compression::fast());
            let mut out = vec![];
            z.read_to_end(&mut out).unwrap();
            files.push(out);
        }
        let frames = arrays(&new).map(|a| zstd::encode_all(&a[..], 3).unwrap());
        let mut b = head(4, 1, 6);
        b.extend(32u32.to_le_bytes());
        b.extend([0; 12]);
        for (f, a) in frames.iter().zip(arrays(&new)) {
            b.extend((f.len() as u64).to_le_bytes());
            b.extend((a.len() as u64).to_le_bytes());
        }
        frames.iter().for_each(|f| b.extend(f));
        files.push(b);
        for f in &files {
            let m = crate::parse("spz", f, &Opts::default()).unwrap();
            let s = m.splats.unwrap();
            let g = s.get(0);
            near(&g.pos, &[1.5, -2.0, 0.25], 1e-6);
            near(&g.rot, &[0.0, 0.0, si, c], 0.01);
            near(&g.size, &[(-2f32).exp(), 1.0, (-4f32).exp()], 1e-3);
            near(&[g.alpha], &[1.0], 1e-4);
            near(&g.rgb[..1], &[0.5 + C0 * 0.5 / 0.15], 1e-3);
            near(&s.view_rgb(0, [0.0, 1.0, 0.0]), &[0.0, -0.488_602_5 * 0.5, 0.488_602_5 * 0.5], 0.01);
        }
        // cut off anywhere it is an error, never a panic
        for f in &files {
            for n in 0..f.len() {
                assert!(crate::parse("spz", &f[..n], &Opts::default()).is_err(), "{n}");
            }
        }
    }

    #[test]
    fn the_box_leaves_out_what_flew_away() {
        let mut t = Taker::new(1000, 0, false, 1.0).unwrap();
        for i in 0..1000 {
            let x = if i % 200 == 0 { 5000.0 } else { (i % 10) as f32 };
            t.take(Splat { pos: [x, 0.0, 1.0], rot: [0.0, 0.0, 0.0, 1.0], size: [0.1; 3], rgb: [0.5; 3], alpha: 1.0 });
        }
        t.take(Splat { pos: [f32::NAN, 0.0, 0.0], alpha: 1.0, ..Splat::default() });
        assert_eq!(t.lost, 1);
        let (lo, hi) = t.out.bounds();
        assert!(lo[0] < 0.0 && lo[0] > -1.0 && hi[0] > 9.0 && hi[0] < 10.0, "{lo:?} {hi:?}");
    }
}

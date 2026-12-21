// SPDX-FileCopyrightText: 2011-2026 Blender Authors
// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported from Blender 5.3.1: source/blender/blenlib/intern/noise.cc (Jenkins lookup3 hash,
// `hash_float`, `hash_to_float`), source/blender/blenlib/BLI_rand.hh + intern/rand.cc
// (`RandomNumberGenerator`, drand48) and intern/math_rotation_c.cc (`vec_to_quat`).
//! Blender's integer hash and random number generator, bit-exact, so seeds give the same points
//! and random values as Geometry Nodes.

#[inline]
fn rot(x: u32, k: u32) -> u32 {
    x.rotate_left(k)
}

#[inline]
fn mix(a: &mut u32, b: &mut u32, c: &mut u32) {
    *a = a.wrapping_sub(*c);
    *a ^= rot(*c, 4);
    *c = c.wrapping_add(*b);
    *b = b.wrapping_sub(*a);
    *b ^= rot(*a, 6);
    *a = a.wrapping_add(*c);
    *c = c.wrapping_sub(*b);
    *c ^= rot(*b, 8);
    *b = b.wrapping_add(*a);
    *a = a.wrapping_sub(*c);
    *a ^= rot(*c, 16);
    *c = c.wrapping_add(*b);
    *b = b.wrapping_sub(*a);
    *b ^= rot(*a, 19);
    *a = a.wrapping_add(*c);
    *c = c.wrapping_sub(*b);
    *c ^= rot(*b, 4);
    *b = b.wrapping_add(*a);
}

#[inline]
fn fin(a: &mut u32, b: &mut u32, c: &mut u32) {
    *c ^= *b;
    *c = c.wrapping_sub(rot(*b, 14));
    *a ^= *c;
    *a = a.wrapping_sub(rot(*c, 11));
    *b ^= *a;
    *b = b.wrapping_sub(rot(*a, 25));
    *c ^= *b;
    *c = c.wrapping_sub(rot(*b, 16));
    *a ^= *c;
    *a = a.wrapping_sub(rot(*c, 4));
    *b ^= *a;
    *b = b.wrapping_sub(rot(*a, 14));
    *c ^= *b;
    *c = c.wrapping_sub(rot(*b, 24));
}

/// `noise::hash(kx)`.
///
/// ```
/// assert_eq!(kiln_geo::hash::hash1(0), kiln_geo::hash::hash1(0));
/// assert_ne!(kiln_geo::hash::hash1(0), kiln_geo::hash::hash1(1));
/// ```
pub fn hash1(kx: u32) -> u32 {
    let init = 0xdeadbeefu32.wrapping_add(1 << 2).wrapping_add(13);
    let (mut a, mut b, mut c) = (init, init, init);
    a = a.wrapping_add(kx);
    fin(&mut a, &mut b, &mut c);
    c
}

/// `noise::hash(kx, ky)`.
pub fn hash2(kx: u32, ky: u32) -> u32 {
    let init = 0xdeadbeefu32.wrapping_add(2 << 2).wrapping_add(13);
    let (mut a, mut b, mut c) = (init, init, init);
    b = b.wrapping_add(ky);
    a = a.wrapping_add(kx);
    fin(&mut a, &mut b, &mut c);
    c
}

/// `noise::hash(kx, ky, kz)`.
pub fn hash3(kx: u32, ky: u32, kz: u32) -> u32 {
    let init = 0xdeadbeefu32.wrapping_add(3 << 2).wrapping_add(13);
    let (mut a, mut b, mut c) = (init, init, init);
    c = c.wrapping_add(kz);
    b = b.wrapping_add(ky);
    a = a.wrapping_add(kx);
    fin(&mut a, &mut b, &mut c);
    c
}

/// `noise::hash(kx, ky, kz, kw)`.
pub fn hash4(kx: u32, ky: u32, kz: u32, kw: u32) -> u32 {
    let init = 0xdeadbeefu32.wrapping_add(4 << 2).wrapping_add(13);
    let (mut a, mut b, mut c) = (init, init, init);
    a = a.wrapping_add(kx);
    b = b.wrapping_add(ky);
    c = c.wrapping_add(kz);
    mix(&mut a, &mut b, &mut c);
    a = a.wrapping_add(kw);
    fin(&mut a, &mut b, &mut c);
    c
}

/// `noise::hash_float(float3)`: the hash of the bit patterns.
pub fn hash_float3(k: [f32; 3]) -> u32 {
    hash3(k[0].to_bits(), k[1].to_bits(), k[2].to_bits())
}

/// `uint_to_float_01`.
#[inline]
pub fn to_01(k: u32) -> f32 {
    k as f32 / 4294967295u32 as f32
}

/// Blender's `RandomNumberGenerator` (drand48 constants).
#[derive(Clone, Debug)]
pub struct Rng {
    x: u64,
}

impl Rng {
    /// Seeded like `RandomNumberGenerator(seed)`.
    pub fn new(seed: u32) -> Rng {
        Rng {
            x: ((seed as u64) << 16) | 0x330E,
        }
    }
    #[inline]
    fn step(&mut self) {
        self.x = (0x5DEECE66Du64.wrapping_mul(self.x).wrapping_add(0xB)) & 0x0000_FFFF_FFFF_FFFF;
    }
    /// `get_int32`.
    pub fn int32(&mut self) -> i32 {
        self.step();
        (self.x >> 17) as i32
    }
    /// `get_float`: [0, 1).
    pub fn float(&mut self) -> f32 {
        self.int32() as f32 / 2147483648.0
    }
    /// `skip(n)`.
    pub fn skip(&mut self, n: usize) {
        for _ in 0..n {
            self.step();
        }
    }
    /// `round_probabilistic`.
    pub fn round_probabilistic(&mut self, x: f32) -> i32 {
        let f = x - x.floor();
        let up = f > self.float();
        x as i32 + i32::from(up)
    }
    /// `get_barycentric_coordinates`.
    pub fn bary(&mut self) -> [f32; 3] {
        let mut r1 = self.float();
        let mut r2 = self.float();
        if r1 + r2 > 1.0 {
            r1 = 1.0 - r1;
            r2 = 1.0 - r2;
        }
        [r1, r2, 1.0 - r1 - r2]
    }
}

/// Quaternion `[w, x, y, z]` product `a * b` (`mul_qt_qtqt`).
fn qmul(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[0] * b[0] - a[1] * b[1] - a[2] * b[2] - a[3] * b[3],
        a[0] * b[1] + a[1] * b[0] + a[2] * b[3] - a[3] * b[2],
        a[0] * b[2] + a[2] * b[0] + a[3] * b[1] - a[1] * b[3],
        a[0] * b[3] + a[3] * b[0] + a[1] * b[2] - a[2] * b[1],
    ]
}

/// Third column (Z axis) of the rotation matrix of `q` (`quat_to_mat3(...)[2]`).
fn qz(q: [f32; 4]) -> [f32; 3] {
    let (w, x, y, z) = (q[0] as f64, q[1] as f64, q[2] as f64, q[3] as f64);
    [
        (2.0 * (x * z + w * y)) as f32,
        (2.0 * (y * z - w * x)) as f32,
        (1.0 - 2.0 * (x * x + y * y)) as f32,
    ]
}

/// `vec_to_quat(vec, OB_NEGZ, OB_POSY)` normalized: the rotation Distribute Points on Faces
/// outputs for a surface normal. Returns `[w, x, y, z]`.
///
/// ```
/// let q = kiln_geo::hash::normal_to_rotation([0.0, 0.0, 1.0]);
/// assert!((q[0].abs() - 1.0).abs() < 1e-6 || q[0].abs() < 1e-6);
/// ```
pub fn normal_to_rotation(vec: [f32; 3]) -> [f32; 4] {
    let eps = 1e-4f32;
    let len = (vec[0] * vec[0] + vec[1] * vec[1] + vec[2] * vec[2]).sqrt();
    if len == 0.0 {
        return [1.0, 0.0, 0.0, 0.0];
    }
    // axis = OB_NEGZ (5) > 2: tvec = vec, axis z
    let t = vec;
    let mut nor = [-t[1], t[0], 0.0f32];
    if t[0].abs() + t[1].abs() < eps {
        nor[0] = 1.0;
    }
    let co = t[2] / len;
    let nl = (nor[0] * nor[0] + nor[1] * nor[1] + nor[2] * nor[2]).sqrt();
    if nl != 0.0 {
        nor = nor.map(|v| v / nl);
    }
    let ang = co.clamp(-1.0, 1.0).acos();
    let (si, c) = ((0.5 * ang).sin(), (0.5 * ang).cos());
    let mut q = [c, nor[0] * si, nor[1] * si, nor[2] * si];
    // axis (z) != upflag (y)
    let fp = qz(q);
    let angle = -0.5 * (-fp[0]).atan2(-fp[1]);
    let co2 = angle.cos();
    let si2 = angle.sin() / len;
    let q2 = [co2, t[0] * si2, t[1] * si2, t[2] * si2];
    q = qmul(q2, q);
    let l = (q.iter().map(|v| v * v).sum::<f32>()).sqrt();
    if l > 0.0 {
        q = q.map(|v| v / l);
    }
    q
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rng_matches_drand48() {
        // drand48 with seed 0: first x = 0x5DEECE66D * 0x330E + 0xB (mod 2^48)
        let mut r = Rng::new(0);
        let x1: u64 = (0x5DEECE66Du64 * 0x330E + 0xB) & 0xFFFF_FFFF_FFFF;
        assert_eq!(r.int32(), (x1 >> 17) as i32);
        let f = Rng::new(7).float();
        assert!((0.0..1.0).contains(&f));
    }

    #[test]
    fn bary_sums_to_one() {
        let mut r = Rng::new(hash2(3, 0));
        for _ in 0..100 {
            let b = r.bary();
            assert!((b[0] + b[1] + b[2] - 1.0).abs() < 1e-6 && b.iter().all(|v| *v >= -1e-6));
        }
    }
}

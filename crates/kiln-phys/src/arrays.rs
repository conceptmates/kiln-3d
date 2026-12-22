//! The arrays custom particle code works on: one block of 32-bit floats per step, one array per quantity. This layout
//! is public and stable. Plugins (WASM, Python) use it, and any other language Kiln grows can.
//!
//! Component `c` of particle `i` is at `c * cap + i`, where `cap` is how many particles the block has room for and the
//! components are numbered in the order of [`ARRAYS`] (a vector takes three, x y z). After them comes one more, `id`:
//! the particle's birth number as the bits of a `u32`, which never changes and is what per-particle randomness should
//! come from ([`kiln_ir::noise::rand`]). Values are SI units in world space, colours linear.
//!
//! Code runs once per step, before Kiln's own forces, motion and contact. It may write every array but `id`; to remove
//! a particle it sets `life` to 0; to make some it writes them after the last one and says how many there are now.
use crate::particles::{col, Soa};

/// One quantity: name, components, and its first column in [`Soa`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Array {
    pub name: &'static str,
    pub width: usize,
    pub col: usize,
}

const fn a(name: &'static str, width: usize, col: usize) -> Array {
    Array { name, width, col }
}

pub const ARRAYS: [Array; 11] = [
    a("pos", 3, col::POS),
    a("vel", 3, col::VEL),
    // seconds since birth, and at which age it dies
    a("age", 1, col::AGE),
    a("life", 1, col::LIFE),
    // rad/s and rad
    a("spin", 1, col::SPIN),
    a("turn", 1, col::TURN),
    a("size", 1, col::SIZE),
    a("color", 3, col::COLOR),
    a("glow", 1, col::GLOW),
    a("opacity", 1, col::OPACITY),
    // free for the code; 0 at birth
    a("user", 4, col::USER),
];

/// Components of [`ARRAYS`]; `id` is number `WIDTH`.
pub const WIDTH: usize = 20;
const _: () = {
    let (mut i, mut n) = (0, 0);
    while i < ARRAYS.len() {
        n += ARRAYS[i].width;
        i += 1;
    }
    assert!(n == WIDTH);
};

/// The [`Soa`] column of every component, in block order.
pub fn columns() -> impl Iterator<Item = usize> {
    ARRAYS.iter().flat_map(|a| a.col..a.col + a.width)
}

/// Copy the particles into a block of `(WIDTH + 1) * cap` floats (little endian).
pub fn read(soa: &Soa, cap: usize, block: &mut [u8]) {
    let n = soa.len().min(cap);
    let put = |c: usize, block: &mut [u8], v: &mut dyn Iterator<Item = [u8; 4]>| {
        for (o, v) in block[4 * c * cap..][..4 * n]
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(v)
        {
            *o = v;
        }
    };
    for (c, k) in columns().enumerate() {
        put(c, block, &mut soa.f[k].iter().map(|v| v.to_le_bytes()));
    }
    put(WIDTH, block, &mut soa.id.iter().map(|v| v.to_le_bytes()));
}

/// Take back a block holding `n` particles: the living ones first, then new ones, which go to `births`. Values that
/// are not finite numbers are ignored; returns how many.
pub fn write(
    block: &[u8],
    cap: usize,
    n: usize,
    soa: &mut Soa,
    births: &mut Vec<[f32; col::N]>,
) -> usize {
    let old = soa.len();
    let mut bad = 0;
    let get = |c: usize, i: usize| {
        let b = &block[4 * (c * cap + i)..];
        f32::from_le_bytes([b[0], b[1], b[2], b[3]])
    };
    for (c, k) in columns().enumerate() {
        for (i, o) in soa.f[k].iter_mut().enumerate().take(n) {
            let v = get(c, i);
            if v.is_finite() {
                *o = v;
            } else {
                bad += 1;
            }
        }
    }
    for i in old..n {
        let mut r = [0.0f32; col::N];
        for (c, k) in columns().enumerate() {
            let v = get(c, i);
            if v.is_finite() {
                r[k] = v;
            } else {
                bad += 1;
            }
        }
        for a in 0..3 {
            r[col::BIRTH + a] = r[col::POS + a];
        }
        r[col::AGE] = r[col::AGE].max(0.0);
        births.push(r);
    }
    bad
}

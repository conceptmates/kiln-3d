//! Deterministic noise for expressions and particle fields: gradient noise (about -1..1), its sum over octaves, a
//! divergence-free vector field and per-cell white noise. The `_n` forms do `N` points at once; they are written
//! without branches so the compiler turns them into SIMD code (AVX2 when the CPU has it). Every form and width
//! gives the same bits.

/// `N` points: x, y and z lanes.
pub type Lanes<const N: usize> = [[f32; N]; 3];

/// `L` numbers worked on together. The loops over a fixed small `L` are what the compiler turns into SIMD code.
#[derive(Clone, Copy)]
struct F<const L: usize>([f32; L]);
#[derive(Clone, Copy)]
struct U<const L: usize>([u32; L]);

macro_rules! op {
    ($t:ident $n:ident, $tr:ident $f:ident, $a:ident $b:ident $e:expr) => {
        impl<const $n: usize> std::ops::$tr for $t<$n> {
            type Output = Self;
            #[inline(always)]
            fn $f(mut self, o: Self) -> Self {
                for i in 0..$n {
                    let ($a, $b) = (self.0[i], o.0[i]);
                    self.0[i] = $e;
                }
                self
            }
        }
    };
}
op!(F L, Add add, a b a + b);
op!(F L, Sub sub, a b a - b);
op!(F L, Mul mul, a b a * b);
op!(U L, Add add, a b a.wrapping_add(b));
op!(U L, Sub sub, a b a.wrapping_sub(b));
op!(U L, BitXor bitxor, a b a ^ b);
op!(U L, BitAnd bitand, a b a & b);

impl<const L: usize> F<L> {
    #[inline(always)]
    fn all(v: f32) -> Self {
        F([v; L])
    }
}

impl<const L: usize> U<L> {
    #[inline(always)]
    fn all(v: u32) -> Self {
        U([v; L])
    }
    #[inline(always)]
    fn rot(mut self, n: u32) -> Self {
        for v in &mut self.0 {
            *v = v.rotate_left(n);
        }
        self
    }
    /// Values below 2^24.
    #[inline(always)]
    fn float(self) -> F<L> {
        let mut o = F([0.0; L]);
        for i in 0..L {
            o.0[i] = self.0[i] as i32 as f32;
        }
        o
    }
    /// 1 where the value is below `n`, else 0.
    #[inline(always)]
    fn below(self, n: u32) -> F<L> {
        let mut o = F([0.0; L]);
        for i in 0..L {
            o.0[i] = if self.0[i] < n { 1.0 } else { 0.0 };
        }
        o
    }
}

/// Bob Jenkins' final mix, the hash Blender's noise uses.
#[inline(always)]
fn hash_n<const L: usize>(kx: U<L>, ky: U<L>, kz: U<L>) -> U<L> {
    let k = U::all(0xdeadbeefu32.wrapping_add(3 << 2).wrapping_add(13));
    let (mut a, mut b, mut c) = (k + kx, k + ky, k + kz);
    c = (c ^ b) - b.rot(14);
    a = (a ^ c) - c.rot(11);
    b = (b ^ a) - a.rot(25);
    c = (c ^ b) - b.rot(16);
    a = (a ^ c) - c.rot(4);
    b = (b ^ a) - a.rot(14);
    (c ^ b) - b.rot(24)
}

#[inline(always)]
fn hash(kx: u32, ky: u32, kz: u32) -> u32 {
    hash_n(U([kx]), U([ky]), U([kz])).0[0]
}

/// Lattice cell and the place in it. Points further out than 1e9 cells stand still there.
#[inline(always)]
fn cell_n<const L: usize>(p: F<L>) -> (U<L>, F<L>) {
    let (mut c, mut t) = (U([0; L]), F([0.0; L]));
    for l in 0..L {
        let x = p.0[l];
        let x = if x > -1e9 && x < 1e9 { x } else { 0.0 };
        // SAFETY: finite and below 1e9 in size (the line above), so it fits an i32.
        let i = unsafe { x.to_int_unchecked::<i32>() };
        let f = i as f32;
        let down = f > x;
        c.0[l] = (i - down as i32) as u32;
        t.0[l] = x - (i - down as i32) as f32;
    }
    (c, t)
}

#[inline(always)]
fn cell(x: f32) -> (u32, f32) {
    let (c, t) = cell_n(F([x]));
    (c.0[0], t.0[0])
}

/// Gradient noise and its derivative (Perlin 2002 gradients).
#[inline(always)]
fn perlin_l<const L: usize>(p: [F<L>; 3], seed: u32) -> (F<L>, [F<L>; 3]) {
    let ((ix, x), (iy, y), (iz, z)) = (cell_n(p[0]), cell_n(p[1]), cell_n(p[2]));
    let k = F::<L>::all;
    let fade = |t: F<L>| t * t * t * (t * (t * k(6.0) - k(15.0)) + k(10.0));
    let dfade = |t: F<L>| k(30.0) * t * t * (t * (t - k(2.0)) + k(1.0));
    // weight and its slope for the near [0] and far [1] side of the cell
    let side = |t: F<L>| {
        let (w, d) = (fade(t), dfade(t));
        [(k(1.0) - w, k(0.0) - d), (w, d)]
    };
    let (wx, wy, wz) = (side(x), side(y), side(z));
    let (mut v, mut d) = (k(0.0), [k(0.0); 3]);
    for n in 0..8usize {
        let o = [n & 1, n >> 1 & 1, n >> 2];
        let h = hash_n(
            ix + U::all(o[0] as u32),
            iy + U::all(o[1] as u32),
            iz + U::all(o[2] as u32),
        );
        let h = (h ^ U::all(seed)) & U::all(15);
        let (rx, ry, rz) = (x - k(o[0] as f32), y - k(o[1] as f32), z - k(o[2] as f32));
        let su = k(1.0) - k(2.0) * (h & U::all(1)).float();
        let sv = k(1.0) - (h & U::all(2)).float();
        let (ux, vy) = (h.below(8), h.below(4));
        // 12 and 14
        let vx = ((h & U::all(13)) ^ U::all(12)).below(1);
        let gx = ux * su + vx * sv;
        let gy = (k(1.0) - ux) * su + vy * sv;
        let gz = (k(1.0) - vy - vx) * sv;
        let ((ex, sx), (ey, sy), (ez, sz)) = (wx[o[0]], wy[o[1]], wz[o[2]]);
        let n = gx * rx + gy * ry + gz * rz;
        let f = ex * ey * ez;
        v = v + n * f;
        d[0] = d[0] + (gx * f + n * sx * ey * ez);
        d[1] = d[1] + (gy * f + n * ex * sy * ez);
        d[2] = d[2] + (gz * f + n * ex * ey * sz);
    }
    (v, d)
}

#[inline(always)]
fn curl_l<const L: usize>(p: [F<L>; 3]) -> [F<L>; 3] {
    let k = F::<L>::all;
    let at = |x: f32, y: f32, z: f32| [p[0] + k(x), p[1] + k(y), p[2] + k(z)];
    let x = perlin_l(p, 0).1;
    let y = perlin_l(at(31.416, -47.853, 12.793), 5).1;
    let z = perlin_l(at(-23.145, -11.408, -18.531), 10).1;
    let g = k(0.63);
    [(z[1] - y[2]) * g, (x[2] - z[0]) * g, (y[0] - x[1]) * g]
}

/// Lanes worked on together.
const L: usize = 8;

/// `L` points of `p` from `i` on.
#[inline(always)]
fn take<const N: usize>(p: &Lanes<N>, i: usize) -> [F<L>; 3] {
    let mut o = [F([0.0; L]); 3];
    for a in 0..3 {
        o[a].0.copy_from_slice(&p[a][i..i + L]);
    }
    o
}

/// The same code twice: for any CPU, and with AVX2 switched on.
macro_rules! wide {
    ($(#[$doc:meta])* $name:ident, $body:ident, ($($a:ident: $t:ty),*)) => {
        $(#[$doc])*
        pub fn $name<const N: usize>($($a: $t),*) {
            #[cfg(target_arch = "x86_64")]
            {
                #[target_feature(enable = "avx2")]
                fn fast<const N: usize>($($a: $t),*) {
                    $body($($a),*)
                }
                if N >= 8 && std::arch::is_x86_feature_detected!("avx2") {
                    // SAFETY: the CPU has AVX2 (checked on the line above).
                    return unsafe { fast($($a),*) };
                }
            }
            $body($($a),*)
        }
    };
}

#[inline(always)]
fn curl_body<const N: usize>(p: &Lanes<N>, out: &mut Lanes<N>) {
    let whole = N - N % L;
    for i in (0..whole).step_by(L) {
        let c = curl_l(take(p, i));
        for a in 0..3 {
            out[a][i..i + L].copy_from_slice(&c[a].0);
        }
    }
    for i in whole..N {
        let c = curl_l([F([p[0][i]]), F([p[1][i]]), F([p[2][i]])]);
        (0..3).for_each(|a| out[a][i] = c[a].0[0]);
    }
}
wide!(
    /// [`curl`] of `N` points.
    curl_n, curl_body, (p: &Lanes<N>, out: &mut Lanes<N>)
);

#[inline(always)]
fn perlin_body<const N: usize>(p: &Lanes<N>, scale: f32, gain: f32, out: &mut [f32; N]) {
    let whole = N - N % L;
    for i in (0..whole).step_by(L) {
        let q = take(p, i).map(|v| v * F::all(scale));
        let n = perlin_l(q, 0).0;
        for l in 0..L {
            out[i + l] += gain * n.0[l];
        }
    }
    for i in whole..N {
        out[i] += gain * perlin([p[0][i] * scale, p[1][i] * scale, p[2][i] * scale]);
    }
}
wide!(
    /// Adds `gain * perlin(p * scale)` to `out`.
    add_perlin_n, perlin_body, (p: &Lanes<N>, scale: f32, gain: f32, out: &mut [f32; N])
);

/// Gradient noise, about -1..1, 0 at whole numbers.
///
/// ```
/// use kiln_ir::noise::perlin;
/// assert_eq!(perlin([1.0, 2.0, 3.0]), 0.0);
/// assert!(perlin([0.3, 0.7, 0.2]).abs() <= 1.0);
/// ```
pub fn perlin(p: [f32; 3]) -> f32 {
    perlin_l(p.map(|v| F([v])), 0).0 .0[0]
}

/// Sum of `octaves` noises, each at twice the frequency and half the strength, scaled to about -1..1.
pub fn fbm_n<const N: usize>(p: &Lanes<N>, octaves: u32, out: &mut [f32; N]) {
    let (mut a, mut n, mut f) = (1.0, 0.0, 1.0);
    *out = [0.0; N];
    for _ in 0..octaves.clamp(1, 8) {
        add_perlin_n(p, f, a, out);
        n += a;
        a *= 0.5;
        f *= 2.0;
    }
    out.iter_mut().for_each(|v| *v /= n);
}

/// Curl noise: a smooth field without sources or sinks, RMS length about 1. Things carried by it swirl and do not
/// bunch up.
///
/// ```
/// // the divergence is about zero, and many at once give the same bits as one
/// use kiln_ir::noise::{curl, curl_n};
/// let (p, h) = ([0.31f32, 0.77, 0.12], 1e-2);
/// let d: f32 = (0..3).map(|i| {
///     let (mut a, mut b) = (p, p);
///     a[i] += h;
///     b[i] -= h;
///     (curl(a)[i] - curl(b)[i]) / (2.0 * h)
/// }).sum();
/// assert!(d.abs() < 1e-2, "{d}");
/// let q = p.map(|v| std::array::from_fn::<f32, 64, _>(|i| v + i as f32 * 0.37));
/// let mut out = [[0.0; 64]; 3];
/// curl_n(&q, &mut out);
/// assert!((0..64).all(|i| curl([q[0][i], q[1][i], q[2][i]]) == [out[0][i], out[1][i], out[2][i]]));
/// ```
pub fn curl(p: [f32; 3]) -> [f32; 3] {
    curl_l(p.map(|v| F([v]))).map(|v| v.0[0])
}

/// A fixed random number in 0..1 for the unit cell of `p`.
pub fn white(p: [f32; 3]) -> f32 {
    let c = p.map(|x| cell(x).0);
    (hash(c[0], c[1], c[2]) >> 8) as f32 / 16777216.0
}

/// A random number in 0..1 for (seed, item, channel).
///
/// ```
/// use kiln_ir::noise::rand;
/// assert_eq!(rand(1, 2, 3), rand(1, 2, 3));
/// assert!(((0..1000).map(|i| rand(7, i, 0)).sum::<f32>() / 1000.0 - 0.5).abs() < 0.03);
/// ```
#[inline]
pub fn rand(seed: u32, item: u32, channel: u32) -> f32 {
    (hash(item, channel ^ 0x9E3779B9, seed) >> 8) as f32 / 16777216.0
}

//! Radix-2 inverse FFT of square complex grids (the CPU reference of the GPU kernel).

/// A complex number.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct C(pub f32, pub f32);

impl C {
    pub(crate) fn mul(self, o: C) -> C {
        C(self.0 * o.0 - self.1 * o.1, self.0 * o.1 + self.1 * o.0)
    }
    pub(crate) fn add(self, o: C) -> C {
        C(self.0 + o.0, self.1 + o.1)
    }
    pub(crate) fn sub(self, o: C) -> C {
        C(self.0 - o.0, self.1 - o.1)
    }
}

/// `e^(2 pi i k / n)` for the first half of the circle.
fn twiddles(n: usize) -> Vec<C> {
    (0..n / 2)
        .map(|k| {
            let a = std::f64::consts::TAU * k as f64 / n as f64;
            C(a.cos() as f32, a.sin() as f32)
        })
        .collect()
}

fn line(v: &mut [C], tw: &[C]) {
    let n = v.len();
    let bits = n.trailing_zeros();
    for i in 0..n {
        let j = i.reverse_bits() >> (usize::BITS - bits);
        if i < j {
            v.swap(i, j);
        }
    }
    let mut half = 1;
    while half < n {
        let step = n / (2 * half);
        for block in v.chunks_exact_mut(2 * half) {
            let (a, b) = block.split_at_mut(half);
            for (k, (x, y)) in a.iter_mut().zip(b).enumerate() {
                let t = tw[k * step].mul(*y);
                (*x, *y) = (x.add(t), x.sub(t));
            }
        }
        half *= 2;
    }
}

/// `out[y][x] = sum over ky, kx of v[ky][kx] e^(2 pi i (kx x + ky y) / n)`, in place, not scaled. `n` is a power of 2.
///
/// ```
/// use kiln_water::fft::{inverse, C};
/// let mut v = vec![C::default(); 64];
/// v[1] = C(1.0, 0.0); // one wave along x
/// inverse(&mut v, 8);
/// assert!((v[2].0 - 0.0).abs() < 1e-6 && (v[2].1 - 1.0).abs() < 1e-6);
/// ```
pub fn inverse(v: &mut [C], n: usize) {
    assert!(n.is_power_of_two() && n > 1 && v.len() == n * n);
    let tw = twiddles(n);
    v.chunks_exact_mut(n).for_each(|r| line(r, &tw));
    flip(v, n);
    v.chunks_exact_mut(n).for_each(|r| line(r, &tw));
    flip(v, n);
}

fn flip(v: &mut [C], n: usize) {
    for y in 0..n {
        for x in y + 1..n {
            v.swap(y * n + x, x * n + y);
        }
    }
}

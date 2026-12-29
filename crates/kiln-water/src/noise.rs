//! Smooth noise that is the same on every run, and the net of cell walls that old foam makes.

/// 0 to 1 with flat ends.
pub fn smooth(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * t * (t * (t * 6.0 - 15.0) + 10.0)
}

/// 0 at `a`, 1 at `b` (which may be the smaller one), smooth between.
///
/// ```
/// use kiln_water::noise::step;
/// assert_eq!((step(1.0, 3.0, 0.5), step(1.0, 3.0, 2.0), step(3.0, 1.0, 0.0)), (0.0, 0.5, 1.0));
/// ```
pub fn step(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A random number 0 to 1 for `i`.
///
/// ```
/// let mean = (0..1000).map(|i| kiln_water::noise::rand(i, 7)).sum::<f32>() / 1000.0;
/// assert!((mean - 0.5).abs() < 0.03);
/// ```
pub fn rand(i: u32, seed: u32) -> f32 {
    let mut v = i.wrapping_mul(0x9E37_79B1) ^ seed.wrapping_mul(0x85EB_CA77);
    v = (v ^ (v >> 15)).wrapping_mul(0x2C1B_3C6D);
    v = (v ^ (v >> 12)).wrapping_mul(0x297A_2D39);
    (v ^ (v >> 15)) as f32 / 4_294_967_296.0
}

/// Smooth noise along a line, -1 to 1.
///
/// ```
/// use kiln_water::noise::line;
/// assert!((line(3.0, 1) - line(3.001, 1)).abs() < 1e-3);
/// ```
pub fn line(x: f32, seed: u32) -> f32 {
    let i = x.floor();
    let h = |i: f32| 2.0 * rand(i as i32 as u32, seed) - 1.0;
    h(i) + smooth(x - i) * (h(i + 1.0) - h(i))
}

/// Smooth noise in the plane, -1 to 1.
///
/// ```
/// use kiln_water::noise::plane;
/// assert!((plane(0.4, 2.0, 1) - plane(0.4, 2.001, 1)).abs() < 1e-3);
/// ```
pub fn plane(x: f32, y: f32, seed: u32) -> f32 {
    let j = y.floor();
    let row = |j: f32| line(x, seed ^ (j as i32 as u32).wrapping_mul(0x632B_E5AB));
    let a = row(j);
    a + smooth(y - j) * (row(j + 1.0) - a)
}

/// Smooth noise in space, -1 to 1.
///
/// ```
/// use kiln_water::noise::space;
/// assert!((space(0.4, 2.0, 5.0, 1) - space(0.4, 2.0, 5.001, 1)).abs() < 1e-3);
/// ```
pub fn space(x: f32, y: f32, z: f32, seed: u32) -> f32 {
    let k = z.floor();
    let at = |k: f32| plane(x, y, seed ^ (k as i32 as u32).wrapping_mul(0x1656_67B1));
    let a = at(k);
    a + smooth(z - k) * (at(k + 1.0) - a)
}

/// Distance to the nearest wall between cells about 1 wide: 0 on the wall (second nearest centre minus nearest).
///
/// ```
/// let least = (0..2000).map(|i| kiln_water::noise::web(i as f32 * 0.01, 0.3, 1)).fold(9.0, f32::min);
/// assert!((0.0..0.02).contains(&least));
/// ```
pub fn web(x: f32, y: f32, seed: u32) -> f32 {
    let (i, j) = (x.floor(), y.floor());
    let (mut a, mut b) = (9.0f32, 9.0f32);
    for dj in -1..=1 {
        for di in -1..=1 {
            let (ci, cj) = (i as i32 + di, j as i32 + dj);
            let n = (ci as u32).wrapping_mul(0x632B_E5AB) ^ (cj as u32).wrapping_mul(0x1656_67B1);
            let px = ci as f32 + rand(n, seed) - x;
            let py = cj as f32 + rand(n, seed ^ 0x55) - y;
            let d = px * px + py * py;
            if d < a {
                (a, b) = (d, a);
            } else if d < b {
                b = d;
            }
        }
    }
    b.sqrt() - a.sqrt()
}

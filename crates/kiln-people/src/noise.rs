//! Noise in space: smooth, and the cells of scattered points.

fn hash(x: i32, y: i32, z: i32, s: u32) -> u32 {
    let mut n = (x as u32).wrapping_mul(374_761_393).wrapping_add((y as u32).wrapping_mul(668_265_263)).wrapping_add((z as u32).wrapping_mul(2_147_483_647)).wrapping_add(s.wrapping_mul(1_274_126_177));
    n = (n ^ (n >> 13)).wrapping_mul(1_274_126_177);
    n = (n ^ (n >> 16)).wrapping_mul(2_246_822_519);
    n ^ (n >> 15)
}
fn part(n: u32) -> f32 {
    n as f32 / 4_294_967_295.0
}

/// Smooth noise, -1..1, `f` waves a metre.
pub fn noise(p: [f32; 3], f: f32, s: u32) -> f32 {
    let q = p.map(|v| v * f);
    let c = q.map(f32::floor);
    let t: [f32; 3] = std::array::from_fn(|k| { let u = q[k] - c[k]; u * u * u * (u * (u * 6.0 - 15.0) + 10.0) });
    let [i, j, k] = c.map(|v| v as i32);
    let mut r = 0.0;
    for a in 0..8 {
        let on = [a & 1, a >> 1 & 1, a >> 2];
        let w: f32 = (0..3).map(|k| if on[k] == 1 { t[k] } else { 1.0 - t[k] }).product();
        r += w * part(hash(i + on[0], j + on[1], k + on[2], s));
    }
    r * 2.0 - 1.0
}

/// Noise with finer noise on it, `n` layers.
pub fn layers(p: [f32; 3], f: f32, s: u32, n: u32) -> f32 {
    let (mut r, mut all, mut a, mut f) = (0.0, 0.0, 1.0, f);
    for i in 0..n {
        r += a * noise(p, f, s + 17 * i);
        all += a;
        a *= 0.5;
        f *= 2.0;
    }
    r / all
}

/// Points scattered `f` a metre: how far the nearest and the next one are (in cells), and a random number of the nearest.
pub fn cells(p: [f32; 3], f: f32, s: u32) -> [f32; 3] {
    let q = p.map(|v| v * f);
    let [i, j, k] = q.map(|v| v.floor() as i32);
    let (mut a, mut b, mut n) = (9.0f32, 9.0f32, 0.0);
    for x in i - 1..=i + 1 {
        for y in j - 1..=j + 1 {
            for z in k - 1..=k + 1 {
                let h = hash(x, y, z, s);
                let at = [part(h), part(h.wrapping_mul(2_654_435_761) ^ 0x5bd1_e995), part(h.wrapping_mul(3_266_489_917) ^ 0x27d4_eb2f)];
                let d = (x as f32 + at[0] - q[0]).powi(2) + (y as f32 + at[1] - q[1]).powi(2) + (z as f32 + at[2] - q[2]).powi(2);
                if d < a {
                    (b, a, n) = (a, d, part(h));
                } else if d < b {
                    b = d;
                }
            }
        }
    }
    [a.sqrt(), b.sqrt(), n]
}

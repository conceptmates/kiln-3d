//! Draws the wave's profile at ten moments as a PGM picture: `cargo run --release -p kiln-water --example profile out.pgm`
fn main() {
    let (w, h, rows) = (900usize, 200usize, 10usize);
    let mut px = vec![255u8; w * h * rows];
    let s = kiln_water::wave::Shape::new();
    let times = [-9.0, -4.0, -1.8, -0.6, 0.0, 0.5, 1.0, 1.45, 2.7, 5.0];
    let scale = w as f32 / 9.0;
    for (r, t) in times.iter().enumerate() {
        let n = 60_000;
        for i in 0..n {
            let u = -9.0 + 17.0 * i as f32 / n as f32;
            let o = s.at(u, *t);
            let (x, y) = ((u + o[0] + 4.5) * scale, h as f32 - 30.0 - o[1] * scale);
            if x >= 0.0 && y >= 0.0 && (x as usize) < w && (y as usize) < h {
                px[(r * h + y as usize) * w + x as usize] = 0;
            }
            // the same water at every moment: a tick every 0.25 H
            if (u / 0.25).fract().abs() < 0.0012 {
                for d in 0..5 {
                    let y = (y as usize + d).min(h - 1);
                    if x >= 0.0 && (x as usize) < w {
                        px[(r * h + y) * w + x as usize] = 0;
                    }
                }
            }
        }
    }
    let mut out = format!("P5\n{w} {}\n255\n", h * rows).into_bytes();
    out.extend(px);
    let to = std::env::args().nth(1).unwrap_or("profile.pgm".into());
    std::fs::write(to, out).expect("write");
}

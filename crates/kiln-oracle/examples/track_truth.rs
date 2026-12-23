//! `track_truth <true.kiln> <found.kiln>`: how far the found camera is from the true one. The found path is laid over the true one
//! (turn, move, one scale), as a film alone cannot tell metres.

use kiln_io::glb::Assets;
use kiln_ir::math::Mat4;
use kiln_oracle::{Anim, CamView};
use nalgebra::{Matrix3, Vector3};
use std::path::Path;

/// Camera matrices of all frames, and the lens as mm on a 36 mm sensor.
fn cams(p: &str) -> (Vec<Mat4>, f64) {
    let s = kiln_lang::parse(&std::fs::read_to_string(p).expect(p)).expect(p);
    let a = Anim::load(&s, &mut Assets::new(Path::new(p).parent().unwrap_or(Path::new("."))));
    let view = |f: i32| CamView::active(&s, &a, &a.pose(&s, f as f32), f).expect("a camera");
    let v: Vec<CamView> = (s.timeline.start..=s.timeline.end).map(view).collect();
    let lens = 18.0 / v[0].half[0].max(v[0].half[1]);
    (v.into_iter().map(|v| v.m).collect(), lens)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let ((t, tl), (f, fl)) = (cams(&a[1]), cams(&a[2]));
    assert_eq!(t.len(), f.len(), "frames");
    let pos = |m: &[Mat4]| m.iter().map(|m| Vector3::new(m[0][3], m[1][3], m[2][3])).collect::<Vec<_>>();
    let turn = |m: &Mat4| Matrix3::from_fn(|r, c| m[r][c]);
    let (p, q) = (pos(&f), pos(&t));
    let n = p.len() as f64;
    let (mp, mq) = (p.iter().sum::<Vector3<f64>>() / n, q.iter().sum::<Vector3<f64>>() / n);
    let m: Matrix3<f64> = p.iter().zip(&q).map(|(x, y)| (y - mq) * (x - mp).transpose()).sum();
    let d = m.svd(true, true);
    let (u, v) = (d.u.expect("svd"), d.v_t.expect("svd"));
    let flip = Matrix3::from_diagonal(&Vector3::new(1.0, 1.0, (u * v).determinant().signum()));
    let r = u * flip * v;
    let s = (flip * Matrix3::from_diagonal(&d.singular_values)).trace()
        / p.iter().map(|x| (x - mp).norm_squared()).sum::<f64>();
    let off: Vec<f64> = p.iter().zip(&q).map(|(x, y)| (s * (r * (x - mp)) + mq - y).norm()).collect();
    let way: f64 = q.windows(2).map(|w| (w[1] - w[0]).norm()).sum();
    let rms = (off.iter().map(|x| x * x).sum::<f64>() / n).sqrt();
    let worst = off.iter().copied().fold(0.0, f64::max);
    let angle = |k: usize| {
        let e = turn(&t[k]).transpose() * r * turn(&f[k]);
        ((e.trace() - 1.0) * 0.5).clamp(-1.0, 1.0).acos().to_degrees()
    };
    let turned = (0..t.len()).map(angle).fold(0.0, f64::max);
    println!("true path {way:.3} m in {} frames, true lens {tl:.2} mm", t.len());
    println!("path: rms {:.1} mm = {:.2} % of its length, worst {:.1} mm", rms * 1e3, 100.0 * rms / way, worst * 1e3);
    println!("turn: worst {turned:.3} degrees");
    println!("lens: {fl:.2} mm, {:+.2} %", 100.0 * (fl / tl - 1.0));
    println!("size: the found scene is {:.3} x the true one", 1.0 / s);
}

//! A room drawn here, with a camera that is known: what the solver finds is compared with it. And the clips that must fail.

use kiln_track::ba::Cam;
use kiln_track::klt::{Follow, Img};
use kiln_track::solve::{solve, Solved};
use kiln_track::world::{level, Ask};
use kiln_track::Error;
use nalgebra::{Matrix3, Rotation3, Vector3};

const W: usize = 640;
const H: usize = 360;
/// 28 mm.
const F: f64 = 28.0 / 36.0 * W as f64;

fn hash(i: i64, j: i64, k: i64) -> f64 {
    let mut h = (i.wrapping_mul(73_856_093) ^ j.wrapping_mul(19_349_663) ^ k.wrapping_mul(83_492_791)) as u64;
    h ^= h >> 13;
    h = h.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    h ^= h >> 31;
    (h % 1000) as f64 / 1000.0
}

/// Smooth patches of different sizes.
fn paint(u: f64, v: f64, side: i64) -> f64 {
    let mut s = 0.0;
    for (size, much) in [(0.31, 0.5), (0.11, 0.35), (0.045, 0.15)] {
        let (x, y) = (u / size, v / size);
        let (i, j) = (x.floor(), y.floor());
        let soft = |t: f64| t * t * (3.0 - 2.0 * t);
        let (a, b) = (soft(x - i), soft(y - j));
        let g = |di: i64, dj: i64| hash(i as i64 + di, j as i64 + dj, side);
        s += much * ((g(0, 0) * (1.0 - a) + g(1, 0) * a) * (1.0 - b) + (g(0, 1) * (1.0 - a) + g(1, 1) * a) * b);
    }
    s
}

/// Boxes: a room 6 x 6 x 3 m seen from inside, and two things in it. z is up.
const BOXES: [([f64; 3], [f64; 3]); 3] =
    [([-3.0, -3.0, 0.0], [3.0, 3.0, 3.0]), ([-1.2, 0.8, 0.0], [-0.2, 1.6, 0.8]), ([0.6, 0.2, 0.0], [1.3, 0.9, 1.2])];

/// Brightness along a ray.
fn trace(o: Vector3<f64>, d: Vector3<f64>) -> f64 {
    let mut best = (f64::INFINITY, 0.0);
    for (n, (lo, hi)) in BOXES.iter().enumerate() {
        let (mut near, mut far) = ((f64::NEG_INFINITY, 0), (f64::INFINITY, 0));
        for k in 0..3 {
            let (a, b) = ((lo[k] - o[k]) / d[k], (hi[k] - o[k]) / d[k]);
            if a.min(b) > near.0 {
                near = (a.min(b), k);
            }
            if a.max(b) < far.0 {
                far = (a.max(b), k);
            }
        }
        let (t, k) = if n == 0 { far } else { near };
        if near.0 > far.0 || t <= 0.0 || t >= best.0 {
            continue;
        }
        let p = o + d * t;
        let (u, v) = (p[(k + 1) % 3], p[(k + 2) % 3]);
        best = (t, 40.0 + 170.0 * paint(u, v, (n * 6 + k * 2) as i64 + i64::from(d[k] > 0.0)));
    }
    best.1
}

/// A camera at `p` that looks at `at`, rolled a little.
fn eye(p: [f64; 3], at: [f64; 3], roll: f64) -> Cam {
    let (p, at) = (Vector3::from(p), Vector3::from(at));
    let z = (at - p).normalize();
    let x = z.cross(&Vector3::z()).normalize();
    let r = Matrix3::from_rows(&[x.transpose(), z.cross(&x).transpose(), z.transpose()]);
    let r = Rotation3::from_axis_angle(&Vector3::z_axis(), roll).into_inner() * r;
    Cam { r, t: -(r * p) }
}

fn draw(c: &Cam, blur: f64, noise: f64, seed: i64) -> Img {
    let mut px = vec![0f32; W * H];
    let n = std::thread::available_parallelism().map_or(4, |n| n.get()).min(6);
    std::thread::scope(|s| {
        for (part, rows) in px.chunks_mut(W * H.div_ceil(n)).enumerate() {
            let y0 = part * H.div_ceil(n);
            s.spawn(move || {
                for (i, out) in rows.iter_mut().enumerate() {
                    let (x, y) = (i % W, y0 + i / W);
                    let mut v = 0.0;
                    for (a, b) in [(0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75)] {
                        let d = Vector3::new((x as f64 + a - W as f64 / 2.0) / F, (y as f64 + b - H as f64 / 2.0) / F, 1.0);
                        v += 0.25 * trace(c.pos(), c.r.transpose() * d);
                    }
                    let v = 125.0 + (v - 125.0) * blur;
                    *out = (v + noise * (hash(x as i64, y as i64, seed) - 0.5) * 2.0).round() as f32;
                }
            });
        }
    });
    Img { w: W, h: H, px }
}

/// Hand-held: a slow way to the side with a shake on top.
fn walk(f: usize) -> Cam {
    let t = f as f64 / 30.0;
    let s = |a: f64, b: f64| (t * a + b).sin();
    let p = [-0.9 + 0.35 * t + 0.02 * s(9.0, 0.3), -2.2 + 0.05 * t + 0.015 * s(7.0, 1.0), 1.5 + 0.02 * s(11.0, 2.0)];
    eye(p, [0.1 + 0.03 * s(6.0, 0.0), 1.2, 0.8 + 0.04 * s(8.0, 1.7)], 0.01 * s(5.0, 0.0))
}

struct Clip {
    follow: Follow,
    cams: Vec<Cam>,
}

fn film(n: usize, cam: impl Fn(usize) -> Cam, blur: f64) -> Clip {
    let mut follow = Follow::default();
    let cams: Vec<Cam> = (0..n).map(cam).collect();
    for (f, c) in cams.iter().enumerate() {
        follow.add(draw(c, blur, 2.0, f as i64));
    }
    Clip { follow, cams }
}

fn found(c: &Clip) -> Result<Solved, Error> {
    solve(&c.follow.tracks, &c.follow.alive, W, H, None)
}

/// Lays path `a` over path `b` (turn, move, one scale): rms distance in % of the length of `b`.
fn off(a: &[Vector3<f64>], b: &[Vector3<f64>]) -> f64 {
    let n = a.len() as f64;
    let (ma, mb) = (a.iter().sum::<Vector3<f64>>() / n, b.iter().sum::<Vector3<f64>>() / n);
    let m: Matrix3<f64> = a.iter().zip(b).map(|(x, y)| (y - mb) * (x - ma).transpose()).sum();
    let d = m.svd(true, true);
    let (u, v) = (d.u.unwrap(), d.v_t.unwrap());
    let flip = Matrix3::from_diagonal(&Vector3::new(1.0, 1.0, (u * v).determinant().signum()));
    let r = u * flip * v;
    let var: f64 = a.iter().map(|x| (x - ma).norm_squared()).sum();
    let s = (flip * Matrix3::from_diagonal(&d.singular_values)).trace() / var;
    let e: f64 = a.iter().zip(b).map(|(x, y)| (s * (r * (x - ma)) + mb - y).norm_squared()).sum();
    let way: f64 = b.windows(2).map(|w| (w[1] - w[0]).norm()).sum();
    100.0 * (e / n).sqrt() / way
}

fn path(c: &[Cam]) -> Vec<Vector3<f64>> {
    c.iter().map(Cam::pos).collect()
}

#[test]
fn a_walk_through_a_room_is_found() {
    let c = film(60, walk, 1.0);
    let s = found(&c).unwrap();
    let way = off(&path(&s.cams), &path(&c.cams));
    let lens = 100.0 * (s.lens.f / F - 1.0).abs();
    println!("path {way:.2} % off, lens {lens:.2} % off (says {:.2} %), k {:.4}, error {:.3} px mean, {:.1} degrees",
        s.lens_off * 100.0, s.lens.k, s.mean, s.angle);
    assert!(way < 1.0 && lens < 2.0 && s.mean < 0.3);
    assert!(lens < s.lens_off * 100.0, "the lens is worse than it says");

    // the floor is the lower edge of the picture; the camera is 1.5 m above it
    let first = c.cams[0].pos();
    let ask = Ask { floor: Some(([0.0, 0.8, 1.0, 1.0], 0)), height: Some(first.z), ..Ask::default() };
    let p = level(&s, &c.follow.tracks, W, H, &ask).unwrap();
    for (f, q) in p.pos.iter().enumerate() {
        assert!((q[2] - c.cams[f].pos().z).abs() < 0.02, "frame {f}: {} m, true {}", q[2], c.cams[f].pos().z);
    }
    let guess = level(&s, &c.follow.tracks, W, H, &Ask::default()).unwrap();
    assert_eq!(guess.notes.len(), 2, "{:?}", guess.notes);
    let sky = Ask { floor: Some(([0.0, 0.0, 1.0, 1.0], 0)), ..Ask::default() };
    assert_eq!(level(&s, &c.follow.tracks, W, H, &sky).unwrap_err().code, "E_FLOOR");
}

#[test]
fn a_camera_that_only_turns_is_refused() {
    let turn = |f: usize| {
        let t = f as f64 / 30.0;
        eye([0.0, -2.0, 1.5], [-0.8 + 1.2 * t, 1.5, 1.0 + 0.1 * (t * 5.0).sin()], 0.02 * (t * 4.0).sin())
    };
    let e = found(&film(40, turn, 1.0)).unwrap_err();
    assert!(e.code == "E_TRACK" && e.msg.contains("only turns"), "{e}");
}

#[test]
fn a_blurred_wall_and_a_still_camera_are_refused() {
    let e = found(&film(12, walk, 0.02)).unwrap_err();
    assert!(e.msg.contains("points can be followed"), "{e}");
    let e = found(&film(12, |_| walk(0), 1.0)).unwrap_err();
    assert!(e.msg.contains("stands still"), "{e}");
}

#[test]
fn a_cut_is_named() {
    let cut = |f: usize| if f < 10 { walk(f) } else { eye([1.0, 2.0, 1.4], [0.0 + f as f64 * 0.02, -2.0, 1.0], 0.0) };
    let e = found(&film(20, cut, 1.0)).unwrap_err();
    assert!(e.msg.contains("frame 10"), "{e}");
}

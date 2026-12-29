//! What the sea and the big wave must keep: energy, continuity, the same picture for the same time.
use kiln_water::fft::{inverse, C};
use kiln_water::ocean::{Ocean, Wind, G, N};
use kiln_water::sheet::{Eye, Grid, Sea};
use kiln_water::wave::{Breaker, Shape};

#[test]
fn fft_equals_the_plain_sum() {
    let n = 16;
    let src: Vec<C> = (0..n * n)
        .map(|i| C((i as f32 * 1.7).sin(), (i as f32 * 0.9).cos()))
        .collect();
    let mut v = src.clone();
    inverse(&mut v, n);
    for (y, x) in [(0, 0), (3, 5), (15, 9), (8, 8)] {
        let mut s = [0.0f64; 2];
        for ky in 0..n {
            for kx in 0..n {
                let a = std::f64::consts::TAU * ((kx * x + ky * y) % n) as f64 / n as f64;
                let c = src[ky * n + kx];
                s[0] += f64::from(c.0) * a.cos() - f64::from(c.1) * a.sin();
                s[1] += f64::from(c.0) * a.sin() + f64::from(c.1) * a.cos();
            }
        }
        let g = v[y * n + x];
        assert!(
            (f64::from(g.0) - s[0]).abs() < 1e-3 && (f64::from(g.1) - s[1]).abs() < 1e-3,
            "{g:?} {s:?}"
        );
    }
}

#[test]
fn spread_sums_to_one() {
    let w = Wind::default();
    for f in [0.4, 0.8, 1.5, 4.0] {
        let n = 2000;
        let s: f32 = (0..n)
            .map(|i| w.spread(f, std::f32::consts::TAU * i as f32 / n as f32))
            .sum::<f32>()
            * std::f32::consts::TAU
            / n as f32;
        assert!((s - 1.0).abs() < 0.01, "{f}: {s}");
    }
}

/// The surface holds the energy of the spectrum: its height is 4 standard deviations.
#[test]
fn surface_has_the_height_of_its_spectrum() {
    // few long waves fit the tile, so one sea is off by chance: the mean of several
    let wind = Wind {
        speed: 7.0,
        ..Wind::default()
    };
    let mut var = 0.0;
    for seed in 0..6 {
        for t in Ocean::new(Wind { seed, ..wind }).at(12.5) {
            var += t.mips[0].iter().map(|v| v[2] * v[2]).sum::<f32>() / (N * N) as f32 / 6.0;
        }
    }
    let (h, want) = (4.0 * var.sqrt(), wind.height());
    assert!((h / want - 1.0).abs() < 0.12, "{h} m, spectrum {want} m");
    // JONSWAP at 7 m/s and 100 km: 1.1 m
    assert!((0.8..1.5).contains(&want), "{want}");
}

#[test]
fn waves_go_where_the_wind_goes() {
    // the surface a moment later looks like the surface moved along the wind, not against it
    let wind = Wind {
        speed: 7.0,
        dir: 0.0,
        ..Wind::default()
    };
    let sea = Ocean::new(wind);
    let (a, b) = (sea.at(0.0), sea.at(0.4));
    let c = G / 0.9; // m/s, near the peak
    let miss = |s: f32| {
        (0..4000)
            .map(|i| {
                let (x, y) = ((i % 80) as f32 * 5.1, (i / 80) as f32 * 7.3);
                (b[0].sample(x + s * c * 0.4, y, 0.0).0[2] - a[0].sample(x, y, 0.0).0[2]).powi(2)
            })
            .sum::<f32>()
    };
    assert!(miss(1.0) < 0.5 * miss(-1.0), "{} {}", miss(1.0), miss(-1.0));
}

#[test]
fn slopes_and_folds_belong_to_the_surface() {
    let sea = Ocean::new(Wind {
        speed: 7.0,
        ..Wind::default()
    });
    let t = &sea.at(3.0)[1];
    let e = t.tile / N as f32;
    let (mut err, mut all) = ([0.0f32; 3], [0.0f32; 3]);
    for i in 0..2000 {
        let (x, y) = ((i % 50) as f32 * 1.13, (i / 50) as f32 * 1.37);
        let (m, p, n) = (
            t.sample(x, y, 0.0).0,
            t.sample(x + e, y, 0.0).0,
            t.sample(x - e, y, 0.0).0,
        );
        for (k, (got, d)) in [(m[3], 2), (m[5], 0), (m[7], 1)].into_iter().enumerate() {
            let want = (p[d] - n[d]) / (2.0 * e);
            err[k] += (got - want).powi(2);
            all[k] += got * got;
        }
    }
    for k in 0..3 {
        assert!(err[k] < 0.1 * all[k], "{k}: {} of {}", err[k], all[k]);
    }
}

#[test]
fn averaging_keeps_the_slopes_as_roughness() {
    let sea = Ocean::new(Wind {
        speed: 7.0,
        ..Wind::default()
    });
    for t in sea.at(1.0) {
        let var = |m: &Vec<[f32; 8]>| {
            m.iter().map(|v| v[3] * v[3] + v[4] * v[4]).sum::<f32>() / m.len() as f32
        };
        for (m, l) in t.mips.iter().zip(&t.lost) {
            assert!((var(m) + l - var(&t.mips[0])).abs() < 1e-4 * var(&t.mips[0]).max(1e-3));
        }
    }
}

/// The lip hangs over only after it starts to fall, and the surface never tears.
#[test]
fn the_wave_overhangs_and_stays_whole() {
    let s = Shape::new();
    let [a, b] = s.ends();
    let n = 6000;
    for k in 0..200 {
        let t = -11.0 + 25.0 * k as f32 / 199.0;
        let mut last = [a, 0.0];
        let mut back = 0.0f32;
        for i in 0..=n {
            let u = a + (b - a) * i as f32 / n as f32;
            let o = s.at(u, t);
            let p = [u + o[0], o[1]];
            let step = (p[0] - last[0]).hypot(p[1] - last[1]);
            assert!(
                step < 6.0 * (b - a) / n as f32,
                "t {t} u {u}: a step of {step}"
            );
            back = back.max(last[0] - p[0]);
            last = p;
        }
        if t < -1.8 {
            assert_eq!(back, 0.0, "overhang at {t}");
        }
        if (0.5..2.5).contains(&t) {
            assert!(back > 0.0, "no overhang at {t}");
        }
    }
}

#[test]
fn the_wave_ends_in_the_open_sea_without_a_step() {
    let s = Shape::new();
    let w = Breaker {
        height: 6.0,
        width: 200.0,
        ..Breaker::default()
    };
    let m = w.moving(&s, 2.0);
    let e = 0.02;
    let mut worst = 0.0f32;
    // over both rims: across the wave and at the ends of its crest
    for i in 0..4000 {
        let x = -70.0 + i as f32 * 0.035;
        for (x, y, dx, dy) in [(x, -20.0, e, 0.0), (0.0, x * 1.6, 0.0, e)] {
            let (a, b) = (m.bend(x, y).off, m.bend(x + dx, y + dy).off);
            if a == [0.0; 3] || b == [0.0; 3] {
                worst = worst.max((a[0] - b[0]).hypot(a[2] - b[2]));
            }
        }
    }
    assert!(worst < 2e-3, "a step of {worst} m at the rim");
}

#[test]
fn any_time_directly() {
    let sea = Sea::new(Wind::default(), vec![Breaker::default()], 0.0);
    let eye = Eye {
        pos: [20.0, -15.0, 3.0],
        fwd: [-0.8, 0.6, 0.0],
        half: 0.6,
    };
    let grid = Grid {
        cols: 90,
        rows: 120,
    };
    let alone = sea.at(2.0).mesh(grid, eye);
    for f in 0..4 {
        sea.at(f as f64 * 0.7).mesh(grid, eye);
    }
    assert!(alone == sea.at(2.0).mesh(grid, eye));
    assert!(alone
        .iter()
        .all(|p| p.pos.iter().chain(&p.normal).all(|v| v.is_finite()) && p.rough >= 0.0));
}

#[test]
fn normals_point_out_of_the_water() {
    let sea = Sea::new(
        Wind {
            speed: 5.0,
            ..Wind::default()
        },
        vec![],
        0.0,
    );
    let eye = Eye {
        pos: [0.0, 0.0, 5.0],
        fwd: [1.0, 0.0, 0.0],
        half: 0.6,
    };
    let pts = sea.at(0.0).mesh(
        Grid {
            cols: 200,
            rows: 300,
        },
        eye,
    );
    let up = pts.iter().filter(|p| p.normal[2] > 0.3).count();
    assert!(up > pts.len() * 99 / 100, "{up} of {}", pts.len());
}

fn surf(foam: f32, spray: f32) -> Sea {
    let w = Breaker {
        height: 6.5,
        peel: -6.5,
        foam,
        spray,
        ..Breaker::default()
    };
    Sea::new(Wind::default(), vec![w], 0.0)
}
const EYE: Eye = Eye {
    pos: [5.2, -12.5, 2.4],
    fwd: [-0.15, 0.99, 0.0],
    half: 0.8,
};

/// Old foam is drawn on the water: the same water keeps it as the wave comes, and only the break adds more.
#[test]
fn foam_rides_on_the_water() {
    let sea = surf(1.0, 0.0);
    // where the lip falls only much later, so all foam is old
    let at: Vec<[f32; 2]> = (0..3000)
        .map(|i| [(i % 60) as f32 * 0.31, -12.0 - (i / 60) as f32 * 0.37])
        .collect();
    let foam = |t: f64| -> Vec<(f32, f32)> {
        let now = sea.at(t);
        at.iter()
            .map(|p| now.point(p[0], p[1], 0.05))
            .map(|p| (p.foam, p.pos[0]))
            .collect()
    };
    let (a, b) = (foam(0.0), foam(0.1));
    assert!(a.iter().all(|v| (0.0..=1.0).contains(&v.0)));
    let some = a.iter().filter(|v| v.0 > 0.4).count();
    assert!(
        (30..2000).contains(&some),
        "{some} of {} points are white",
        a.len()
    );
    let gone = a
        .iter()
        .zip(&b)
        .filter(|(x, y)| (x.0 - y.0).abs() > 0.35)
        .count();
    assert!(gone < a.len() / 50, "{gone} points changed in 0.1 s");
    let moved = a
        .iter()
        .zip(&b)
        .map(|(x, y)| (x.1 - y.1).abs())
        .fold(0.0, f32::max);
    assert!(moved > 0.05, "the water moves: {moved}");
}

#[test]
fn no_foam_and_no_spray_when_asked() {
    let sea = surf(0.0, 0.0);
    assert!(sea.spray(1.0).is_empty());
    let calm = Sea::new(
        Wind {
            speed: 1.0,
            ..Wind::default()
        },
        sea.breakers.clone(),
        0.0,
    );
    let g = Grid {
        cols: 200,
        rows: 300,
    };
    assert!(calm.at(0.0).mesh(g, EYE).iter().all(|p| p.foam == 0.0));
    assert!(surf(1.0, 0.0)
        .at(0.0)
        .mesh(g, EYE)
        .iter()
        .any(|p| p.foam > 0.9));
}

/// The falling edge comes apart into fingers, holes and strings; all other water stays whole.
#[test]
fn only_the_edge_of_the_lip_tears() {
    let sea = surf(1.0, 1.0);
    let now = sea.at(0.0);
    let (mut torn, mut whole) = (0, 0);
    // across the wave, along 12 m of its crest where the lip is in the air
    for j in 0..240 {
        let mut here = 0;
        for i in 0..1600 {
            let p = now.point(-14.0 + i as f32 * 0.02, 4.0 + j as f32 * 0.05, 0.02);
            here += usize::from(p.gone);
        }
        assert!(here < 500, "{here} of 1600 points gone");
        if here > 0 {
            torn += 1
        } else {
            whole += 1
        }
    }
    assert!(torn > 120, "torn {torn}, whole {whole}");
    // before the lip falls there is no hole
    for i in 0..4000 {
        assert!(
            !now.point(
                -14.0 + (i % 200) as f32 * 0.15,
                -40.0 + (i / 200) as f32,
                0.02
            )
            .gone
        );
    }
}

/// Drops start above the water, fly, and are the same for the same time.
#[test]
fn spray_flies() {
    let sea = surf(1.0, 1.0);
    let all = sea.spray(0.5);
    assert!(
        all.len() > 20_000 && all.len() <= sea.most_spray(),
        "{} of {}",
        all.len(),
        sea.most_spray()
    );
    assert!(all
        .iter()
        .all(|d| d.pos.iter().chain(&d.vel).all(|v| v.is_finite()) && d.size > 0.0));
    assert!(all
        .iter()
        .all(|d| (0.0..=1.0).contains(&d.dense) && d.pos[2] > -0.4 && d.pos[2] < 30.0));
    let high = all.iter().filter(|d| d.pos[2] > 6.5).count();
    assert!(
        high > all.len() / 50,
        "{high} of {} above the crest",
        all.len()
    );
    assert!(all == sea.spray(0.5));
}

/// White water boils, but from one film frame to the next the same water looks nearly the same: it must not flicker.
/// Foam thrown anew for every frame would jump by 1.2 times its spread; it was 0.2 when this was written, and steady to
/// the eye in a film, so the limit only guards against a change for the worse.
#[test]
fn white_water_does_not_flicker() {
    let sea = surf(1.0, 0.0);
    for (name, from, to) in [("tube", 7.0, 14.0), ("rolling", 16.0, 40.0)] {
        let look = |f: f32| -> Vec<f32> {
            let now = sea.at(f64::from(1.0 + f / 30.0));
            (0..12_000)
                .map(|i| {
                    let (x, y) = (
                        5.0 + (i % 200) as f32 * 0.09,
                        from + (to - from) * (i / 200) as f32 / 60.0,
                    );
                    now.point(x, y, 0.05).foam
                })
                .collect()
        };
        let (a, b, c) = (look(0.0), look(1.0), look(2.0));
        let n = a.len() as f32;
        let mean = b.iter().sum::<f32>() / n;
        let spread = (b.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / n).sqrt();
        // steady change cancels out, jumping to and fro does not
        let s: f32 = a
            .iter()
            .zip(&b)
            .zip(&c)
            .map(|((a, b), c)| (b - 0.5 * (a + c)).powi(2))
            .sum();
        let jump = (s / n).sqrt();
        eprintln!("{name}: foam {mean:.2} +- {spread:.3}, jumps {jump:.3}");
        assert!(
            spread > 0.05 && jump < 0.3 * spread,
            "{name}: jumps {jump} of {spread}"
        );
    }
}

/// Who rides along just ahead of the break sees streaks of foam on the face all the time, not much now and none later.
#[test]
fn face_keeps_its_streaks() {
    let sea = surf(1.0, 0.0);
    // share of foam from 1.7 to 4.5 m behind the crest line and over 4 m of crest, in each half second of 24
    let half = |i: usize| -> f32 {
        let of = |t: f32| -> f32 {
            let now = sea.at(f64::from(t));
            let (crest, s) = (sea.breakers[0].pace() * t, -6.5 * t - 9.5);
            (0..2400)
                .map(|i| {
                    let (x, y) = ((i % 40) as f32 * 0.07, (i / 40) as f32 * 0.067);
                    now.point(crest + 1.7 + x, s - 2.0 + y, 0.02).foam
                })
                .sum::<f32>()
                / 2400.0
        };
        let t = 0.5 * i as f32 - 12.0;
        (of(t) + of(t + 0.12) + of(t + 0.25) + of(t + 0.37)) / 4.0
    };
    let v: Vec<f32> = (0..48).map(half).collect();
    let mean = v.iter().sum::<f32>() / 48.0;
    let (least, most) = v
        .iter()
        .fold((1.0f32, 0.0f32), |(a, b), &x| (a.min(x), b.max(x)));
    let bare = v.iter().filter(|x| **x < 0.4 * mean).count();
    eprintln!(
        "face: foam {mean:.3}, {least:.3} to {most:.3}, {bare} of 48 half seconds nearly bare"
    );
    assert!((0.08..0.35).contains(&mean), "mean {mean}");
    assert!(
        bare <= 3,
        "{bare} of 48 half seconds are nearly bare: {v:.2?}"
    );
}

/// A board on the face goes smoothly with the wave, stays before the lip and never dives.
#[test]
fn a_rider_stays_on_the_face() {
    let sea = surf(1.0, 0.0);
    let mut last: Option<kiln_water::ride::Spot> = None;
    for i in 0..150 {
        let t = f64::from(i) / 30.0;
        let r = sea.rider(t, 0, 9.0, 0.45).unwrap();
        assert!(
            (0.0..6.5).contains(&(r.pos[2] + 1.5)),
            "height {}",
            r.pos[2]
        );
        // out of the water on the side the wave goes to
        assert!(r.normal[0] > 0.1 && r.normal[2] > 0.1, "{:?}", r.normal);
        if let Some(l) = last {
            let step: f32 = (0..3)
                .map(|k| (r.pos[k] - l.pos[k]).powi(2))
                .sum::<f32>()
                .sqrt()
                * 30.0;
            assert!((8.0..18.0).contains(&step), "{step} m/s at frame {i}");
            let turn: f32 = (0..3).map(|k| r.normal[k] * l.normal[k]).sum();
            assert!(turn > 0.99, "frame {i}: the board jumps, {turn}");
        }
        last = Some(r);
    }
}

/// A boat that goes at `v` m/s to -y over a calm sea, at y = 0 at second 0.
fn boat(v: f32) -> Sea {
    use kiln_water::wake::{Hull, Mark};
    let mut sea = Sea::new(
        Wind {
            speed: 1.0,
            ..Default::default()
        },
        vec![],
        0.0,
    );
    let marks = (-150..=30).map(|k| {
        let y = -v * k as f32 / 30.0;
        Mark {
            rest: [0.0, y],
            pos: [0.0, y, 0.0],
            vel: [0.0, -v, 0.0],
            up: [0.0, 0.0, 1.0],
            normal: [0.0, 0.0, 1.0],
            ..Default::default()
        }
    });
    sea.hulls.push(Hull {
        long: 5.0,
        wide: 1.6,
        wake: 1.0,
        seed: 3,
        start: -5.0,
        every: 1.0 / 30.0,
        marks: marks.collect(),
    });
    sea
}

/// Mean foam over a strip of water, `x` from its middle line and `y` behind the boat's middle.
fn strip(sea: &Sea, x: [f32; 2], y: [f32; 2]) -> f32 {
    let now = sea.at(0.0);
    let at = |a: [f32; 2], i: usize| a[0] + (a[1] - a[0]) * (i as f32 + 0.5) / 40.0;
    (0..1600)
        .map(|k| now.point(at(x, k % 40), at(y, k / 40), 0.05).foam)
        .sum::<f32>()
        / 1600.0
}

#[test]
fn what_goes_through_the_water_leaves_a_wake() {
    let (fast, still) = (boat(6.0), boat(0.0));
    let churn = |s: &Sea| strip(s, [-0.4, 0.4], [3.0, 6.0]);
    assert!(churn(&fast) > 0.4, "{}", churn(&fast));
    assert_eq!((churn(&still), still.spray(0.0).len()), (0.0, 0));
    // older water is calmer, there is none ahead, and the arms spread
    assert!(strip(&fast, [-0.4, 0.4], [16.0, 20.0]) < 0.6 * churn(&fast));
    assert_eq!(strip(&fast, [-3.0, 3.0], [-9.0, -3.0]), 0.0);
    let (near, far) = (
        strip(&fast, [3.0, 5.5], [0.0, 1.0]),
        strip(&fast, [3.0, 5.5], [8.0, 11.0]),
    );
    assert!(far > near + 0.03, "{near} {far}");
    // a clear gap at the edge
    assert!(strip(&fast, [0.80, 0.82], [-0.5, 0.5]) < 0.1);
}

#[test]
fn drops_off_a_board_stay_ahead_of_the_face() {
    use kiln_water::wake::{Hull, Mark};
    // how many drops are in the air over the face, up to 6 m from the board
    let seen = |flow: f32| {
        let mut sea = surf(1.0, 0.0);
        let marks = (-60..=30).map(|k| {
            let p = sea.rider(f64::from(k) / 30.0, 0, 8.0, 0.35).unwrap();
            let up = [0.0, 0.0, 1.0];
            Mark {
                rest: p.rest,
                pos: p.pos,
                vel: p.vel,
                flow: p.flow.map(|v| v * flow),
                up,
                normal: p.normal,
            }
        });
        let marks: Vec<Mark> = marks.collect();
        let before = sea.spray(0.5).len();
        sea.hulls.push(Hull {
            long: 1.9,
            wide: 0.5,
            wake: 1.0,
            seed: 1,
            start: -2.0,
            every: 1.0 / 30.0,
            marks,
        });
        let (all, now) = (sea.spray(0.5), sea.at(0.5));
        let mesh = now.mesh(
            Grid::new(0.4),
            Eye {
                pos: sea.hulls[0].at(0.5).pos,
                fwd: [0.0, 1.0, 0.0],
                half: 3.0,
            },
        );
        let far = |a: [f32; 3], b: [f32; 3]| (0..3).map(|c| (a[c] - b[c]).powi(2)).sum::<f32>();
        let water: Vec<_> = mesh
            .iter()
            .filter(|p| far(p.pos, sea.hulls[0].at(0.5).pos) < 64.0)
            .collect();
        let drops = all[before..]
            .iter()
            .step_by(10)
            .filter(|d| far(d.pos, sea.hulls[0].at(0.5).pos) < 36.0);
        let (mut out, mut n) = (0, 0);
        for d in drops {
            let p = water
                .iter()
                .min_by(|a, b| far(a.pos, d.pos).total_cmp(&far(b.pos, d.pos)))
                .unwrap();
            n += 1;
            out += usize::from(
                (0..3)
                    .map(|c| (d.pos[c] - p.pos[c]) * p.normal[c])
                    .sum::<f32>()
                    > 0.02,
            );
        }
        println!(
            "water's speed x{flow}: {out} of {n} over the face, {} in all",
            all.len() - before
        );
        out
    };
    let (still, with) = (seen(0.0), seen(1.0));
    assert!(
        with > 250 && with > 2 * still,
        "every tenth drop: {with}, without the water's speed {still}"
    );
}

#[test]
fn drops_leave_the_edges_and_fit_their_room() {
    let sea = boat(6.0);
    let d = sea.spray(0.0);
    assert!(
        d.len() > 1000 && d.len() <= sea.most_spray(),
        "{} of {}",
        d.len(),
        sea.most_spray()
    );
    let left = d.iter().filter(|d| d.pos[0] > 0.0).count() as f32 / d.len() as f32;
    assert!(
        (0.35..0.65).contains(&left),
        "an upright boat throws to both sides: {left}"
    );
    assert!(d.iter().all(|d| d.pos[2] < 3.0 && d.pos[0].abs() < 6.0));
}

/// Round a bend with one time gravity the spray goes to the outside, high and wide; straight on it stays low.
#[test]
fn a_turn_throws_a_fan_to_the_outside() {
    use kiln_water::wake::Mark;
    let go = |bend: f32| {
        let mut sea = boat(10.0);
        let marks = (-150..=30).map(|k| {
            // to -y at second 0; a bend of 10 m to the left or to the right of that
            let a = 10.0 * k as f32 / 30.0;
            let (p, v) = if bend == 0.0 {
                ([0.0, -a], [0.0, -10.0])
            } else {
                let w = a / 10.0;
                (
                    [bend * 10.0 * (1.0 - w.cos()), -10.0 * w.sin()],
                    [bend * 10.0 * w.sin(), -10.0 * w.cos()],
                )
            };
            Mark {
                rest: p,
                pos: [p[0], p[1], 0.0],
                vel: [v[0], v[1], 0.0],
                up: [0.0, 0.0, 1.0],
                normal: [0.0, 0.0, 1.0],
                ..Default::default()
            }
        });
        sea.hulls[0].marks = marks.collect();
        let d = sea.spray(0.0);
        assert!(d.len() <= sea.most_spray(), "{} drops", d.len());
        // of what is higher than 2 m: how much, and the share farther from the middle of the bend than the boat
        let high: Vec<_> = d.iter().filter(|d| d.pos[2] > 2.0).collect();
        let out = high
            .iter()
            .filter(|d| (d.pos[0] - 10.0 * bend).hypot(d.pos[1]) > 10.0);
        let top = d.iter().map(|d| d.pos[2]).fold(0.0, f32::max);
        println!(
            "bend {bend}: {} drops, {} high, top {top:.2} m",
            d.len(),
            high.len()
        );
        (
            high.len(),
            out.count() as f32 / high.len().max(1) as f32,
            top,
        )
    };
    let (straight, left, right) = (go(0.0), go(1.0), go(-1.0));
    for t in [left, right] {
        assert!(t.0 > 4 * straight.0 && t.0 > 1000, "{t:?} {straight:?}");
        assert!(t.1 > 0.9 && t.2 > 3.5, "{t:?}");
    }
}

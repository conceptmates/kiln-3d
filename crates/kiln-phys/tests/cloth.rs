//! Cloth: convergence, contact, stretch, self-collision, determinism.
mod common;
use common::*;

fn low(v: &[[f64; 3]]) -> f64 {
    v.iter().fold(f64::MAX, |m, p| m.min(p[2]))
}

#[test]
fn sag_converges_with_substeps() {
    // 1 m cotton sheet hung by its corners, 3 s: the lowest point settles as the steps get finer
    let z: Vec<f64> = std::thread::scope(|t| {
        let h: Vec<_> = [40, 80, 160, 320]
            .map(|n| t.spawn(move || {
                let s = sim(&format!("timeline fps=24 frames=0..72\nphysics frames=0..72\nmesh p plane size=1\nobj C mesh=p\ncloth C cotton pin=corners detail=0.09 substeps={n} damping=1\n"));
                (low(&s.verts("C", 72.0)), s.rep.cloths[0].stretch)
            }))
            .into_iter()
            .collect();
        h.into_iter()
            .map(|h| h.join().unwrap())
            .map(|r| {
                println!(
                    "sag {:.5} m, stretch mean {:.3} % max {:.3} %",
                    r.0,
                    r.1[0] * 100.0,
                    r.1[1] * 100.0
                );
                r.0
            })
            .collect()
    });
    let d: Vec<f64> = z.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    println!("changes per doubling: {d:.5?}");
    assert!(d[2] < d[0] && d[2] < 0.01, "{z:?}");
}

#[test]
fn drapes_over_a_box_without_passing_through() {
    let s = sim("timeline fps=24 frames=0..120\nmesh p plane size=1\nmesh c cube size=0.4\nmesh f plane size=4\nobj F mesh=f\nbody F passive\nobj Box mesh=c pos=0,0,0.2\nbody Box passive\nobj C mesh=p pos=0.03,0.02,0.6\ncloth C cotton detail=0.05\n");
    let r = &s.rep.cloths[0];
    println!("{r:?}; {:.0} ms/frame", s.ms[1] / 120.0);
    let mut worst = 0f64;
    for f in 0..=120 {
        for p in s.verts("C", f as f32) {
            assert!(p.iter().all(|x| x.is_finite()));
            let q = [0.2 - p[0].abs(), 0.2 - p[1].abs(), 0.4 - p[2], p[2]];
            worst = worst
                .max(q.iter().fold(f64::MAX, |m, x| m.min(*x)))
                .max(-p[2]);
        }
    }
    let r = &s.rep.cloths[0];
    println!("deepest vertex: {:.3} mm (thickness 3 mm)", worst * 1e3);
    assert!(worst < 3e-3 && r.depth < 3e-3);
    assert!(
        r.stretch[0] < 0.02 && r.stretch[1] < 0.02,
        "stretch {:?}",
        r.stretch
    );
    assert!(low(&s.verts("C", 120.0)) < 0.2, "the sides hang down");
    assert!(r.crossings == 0, "{} crossings", r.crossings);
}

#[test]
fn folds_onto_itself() {
    // a strip falling edge-on crumples on the floor
    let s = sim("timeline fps=24 frames=0..60\nmesh p plane size=1\nmesh f plane size=4\nobj F mesh=f\nbody F passive\nobj C mesh=p pos=0,0,0.55 rot=88,0,0 scale=0.4,1,1\ncloth C silk detail=0.05\n");
    let r = &s.rep.cloths[0];
    println!("{r:?}; {:.0} ms/frame", s.ms[1] / 60.0);
    assert!(low(&s.verts("C", 60.0)) > -1e-3);
    let hi = s.verts("C", 60.0).iter().fold(f64::MIN, |m, p| m.max(p[2]));
    assert!(hi > 0.004, "layers are apart: {hi}");
    assert!(
        r.crossings * 100 <= r.tris,
        "{} crossings of {} triangles",
        r.crossings,
        r.tris
    );
}

#[test]
fn pins_follow_and_wind_blows() {
    let src = |wind: &str| {
        format!("timeline fps=24 frames=0..48\nphysics frames=0..48 {wind}seed=1\nmesh p plane size=1\nmesh r cylinder r=0.01 depth=1.2\nobj Rod mesh=r rot=0,90,0 pos=0,0,0.5\nclip a\ntrack a Rod.pos linear 0:0,0,0.5 24:0.3,0,0.5\nobj C mesh=p rot=90,0,0\ncloth C linen pin=@Rod detail=0.06\n")
    };
    let (a, b) = (sim(&src("")), sim(&src("wind=0,4,0 gust=0.3 ")));
    let top = |s: &Sim, f: f32| {
        let v0 = s.verts("C", 0.0);
        let v = s.verts("C", f);
        let i = (0..v0.len())
            .filter(|i| v0[*i][2] > 0.499)
            .collect::<Vec<_>>();
        i.iter()
            .map(|&i| (v[i][0] - v0[i][0], v[i][2]))
            .fold((0.0, 0.0), |m, x| {
                (m.0 + x.0 / i.len() as f64, m.1 + x.1 / i.len() as f64)
            })
    };
    let (dx, z) = top(&a, 48.0);
    println!(
        "pinned edge moved {dx:.4} m, stays at {z:.4}; pinned {}",
        a.rep.cloths[0].pinned
    );
    assert!((dx - 0.3).abs() < 1e-3 && (z - 0.5).abs() < 1e-3);
    let y = |s: &Sim| {
        s.verts("C", 48.0)
            .iter()
            .map(|p| p[1])
            .fold(f64::MIN, f64::max)
    };
    println!(
        "furthest downwind: still {:.3} m, wind {:.3} m",
        y(&a),
        y(&b)
    );
    assert!(y(&b) > y(&a) + 0.1);
}

#[test]
fn same_bytes_and_seek_equals_play() {
    let src = |end: i32| {
        format!("timeline fps=24 frames=0..{end}\nphysics wind=1,0,0 gust=0.5\nmesh p plane size=0.5\nmesh b sphere r=0.1\nobj B mesh=b\nbody B passive\nobj C mesh=p pos=0,0,0.15\ncloth C silk detail=0.05\n")
    };
    let run = |end| {
        let s = kiln_lang::parse(&format!("kiln 1\nscene t\n{}", src(end))).unwrap();
        kiln_io::phys::bake(
            &s,
            &mut kiln_io::glb::Assets::new("."),
            kiln_io::phys::Cache::Off,
        )
        .unwrap()
    };
    let (a, b, c) = (run(16), run(16), sim(&src(8)));
    assert!(a.scene == b.scene && a.key == b.key && a.report == b.report);
    let a = Sim {
        scene: a.scene,
        rep: a.report,
        ms: a.ms,
    };
    // kept frames differ between the two ranges, so compare within the key tolerance (0.1 mm)
    for f in 0..=8 {
        for (p, q) in a.verts("C", f as f32).iter().zip(c.verts("C", f as f32)) {
            assert!(
                (0..3).all(|k| (p[k] - q[k]).abs() < 3e-4),
                "frame {f}: {p:?} {q:?}"
            );
        }
    }
}

#[test]
fn normals_follow_the_cloth() {
    let s = sim("timeline fps=24 frames=0..24\nphysics frames=0..24\nmesh p plane size=1\nobj C mesh=p\ncloth C cotton pin=left detail=0.1\n");
    let kiln_ir::ObjKind::Mesh(mi) = &s.scene.object(s.id("C")).unwrap().kind else {
        panic!()
    };
    let kiln_ir::MeshSrc::Inline(d) = &s.scene.mesh(mi.mesh).unwrap().src else {
        panic!()
    };
    let p = &d.prims[0];
    let t = p.targets.last().unwrap();
    let at = |i: u32| {
        let i = i as usize;
        [0, 1, 2].map(|k| (p.positions[i][k] + t.positions[i][k]) as f64)
    };
    let mut worst = 1f64;
    for tr in p.indices.as_chunks::<3>().0 {
        let q = tr.map(at);
        let e = |a: [f64; 3], b: [f64; 3]| [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let (u, v) = (e(q[0], q[1]), e(q[0], q[2]));
        let n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        let l = n.iter().map(|x| x * x).sum::<f64>().sqrt();
        for i in tr {
            let i = *i as usize;
            let m = [0, 1, 2].map(|k| (p.normals[i][k] + t.normals[i][k]) as f64);
            assert!((m.iter().map(|x| x * x).sum::<f64>().sqrt() - 1.0).abs() < 1e-5);
            worst = worst.min((0..3).map(|k| n[k] / l * m[k]).sum());
        }
    }
    println!("smallest cosine between a face and its vertex normals: {worst:.3}");
    assert!(worst > 0.7);
}

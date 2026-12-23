//! Calls of code blocks that change shapes: cut, fuse, common, bevel, shell, inset, remesh.
use kiln_io::glb::Assets;
use kiln_ir::math::mat4_point;
use kiln_ir::{MeshSrc, ObjKind, PrimData, Scene};
use std::collections::HashMap;

fn low(src: &str) -> Result<(Scene, Vec<String>), String> {
    let s = kiln_lang::parse(src).map_err(|e| format!("{e:?}"))?;
    let (s, st) =
        kiln_io::code::lowered(&s, &mut Assets::new(".")).map_err(|e| format!("{e:?}"))?;
    Ok((s.into_owned(), st.into_iter().flat_map(|s| s.log).collect()))
}
fn prims<'a>(s: &'a Scene, name: &str) -> &'a [PrimData] {
    let o = s
        .objects
        .iter()
        .find(|o| o.name == name)
        .expect("the object");
    let ObjKind::Mesh(m) = &o.kind else {
        panic!("no mesh")
    };
    match &s.mesh(m.mesh).expect("its mesh").src {
        MeshSrc::Inline(d) => &d.prims,
        x => panic!("{x:?}"),
    }
}
/// Volume and loose edges in world space, corners joined by place.
fn solid(s: &Scene, name: &str) -> (f64, usize) {
    let o = s
        .objects
        .iter()
        .find(|o| o.name == name)
        .expect("the object");
    let m = s.world_matrices()[&o.id];
    let (mut vol, mut edges) = (0.0, HashMap::new());
    for p in prims(s, name) {
        for t in p.indices.chunks(3) {
            let v = [0, 1, 2].map(|k| mat4_point(&m, p.positions[t[k] as usize].map(f64::from)));
            let [a, b, c] = v;
            vol += (a[0] * (b[1] * c[2] - b[2] * c[1])
                + a[1] * (b[2] * c[0] - b[0] * c[2])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.0;
            let q = v.map(|p| p.map(|x| (x * 1e4).round() as i64));
            for k in 0..3 {
                let (a, b) = (q[k], q[(k + 1) % 3]);
                if a == b {
                    continue; // too short to be a gap
                }
                *edges
                    .entry(if a < b { (a, b) } else { (b, a) })
                    .or_insert(0) += if a < b { 1 } else { -1 };
            }
        }
    }
    (vol, edges.values().filter(|x| **x != 0).count())
}
fn near(a: f64, b: f64, e: f64) {
    assert!((a - b).abs() < e, "{a} is not {b}");
}

#[test]
fn a_door_is_cut_in_a_wall() {
    let (s, log) = low(
        "mat Brick base=0.5,0.2,0.1\nmat Wood base=0.4,0.3,0.1\ncode C {
  box(Wall, size=[4, 0.2, 3], pos=[0, 0, 1.5], mat=Brick)
  cut(Wall, box(size=[1, 1, 2], pos=[0.5, 0, 1], mat=Wood))
}",
    )
    .unwrap();
    assert_eq!(s.objects.len(), 1, "the tool is used up");
    let (v, open) = solid(&s, "Wall");
    near(v, 4.0 * 0.2 * 3.0 - 0.2 * 2.0, 1e-4);
    assert_eq!((open, log.len()), (0, 0), "{log:?}");
    // the reveal is of wood, the wall of brick with the UVs a whole box has
    let o = &s.objects[0];
    let ObjKind::Mesh(m) = &o.kind else { panic!() };
    let mats = &s.mesh(m.mesh).unwrap().mats;
    assert_eq!(mats.len(), 2);
    let (whole, _) = low("code C { box(Wall, size=[4, 0.2, 3]); box(B); cut(Wall, B, keep=true) }")
        .map(|x| (x.0, 0))
        .unwrap();
    assert_eq!(whole.objects.len(), 2);
    let p = &prims(&s, "Wall")[0];
    for (v, (n, uv)) in p.positions.iter().zip(p.normals.iter().zip(&p.uv0)) {
        if n[1] < -0.9 {
            // front of a cube: u and v go with x and z, whatever way round
            let (x, z) = (v[0] + 0.5, v[2] + 0.5);
            let fits = |a: f32, b: f32| (a - b).abs() < 1e-4 || (a + b - 1.0).abs() < 1e-4;
            let mut t = *uv;
            // a cube's UVs are an unfolded cross: the front is a square of it
            let (lo, hi) = p.normals.iter().zip(&p.uv0).filter(|x| x.0[1] < -0.9).fold(
                ([9f32; 2], [-9f32; 2]),
                |(a, b), (_, u)| {
                    (
                        [0, 1].map(|i| a[i].min(u[i])),
                        [0, 1].map(|i| b[i].max(u[i])),
                    )
                },
            );
            (0..2).for_each(|i| t[i] = (t[i] - lo[i]) / (hi[i] - lo[i]));
            assert!(
                fits(t[0], x) && fits(t[1], z) || fits(t[1], x) && fits(t[0], z),
                "{v:?} {t:?}"
            );
        }
    }
}

#[test]
fn shapes_meet_where_they_stand() {
    // turned, scaled, on a parent
    let (s, _) = low("obj Root pos=5,0,0 rot=0,0,30
code C {
  box(A, size=[2, 2, 2], pos=[1, 2, 3], rot=[10, 20, 30], parent=Root)
  sphere(B, r=0.5, scale=[2, 1, 1], pos=[1, 2, 3], parent=Root)
  cylinder(D, r=0.2, h=9, pos=[1, 2, 3], rot=[10, 20, 30], parent=Root)
  common(B, A, keep=true)
  cut(A, D)
}")
    .unwrap();
    let (v, open) = solid(&s, "A");
    near(v, 8.0 - 2.0 * std::f64::consts::PI * 0.04, 4e-3);
    assert_eq!(open, 0);
    // the ball was cut off where it left the box, before the hole; the hole went into A only
    let (v, _) = low("code C { sphere(B, r=0.5); box(A, size=9); common(B, A) }")
        .map(|x| solid(&x.0, "B"))
        .unwrap();
    near(v, std::f64::consts::FRAC_PI_6, 3e-3);
}

#[test]
fn fuse_and_the_line_back() {
    let (s, log) = low("code C {
  box(A); box(B, pos=[0.5, 0, 0], size=[1, 0.5, 0.5]); fuse(A, B)
  box(D, pos=[9, 0, 0]); cut(D, sphere(r=0.1))
}")
    .unwrap();
    near(solid(&s, "A").0, 1.0 + 0.5 * 0.25, 1e-5);
    assert_eq!(log, ["D: nothing was cut: the shapes do not touch"]);
}

#[test]
fn a_round_shape_stays_smooth_after_a_cut() {
    let (s, _) =
        low("code C { sphere(A, r=1); cut(A, box(size=[1, 1, 3], pos=[1, 0, 0])) }").unwrap();
    assert_eq!(solid(&s, "A").1, 0);
    let p = &prims(&s, "A")[0];
    for (v, n) in p.positions.iter().zip(&p.normals) {
        let l = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        let out = v.iter().zip(n).map(|(a, b)| a / l * b).sum::<f32>();
        let flat = n.iter().any(|x| x.abs() > 0.999);
        assert!(flat || out > 0.995, "{v:?} {n:?}");
    }
}

#[test]
fn bevel_shell_inset_remesh() {
    let (s, log) = low("code C {
  box(A); bevel(A, 0.1, seg=4)
  box(B); shell(B, 0.1)
  cylinder(Cup, r=0.5, h=1); shell(Cup, 0.05, open=true)
  box(D); inset(D, 0.2, depth=-0.1, side=top)
  sphere(E, r=0.5); fuse(E, box(size=[0.4, 0.4, 2])); remesh(E, 0.03)
}")
    .unwrap();
    assert!(log.is_empty(), "{log:?}");
    let pi = std::f64::consts::PI;
    // twelve round edges and eight round corners less
    let want = 0.8f64.powi(3) + 6.0 * 0.1 * 0.64 + 3.0 * pi * 0.01 * 0.8 + 4.0 / 3.0 * pi * 0.001;
    let (v, open) = solid(&s, "A");
    near(v, want, 4e-3);
    assert_eq!(open, 0);
    near(solid(&s, "B").0, 1.0 - 0.512, 1e-5);
    let (v, open) = solid(&s, "Cup");
    near(v, pi * (0.25 - 0.45f64.powi(2) * 0.95), 4e-3);
    assert_eq!(open, 0);
    near(solid(&s, "D").0, 1.0 - 0.36 * 0.1, 1e-5);
    let (v, open) = solid(&s, "E");
    near(v, std::f64::consts::FRAC_PI_6 + 0.16 * 1.0, 0.03);
    assert_eq!(open, 0);
}

#[test]
fn mistakes_say_what_to_do() {
    let e = |s: &str| low(&format!("code C {{ {s} }}")).unwrap_err();
    assert!(e("plane(A); box(B); cut(A, B)").contains("open"));
    assert!(
        e("box(A); box(B, size=0.5, pos=[0.5, 0, 0]); box(D); cut(A, B); cut(D, B)")
            .contains("keep=true")
    );
    assert!(e("box(A); cut(A, Dor)").contains("unknown object 'Dor'"));
    let x = e("box(A); shell(A, 0.6)");
    assert!(x.contains("does not fit"), "{x}");
    assert!(e("box(A); inset(A, 0.1, depth=-0.3)").contains("run into"));
    assert!(e("box(A); bevel(A)").contains("needs a size"));
    assert!(e("box(A); bevel(A, 0.1, side=top)").contains("keys: r seg angle"));
    assert!(e("box(A); box(B, pos=[5, 0, 0]); common(A, B)").contains("nothing is left"));
    // lists, and functions of older files with these names
    low("code C { xs = [1, 2, 3, 4]; xs.cut(2); cut(xs, 1); box(pos=[xs[0], 0, 0]) }").unwrap();
    let (s, _) = low("code C { fn bevel(a) { box(size=a) }; bevel(2) }").unwrap();
    assert_eq!(s.objects.len(), 1);
}

/// Largest distance of the points of a shape from `c`, and the smallest.
fn reach(s: &Scene, name: &str, c: [f64; 3]) -> (f64, f64) {
    let o = s
        .objects
        .iter()
        .find(|o| o.name == name)
        .expect("the object");
    let m = s.world_matrices()[&o.id];
    prims(s, name)
        .iter()
        .flat_map(|p| &p.positions)
        .map(|p| {
            let p = mat4_point(&m, p.map(f64::from));
            (0..3).map(|k| (p[k] - c[k]).powi(2)).sum::<f64>().sqrt()
        })
        .fold((0.0, 9e9), |(a, b), d| (d.max(a), d.min(b)))
}

#[test]
fn brushes_work_in_world_metres() {
    // a big flat face without any vertex near the brush, on a scaled and turned object
    let (s, log) = low("code C {
  box(A, size=[4, 4, 1], pos=[0, 0, 2], rot=[0, 0, 30])
  push(A, at=[0.3, 0.4, 2.5], r=0.5, by=0.25)
  box(B, size=[4, 4, 1], pos=[9, 0, 2]); push(B, at=[9, 0, 9], r=0.5, by=0.2)
  sphere(D, r=1); push(D, at=[1, 0, 0], r=0.4, by=-0.3); smooth(D, at=[1, 0, 0], r=0.6)
  sphere(E, r=1); inflate(E, at=[0, 0, 1], r=0.5, by=0.2); flatten(E, at=[0, 0, 1.2], r=0.9)
  sphere(F, r=1); crease(F, at=[[-0.3, -0.95, 0], [0.3, -0.95, 0]], r=0.2, by=0.1)
}")
    .unwrap();
    assert_eq!(log, ["B: nothing was touched: no surface within r of at"]);
    for n in ["A", "D", "E", "F"] {
        assert_eq!(solid(&s, n).1, 0, "{n} stays closed");
    }
    // the volume of the bump: by * pi r² / 3 for the fall-off (1 - d²)²
    near(
        solid(&s, "A").0,
        16.0 + 0.25 * std::f64::consts::PI * 0.25 / 3.0,
        2e-3,
    );
    // the triangles there are an eighth of the radius wide
    let hit = [0.3, 0.4, 2.75];
    assert!(reach(&s, "A", hit).1 < 0.05, "the middle rises by 0.25");
    let (_, low_) = reach(&s, "D", [0.0; 3]);
    assert!((0.7..0.97).contains(&low_), "smooth lifts the dent: {low_}");
    let (_, low_) = reach(&s, "F", [0.0; 3]);
    assert!((0.88..0.93).contains(&low_), "{low_}");
}

#[test]
fn whole_shapes_bend() {
    let (s, _) = low("code C {
  cylinder(A, r=0.1, h=2); bend(A, 180)
  box(B, size=[0.4, 0.4, 2]); twist(B, 90)
  box(D); taper(D, 0.5)
  box(E); lattice(E, [[0,0,0], [0,0,0], [0,0,0], [0,0,0], [0,0,1], [0,0,1], [0,0,1], [0,0,1]])
}")
    .unwrap();
    let pi = std::f64::consts::PI;
    let v = |n: &str| {
        let (v, open) = solid(&s, n);
        assert_eq!(open, 0, "{n}");
        v
    };
    near(v("A"), pi * 0.01 * 2.0, 1e-3);
    // half a circle: its ends are 2 * 2 / pi apart
    let a = prims(&s, "A");
    let z = a.iter().flat_map(|p| &p.positions).map(|p| p[2] as f64);
    let (lo, hi) = z.fold((9.0, -9.0f64), |(a, b), z| (z.min(a), z.max(b)));
    near(hi - lo, 4.0 / pi + 0.2, 0.01);
    near(v("B"), 0.32, 5e-3);
    near(v("D"), 1.75 / 3.0, 2e-3);
    near(v("E"), 2.0, 1e-4);
}

#[test]
fn balls_melt_together() {
    let (s, _) = low("code C {
  obj(A, mesh=blob([0, 0, 0], r=0.5, cell=0.04))
  obj(B, mesh=blob([[0, 0, 0], [0.8, 0, 0]], r=[0.5, 0.4], cell=0.04))
}")
    .unwrap();
    let (far, close) = reach(&s, "A", [0.0; 3]);
    near(far, 0.5, 1e-3);
    near(close, 0.5, 1e-3);
    let (a, b) = (solid(&s, "A"), solid(&s, "B"));
    assert_eq!((a.1, b.1), (0, 0));
    // exactly: each edge is used once each way
    let t = &prims(&s, "B")[0].indices;
    let edges: Vec<(u32, u32)> = t
        .chunks(3)
        .flat_map(|t| [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])])
        .collect();
    let set: std::collections::HashSet<_> = edges.iter().collect();
    assert_eq!(set.len(), edges.len());
    assert!(edges.iter().all(|(a, b)| a != b && set.contains(&(*b, *a))));
    near(a.0, std::f64::consts::FRAC_PI_6, 0.01);
    assert!(b.0 > std::f64::consts::FRAC_PI_6 + 0.268, "more than both: a neck joins them");
    let e = |s: &str| low(&format!("code C {{ {s} }}")).unwrap_err();
    assert!(e("obj(mesh=blob([0, 0, 0], r=1, cell=0.001))").contains("cell="));
    assert!(e("box(A); push(A, r=1, by=1)").contains("needs a place"));
    low("code C { xs = [1]; push(xs, 2); xs.push(3); box(pos=[xs[2], 0, 0]) }").unwrap();
}

/// A helper triangle of the post's flat top must not decide how round every edge gets.
#[test]
fn a_bevel_after_a_fuse_keeps_its_width() {
    let post = "a = cylinder(Post, r=0.2, h=1, pos=[0,0,0.5]); fuse(a, box(size=[0.8,0.2,0.2], pos=[0,0,0.9]))";
    let (plain, _) = low(&format!("code C {{ {post} }}")).unwrap();
    let v0 = solid(&plain, "Post").0;
    let bevel = |w: f64| {
        let (s, log) = low(&format!("code C {{ {post}; bevel(a, {w}, seg=3) }}")).unwrap();
        let (v, open) = solid(&s, "Post");
        assert_eq!(open, 0);
        (v0 - v, log.join(" "))
    };
    // beside the arm one step of the round post is 6.7 mm long: 5 mm fits, 20 mm would fold it
    let (small, _) = bevel(0.005);
    let (large, log) = bevel(0.02);
    assert!(small > 1e-5 && large > 2.0 * small, "{small} {large} {log}");
    let got = log
        .split("clamped to ")
        .nth(1)
        .and_then(|w| w.split(' ').next()?.parse().ok());
    assert!(got.is_none_or(|w: f64| w > 0.007), "{log}");
}

//! The newer `geo` nodes, against values Blender 5.3.1 gives for the same graphs
//! (`kiln-geo/tests/data/nodes.json`, made by `kiln-geo/parity/nodes.py`).
use kiln_geo::eval::{eval, Env};
use kiln_geo::geom::*;
use serde_json::Value;

fn graph(src: &str) -> Result<Geometry, String> {
    let lines: Vec<String> = src
        .split(';')
        .map(|l| format!("geo G {}", l.trim()))
        .collect();
    let s = kiln_lang::parse(&lines.join("\n")).map_err(|e| format!("{e:?}"))?;
    // what is written comes back
    let again = kiln_lang::parse(&kiln_lang::print(&s)).map_err(|e| format!("{e:?}"))?;
    assert_eq!(s.objects[0].geo, again.objects[0].geo, "{src}");
    let env = Env {
        host: None,
        host_world: IDENT,
        object: &|_| None,
        picture: &|_| Err("none".into()),
        eyes: &[],
    };
    eval(s.objects[0].geo.as_ref().expect("a graph"), &env).map_err(|e| e.to_string())
}

fn nums(v: &Value) -> Vec<f32> {
    match v {
        Value::Array(a) => a.iter().flat_map(nums).collect(),
        v => vec![v.as_f64().expect("a number") as f32],
    }
}
fn near(what: &str, a: &[f32], b: &[f32], tol: f32) {
    assert_eq!(a.len(), b.len(), "{what}");
    for (i, (x, y)) in a.iter().zip(b).enumerate() {
        assert!(
            (x - y).abs() <= tol,
            "{what} at {i}: {x}, Blender {y}\n{a:?}\n{b:?}"
        );
    }
}
/// Faces as their corner places, first corner and order aside.
fn faces(pos: &[V3], faces: &[Vec<usize>]) -> Vec<Vec<[i64; 3]>> {
    let mut out: Vec<Vec<[i64; 3]>> = faces
        .iter()
        .map(|f| {
            let mut c: Vec<[i64; 3]> = f
                .iter()
                .map(|i| pos[*i].map(|x| (x as f64 * 1e4).round() as i64))
                .collect();
            let first = (0..c.len()).min_by_key(|i| c[*i]).unwrap_or(0);
            c.rotate_left(first);
            c
        })
        .collect();
    out.sort();
    out
}

#[test]
fn as_in_blender() {
    let all: Value =
        serde_json::from_str(include_str!("../../kiln-geo/tests/data/nodes.json")).unwrap();
    let grid = "g=grid size_x=2 size_y=2; ";
    let two = "g=grid size_x=2 size_y=2; i=index; c=compare op=lt a=i b=2; ";
    let boxes = "l=line count=2 start=1,2,3; b=cube; n=instance points=l inst=b rot=11.459156,17.188734,22.918312 scale=1,2,3; ";
    let turn = "by=28.647890,34.377468,40.107046 pivot=0.1,0.2,0.3";
    let map = "p=pos; s=separate v=p; m=map v=s.x from_min=-0.7 from_max=1.4 to_min=2 to_max=5";
    let along = "s=spiral res=5 turns=1.3; p=to_points curve=s count=4; ";
    let ball = "g=grid size_x=2 size_y=2; b=ico r=1.3 sub=2; p=pos; ";
    let ray = format!("{ball}r=raycast geo=b value=p dir=0.3,0.2,-1 length=1.6; ");
    let cases: Vec<(&str, String)> = vec![
        ("spiral", "s=spiral res=5 turns=1.3".into()),
        ("spiral_r", "s=spiral res=5 turns=1.3 reverse=1".into()),
        ("star", "s=star points=3 twist=17.188734".into()),
        ("rect", "s=rect x=3 y=2".into()),
        ("arc", "s=arc res=5 r=2 start=22.918312 sweep=114.591559".into()),
        ("bezier", "s=bezier res=5 h2=0,0,1".into()),
        ("trim", "s=spiral res=5 turns=1.3; t=trim curve=s start=0.2 end=0.7".into()),
        ("to_points", format!("{along}v=store geo=p name=v value=p.tangent; w=store geo=v name=w value=p.normal")),
        ("to_points_rot", format!("{along}v=store geo=p name=v value=p.rot")),
        ("noise", format!("{grid}n=noise; v=store geo=g name=v value=n.color; w=store geo=v name=w value=n")),
        ("noise_b", format!("{grid}n=noise scale=3.3 detail=3.4 rough=0.7 lac=2.2 distort=0.8; v=store geo=g name=v value=n.color; w=store geo=v name=w value=n")),
        ("align_z", format!("{grid}p=pos; a=align rot=11.459156,17.188734,22.918312 t=0.8 to=p; v=store geo=g name=v value=a")),
        ("align_x_z", format!("{grid}p=pos; a=align rot=11.459156,17.188734,22.918312 t=0.8 to=p axis=x pivot=z; v=store geo=g name=v value=a")),
        ("extrude", format!("{two}e=extrude mesh=g sel=c scale=0.5 each=0")),
        ("extrude_i", format!("{two}e=extrude mesh=g sel=c scale=0.5")),
        ("extrude_cube", format!("{}e=extrude mesh=g sel=c scale=0.5 each=0", two.replace("grid size_x=2 size_y=2", "cube"))),
        ("scale_el", format!("{two}e=scale_faces geo=g sel=c scale=0.5")),
        ("subdiv", "g=circle verts=5 fill=ngon; s=subdivide mesh=g".into()),
        ("ico", "g=ico".into()),
        ("tr_l", format!("{boxes}m=move_inst inst=n by=0.5,0.6,0.7")),
        ("tr_w", format!("{boxes}m=move_inst inst=n by=0.5,0.6,0.7 own=0")),
        ("ro_l", format!("{boxes}m=turn_inst inst=n {turn}")),
        ("ro_w", format!("{boxes}m=turn_inst inst=n {turn} own=0")),
        ("sc_l", format!("{boxes}m=scale_inst inst=n by=0.5,0.6,0.7 pivot=0.1,0.2,0.3")),
        ("sc_w", format!("{boxes}m=scale_inst inst=n by=0.5,0.6,0.7 pivot=0.1,0.2,0.3 own=0")),
        ("prox", "l=line count=3 start=2,0,0 offset=-1.3,0.4,0.9; b=cube; n=near geo=b; v=store geo=l name=v value=n; w=store geo=v name=w value=n.dist".into()),
        ("map_linear", format!("{grid}{map}; w=store geo=g name=w value=m")),
        ("map_smoothstep", format!("{grid}{map} mode=smooth; w=store geo=g name=w value=m")),
        ("map_smootherstep", format!("{grid}{map} mode=smoother; w=store geo=g name=w value=m")),
        ("vor", format!("{grid}n=voronoi; w=store geo=g name=w value=n; v=store geo=w name=v value=n.color")),
        ("vor_pos", format!("{grid}n=voronoi scale=2.3; v=store geo=g name=v value=n.pos")),
        ("vor_f2", format!("{grid}n=voronoi feature=f2 metric=manhattan scale=2.3; w=store geo=g name=w value=n; v=store geo=w name=v value=n.color")),
        ("vor_smooth", format!("{grid}n=voronoi feature=smooth scale=1.7 smooth=0.6; w=store geo=g name=w value=n; v=store geo=w name=v value=n.color")),
        ("vor_edge", format!("{grid}n=voronoi feature=edge scale=1.7 random=0.8; w=store geo=g name=w value=n")),
        ("vor_oct", format!("{grid}n=voronoi metric=minkowski scale=1.3 exp=1.7 detail=2.4 rough=0.6 lac=2.1; w=store geo=g name=w value=n; v=store geo=w name=v value=n.color")),
        ("ray_position", format!("{ray}v=store geo=g name=v value=r.pos")),
        ("ray_normal", format!("{ray}v=store geo=g name=v value=r.normal")),
        ("ray_distance", format!("{ray}w=store geo=g name=w value=r.dist")),
        ("ray_attribute", format!("{ray}v=store geo=g name=v value=r.value")),
        ("s_index", format!("{ball}q=cube; i=index; k=math op=mul a=i b=0.5; s=sample_index geo=q value=p index=k domain=faces; v=store geo=g name=v value=s")),
        ("s_near", format!("{ball}q=cube; i=index; k=combine x=0.31 y=0.2 z=i; s=sample_nearest geo=q at=k domain=faces; w=store geo=g name=w value=s")),
        ("s_surf", format!("{ball}i=index; k=combine x=0.31 y=0.2 z=i; s=sample_surface geo=b value=p at=k; v=store geo=g name=v value=s")),
        ("del_pt", format!("{two}d=delete geo=g sel=c")),
        ("del_face", format!("{two}d=delete geo=g sel=c domain=faces")),
    ];
    for (name, src) in &cases {
        let g = graph(src).unwrap_or_else(|e| panic!("{name}: {e}"));
        let want = &all[*name];
        assert!(want.is_object(), "{name}");
        let mut attrs = &Attrs::new();
        if let Some(m) = &g.mesh {
            attrs = &m.attrs;
            let pos = nums(&want["pos"]);
            let pos: Vec<V3> = pos.as_chunks().0.to_vec();
            let mine: Vec<Vec<usize>> = (0..m.faces())
                .map(|f| m.face(f).iter().map(|v| *v as usize).collect())
                .collect();
            let theirs: Vec<Vec<usize>> = serde_json::from_value(want["faces"].clone()).unwrap();
            assert_eq!(m.pos.len(), pos.len(), "{name}");
            assert_eq!(faces(&m.pos, &mine), faces(&pos, &theirs), "{name}");
            if !m.attrs.is_empty() {
                near(name, m.pos.as_flattened(), pos.as_flattened(), 1e-5);
            }
        }
        if let Some(p) = &g.points {
            attrs = &p.attrs;
            near(name, p.pos.as_flattened(), &nums(&want["pts"]), 2e-5);
        }
        if let Some(c) = &g.curves {
            // Blender gives the points of the curve a Bezier makes only as points
            let k = if want["curve"].is_null() {
                "pts"
            } else {
                "curve"
            };
            near(name, c.curves[0].pts.as_flattened(), &nums(&want[k]), 2e-5);
            let closed = want["cyc"][0].as_bool().unwrap_or(false);
            assert_eq!(c.curves[0].cyclic, closed, "{name}");
        }
        if let Some(i) = &g.inst {
            let rows = i.xf.iter().flat_map(|m| (0..16).map(|k| m[k % 4][k / 4]));
            near(name, &rows.collect::<Vec<_>>(), &nums(&want["inst"]), 1e-5);
        }
        for k in ["v", "w"] {
            if want["at"][k].is_null() {
                continue;
            }
            let mine = match &attrs[k] {
                Col::V(v) => v.as_flattened().to_vec(),
                Col::F(v) => v.clone(),
                Col::I(v) => v.iter().map(|x| *x as f32).collect(),
                c => panic!("{name} {k}: {c:?}"),
            };
            near(&format!("{name} {k}"), &mine, &nums(&want["at"][k]), 5e-5);
        }
    }
}

#[test]
fn faces_pulled_out_can_be_picked_again() {
    // a tower: pull all faces of a cube's top out twice, the second time smaller
    let g = graph("b=cube; n=normal; s=separate v=n; up=compare a=s.z b=0.5; e=extrude mesh=b sel=up scale=0.5; k=scale_faces geo=e sel=e.top scale=0.5; f=extrude mesh=k sel=e.top scale=1").unwrap();
    let m = g.mesh.unwrap();
    assert_eq!((m.pos.len(), m.faces()), (16, 6 + 8));
    let hi = m.pos.iter().map(|p| p[2]).fold(0.0, f32::max);
    assert!((hi - 2.0).abs() < 1e-6, "{hi}");
    // points only on the side walls of the first step
    let g =
        graph("b=cube; e=extrude mesh=b scale=1; p=scatter mesh=e density=50 sel=e.side").unwrap();
    for p in g.points.unwrap().pos {
        let out = p.iter().filter(|x| x.abs() > 0.5 + 1e-5).count();
        assert_eq!(out, 1, "{p:?}");
    }
}

#[test]
fn small_things() {
    let m = |s: &str| graph(s).unwrap().mesh.unwrap();
    // a cube of loose quads is one cube again
    let loose = "b=cube; n=normal; e=extrude mesh=b scale=0; s=weld geo=e";
    assert_eq!(m(loose).pos.len(), 8);
    let a = m("a=cube; b=grid; s=switch on=1 a=a b=b");
    assert_eq!(a.faces(), 4);
    let b = m("a=cube size=1,2,3; t=transform geo=a pos=1,0,0; b=bounds geo=t; c=cube size=b.max");
    let hi = b
        .pos
        .iter()
        .fold([0.0f32; 3], |h, p| [0, 1, 2].map(|k| h[k].max(p[k])));
    assert_eq!(hi, [0.75, 0.5, 0.75]);
    let half = m("g=grid; s=shade mesh=g; f=flip mesh=s");
    assert!(half.smooth && half.face_normal(0)[2] < -0.9);
    assert_eq!(
        m("r=rect x=2 y=3; f=fill curve=r").face_normal(0),
        [0.0, 0.0, 1.0]
    );
    let p = graph("i=index; x=combine x=i; p=points count=4 pos=x; d=split geo=p sel=q.yes; q=compare a=i b=1.5; n=join a=d.no").unwrap();
    assert_eq!(p.points.unwrap().pos.len(), 2);
}

/// Every second curve inside another is a hole, as in Blender; an island in the hole is filled again.
#[test]
fn a_curve_inside_another_is_a_hole() {
    let all: Value =
        serde_json::from_str(include_str!("../../kiln-geo/tests/data/nodes.json")).unwrap();
    let area = |pos: &[V3], f: &[usize]| {
        let at = |i: usize| pos[f[i % f.len()]];
        (0..f.len())
            .map(|i| at(i)[0] * at(i + 1)[1] - at(i + 1)[0] * at(i)[1])
            .sum::<f32>()
            / 2.0
    };
    let fill = |src: &str| {
        let m = graph(src).unwrap().mesh.unwrap();
        let faces: Vec<Vec<usize>> = (0..m.faces())
            .map(|f| m.face(f).iter().map(|v| *v as usize).collect())
            .collect();
        // each face looks up
        assert!(faces.iter().all(|f| area(&m.pos, f) > 0.0), "{src}");
        (
            m.pos.len(),
            faces.iter().map(|f| area(&m.pos, f)).sum::<f32>(),
        )
    };
    let want = &all["fill_hole"];
    let pos = nums(&want["pos"]);
    let pos: &[V3] = pos.as_chunks().0;
    let theirs: Vec<Vec<usize>> = serde_json::from_value(want["faces"].clone()).unwrap();
    let theirs: f32 = theirs.iter().map(|f| area(pos, f)).sum();
    let ring = "a=curve_circle res=8 r=1; b=curve_circle res=8 r=2; j=join a=a b=b; ";
    let (n, mine) = fill(&format!("{ring}f=fill curve=j"));
    assert_eq!(n, pos.len());
    assert!((mine - theirs).abs() < 1e-4, "{mine}, Blender {theirs}");
    let (n, island) =
        fill("a=rect x=4 y=4; b=rect x=2 y=2; c=rect x=1 y=1; j=join a=a b=b c=c; f=fill curve=j");
    assert_eq!(n, 12);
    assert!((island - 13.0).abs() < 1e-5, "{island}");
}

/// `store name=color` and `name=uv` reach the mesh that is drawn.
#[test]
fn stored_colours_are_drawn() {
    let s = kiln_lang::parse("obj G\ngeo G g=grid\ngeo G p=pos\ngeo G c=store geo=g name=color value=p\ngeo G u=store geo=c name=uv value=p").unwrap();
    let mut a = kiln_io::glb::Assets::new(".");
    let (s, _) = kiln_io::geo::lowered(&s, &mut a);
    let d = s.meshes.iter().find_map(|m| match &m.src {
        kiln_ir::MeshSrc::Inline(d) => Some(&d.prims[0]),
        _ => None,
    });
    let d = d.expect("a mesh");
    for ((p, c), u) in d.positions.iter().zip(&d.colors).zip(&d.uv0) {
        assert_eq!([p[0], p[1], p[2], 1.0], *c);
        assert_eq!([p[0], 1.0 - p[1]], *u);
    }
}

#[test]
fn shade_by_angle_keeps_the_edge_and_smooths_the_wall() {
    let src = "obj A\ngeo A c=curve_circle res=32 r=1\ngeo A f=fill curve=c\n\
               geo A e=extrude mesh=f scale=1 each=0\ngeo A s=shade mesh=e angle=40\n";
    let s = kiln_lang::parse(src).unwrap_or_else(|e| panic!("{e:?}"));
    let (s, st) = kiln_io::geo::lowered(&s, &mut kiln_io::glb::Assets::new("."));
    assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
    let kiln_ir::MeshSrc::Inline(d) = &s.meshes.last().expect("mesh").src else {
        panic!()
    };
    let p = &d.prims[0];
    let (mut wall, mut cap) = (0, 0);
    for (q, n) in p.positions.iter().zip(&p.normals) {
        if n[2].abs() > 0.5 {
            assert!(n[2].abs() > 0.9999, "{n:?}");
            cap += 1;
        } else {
            // round: along the radius, not along the facet
            let l = q[0].hypot(q[1]);
            assert!(
                (n[0] * q[0] + n[1] * q[1]) / l > 0.999 && n[2].abs() < 1e-4,
                "{q:?} {n:?}"
            );
            wall += 1;
        }
    }
    assert!(wall > 100 && cap > 30, "{wall} {cap}");
}

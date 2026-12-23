//! The rule for pictures on shapes: seen from outside (a plane: from above, +y up) they read upright and are never
//! mirrored, as in Blender. Meshes keep UVs as glTF has them: v counts from the top of the picture.
use kiln_ir::{MeshData, MeshSrc, Prim};

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|k| a[k] - b[k])
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|k| a[k] * b[k]).sum()
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|k| a[(k + 1) % 3] * b[(k + 2) % 3] - a[(k + 2) % 3] * b[(k + 1) % 3])
}

/// Every triangle: its normal, and the way up of the picture on it (0 where the picture has no size).
fn ups(d: &MeshData) -> Vec<([f32; 3], [f32; 3])> {
    let mut o = vec![];
    for p in &d.prims {
        assert_eq!(p.uv0.len(), p.positions.len());
        for t in p.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| p.positions[i as usize]);
            let [ta, tb, tc] = t.map(|i| p.uv0[i as usize]).map(|t| [t[0], 1.0 - t[1]]);
            let (e, f) = (sub(b, a), sub(c, a));
            let ([u1, v1], [u2, v2]) = (
                [tb[0] - ta[0], tb[1] - ta[1]],
                [tc[0] - ta[0], tc[1] - ta[1]],
            );
            let det = u1 * v2 - u2 * v1;
            if det.abs() < 1e-9 {
                continue;
            }
            assert!(det > 0.0, "mirrored at {a:?}");
            o.push((
                cross(e, f),
                [0, 1, 2].map(|k| (f[k] * u1 - e[k] * u2) / det),
            ));
        }
    }
    o
}

#[test]
fn pictures_on_shapes_read_upright() {
    let make = |p: &str| kiln_io::prim::build(&Prim::default_of(p).expect(p));
    for p in ["plane", "star", "poly"] {
        for (_, up) in ups(&make(p)) {
            assert!(up[1] > 0.0 && up[0].abs() < 1e-3 * up[1], "{p}: {up:?}");
        }
    }
    for p in ["cube", "cylinder", "cone", "sphere", "torus"] {
        let mut n = 0;
        for (out, up) in ups(&make(p)) {
            // sides that face outwards, not the tops, nor the hole of the torus
            let l = dot(out, out).sqrt();
            if out[2].abs() < 0.5 * l && p != "torus" {
                assert!(up[2] > 0.0, "{p}: {up:?}");
                n += 1;
            }
        }
        assert!(n > 0 || p == "torus", "{p}");
    }
    // the corners of a plane, as a glTF viewer reads them
    let d = make("plane");
    for (p, uv) in d.prims[0].positions.iter().zip(&d.prims[0].uv0) {
        assert_eq!(*uv, [f32::from(p[0] > 0.0), f32::from(p[1] < 0.0)]);
    }
}

#[test]
fn uvs_in_code_are_v_up_too() {
    let src = "mesh p plane size=2\nobj A mesh=p\ncode Half verts on=A { uv = [uv.x*0.5, uv.y*0.5] }\n\
               code Make {\n  obj(B, mesh={verts=[[0,0,0],[1,0,0],[1,1,0],[0,1,0]], faces=[[0,1,2,3]], uvs=[[0,0],[1,0],[1,1],[0,1]]})\n}\n";
    let s = kiln_lang::parse(src).unwrap_or_else(|e| panic!("{e:?}"));
    let mut a = kiln_io::glb::Assets::new(".");
    let (s, _) = kiln_io::code::lowered(&s, &mut a).expect("code");
    let mut n = 0;
    for m in &s.meshes {
        let MeshSrc::Inline(d) = &m.src else { continue };
        n += 1;
        for (_, up) in ups(d) {
            assert!(up[1] > 0.0, "{}: {up:?}", m.name);
        }
        // the lower left corner of the picture is the lower left corner of the shape
        let p = &d.prims[0];
        let low = (0..p.positions.len()).min_by(|a, b| {
            let k = |i: &usize| p.positions[*i][0] + p.positions[*i][1];
            k(a).total_cmp(&k(b))
        });
        assert_eq!(p.uv0[low.expect("vertex")], [0.0, 1.0], "{}", m.name);
    }
    assert_eq!(n, 2);
}

#[test]
fn made_meshes_get_uvs_where_a_picture_is() {
    let src = "mat P base_tex=\"p.png\"\nmat Q base=1,0,0\nmesh c cube size=1\n\
               obj A mat=P scale=2\ngeo A i=ico r=1 sub=3\nobj B mat=Q\ngeo B i=ico r=1 sub=3\n\
               obj C mesh=c uv=box,0.5 scale=3\nobj D mesh=c uv=auto\n";
    let s = kiln_lang::parse(src).unwrap_or_else(|e| panic!("{e:?}"));
    let (s, st) = kiln_io::geo::lowered(&s, &mut kiln_io::glb::Assets::new("."));
    assert!(st.iter().all(|x| x.err.is_none()), "{st:?}");
    let mesh = |n: &str| {
        let o = s.objects.iter().find(|o| o.name == n).expect(n);
        assert!(o.uv.is_none());
        let kiln_ir::ObjKind::Mesh(m) = &o.kind else {
            panic!()
        };
        let MeshSrc::Inline(d) = &s.mesh(m.mesh).expect("mesh").src else {
            panic!()
        };
        (**d).clone()
    };
    assert_eq!(
        mesh("A").prims[0].uv0.len(),
        mesh("A").prims[0].positions.len()
    );
    assert!(mesh("B").prims[0].uv0.is_empty(), "no picture, no UVs");
    for n in ["A", "C"] {
        assert!(ups(&mesh(n))
            .iter()
            .all(|(out, up)| out[2].abs() > dot(*out, *out).sqrt() * 0.5 || up[2] > 0.0));
    }
    // a 3 metre side has 6 pictures of half a metre
    let u = |d: &MeshData| {
        let v = d.prims[0].uv0.iter().map(|t| t[0]);
        v.clone().fold(f32::MIN, f32::max) - v.fold(f32::MAX, f32::min)
    };
    assert_eq!(u(&mesh("C")), 6.0);
    let d = mesh("D");
    assert!(d.prims[0]
        .uv0
        .iter()
        .flatten()
        .all(|x| (0.0..=1.0).contains(x)));
}

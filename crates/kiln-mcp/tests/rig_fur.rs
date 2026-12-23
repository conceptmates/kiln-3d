//! Fur on Kiln's own rigs (`bone` lines, `armature=`): the rig step hands on a posed mesh for every frame, and the strands
//! must stand on the same spots of the skin in all of them. On the CPU.
use kiln_ir::strands::{grow_posed, Grown, Skin};
use kiln_ir::{MeshData, MeshSrc, ObjKind, PrimData};
use kiln_mcp::riglower;

/// An arm along z, two metres long: 24 x 40 quads, bent at its middle by the bone `lower`, one degree per frame.
fn scene() -> kiln_ir::Scene {
    let mut s = kiln_lang::parse(
        "kiln 1\nscene arm\ntimeline fps=24 frames=0..90\nmat fur base=0.4,0.3,0.2\nmesh arm cube size=1 mat=fur\nobj Rig\n\
         bone Rig.upper head=0,0,0 tail=0,0,1\nbone Rig.lower head=0,0,1 tail=0,0,2 parent=upper connect\n\
         pose Rig.lower frame=0 rot=0,0,0 order=XYZ\npose Rig.lower frame=90 rot=90,0,0 order=XYZ\n\
         obj Arm mesh=arm armature=Rig parent=Rig\n\
         strands Arm count=20000 length=0.05\nstrands Arm count=20000 length=0.1 near=0,-0.1,1.7,0.2",
    )
    .unwrap();
    let mut p = PrimData::default();
    for k in 0..=40u32 {
        for i in 0..24u32 {
            let (a, z) = (i as f32 * std::f32::consts::TAU / 24.0, k as f32 / 20.0);
            p.positions.push([0.1 * a.cos(), 0.1 * a.sin(), z]);
            p.normals.push([a.cos(), a.sin(), 0.0]);
            let w = ((z - 0.8) / 0.4).clamp(0.0, 1.0);
            p.joints.push([0, 1, 0, 0]);
            p.weights.push([1.0 - w, w, 0.0, 0.0]);
            if k < 40 {
                let (b, c, d) = (k * 24 + (i + 1) % 24, (k + 1) * 24 + i, (k + 1) * 24 + (i + 1) % 24);
                p.indices.extend([k * 24 + i, b, d, k * 24 + i, d, c]);
            }
        }
    }
    s.meshes[0].src = MeshSrc::Inline(Box::new(MeshData { prims: vec![p] }));
    s.meshes[0].extras.insert("kiln_joints".into(), serde_json::json!(["upper", "lower"]));
    s
}

/// The arm's posed vertices at `frame`, and its two coats.
fn coats(s: &kiln_ir::Scene, frame: f32) -> (Vec<[f32; 3]>, Vec<[u32; 3]>, Vec<Grown>) {
    let dir = std::path::Path::new(".");
    let anim = kiln_oracle::Anim::load(s, &mut kiln_io::glb::Assets::new(dir));
    let (low, warn) = riglower::lowered(s, dir, &anim, frame, &mut riglower::RigCache::default());
    assert!(warn.is_empty(), "{warn:?}");
    let o = low.objects.iter().find(|o| o.name == "Arm").unwrap();
    let ObjKind::Mesh(mi) = &o.kind else { panic!() };
    let MeshSrc::Inline(d) = &low.meshes.iter().find(|m| m.id == mi.mesh).unwrap().src else { panic!("not posed") };
    let p = &d.prims[0];
    let tris: Vec<[u32; 3]> = p.indices.as_chunks::<3>().0.to_vec();
    let skin = Skin { positions: &p.positions, normals: &p.normals, uvs: &[], tris: &tris };
    let g = o.strands.iter().map(|s| grow_posed(s, 0, &skin, [1.0; 3], &|_| 1.0)).collect();
    (p.positions.clone(), tris, g)
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>().sqrt()
}

#[test]
fn fur_on_a_rig_stays_on_its_spots_of_the_skin() {
    let s = scene();
    let (_, _, rest) = coats(&s, 0.0);
    let (_, _, a) = coats(&s, 30.0);
    assert!(rest[1].roots.len() > 300, "the patch near= has only {} strands", rest[1].roots.len());
    for frame in [30.0, 32.0, 45.0, 90.0] {
        let (pos, tris, g) = coats(&s, frame);
        for (coat, (g, r)) in g.iter().zip(&rest).enumerate() {
            assert_eq!(g.roots, r.roots, "coat {coat} at {frame} degrees: other strands or other spots");
            let w = g.segs + 1;
            for (root, c) in g.roots.iter().zip(g.points.chunks_exact(w)) {
                let [p, q, t] = tris[root.tri as usize].map(|i| pos[i as usize]);
                let on: [f32; 3] = std::array::from_fn(|k| p[k] + (q[k] - p[k]) * root.bary[0] + (t[k] - p[k]) * root.bary[1]);
                assert!(dist(on, c[0]) < 1e-4, "coat {coat} at {frame} degrees: a root is {} off the skin", dist(on, c[0]));
            }
            // carried over, not grown anew: every strand keeps its length
            let len = |g: &Grown, i: usize| g.points[i * w..(i + 1) * w].windows(2).map(|p| dist(p[0], p[1])).sum::<f32>();
            let off = (0..g.roots.len()).map(|i| (len(g, i) - len(r, i)).abs()).fold(0.0, f32::max);
            assert!(off < 1e-4, "coat {coat} at {frame} degrees: a strand is {off} longer or shorter");
        }
    }
    // Two degrees move the end of the arm, a metre from its bend, by 35 mm, and no tip further than its skin and turn.
    let (_, _, b) = coats(&s, 32.0);
    let far = a[0].points.iter().zip(&b[0].points).map(|(a, b)| dist(*a, *b)).fold(0.0, f32::max);
    assert!(far < 0.045, "a tip moved {far} m in two degrees");
}

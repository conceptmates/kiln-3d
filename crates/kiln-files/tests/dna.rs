//! MetaHuman files: Epic's own test files (OpenRigLogic, MIT), and a small head written here.
use kiln_files::dna::{Dna, Group, Lines, Lods, Shell, Target};
use kiln_files::{model, parse, Model, Opts};

const OLD: &[u8] = include_bytes!("data/openriglogic-2.1.dna");
const NEW: &[u8] = include_bytes!("data/openriglogic-2.7.dna");

type V3 = [f32; 3];
type M3 = [[f32; 3]; 3];

/// With bones and shape keys.
fn rig() -> Opts {
    Opts { bones: true, ..Default::default() }
}
fn face(text: &str) -> Opts {
    Opts { face: text.into(), fps: Some(24.0), ..Default::default() }
}

fn near(a: V3, b: V3) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5)
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
/// Row times matrix, as in Epic's code.
fn by(v: V3, m: M3) -> V3 {
    [0, 1, 2].map(|k| (0..3).map(|i| v[i] * m[i][k]).sum())
}

/// How each sense of a file's axis looks in glTF.
fn sense(w: u16) -> V3 {
    [[1., 0., 0.], [-1., 0., 0.], [0., 1., 0.], [0., -1., 0.], [0., 0., 1.], [0., 0., -1.]][usize::from(w)]
}

/// A roof of two faces over the neck and the jaw, given in glTF's space in metres, written in a file with these axes.
fn head(version: u16, axes: [u16; 3], unit: f32) -> Dna {
    let to = axes.map(sense);
    let hand = dot(cross(to[0], to[1]), to[2]);
    let file = |p: V3| to.map(|t| dot(t, p) / unit);
    let turn = |deg: V3| to.map(|t| dot(t, deg) * hand);
    let ring = |r: [u32; 4]| if hand < 0.0 { r.into_iter().rev().collect() } else { r.to_vec() };
    let level = |n: u16| Lods { rows: vec![0, 1], lists: vec![(0..n).collect(), vec![0]] };
    let flat = |l: f32| [0.0, l, l * 0.5].map(|v| v);
    Dna {
        version: [2, version],
        name: "Mia".into(),
        kind: [5, 1, 30],
        meta: vec![("made".into(), "here".into())],
        units: [u16::from(unit == 1.0), 0],
        axes,
        turns: if version > 6 { [0, 1, 1, 1] } else { [0; 4] },
        clock: 0,
        levels: [2, 0],
        words: ["A".into(), "db".into()],
        lods: [level(2), level(1), level(1), level(1)],
        gui: vec!["jaw".into()],
        raw: vec!["jawOpen".into(), "smile".into()],
        joints: vec!["neck".into(), "jaw".into()],
        shapes: vec!["grin".into()],
        maps: vec!["wrinkle".into()],
        meshes: vec!["head".into(), "head_far".into()],
        mesh_shapes: [vec![0], vec![0]],
        parents: vec![0, 0],
        rest: [vec![file([0.0, 1.5, 0.0]), file([0.0, 0.1, 0.05])], vec![turn([0.0, 30.0, 0.0]), turn([20.0, 0.0, 0.0])]],
        psds: 1,
        from_gui: Lines { from: vec![0, 0], to: vec![0, 1], low: vec![0.0, -1.0], high: vec![1.0, 0.0], slope: vec![1.0, -2.0], cut: vec![0.0, 0.0] },
        // both controls at once
        psd_rows: vec![2, 2],
        psd_cols: vec![0, 1],
        psd_values: vec![2.0, 1.0],
        size: [18, 3],
        groups: vec![Group { rows: vec![2, 1], from: vec![0, 2], to: vec![9 + 3, 9], values: vec![25.0, -4.0, 0.5, 0.0], joints: vec![1] }],
        shape_rows: vec![1, 0],
        shape_from: vec![1],
        shape_to: vec![0],
        map_rows: vec![1, 0],
        map_lines: Lines { from: vec![2], to: vec![0], low: vec![0.0], high: vec![1.0], slope: vec![1.0], cut: vec![0.0] },
        shells: vec![
            Shell {
                pos: [[-0.1, 1.7, 0.0], [0.1, 1.7, 0.0], [0.1, 1.7, 0.1], [-0.1, 1.7, 0.1], [0.1, 1.6, 0.2], [-0.1, 1.6, 0.2]].map(file).to_vec(),
                uv: [flat(1.0).to_vec(), flat(0.25).to_vec()],
                nor: vec![to.map(|t| dot(t, [0.0, 1.0, 0.0])), to.map(|t| dot(t, [0.0, 0.8, 0.6]))],
                corners: [vec![0, 3, 2, 1, 3, 5, 4, 2], vec![0, 1, 2, 0, 1, 2, 0, 1], vec![0, 0, 0, 0, 1, 1, 1, 1]],
                faces: vec![ring([0, 1, 2, 3]), ring([4, 5, 6, 7])],
                most: 6,
                skin: vec![(vec![0.75, 0.25], vec![1, 0]); 6],
                targets: vec![Target { moves: vec![file([0.0, 0.02, 0.0])], points: vec![4], channel: 0 }],
            },
            Shell { corners: [vec![0], vec![0], vec![0]], pos: vec![[0.0; 3]], uv: [vec![0.0], vec![0.0]], nor: vec![[0.0; 3]], ..Default::default() },
        ],
        skipped: vec![],
    }
}

#[test]
fn epics_files_read_and_come_out_the_same() {
    let d = Dna::read(OLD).unwrap();
    assert_eq!((d.name.as_str(), d.version, d.axes, d.units), ("test", [2, 1], [1, 2, 4], [1, 1]));
    assert_eq!(d.meta[1], ("key-B".into(), "value-B".into()));
    assert_eq!((d.joints.len(), d.raw.len(), d.psds), (9, 9, 12));
    assert_eq!(d.meshes, ["MA", "MB", "MC"]);
    assert_eq!(d.parents, [0, 0, 0, 1, 1, 4, 2, 4, 2]);
    assert_eq!(d.psd_values[..5], [1.0, 0.9, 0.9, 0.6, 1.0]);
    assert_eq!((d.groups[0].to.as_slice(), d.groups[0].values[20]), ([2, 3, 5].as_slice(), 1.0));
    assert_eq!(d.shells[1].skin[1], (vec![0.8, 0.2], vec![3, 4]));
    assert_eq!(d.shells[0].targets[0].moves[2], [9.0; 3]);
    assert!(d.write() == OLD, "2.1 is written another way than Epic does");

    let n = Dna::read(NEW).unwrap();
    assert_eq!((n.turns, n.version), ([3, 1, u32::MAX, 1], [2, 7]));
    assert_eq!(n.skipped, ["mlbh 1.0", "rbfb 1.0", "rbfe 1.0", "jbmd 1.0", "twsw 1.0", "mlbe 1.0"]);
    let same = |d: &Dna| Dna { version: [2, 1], turns: [0; 4], skipped: vec![], ..d.clone() };
    assert!(same(&n) == same(&d), "the same figure in both files");
    // the parts Kiln reads lie in 2.7 as Epic writes them: only the list of parts and what stands behind them differ
    let again = n.write();
    let part = |b: &[u8], id: &[u8]| {
        let i = b.windows(4).position(|w| w == id).unwrap();
        let at = |k: usize| u32::from_be_bytes(b[i + k..i + k + 4].try_into().unwrap()) as usize;
        b[at(8)..at(8) + at(12)].to_vec()
    };
    for id in [b"desc", b"defn", b"bhvr", b"geom", b"dsce"] {
        assert!(part(&again, id) == part(NEW, id), "{}", String::from_utf8_lossy(id));
    }

    // its right is our -x; two meshes at the finest level
    let m = d.model(None).unwrap();
    assert_eq!(m.meshes.len(), 2);
    assert_eq!(m.meshes[0].prims[0].pos[0], [-7.0, 7.0, 7.0]);
    assert_eq!(m.nodes[5].parent, Some(4));
}

#[test]
fn every_version_comes_back() {
    for v in [1, 2, 4, 6, 7, 8] {
        let mut d = head(v, [0, 2, 4], 0.01);
        d.clock = u8::from(v == 8);
        assert_eq!(Dna::read(&d.write()).unwrap(), d, "2.{v}");
    }
}

/// Whatever way a file counts, the figure is the same.
#[test]
fn axes_units_and_the_hand_of_the_space() {
    let want = head(4, [0, 2, 4], 1.0).model(None).unwrap();
    let p = &want.meshes[0].prims[0];
    assert!(near(p.pos[0], [-0.1, 1.7, 0.0]) && p.pos.len() == 8 && p.idx.len() == 12, "{p:?}");
    // the jaw: 1.5 up, then turned by 30 degrees to the left with the neck
    let jaw = want.world(1);
    let (s, c) = 30f64.to_radians().sin_cos();
    for (k, x) in [0.05 * s, 1.6, 0.05 * c].into_iter().enumerate() {
        assert!((jaw[k][3] - x).abs() < 1e-6, "{jaw:?}");
    }
    for (version, axes, unit) in [(1, [1, 2, 4], 0.01), (4, [1, 5, 2], 0.01), (7, [0, 5, 2], 1.0), (8, [4, 0, 2], 0.01), (2, [3, 4, 1], 1.0)] {
        let m = parse("dna", &head(version, axes, unit).write(), &rig()).unwrap();
        let q = &m.meshes[0].prims[0];
        assert_eq!((q.pos.len(), q.idx.len(), &m.meshes[0].targets), (8, 12, &want.meshes[0].targets), "{axes:?}");
        for t in q.idx.chunks(3) {
            let [a, b, c] = [0, 1, 2].map(|k| q.pos[t[k] as usize]);
            assert!(dot(cross(sub(b, a), sub(c, a)), q.nor[t[0] as usize]) > 0.0, "{axes:?}: a face looks inwards");
        }
        for (i, a) in p.pos.iter().enumerate() {
            let j = q.pos.iter().zip(&q.nor).position(|(b, n)| near(*a, *b) && near(p.nor[i], *n)).unwrap_or_else(|| panic!("{axes:?}: {a:?}"));
            assert_eq!((p.uv[i], p.weights[i], p.joints[i]), (q.uv[j], q.weights[j], q.joints[j]), "{axes:?}");
            assert!(near(p.targets[0][i], q.targets[0][j]), "{axes:?}");
        }
        for i in 0..2 {
            let (a, b) = (want.world(i), m.world(i));
            assert!((0..3).all(|r| (0..4).all(|c| (a[r][c] - b[r][c]).abs() < 1e-6)), "{axes:?} joint {i}: {a:?} {b:?}");
        }
    }
    // a bone's matrix takes the mesh back to the bone
    let w = want.world(1);
    let b = want.skins[0].ibm[1];
    let back = |p: [f64; 3]| [0, 1, 2].map(|r| (0..3).map(|k| f64::from(b[k * 4 + r]) * p[k]).sum::<f64>() + f64::from(b[12 + r]));
    assert!(back([w[0][3], w[1][3], w[2][3]]).iter().all(|x| x.abs() < 1e-6));
}

/// Turns about three axes, against the matrices as Epic's code multiplies them.
#[test]
fn three_turns_in_every_order() {
    let orders = [[0, 1, 2], [0, 2, 1], [1, 0, 2], [1, 2, 0], [2, 0, 1], [2, 1, 0]];
    let angles = [0.4f32, -0.7, 1.1];
    for axes in [[0, 2, 4], [1, 2, 4], [1, 5, 2]] {
        for (o, order) in orders.iter().enumerate() {
            for signs in [[1, 1, 1], [1, u32::MAX, 1], [u32::MAX, 1, u32::MAX]] {
                let mut d = head(7, axes, 1.0);
                d.units[1] = 1;
                d.turns = [o as u32, signs[0], signs[1], signs[2]];
                d.rest[1][0] = angles;
                let m = d.model(None).unwrap();
                let one = |i: usize| -> M3 {
                    let (s, c) = (angles[i] * signs[i] as i32 as f32).sin_cos();
                    [[[1., 0., 0.], [0., c, s], [0., -s, c]], [[c, 0., -s], [0., 1., 0.], [s, 0., c]], [[c, s, 0.], [-s, c, 0.], [0., 0., 1.]]][i]
                };
                let to = axes.map(sense);
                for v in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
                    // turned in the file's space, and then ours; ours, and then turned
                    let want = by(order.iter().fold(v, |v, i| by(v, one(*i))), to);
                    let r = model::mat3(m.nodes[0].r.map(f64::from));
                    let p = by(v, to);
                    let got = [0, 1, 2].map(|k| (0..3).map(|i| r[k][i] as f32 * p[i]).sum());
                    assert!(near(want, got), "{axes:?} {order:?} {signs:?}: {want:?} {got:?}");
                }
            }
        }
    }
}

#[test]
fn the_four_strongest_bones_stay() {
    let mut d = head(4, [0, 2, 4], 0.01);
    (d.joints, d.parents) = ((0..6).map(|i| format!("b{i}")).collect(), vec![0; 6]);
    d.rest = [vec![[0.0; 3]; 6], vec![[0.0; 3]; 6]];
    d.shells[0].skin[0] = (vec![0.05, 0.3, 0.1, 0.25, 0.1, 0.2], vec![0, 1, 2, 3, 4, 5]);
    d.shells[0].skin[1] = (vec![], vec![]);
    let m = d.model(None).unwrap();
    let p = &m.meshes[0].prims[0];
    let at = |v: V3| p.pos.iter().position(|q| near(*q, v)).unwrap();
    let i = at([-0.1, 1.7, 0.0]);
    assert_eq!(p.joints[i], [1, 3, 5, 2]);
    assert!((p.weights[i][0] - 0.3 / 0.85).abs() < 1e-6 && (p.weights[i].iter().sum::<f32>() - 1.0).abs() < 1e-6);
    assert_eq!(p.weights[at([0.1, 1.7, 0.0])], [1.0, 0.0, 0.0, 0.0]);
    assert!(m.notes.iter().any(|n| n.contains("up to 6 bones") && n.contains("15 %")), "{:?}", m.notes);
}

#[test]
fn controls_move_joints_shapes_and_maps() {
    let d = head(4, [0, 2, 4], 0.01);
    let f = d.face(&[1.0, 0.0]);
    assert_eq!((f.joints[1], f.shapes[0], f.maps[0]), ([0.5, 0.0, 0.0, 25.0, 0.0, 0.0, 0.0, 0.0, 0.0], 0.0, 0.0));
    // the correction for both is 2 * 0.25 * 0.5
    let f = d.face(&[0.25, 0.5]);
    assert_eq!((f.joints[1][3], f.shapes[0], f.maps[0]), (25.0 * 0.25 - 4.0 * 0.25, 0.5, 0.25));
    assert_eq!(f.joints[0], [0.0; 9]);
    // a correction is no more than 1, whatever comes in
    assert_eq!(d.face(&[1.0, 1.0]).maps[0], 1.0);
    assert_eq!(d.from_panel(&[0.5]), [0.5, 0.0]);
    assert_eq!(d.from_panel(&[-0.25]), [0.0, 0.5]);
}

/// A broken file is an error or a figure, never a crash and never a heap of memory.
#[test]
fn broken_files() {
    let whole = |b: &[u8], o: &Opts| {
        let m: Model = Dna::read(b).and_then(|d| { d.face(&[1.0; 12]); d.from_panel(&[0.5; 12]); d.model(None) })?;
        Ok::<_, kiln_files::Error>(m.glb().len() + parse("dna", b, o)?.glb().len())
    };
    for (name, b) in [("2.1", OLD.to_vec()), ("2.7", NEW.to_vec()), ("head", head(4, [0, 2, 4], 0.01).write())] {
        let first = Dna::read(&b).unwrap().raw.first().cloned().unwrap_or("rest".into());
        let o = face(&format!("0:rest 3:{first},0.5"));
        let all = |b: &[u8]| whole(b, &o);
        assert!(all(&b).is_ok(), "{name}");
        for n in 0..b.len() {
            let mut x = b.clone();
            for v in [0xff, 0x7f, 0x01, 0x00] {
                x[n] = v;
                let _ = all(&x);
            }
            if name == "head" {
                assert!(all(&b[..n]).is_err(), "cut at {n}");
            } else if n % 7 == 0 {
                let _ = all(&b[..n]);
            }
        }
    }
    let wrong = |f: &dyn Fn(&mut Dna)| {
        let mut d = head(4, [0, 2, 4], 0.01);
        f(&mut d);
        whole(&d.write(), &face("")).unwrap_err().0
    };
    assert!(wrong(&|d| d.parents = vec![1, 0]).contains("hangs on itself"));
    assert!(wrong(&|d| d.axes = [0, 1, 2]).contains("axes"));
    assert!(wrong(&|d| d.shells[0].corners[0][3] = 6).contains("mesh head"));
    assert!(wrong(&|d| d.shells[0].skin[2].1[0] = 2).contains("mesh head"));
    assert!(wrong(&|d| d.shells.truncate(1)).contains("names"));
    assert_eq!(parse("dna", b"DNB\0", &Opts::default()).unwrap_err().0, "not a .dna file");
    let e = parse("dna", b"DNA\0\x01\0\x05", &Opts::default()).unwrap_err().0;
    assert!(e.contains("1.5"), "{e}");
}

fn about(axis: usize, deg: f64) -> [f64; 4] {
    let (s, c) = (deg.to_radians() / 2.0).sin_cos();
    let mut q = [0.0, 0.0, 0.0, c];
    q[axis] = s;
    q
}

/// A pose gives the meshes the shape the rig would, whatever the axes and the unit of the file.
#[test]
fn a_pose_bends_the_meshes_as_the_rig_does() {
    for (version, axes, unit) in [(4, [0, 2, 4], 0.01), (1, [1, 2, 4], 0.01), (8, [4, 0, 2], 0.01), (2, [3, 4, 1], 1.0)] {
        let mut d = head(version, axes, unit);
        d.raw = ["CTRL_expressions.jawOpen", "CTRL_expressions.browRaiseInL"].map(String::from).to_vec();
        // the jaw goes 4 mm to the front, turns down by 25 degrees and gets a tenth wider
        let to = axes.map(sense);
        let hand = dot(cross(to[0], to[1]), to[2]);
        let by = [to.map(|t| t[2] * 0.004 / unit), to.map(|t| t[0] * 25.0 * hand), to.map(|t| t[0].abs() * 0.1)];
        d.groups = vec![Group { rows: vec![9, 0], from: vec![0], to: (9..18).collect(), values: by.concat(), joints: vec![1] }];
        let b = d.write();
        let still = parse("dna", &b, &face("")).unwrap();
        assert_eq!((still.nodes.len(), still.skins.len(), still.meshes[0].targets.len(), still.clips.len()), (1, 0, 0, 0));
        let m = parse("dna", &b, &face("jawopen + brow_raise_in,0.5")).unwrap();
        assert_eq!((m.nodes.len(), m.meshes[0].targets.len(), m.clips.len()), (1, 0, 0));

        let neck = model::trs([0.0, 1.5, 0.0], about(1, 30.0), [1.0; 3]);
        let jaw = |z, deg, wide| model::mul(&neck, &model::trs([0.0, 0.1, z], about(0, deg), [wide, 1.0, 1.0]));
        let (old, new) = (jaw(0.05, 20.0, 1.0), jaw(0.054, 45.0, 1.1));
        let (a, b) = (&still.meshes[0].prims[0], &m.meshes[0].prims[0]);
        assert_eq!((&a.idx, &a.uv), (&b.idx, &b.uv));
        for (p, q) in a.pos.iter().zip(&b.pos) {
            let mut p = p.map(f64::from);
            // the brow lifts this point, half of the way
            p[1] += if near(p.map(|x| x as f32), [0.1, 1.6, 0.2]) { 0.01 } else { 0.0 };
            let at = [0, 1, 2].map(|k| p[k] - old[k][3]);
            let own = [0, 1, 2].map(|c| (0..3).map(|r| old[r][c] * at[r]).sum::<f64>());
            // three quarters of it hang on the jaw, the rest on the neck
            let want = [0, 1, 2].map(|r| (0.25 * p[r] + 0.75 * ((0..3).map(|c| new[r][c] * own[c]).sum::<f64>() + new[r][3])) as f32);
            assert!(near(want, *q), "{axes:?}: {want:?} {q:?}");
        }
        for t in b.idx.chunks(3) {
            let [x, y, z] = [0, 1, 2].map(|k| b.pos[t[k] as usize]);
            let way = cross(sub(y, x), sub(z, x));
            assert!(t.iter().all(|i| dot(way, b.nor[*i as usize]) > 0.8 * dot(way, way).sqrt()), "{axes:?}: a normal looks away");
        }
    }
}

/// Poses after one another: shape keys, enough of them for the arc of the jaw, and weights that start and stop slowly.
#[test]
fn a_movement_goes_the_true_way() {
    let mut d = head(4, [0, 2, 4], 0.01);
    d.raw = vec!["jawOpen".into(), "browRaiseInL".into()];
    let b = d.write();
    let read = |text: &str| parse("dna", &b, &face(text)).unwrap();
    let m = read("2:rest 14:jawOpen 20:jawOpen 44:rest");
    let (mesh, p) = (&m.meshes[0], &m.meshes[0].prims[0]);
    let [(0, model::Keys::Shape(rows))] = &m.clips[0].tracks[..] else { panic!("{:?}", m.clips) };
    assert_eq!((rows.len(), mesh.targets.len(), p.targets.len(), p.target_nor.len()), (13 + 1 + 24, 4, 4, 4));
    assert!(rows.windows(2).all(|r| r[0].0 < r[1].0) && (rows[0].0 - 2.0 / 24.0).abs() < 1e-6 && (rows[37].0 - 44.0 / 24.0).abs() < 1e-6);
    for (t, w) in rows {
        let f = t * 24.0;
        let u = if f < 14.0 { (f - 2.0) / 12.0 } else if f < 20.0 { 1.0 } else { (44.0 - f) / 24.0 };
        let want = read(&format!("jawOpen,{}", (u * u * (3.0 - 2.0 * u)).clamp(0.0, 1.0)));
        let want = &want.meshes[0].prims[0];
        let sum = |a: &[V3], by: &[Vec<V3>], i: usize| [0, 1, 2].map(|k| a[i][k] + w.iter().zip(by).map(|(w, t)| w * t[i][k]).sum::<f32>());
        for i in 0..p.pos.len() {
            let (at, nor) = (sum(&p.pos, &p.targets, i), sum(&p.nor, &p.target_nor, i));
            let off = sub(at, want.pos[i]);
            assert!(dot(off, off).sqrt() < 2.2e-4, "frame {f}: {at:?} {:?}", want.pos[i]);
            assert!(dot(nor, want.nor[i]) > 0.999, "frame {f}: {nor:?} {:?}", want.nor[i]);
        }
    }
    // a small way is straight enough, and what does not move has no shapes
    assert_eq!(read("0:rest 9:jawOpen,0.1").meshes[0].targets.len(), 1);
    let none = read("0:rest 9:rest");
    assert!(none.meshes[0].targets.is_empty() && none.clips.is_empty());
}

#[test]
fn words_and_controls_of_a_face() {
    let names = ["mouthCornerPullL", "mouthCornerPullR", "eyeCheekRaiseL", "eyeCheekRaiseR", "mouthDimpleL", "mouthDimpleR", "jawOpen", "eyeBlinkL", "eyeBlinkR", "browRaiseInL"];
    let d = Dna { raw: names.map(|n| format!("CTRL_expressions.{n}")).to_vec(), ..Default::default() };
    let (p, lacks) = d.poses(" Smile,0.5 ").unwrap();
    let near = |a: &[f32], b: &[f32]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6);
    assert!(p[0].0 == 0.0 && near(&p[0].1, &[0.425, 0.425, 0.275, 0.275, 0.1, 0.1, 0.0, 0.0, 0.0, 0.0]), "{p:?}");
    assert_eq!(lacks, ["eyeSquintInner"]);
    // a side of its own, and no more than all
    let (p, _) = d.poses("0:eyeBlink,0.6+eyeBlinkL,0.7 7.5:jaw_open").unwrap();
    assert!(p[1].0 == 7.5 && near(&p[0].1[6..], &[0.0, 1.0, 0.6, 0.0]) && near(&p[1].1[6..], &[1.0, 0.0, 0.0, 0.0]), "{p:?}");
    for (text, says) in [
        ("mouthCornerPul", "like it: mouthCornerPull"),
        ("smile,1.5", "0 to 1"),
        ("smile,much", "0 to 1"),
        ("0:rest smile", "after its frame"),
        ("-1:rest 3:smile", "after its frame"),
        ("5:rest 5:smile", "frames go up"),
        ("", "smile,0.6"),
    ] {
        let e = d.poses(text).unwrap_err().0;
        assert!(e.contains(says), "{text}: {e}");
    }
    assert!(Dna::default().poses("smile").unwrap_err().0.contains("no controls for a face"));
    // two hundred shapes are enough for a speech
    let mut d = head(4, [0, 2, 4], 0.01);
    d.raw[1] = "browRaiseInL".into();
    let long: Vec<String> = (0..300).map(|i| format!("{i}:jawOpen,{}", i as f32 / 300.0)).collect();
    assert!(parse("dna", &d.write(), &face(&long.join(" "))).unwrap_err().0.contains("more than 200 shapes"));
}

#[test]
fn films_over_the_eyes_stay_out() {
    let mut d = head(4, [0, 2, 4], 0.01);
    d.meshes[0] = "eyeshell_lod0_mesh".into();
    let m = parse("dna", &d.write(), &Opts::default()).unwrap();
    assert!(m.meshes.is_empty() && m.notes[0].contains("eyeshell_lod0_mesh"), "{:?}", m.notes);
    assert_eq!(parse("dna", &d.write(), &rig()).unwrap().meshes.len(), 1);
    let both = Opts { bones: true, ..face("rest") };
    assert!(parse("dna", &d.write(), &both).unwrap_err().0.contains("one of the two"));
}

/// How long a file as large as a MetaHuman's head takes, and how large the .glb gets:
/// `cargo test -p kiln-files --test dna -- --ignored --nocapture`; the file stays in target/tmp.
#[test]
#[ignore = "a measurement"]
fn as_large_as_a_metahuman() {
    let mut d = head(4, [0, 2, 4], 0.01);
    let (w, h, bones, keys) = (160usize, 150usize, 870usize, 700usize);
    d.joints = (0..bones).map(|i| format!("FACIAL_{i}")).collect();
    d.parents = (0..bones).map(|i| (i / 3) as u16).collect();
    d.rest = [vec![[0.1, 0.4, 0.2]; bones], vec![[1.0, -2.0, 3.0]; bones]];
    d.shapes = (0..keys).map(|i| format!("key_{i}")).collect();
    let on = |x: usize, y: usize| {
        let (a, b) = (x as f32 / (w - 1) as f32 * std::f32::consts::TAU, y as f32 / (h - 1) as f32 * std::f32::consts::PI);
        [a.sin() * b.sin(), b.cos(), a.cos() * b.sin()]
    };
    let grid = || (0..h).flat_map(|y| (0..w).map(move |x| (x, y)));
    let s = &mut d.shells[0];
    s.nor = grid().map(|(x, y)| on(x, y)).collect();
    s.pos = s.nor.iter().map(|p| p.map(|v| v * 10.0)).collect();
    s.uv = [grid().map(|(x, _)| x as f32 / w as f32).collect(), grid().map(|(_, y)| y as f32 / h as f32).collect()];
    s.corners = [0, 1, 2].map(|_| (0..(w * h) as u32).collect());
    s.faces = (0..h - 1).flat_map(|y| (0..w - 1).map(move |x| [y * w + x, y * w + w + x, y * w + w + x + 1, y * w + x + 1].map(|i| i as u32).to_vec())).collect();
    s.skin = (0..w * h).map(|i| (vec![0.3, 0.2, 0.15, 0.1, 0.1, 0.05, 0.05, 0.05], (0..8).map(|k| ((i / 40 + k * 7) % bones) as u16).collect())).collect();
    s.targets = (0..keys).map(|k| Target { moves: vec![[0.1, 0.0, 0.05]; 1500], points: (0..1500).map(|i| ((k * 31 + i * 3) % (w * h)) as u32).collect(), channel: k as u16 }).collect();
    let at = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("large.dna");
    let b = d.write();
    std::fs::write(&at, &b).unwrap();
    let t = std::time::Instant::now();
    let m = kiln_files::read(&at, &rig()).unwrap();
    let read = t.elapsed();
    let glb = m.glb().len();
    let t2 = std::time::Instant::now();
    let f = kiln_files::read(&at, &face("0:rest 12:jawOpen 40:rest")).unwrap();
    println!("with a movement: {:.2?}, {} shapes, glb {:.1} MB", t2.elapsed(), f.meshes[0].targets.len(), f.glb().len() as f64 / 1e6);
    println!("{}: {:.1} MB, read {read:.2?}, glb {:.1} MB in {:.2?}; {} points, {:?}", at.display(), b.len() as f64 / 1e6, glb as f64 / 1e6, t.elapsed() - read, m.meshes[0].prims[0].pos.len(), m.notes);
}

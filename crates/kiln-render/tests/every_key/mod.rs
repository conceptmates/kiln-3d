//! Every property a track can name, on every kind of object: two frames must differ, or `kiln_ir::keys::idle` must have
//! said that the keys do nothing. Shared by the tests of the native engines, the Blender bridge and standalone Cycles.
use kiln_ir::*;

pub struct Case {
    /// `thing.prop`.
    pub name: String,
    pub scene: Scene,
    /// The scene's own notes say these keys do nothing.
    pub idle: bool,
}

const WORLD: &str = "kiln 1\nscene k\ntimeline fps=10 frames=0..10\nrender res=64x36 view=Standard\nworld color=0.1,0.1,0.12\n\
    mat grey base=0.6,0.6,0.6 rough=0.7\nmat red base=0.7,0.12,0.08 rough=0.6\nmesh floor plane size=30\nmesh box cube size=0.8\n\
    obj Floor mesh=floor mat=grey\nobj Post mesh=box pos=-0.9,0.9,0.7 scale=0.3,0.3,1.8 mat=red\n";
const CAM: &str = "cam C pos=0,-5,2.6 rot=68,0,0 lens=32\n";
const SUN: &str = "light Day sun strength=3 rot=40,0,30\n";

/// What is keyed: its lines, and whether it is the camera or the only light.
const THINGS: [(&str, &str, bool, bool); 17] = [
    ("mesh", "obj T mesh=box pos=0.4,0,0.6 rot=0,0,20 mat=red", false, false),
    ("shape", "obj T mesh=box pos=0.4,0,0.6 mat=red", false, false),
    ("parent", "obj T pos=0.4,0,0.2\nobj Kid mesh=box parent=T pos=0.3,0,0.4 mat=red", false, false),
    ("empty", "obj T pos=0.4,0,0.2", false, false),
    ("point", "light T point power=120 radius=0.02 pos=0.6,-0.4,2.4", false, true),
    ("sun", "light T sun strength=2 angle=0.5 rot=40,0,30", false, true),
    ("spot", "light T spot power=300 cone=35 radius=0.02 pos=-0.4,-0.4,3.4", false, true),
    ("area", "light T area power=90 size=0.3 pos=0.5,-0.6,2.4 rot=15,0,0", false, true),
    ("panel", "light T area power=90 shape=rectangle size=0.3,0.6 pos=0.5,-0.6,2.4 rot=15,0,0", false, true),
    ("warm", "light T area power=90 size=0.4 temp=2700 soft=0.5 spread=60 pos=0.5,-0.6,2.4 rot=15,0,0", false, true),
    ("disk", "light T area power=90 shape=disk size=0.4 pos=0.5,-0.6,2.4 rot=15,0,0", false, true),
    ("late", "obj T mesh=box pos=0.4,0,0.6 mat=red hide=true", false, false),
    ("cam", "cam T pos=0,-5,2.6 rot=68,0,0 lens=32", true, false),
    ("blur", "cam T pos=0,-5,2.6 rot=68,0,0 lens=32 fstop=0.05 focus=1.5", true, false),
    ("focus", "cam T pos=0,-5,2.6 rot=68,0,0 lens=32 fstop=0.02 focus_obj=Post", true, false),
    ("ortho", "cam T pos=0,-5,2.6 rot=68,0,0 ortho=6", true, false),
    ("fisheye", "cam T pos=0,-3,2 rot=60,0,0 pano=fisheye fov=160", true, false),
];

/// First and last value of `prop` on an object at rest in `o`.
fn values(prop: Prop, o: &Object) -> [Vec<f32>; 2] {
    let light = match &o.kind {
        ObjKind::Light(l) => l.clone(),
        _ => Light::new(LightKind::Point),
    };
    let sum = |v: [f32; 3], d: [f32; 3]| (0..3).map(|i| v[i] + d[i]).collect::<Vec<_>>();
    match prop {
        Prop::Pos => [o.xf.pos.to_vec(), sum(o.xf.pos, [0.4, 0.2, 0.3])],
        Prop::Rot => [o.xf.rot.to_vec(), sum(o.xf.rot, [0.15, 0.2, 0.3])],
        Prop::Quat => {
            let q = |r: Vec<f32>| math::euler_to_quat([0, 1, 2].map(|i| f64::from(r[i]))).map(|x| x as f32).to_vec();
            [q(o.xf.rot.to_vec()), q(sum(o.xf.rot, [0.15, 0.2, 0.3]))]
        }
        Prop::Scale => [o.xf.scale.to_vec(), o.xf.scale.map(|s| s * if matches!(o.kind, ObjKind::Light(_)) { 8.0 } else { 1.7 }).to_vec()],
        Prop::Morph => [vec![0.0], vec![1.0]],
        Prop::Focus => [vec![1.5], vec![5.0]],
        Prop::Fstop => [vec![0.02], vec![22.0]],
        Prop::Lens => [vec![32.0], vec![60.0]],
        Prop::Shift => [vec![0.0; 2], vec![0.2, 0.1]],
        Prop::Power => [vec![light.power], vec![light.power * 3.0]],
        Prop::Color => [vec![1.0; 3], vec![1.0, 0.1, 0.1]],
        Prop::Radius => [vec![0.02], vec![1.4]],
        Prop::Angle => [vec![0.01], vec![0.9]],
        Prop::Cone => [vec![0.6], vec![1.2]],
        Prop::Size => [light.size.to_vec(), vec![2.4, 1.2]],
        Prop::Vis => [vec![1.0], vec![0.0]],
    }
}

/// A box that a shape key stretches.
fn stretchy(s: &mut Scene) {
    let mut d = kiln_io::prim::build(&Prim::Cube { size: 0.8 });
    for p in &mut d.prims {
        let positions = p.positions.iter().map(|v| [v[0] * 0.8, 0.0, v[2] * 0.8]).collect();
        p.targets = vec![MorphData { positions, ..Default::default() }];
    }
    let id = s.alloc_id();
    let mats = s.materials.iter().filter(|m| m.name == "red").map(|m| m.id).collect();
    s.meshes.push(Mesh {
        id,
        name: "stretchy".into(),
        src: MeshSrc::Inline(Box::new(d)),
        mats,
        targets: vec!["wide".into()],
        extras: Default::default(),
    });
    let o = s.objects.iter_mut().find(|o| o.name == "T").unwrap();
    o.kind = ObjKind::Mesh(MeshInst { mesh: id, skin: None, morph: vec![0.0], outline: None });
}

/// All of them; `KILN_PART=2/4` takes every fourth from the second on, for a GPU that is ours for a short while only.
pub fn cases() -> Vec<Case> {
    let mut out = vec![];
    for (thing, lines, camera, lamp) in THINGS {
        let text = [WORLD, if camera { "" } else { CAM }, if lamp { "" } else { SUN }, lines, "\nclip c\n"].concat();
        let mut base = kiln_lang::parse(&text).unwrap();
        if thing == "shape" {
            stretchy(&mut base);
        }
        let o = base.objects.iter().find(|o| o.name == "T").unwrap().clone();
        for prop in Prop::ALL {
            let mut scene = base.clone();
            let values = values(prop, &o).concat();
            // held until the last frame, so nothing is halfway inside a shutter
            let t = Track { target: o.id, prop, interp: Interp::Step, times: vec![0.0, 10.0], values };
            scene.clips[0].tracks.push(t);
            let idle = !keys::idle(&scene).is_empty();
            // the language takes it back as it was
            if thing != "shape" {
                let text = kiln_lang::print(&scene);
                assert_eq!(kiln_lang::print(&kiln_lang::parse(&text).unwrap()), text, "{thing}.{}", prop.key());
            }
            out.push(Case { name: format!("{thing}.{}", prop.key()), scene, idle });
        }
    }
    let part = std::env::var("KILN_PART").ok().and_then(|p| p.split_once('/').map(|(i, n)| (i.parse().unwrap(), n.parse().unwrap())));
    if let Some((i, n)) = part {
        let i: usize = i;
        return out.into_iter().skip(i - 1).step_by(n).collect();
    }
    out
}

/// How much two pictures (RGB or RGBA, 0..255) differ: the mean of the 40 pixels that differ most.
pub fn difference(a: &[f32], b: &[f32], channels: usize) -> f32 {
    let mut d: Vec<f32> = a
        .chunks(channels)
        .zip(b.chunks(channels))
        .map(|(p, q)| (0..3).map(|c| (p[c] - q[c]).abs()).fold(0.0, f32::max))
        .collect();
    d.sort_by(|a, b| b.total_cmp(a));
    d[..40].iter().sum::<f32>() / 40.0
}

/// What is wrong with a case whose two frames differ by `d`, as a line.
pub fn verdict(c: &Case, engine: &str, d: f32) -> Option<String> {
    match (c.idle, d > 6.0) {
        (false, false) => Some(format!("{engine}: {} changes nothing ({d:.1}) and nobody says so", c.name)),
        (true, true) => Some(format!("{engine}: {} is said to do nothing but changes the picture ({d:.1})", c.name)),
        _ => None,
    }
}

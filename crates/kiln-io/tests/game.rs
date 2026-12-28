//! `kiln export --game`: one light file, and materials made of nodes as plain pictures or numbers. What a file shows at a
//! place is read back from it and held against what the scene says there.
use kiln_io::game::{self, How};
use kiln_io::glb::Assets;
use kiln_ir as ir;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

type V = [f32; 3];
type M = [[f32; 4]; 4];

fn dir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("kiln-game-{name}-{}", std::process::id()));
    std::fs::remove_dir_all(&d).ok();
    std::fs::create_dir_all(&d).unwrap();
    d
}

struct File {
    d: gltf::Gltf,
    says: String,
}

fn file(t: &str, words: &[&str], dir: &Path) -> File {
    of(&kiln_lang::parse(t).unwrap_or_else(|e| panic!("{e:?}")), words, dir)
}

fn of(s: &ir::Scene, words: &[&str], dir: &Path) -> File {
    let g = game::export(s, "thing", &How::parse(words).unwrap(), &mut Assets::new(dir)).unwrap_or_else(|e| panic!("{e}"));
    File { d: gltf::Gltf::from_slice(&g.glb).unwrap(), says: g.says.join("\n") }
}

/// One thing of these triangles, with the material of the line `mat`.
fn thing(mat: &str, p: ir::PrimData) -> ir::Scene {
    let mut s = kiln_lang::parse(mat).unwrap_or_else(|e| panic!("{e:?}"));
    let (mesh, mat) = (s.alloc_id(), s.materials[0].id);
    let src = ir::MeshSrc::Inline(Box::new(ir::MeshData { prims: vec![p] }));
    s.meshes.push(ir::Mesh { id: mesh, name: "M".into(), src, mats: vec![mat], targets: vec![], extras: ir::Extras::new() });
    let kind = ir::ObjKind::Mesh(ir::MeshInst { mesh, skin: None, morph: vec![], outline: None });
    s.add_object(ir::Object { kind, ..ir::Object::new(ir::Id(0), "O") });
    s.canonical_ids();
    s
}

fn made(t: &str, words: &[&str]) -> File {
    file(t, words, Path::new("."))
}

fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn unit(a: V) -> V {
    a.map(|x| x / dot(a, a).sqrt())
}
fn mix(c: [V; 3], w: V) -> V {
    [0, 1, 2].map(|k| c[0][k] * w[0] + c[1][k] * w[1] + c[2][k] * w[2])
}
fn close(a: V, b: V, by: f32) -> bool {
    (0..3).all(|k| (a[k] - b[k]).abs() <= by)
}

/// All triangles of a mesh with one material, in the world of the scene: z is up.
struct Skin {
    p: Vec<V>,
    n: Vec<V>,
    uv: Vec<[f32; 2]>,
    tris: Vec<[u32; 3]>,
    /// Factors: colour, metal and roughness, light.
    base: [f32; 4],
    mr: [f32; 2],
    light: V,
    pics: [Option<image::RgbaImage>; 4],
}

/// What the file shows at a place.
#[derive(Debug)]
struct Look {
    base: V,
    metal: f32,
    rough: f32,
    light: V,
    n: V,
}

impl File {
    fn node(&self, name: &str) -> gltf::Node<'_> {
        self.d.nodes().find(|n| n.name() == Some(name)).unwrap_or_else(|| panic!("no node {name}: {}", self.says))
    }

    fn names(&self) -> Vec<&str> {
        self.d.nodes().filter_map(|n| n.name()).collect()
    }

    fn picture(&self, i: gltf::Image) -> image::RgbaImage {
        let gltf::image::Source::View { view, .. } = i.source() else { panic!("a file of its own") };
        let all = self.d.blob.as_ref().unwrap();
        image::load_from_memory(&all[view.offset()..view.offset() + view.length()]).unwrap().to_rgba8()
    }

    /// Widths of all pictures.
    fn wide(&self) -> Vec<u32> {
        self.d.images().map(|i| self.picture(i).width()).collect()
    }

    fn skins(&self) -> Vec<Skin> {
        fn walk(f: &File, n: gltf::Node, up: &M, out: &mut Vec<Skin>) {
            let own = n.transform().matrix();
            let m: M = std::array::from_fn(|c| std::array::from_fn(|r| (0..4).map(|k| up[k][r] * own[c][k]).sum()));
            for p in n.mesh().into_iter().flat_map(|m| m.primitives().collect::<Vec<_>>()) {
                out.push(f.skin(&p, &m));
            }
            n.children().for_each(|c| walk(f, c, &m, out));
        }
        let mut out = vec![];
        let one: M = std::array::from_fn(|c| std::array::from_fn(|r| f32::from(c == r)));
        self.d.scenes().next().unwrap().nodes().for_each(|n| walk(self, n, &one, &mut out));
        out
    }

    fn skin(&self, p: &gltf::Primitive, m: &M) -> Skin {
        let r = p.reader(|_| self.d.blob.as_deref());
        let to = |v: V, w: f32| {
            let q: V = std::array::from_fn(|r| m[0][r] * v[0] + m[1][r] * v[1] + m[2][r] * v[2] + m[3][r] * w);
            [q[0], -q[2], q[1]]
        };
        let (mat, pbr) = (p.material(), p.material().pbr_metallic_roughness());
        let k = mat.emissive_strength().unwrap_or(1.0);
        let pics = [pbr.base_color_texture().map(|t| t.texture()), pbr.metallic_roughness_texture().map(|t| t.texture()), mat.normal_texture().map(|t| t.texture()), mat.emissive_texture().map(|t| t.texture())];
        Skin {
            p: r.read_positions().unwrap().map(|p| to(p, 1.0)).collect(),
            n: r.read_normals().unwrap().map(|n| unit(to(n, 0.0))).collect(),
            uv: r.read_tex_coords(0).map_or(vec![], |u| u.into_f32().collect()),
            tris: r.read_indices().unwrap().into_u32().collect::<Vec<_>>().as_chunks::<3>().0.to_vec(),
            base: pbr.base_color_factor(),
            mr: [pbr.metallic_factor(), pbr.roughness_factor()],
            light: mat.emissive_factor().map(|e| e * k),
            pics: pics.map(|t| t.map(|t| self.picture(t.source()))),
        }
    }

    fn count(&self) -> usize {
        self.skins().iter().map(|s| s.tris.len()).sum()
    }
}

/// What is seen at the place of the surface nearest to `p`.
fn at(skins: &[Skin], p: V) -> Look {
    let mut best = (0.02, None);
    for s in skins {
        for t in &s.tris {
            let c = t.map(|i| s.p[i as usize]);
            let (a, b, q) = (sub(c[1], c[0]), sub(c[2], c[0]), sub(p, c[0]));
            let n = cross(a, b);
            let nn = dot(n, n);
            if nn == 0.0 {
                continue;
            }
            let (v, w) = (dot(cross(q, b), n) / nn, dot(cross(a, q), n) / nn);
            let far = dot(q, n).abs() / nn.sqrt();
            if v > -1e-3 && w > -1e-3 && v + w < 1.001 && far < best.0 {
                best = (far, Some((s, *t, [1.0 - v - w, v, w])));
            }
        }
    }
    let (s, t, w) = best.1.unwrap_or_else(|| panic!("nothing at {p:?}"));
    let n = unit(mix(t.map(|i| s.n[i as usize]), w));
    let c = t.map(|i| s.p[i as usize]);
    let uv = t.map(|i| s.uv.get(i as usize).copied().unwrap_or_default());
    let on: [f32; 2] = std::array::from_fn(|k| uv[0][k] * w[0] + uv[1][k] * w[1] + uv[2][k] * w[2]);
    let see = |k: usize| {
        s.pics[k].as_ref().map_or([1.0; 4], |i| {
            // between the four texels around, as an engine reads it
            let (w, h) = (i.width() as i64, i.height() as i64);
            let (x, y) = (on[0] * w as f32 - 0.5, on[1] * h as f32 - 0.5);
            let (a, b) = (x - x.floor(), y - y.floor());
            let px = |k: i64, l: i64| i.get_pixel((x.floor() as i64 + k).rem_euclid(w) as u32, (y.floor() as i64 + l).rem_euclid(h) as u32).0;
            let of = [px(0, 0), px(1, 0), px(0, 1), px(1, 1)];
            let by = [(1.0 - a) * (1.0 - b), a * (1.0 - b), (1.0 - a) * b, a * b];
            std::array::from_fn(|c| (0..4).map(|k| f32::from(of[k][c]) / 255.0 * by[k]).sum())
        })
    };
    let flat = |x: f32| if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) };
    let (b, g, l) = (see(0), see(1), see(3));
    let mut up = n;
    if s.pics[2].is_some() {
        // along u, and up in the picture: v goes down
        let (e, f, q) = (sub(c[1], c[0]), sub(c[2], c[0]), see(2).map(|x| x * 2.0 - 1.0));
        let (a, b) = ([uv[1][0] - uv[0][0], uv[2][0] - uv[0][0]], [uv[1][1] - uv[0][1], uv[2][1] - uv[0][1]]);
        let det = a[0] * b[1] - a[1] * b[0];
        let u: V = std::array::from_fn(|k| (e[k] * b[1] - f[k] * b[0]) / det);
        let v: V = std::array::from_fn(|k| (f[k] * a[0] - e[k] * a[1]) / det);
        let tan = unit(sub(u, n.map(|x| x * dot(n, u))));
        let side = cross(n, tan);
        let side = if dot(side, v) > 0.0 { side.map(|x| -x) } else { side };
        up = unit(std::array::from_fn(|k| tan[k] * q[0] + side[k] * q[1] + n[k] * q[2]));
    }
    Look {
        base: std::array::from_fn(|k| flat(b[k]) * s.base[k]),
        metal: g[2] * s.mr[0],
        rough: g[1] * s.mr[1],
        light: std::array::from_fn(|k| flat(l[k]) * s.light[k]),
        n: up,
    }
}

#[test]
fn nodes_that_say_one_colour_become_numbers() {
    let f = made(
        "mesh Box cube size=1\nmat A { base = mix(#ff0000, #0000ff, 0) + noise(obj)*0; rough = 0.25; emit = vec(0, 2, 0) } metal=0\n\
         obj A mesh=Box mat=A\n",
        &[],
    );
    assert_eq!(f.d.images().count(), 0, "{}", f.says);
    let p = f.d.meshes().next().unwrap().primitives().next().unwrap();
    assert!(p.get(&gltf::Semantic::TexCoords(0)).is_none());
    let l = at(&f.skins(), [0.1, 0.2, 0.5]);
    assert!(close(l.base, [1.0, 0.0, 0.0], 0.01) && (l.rough - 0.25).abs() < 0.01 && l.metal == 0.0, "{l:?}");
    assert!(close(l.light, [0.0, 2.0, 0.0], 0.02), "{l:?}");
}

/// A floor of any size costs one small picture.
#[test]
fn a_pattern_along_the_uvs_becomes_a_tile() {
    let f = made("mesh F plane size=4\nmat T { base = checker(uv*8, #ffffff, #000000, scale=1).color }\nobj F mesh=F mat=T\n", &[]);
    assert!(f.d.images().count() == 1 && f.wide()[0] <= 512, "{:?} {}", f.wide(), f.says);
    let s = f.skins();
    assert_eq!(s[0].tris.len(), 2);
    let across = s[0].uv.iter().map(|u| u[0]).fold(f32::MIN, f32::max) - s[0].uv.iter().map(|u| u[0]).fold(f32::MAX, f32::min);
    assert!((across - 4.0).abs() < 1e-3, "{across}");
    let light = |i: usize, j: usize| at(&s, [i as f32 * 0.5 - 1.75, j as f32 * 0.5 - 1.75, 0.0]).base[1];
    let first = light(0, 0);
    for (i, j) in (0..8).flat_map(|i| (0..8).map(move |j| (i, j))) {
        let want = if (i + j) % 2 == 0 { first } else { 1.0 - first };
        assert!((light(i, j) - want).abs() < 0.02, "{i} {j}: {}", light(i, j));
    }
}

/// The picture is as small as it can be, and an edge in it stays an edge.
#[test]
fn an_edge_stays_sharp() {
    let f = made("mesh F plane size=4\nmat T { base = checker(uv*8, #ffffff, #000000, scale=1).color }\nobj F mesh=F mat=T\n", &[]);
    let s = f.skins();
    let light = |x: f32| at(&s, [x, 0.25, 0.0]).base[1];
    // 2 cm on both sides of it, looked at from 2 m
    for edge in [-1.5f32, -0.5, 0.5, 1.0] {
        let (a, b) = (light(edge - 0.02), light(edge + 0.02));
        assert!((a - b).abs() > 0.98, "at {edge}: {a} {b}, {:?}", f.wide());
    }
}

/// `obj` turns with the thing, and what the picture says lies where the nodes said it.
#[test]
fn a_pattern_in_space_gets_a_sheet() {
    let f = made(
        "mesh S sphere r=0.5 seg=48 rings=24\n\
         mat D { base = obj.z > 0.1 ? #ff2000 : #0040ff; rough = obj.x > 0 ? 0.2 : 0.8 } metal=0\n\
         obj S mesh=S mat=D pos=3,0,0 rot=0,0,90\n",
        &[],
    );
    assert_eq!(f.d.images().count(), 2, "{}", f.says);
    let s = f.skins();
    assert!(s[0].uv.iter().flatten().all(|x| (0.0..=1.0).contains(x)));
    let red = [1.0, 0.0144, 0.0];
    let blue = [0.0, 0.0513, 1.0];
    for d in [[0.6, 0.1, 0.8], [-0.5, 0.4, 0.7], [0.3, -0.8, -0.5], [-0.7, -0.2, -0.6], [0.9, 0.3, 0.32], [-0.9, 0.3, -0.1]] {
        let own = unit(d).map(|x| x * 0.498);
        // turned a quarter round z
        let l = at(&s, [3.0 - own[1], own[0], own[2]]);
        assert!(close(l.base, if own[2] > 0.1 { red } else { blue }, 0.03), "{d:?} {l:?}");
        assert!((l.rough - if own[0] > 0.0 { 0.2 } else { 0.8 }).abs() < 0.03, "{d:?} {l:?}");
    }
}

#[test]
fn bumps_become_a_normal_map() {
    let f = made(
        "mesh P plane size=1\nmat B { bump = sin(obj.x*40)*0.004 + sin(obj.y*25)*0.004 } base=#888888\n\
         obj P mesh=P mat=B rot=0,0,30\n",
        &[],
    );
    assert_eq!(f.d.images().count(), 1, "{}", f.says);
    let (s, (sin, cos)) = (f.skins(), 30f32.to_radians().sin_cos());
    for k in 0..40 {
        let [x, y] = [(k * 7 % 40) as f32 / 44.0 - 0.45, (k * 11 % 40) as f32 / 44.0 - 0.45];
        let n = unit([-0.16 * (40.0 * x).cos(), -0.1 * (25.0 * y).cos(), 1.0]);
        let to = |x: f32, y: f32, z: f32| [x * cos - y * sin, x * sin + y * cos, z];
        let l = at(&s, to(x, y, 0.0));
        assert!(close(l.n, to(n[0], n[1], n[2]), 0.025), "{x} {y}: {:?} not {n:?}", l.n);
    }
}

/// A picture of few texels on something large says so.
#[test]
fn a_large_thing_says_that_it_is_blurred() {
    let t = "mesh P plane size=40\nmat B { base = mix(#336633, #88aa55, noise(obj, scale=9)) }\nobj P mesh=P mat=B\n";
    let f = made(t, &["tex=256"]);
    assert_eq!(f.wide(), [256], "{}", f.says);
    assert!(f.says.contains("6 texels a metre where 468 would"), "{}", f.says);
}

/// Shapes for every frame of a large surface stay out: it stands as at the frame. A small one keeps moving.
#[test]
fn a_sea_of_shapes_stands_still() {
    let t = |cells: usize| {
        format!("timeline fps=30 frames=0..30\nmat W base=#335577\ncode Make {{ obj(Sea, mesh=grid(10, {cells}, {cells}), mat=W) }}\n\
                 code Swell verts on=Sea {{ pos.z += sin(pos.x + time)*0.2 }}\n")
    };
    let small = made(&t(10), &[]);
    assert!(small.d.animations().count() == 1 && small.d.meshes().any(|m| m.primitives().any(|p| p.morph_targets().count() > 9)), "{}", small.says);
    let large = made(&t(400), &[]);
    assert!(large.d.animations().count() == 0 && large.says.contains("the movement of Sea"), "{}", large.says);
    assert!(large.d.meshes().all(|m| m.primitives().all(|p| p.morph_targets().count() == 0)));
    // the shape at the first frame
    let l = large.skins();
    let high = l[0].p.iter().find(|p| (p[0] - 1.5).abs() < 0.02).unwrap();
    assert!((high[2] - 1.5f32.sin() * 0.2).abs() < 0.002, "{high:?}");
}

/// Plain and node materials on one sheet: one draw call for a thing of many parts.
#[test]
fn one_draws_everything_at_once() {
    let t = "mesh Box cube size=0.5\nmat A base=#ff0000 rough=0.9 metal=0\nmat B { base = obj.z > 0 ? #00ff00 : #0000ff } rough=0.4 metal=0\n\
             mat C base=#ffffff rough=0.1 metal=1\nobj A mesh=Box mat=A\nobj B mesh=Box mat=B pos=1,0,0\nobj C mesh=Box mat=C pos=2,0,0\n";
    assert_eq!(made(t, &[]).skins().len(), 3);
    let f = made(t, &["one"]);
    let s = f.skins();
    assert_eq!((s.len(), f.d.materials().count()), (1, 1), "{}", f.says);
    for (p, base, rough, metal) in [
        ([0.1, 0.1, 0.25], [1.0, 0.0, 0.0], 0.9, 0.0),
        ([1.25, 0.1, 0.15], [0.0, 1.0, 0.0], 0.4, 0.0),
        ([1.25, 0.1, -0.15], [0.0, 0.0, 1.0], 0.4, 0.0),
        ([2.1, -0.25, 0.1], [1.0, 1.0, 1.0], 0.1, 1.0),
    ] {
        let l = at(&s, p);
        assert!(close(l.base, base, 0.02) && (l.rough - rough).abs() < 0.02 && (l.metal - metal).abs() < 0.02, "{p:?} {l:?}");
    }
}

/// A file of another program that was painted corner by corner (`COLOR_0`) keeps its colours: as they are, and in the one picture
/// of all things.
#[test]
fn colours_of_the_corners_come_along() {
    let d = dir("corners");
    let mut bin: Vec<u8> = [0f32, 0., 0., 1., 0., 0., 1., 1., 0., 0., 1., 0.].iter().flat_map(|v| v.to_le_bytes()).collect();
    let paint = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [1.0; 3]];
    paint.iter().for_each(|c| bin.extend(c.iter().chain(&[1.0f32]).map(|x| (x * 255.0) as u8)));
    bin.extend([0u16, 1, 2, 0, 2, 3].iter().flat_map(|i| i.to_le_bytes()));
    std::fs::write(d.join("quad.bin"), &bin).unwrap();
    let q = serde_json::json!({
        "asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0, 1]}],
        "nodes": [{"name": "Painted", "mesh": 0}, {"name": "Plain", "mesh": 1, "translation": [2, 0, 0]}],
        "meshes": [
            {"primitives": [{"attributes": {"POSITION": 0, "COLOR_0": 1}, "indices": 2, "material": 0}]},
            {"primitives": [{"attributes": {"POSITION": 0}, "indices": 2, "material": 1}]}
        ],
        "buffers": [{"uri": "quad.bin", "byteLength": 76}],
        "bufferViews": [{"buffer": 0, "byteLength": 48}, {"buffer": 0, "byteOffset": 48, "byteLength": 16}, {"buffer": 0, "byteOffset": 64, "byteLength": 12}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5121, "normalized": true, "count": 4, "type": "VEC4"},
            {"bufferView": 2, "componentType": 5123, "count": 6, "type": "SCALAR"}
        ],
        "materials": [
            {"name": "Paint", "pbrMetallicRoughness": {"baseColorFactor": [0.5, 1, 1, 1], "metallicFactor": 0}},
            {"name": "Blue", "pbrMetallicRoughness": {"baseColorFactor": [0, 0, 1, 1], "metallicFactor": 0}}
        ]
    });
    std::fs::write(d.join("q.gltf"), q.to_string()).unwrap();
    let opts = kiln_io::import::ImportOpts { asset_ref: "q.gltf".into(), ..Default::default() };
    let s = kiln_io::import::import_gltf(&d.join("q.gltf"), &opts).unwrap().scene;

    let f = of(&s, &["each"], &d);
    let (n, m) = (f.node("Painted"), f.node("Painted").transform().matrix());
    let p = n.mesh().unwrap().primitives().next().unwrap();
    let colors: Vec<_> = p.reader(|_| f.d.blob.as_deref()).read_colors(0).expect("no COLOR_0").into_rgba_f32().collect();
    let places = f.skin(&p, &m).p;
    assert!(places.len() >= 4 && places.len() == colors.len());
    for (at, c) in places.iter().zip(&colors) {
        let k = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 0.0, 1.0], [0.0, 0.0, 1.0]].iter().position(|q| close(*at, *q, 1e-3)).unwrap();
        assert!(close([c[0], c[1], c[2]], paint[k], 0.01), "{at:?} {c:?}");
    }
    let plain = f.node("Plain").mesh().unwrap().primitives().next().unwrap();
    assert!(plain.get(&gltf::Semantic::Colors(0)).is_none() && close(at(&f.skins(), [2.5, 0.0, 0.5]).base, [0.0, 0.0, 1.0], 0.01));

    let f = of(&s, &["one"], &d);
    let s = f.skins();
    assert_eq!((s.len(), f.d.materials().count()), (1, 1), "{}", f.says);
    for (p, want) in [([0.9, 0.0, 0.1], [0.05, 0.8, 0.1]), ([0.1, 0.0, 0.9], [0.45, 0.8, 0.9]), ([2.5, 0.0, 0.5], [0.0, 0.0, 1.0])] {
        let l = at(&s, p);
        // a jpg
        assert!(close(l.base, want, 0.05), "{p:?} {l:?}");
    }
    std::fs::remove_dir_all(d).ok();
}

#[test]
fn a_picture_is_no_sharper_than_the_screen() {
    let d = dir("small");
    let i = image::RgbImage::from_fn(1024, 1024, |x, y| image::Rgb([40, (x / 512 * 200) as u8, (y / 4) as u8]));
    i.save(d.join("big.png")).unwrap();
    let t = "mesh P plane size=0.1\nmat M base=1,1,1 base_tex=big.png\nobj P mesh=P mat=M\n";
    let f = file(t, &[], &d);
    assert_eq!(f.wide(), [256], "{}", f.says);
    let s = f.skins();
    // half of green is dark, and blue grows downwards
    let (a, b) = (at(&s, [-0.02, 0.02, 0.0]).base, at(&s, [0.02, -0.02, 0.0]).base);
    assert!(a[1] < 0.01 && (b[1] - 0.578).abs() < 0.03 && a[2] < b[2], "{a:?} {b:?}");
    for (size, wide) in [("0.5", 512), ("2", 1024)] {
        assert_eq!(file(&t.replace("0.1", size), &[], &d).wide(), [wide], "{size}");
    }
    // sides of any length become powers of two, with the same things at the same places
    let i = image::RgbImage::from_fn(300, 200, |x, y| image::Rgb([40, if x < 150 { 0 } else { 200 }, (y + 20) as u8]));
    i.save(d.join("big.png")).unwrap();
    let f = file(t, &["dense=1558"], &d);
    let i = f.picture(f.d.images().next().unwrap());
    assert_eq!((i.width(), i.height()), (128, 64), "{}", f.says);
    for (x, y, want) in [(10, 32, [40, 0, 121]), (100, 32, [40, 200, 121]), (100, 63, [40, 200, 218])] {
        let c = i.get_pixel(x, y).0;
        assert!((0..3).all(|k| (i32::from(c[k]) - want[k]).abs() <= 6), "{x} {y}: {c:?} not {want:?}");
    }
    std::fs::remove_dir_all(d).ok();
}

/// A net is cut out of its picture. A smaller picture shows as much of it, and its edges are as sharp as the screen.
#[test]
fn a_net_gets_no_thicker() {
    let d = dir("net");
    let on = |x: u32| (3..21).contains(&(x % 128));
    image::RgbaImage::from_fn(2048, 2048, |x, y| image::Rgba([40, 40, 40, if on(x) || on(y) { 255 } else { 0 }])).save(d.join("net.png")).unwrap();
    let f = file("mesh P plane size=0.1\nmat M base=1,1,1 base_tex=net.png alpha=mask cutoff=0.42\nobj P mesh=P mat=M\n", &[], &d);
    assert_eq!(f.wide(), [512], "{}", f.says);
    let i = f.picture(f.d.images().next().unwrap());
    let a = |x: u32, y: u32| f32::from(i.get_pixel(x % 512, y % 512).0[3]) / 255.0;
    // as it is drawn: mixed between texels, then cut
    let all = (0..2048u32).flat_map(|y| (0..2048u32).map(move |x| (x, y)));
    let seen = all.filter(|(x, y)| {
        let ((i, u), (j, v)) = ((x / 4, (x % 4) as f32 / 4.0 + 0.125), (y / 4, (y % 4) as f32 / 4.0 + 0.125));
        (a(i, j) * (1.0 - u) + a(i + 1, j) * u) * (1.0 - v) + (a(i, j + 1) * (1.0 - u) + a(i + 1, j + 1) * u) * v >= 0.42
    });
    let (seen, want) = (seen.count() as f32 / 2048f32.powi(2), 1.0 - (110f32 / 128.0).powi(2));
    assert!((seen - want).abs() < 0.01, "{seen} not {want}");
    std::fs::remove_dir_all(d).ok();
}

/// A file holds no colour brighter than white: what a corner has over goes to the material.
#[test]
fn bright_corners_fit_into_a_file() {
    let corners = [[2.0, 0.5, 1.0, 1.0], [1.0, 1.0, 1.0, 1.0], [0.5, 2.0, 0.0, 1.0], [2.0, 2.0, 2.0, 0.5]];
    let p = ir::PrimData {
        positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0], [0.0, 1.0, 0.0]],
        normals: vec![[0.0, 0.0, 1.0]; 4],
        colors: corners.to_vec(),
        indices: vec![0, 1, 2, 0, 2, 3],
        ..Default::default()
    };
    let at = p.positions.clone();
    let f = of(&thing("mat Glow base=0.4,0.8,0.5 vcol=true unlit=true\n", p), &[], Path::new("."));
    assert!(f.says.contains("colours brighter than white"), "{}", f.says);
    let q = f.d.meshes().next().unwrap().primitives().next().unwrap();
    let r = q.reader(|_| f.d.blob.as_deref());
    let base = q.material().pbr_metallic_roughness().base_color_factor();
    let c: Vec<[f32; 4]> = r.read_colors(0).unwrap().into_rgba_f32().collect();
    assert_eq!(c.len(), 4);
    for (p, c) in r.read_positions().unwrap().zip(c) {
        let k = at.iter().position(|a| close([p[0], -p[2], p[1]], *a, 1e-4)).unwrap();
        for i in 0..4 {
            let want = (corners[k][i] * [0.4, 0.8, 0.5, 1.0][i]).min(1.0);
            assert!(base[i] <= 1.0 && c[i] <= 1.0 && (c[i] * base[i] - want).abs() < 1e-3, "{k} {i}: {} x {} not {want}", c[i], base[i]);
        }
    }
}

/// Too few texels for a thing say less, but nothing wrong: the room between its pieces goes first, then one mean colour is left.
#[test]
fn few_texels_still_say_the_colour() {
    // many small squares, dark ones and light ones
    let mut p = ir::PrimData::default();
    for i in 0..900u32 {
        let (x, y, n) = ((i % 30) as f32 * 0.1, (i / 30) as f32 * 0.1, i * 4);
        for q in [[0.0, 0.0], [0.05, 0.0], [0.05, 0.05], [0.0, 0.05]] {
            p.positions.push([x + q[0], y + q[1], 0.0]);
            p.normals.push([0.0, 0.0, 1.0]);
        }
        p.indices.extend([n, n + 1, n + 2, n, n + 2, n + 3]);
    }
    let s = thing("mat Two { base = obj.x > 1.5 ? #ffffff : #202020 } metal=0\n", p);
    let see = |tex: &str| {
        let k = of(&s, &[tex], Path::new(".")).skins();
        [0.025, 2.925].map(|x| at(&k, [x, 1.025, 0.0]))
    };
    let [a, b] = see("tex=512");
    assert!(a.base[0] < 0.05 && b.base[0] > 0.95, "{a:?} {b:?}");
    for q in see("tex=16") {
        assert!((q.base[0] - 0.5).abs() < 0.1 && q.metal == 0.0, "{q:?}");
    }
}

/// Brushed metal lies some way on its surface, and so do bumps that only the clear coat has: the file says it at every corner.
#[test]
fn brushed_metal_knows_its_way() {
    // two halves with the same picture, the left one mirrored
    let at = |i: u8| [f32::from(i % 3) - 1.0, f32::from(i / 3), 0.0];
    let p = ir::PrimData {
        positions: (0..6).map(at).collect(),
        normals: vec![[0.0, 0.0, 1.0]; 6],
        uv0: (0..6).map(|i| [at(i)[0].abs(), at(i)[1]]).collect(),
        indices: vec![0, 1, 4, 0, 4, 3, 1, 2, 5, 1, 5, 4],
        ..Default::default()
    };
    let d = dir("way");
    image::RgbImage::from_fn(64, 64, |x, _| image::Rgb([128, 124 + (x % 8) as u8, 250])).save(d.join("n.png")).unwrap();
    type Read = (Vec<V>, Vec<V>, Vec<[f32; 2]>, Option<Vec<[f32; 4]>>, Vec<[u32; 3]>);
    let read = |mat: &str, p: &ir::PrimData| -> Read {
        let f = of(&thing(mat, p.clone()), &[], &d);
        let q = f.d.meshes().next().unwrap().primitives().next().unwrap();
        let r = q.reader(|_| f.d.blob.as_deref());
        (
            r.read_positions().unwrap().collect(),
            r.read_normals().unwrap().collect(),
            r.read_tex_coords(0).map_or(vec![], |u| u.into_f32().collect()),
            r.read_tangents().map(Iterator::collect),
            r.read_indices().unwrap().into_u32().collect::<Vec<_>>().as_chunks::<3>().0.to_vec(),
        )
    };
    let brushed = "mat B base=#888888 metal=1 rough=0.3 aniso=0.8\n";
    for mat in [brushed, "mat C base=#aa0000 clearcoat=1 clearcoat_normal_tex=n.png\n"] {
        let (at, n, uv, way, tris) = read(mat, &p);
        let way = way.expect("directions");
        assert_eq!((at.len(), tris.len()), (8, 4), "the middle belongs to both halves: {mat}");
        for t in tris {
            let [a, b, c] = t.map(|i| i as usize);
            let (e, f) = (sub(at[b], at[a]), sub(at[c], at[a]));
            let (s, t) = ([uv[b][0] - uv[a][0], uv[c][0] - uv[a][0]], [uv[b][1] - uv[a][1], uv[c][1] - uv[a][1]]);
            let det = s[0] * t[1] - s[1] * t[0];
            let right = unit(std::array::from_fn(|k| (e[k] * t[1] - f[k] * t[0]) / det));
            let down = unit(std::array::from_fn(|k| (f[k] * s[0] - e[k] * s[1]) / det));
            for i in [a, b, c] {
                let [x, y, z, w] = way[i];
                let up = cross(n[i], [x, y, z]).map(|x| x * w);
                assert!(dot([x, y, z], right) > 0.999 && dot(up, down) < -0.999, "{mat} {:?}: {:?}", at[i], way[i]);
            }
        }
    }
    // a normal map says it already, and without UVs it goes round the thing
    assert!(read("mat B metal=1 aniso=0.8 normal_tex=n.png\n", &p).3.is_none());
    let wall = ir::PrimData { positions: p.positions.iter().map(|p| [0.0, p[0], p[1]]).collect(), normals: vec![[1.0, 0.0, 0.0]; 6], uv0: vec![], ..p };
    let way = read(brushed, &wall).3.expect("directions");
    assert!(way.iter().all(|w| close([w[0], w[1], w[2]], [0.0, 0.0, -1.0], 1e-3) && w[3] == 1.0), "{way:?}");
    std::fs::remove_dir_all(d).ok();
}

/// A leaf of a tree that Kiln made says in the whole part of its U how much sky it sees. A file for a game has plain UVs.
#[test]
fn a_leaf_has_plain_uvs() {
    let d = dir("leaf");
    image::RgbImage::from_fn(64, 64, |x, y| image::Rgb([(x * 4) as u8, (y * 4) as u8, 0])).save(d.join("leaf.png")).unwrap();
    let corner = |i: u32| -> [f32; 2] { [[0.0, 0.0], [0.9, 0.0], [0.5, 1.0]][i as usize % 3] };
    let p = ir::PrimData {
        positions: (0..9u32).map(|i| [corner(i)[0] + (i / 3) as f32, corner(i)[1], 0.0]).collect(),
        normals: vec![[0.0, 0.0, 1.0]; 9],
        // the first one sees all of the sky
        uv0: (0..9u32).map(|i| [corner(i)[0] + [0.0, 66.0, 71.0][i as usize / 3], corner(i)[1]]).collect(),
        indices: (0..9).collect(),
        ..Default::default()
    };
    let mut s = thing("mat Leaf base=1,1,1 base_tex=leaf.png\n", p);
    let most = |s: &ir::Scene| of(s, &[], &d).skins().iter().flat_map(|s| s.uv.clone()).fold(0.0f32, |a, uv| a.max(uv[0]));
    assert!(most(&s) > 71.0, "a thing of another kind keeps its UVs");
    s.meshes[0].extras.insert("part".into(), "tree?kind=oak".into());
    assert!((most(&s) - 0.9).abs() < 1e-3, "{}", most(&s));
    std::fs::remove_dir_all(d).ok();
}

const PARTS: &str = "mesh Ball sphere r=0.5 seg=64 rings=32\nmesh Box cube size=1\nmat A base=#808080\n\
                     obj Body mesh=Box mat=A pos=5,2,3\nobj Knob mesh=Ball mat=A pos=5,2,4\nobj PartDoor1 mesh=Box mat=A pos=6,2,3 scale=0.1\n\
                     obj PartDoor2 mesh=Box mat=A pos=6,2,3.5 scale=0.1\nobj x_helper mesh=Box mat=A pos=50,0,0\n";

#[test]
fn a_door_stays_a_door() {
    // a name that is not there is said, and is no error: the same words may go to many scenes
    let f = made(PARTS, &["keep=door:PartDoor*", "without=x_*", "without=y_*", "base"]);
    assert!(f.says.contains("without=y_*: no such object") && !f.says.contains("without=x_*:"), "{}", f.says);
    assert_eq!(f.names(), ["thing", "door"], "{}", f.says);
    assert_eq!(f.skins().len(), 2);
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in f.skins().iter().flat_map(|s| &s.p) {
        (0..3).for_each(|k| (lo[k], hi[k]) = (lo[k].min(p[k]), hi[k].max(p[k])));
    }
    // it stands on the ground in the middle; the ball ends 2 m up
    assert!(lo[2].abs() < 1e-4 && (hi[2] - 2.0).abs() < 1e-3 && (lo[0] + hi[0]).abs() < 1e-3 && (lo[1] + hi[1]).abs() < 1e-3, "{lo:?} {hi:?}");
}

/// An engine sorts what one sees through by node, so it is a node of its own; a leaf cut out of its picture is not meant.
#[test]
fn what_one_sees_through_stays_a_node() {
    let pane = "mat Glass base=1,1,1 transmission=1 rough=0\nmesh Box cube size=1\nobj Pane mesh=Box mat=Glass pos=3,0,1\n";
    let room = "mat A base=1,0,0\nmat Leaf base=0,1,0 alpha=mask\nmat Faint base=1,1,1,0.5 alpha=blend\nmat Full base=0,0,1 alpha=blend\n\
                obj Wall mesh=Box mat=A\nobj Cut mesh=Box mat=Leaf pos=6,0,0\nobj Net mesh=Box mat=Faint pos=6,3,0\nobj Blue mesh=Box mat=Full pos=9,0,0\n";
    let f = made(&format!("{pane}{room}"), &["lod=1", "solid=box"]);
    let names: Vec<&str> = f.names().into_iter().filter(|n| !n.contains("_LOD")).collect();
    assert_eq!(names, ["thing", "Pane", "Net", "thing_body"], "{}", f.says);
    let there = |c: V| f.skins().iter().any(|s| (0..3).all(|k| (s.p.iter().map(|p| p[k]).sum::<f32>() / s.p.len() as f32 - c[k]).abs() < 1e-4));
    assert!(there([3.0, 0.0, 1.0]) && there([6.0, 3.0, 0.0]) && there([6.0, 0.0, 0.0]), "{}", f.says);
    // alone it needs none
    assert_eq!(made(pane, &[]).names(), ["thing"]);
}

/// A model of two centimetres is picked up: it is not as coarse as one of two metres would be from the same place.
#[test]
fn a_small_thing_is_picked_up() {
    let of = |size: &str| made(&format!("mesh Ball sphere r={size} seg=256 rings=128\nmat A base=1,0,0\nobj Ball mesh=Ball mat=A\n"), &[]);
    let (small, large) = (of("0.01"), of("0.3"));
    assert!(small.count() * 5 > large.count() && large.count() < 60_000, "{} {}", small.count(), large.count());
}

#[test]
fn triangles_levels_and_shapes_to_bump_into() {
    let whole = made(PARTS, &["without=x_*"]);
    let few = made(PARTS, &["without=x_*", "tris=300"]);
    assert!(whole.count() > 600 && few.count() <= 300 && few.count() > 150, "{} {}", whole.count(), few.count());
    assert!(few.says.contains("tris=300: from near") && !whole.says.contains("from near"), "{}", few.says);
    let f = made(PARTS, &["without=x_*", "lod=2", "solid=box"]);
    assert_eq!(f.names(), ["thing", "thing_LOD1", "thing_LOD2"], "{}", f.says);
    let of = |n: &str| f.node(n).mesh().unwrap().primitives().map(|p| p.indices().unwrap().count() / 3).sum::<usize>();
    let n = ["thing", "thing_LOD1", "thing_LOD2"].map(of);
    assert!(n[1] * 2 <= n[0] && n[2] * 4 <= n[0] && n[2] < n[1], "{n:?}");
    let json = f.d.as_json();
    assert!(json.extensions_used.iter().any(|e| e == "MSFT_lod"), "{:?}", json.extensions_used);
    let extra = f.node("thing").extras().as_ref().unwrap().get().to_string();
    assert!(extra.matches("\"box\"").count() == 4 && extra.contains("lod_metres"), "{extra}");
    let godot = made(PARTS, &["without=x_*", "solid=hull", "for=godot"]);
    assert!(godot.names().iter().filter(|n| n.ends_with("-convcolonly")).count() >= 3, "{:?}", godot.names());
}

/// What a number costs is taken from round surfaces first, a letter is nothing but its outline. The reply says how far off that is.
#[test]
fn a_number_takes_less_from_an_outline() {
    let t = "mesh Ball sphere r=0.5 seg=128 rings=64\nmesh Disc poly r=0.5 sides=128\nmat A base=#808080\nmat B base=1,0,0\n\
             obj Ball mesh=Ball mat=A\nobj Disc mesh=Disc mat=B pos=2,0,0\n";
    let f = made(t, &["tris=600"]);
    let mut area = 0.0;
    for s in f.skins().iter().filter(|s| s.base == [1.0, 0.0, 0.0, 1.0]) {
        for t in &s.tris {
            let [a, b, c] = t.map(|v| s.p[v as usize]);
            let n = cross(sub(b, a), sub(c, a));
            area += dot(n, n).sqrt() / 2.0;
        }
    }
    let part = area / (std::f32::consts::PI * 0.25);
    // 3 m wide, so it is looked at from 1.5 m
    let pixels: f32 = f.says.split("edges are up to ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    let most = 4.0 / 3.0 * pixels * 1.5 / 935.0 / 0.5;
    assert!(f.count() <= 600 && f.count() > 400 && part > 1.0 - most && part > 0.985, "{part} of the disc with {} triangles: {}", f.count(), f.says);
}

/// For a number a ball gives its triangles, and small loose dots beside it stay: they are larger than what its surface is off by.
/// Lighter versions of a field of dots count what is thinned out: they come where a dot is small, not a kilometre away.
#[test]
fn loose_dots_go_when_they_are_small() {
    let dots = |n: usize, by: f32, size: f32| -> String {
        let one = |i: usize| (i, (i % 20) as f32 * by, (i / 20) as f32 * by);
        (0..n).map(one).map(|(i, x, y)| format!("obj D{i} mesh=Box mat=Dots pos={x},{y},2 scale={size}\n")).collect()
    };
    let two = "mesh Ball sphere r=0.5 seg=128 rings=64\nmesh Box cube size=1\nmat A base=#808080\nmat Dots base=1,0,0\n";
    let f = made(&format!("{two}obj Ball mesh=Ball mat=A\n{}", dots(100, 0.1, 0.004)), &["tris=6000"]);
    let red: usize = f.skins().iter().filter(|s| s.base == [1.0, 0.0, 0.0, 1.0]).map(|s| s.tris.len()).sum();
    assert!(f.count() <= 6000 && f.count() > 4500 && red == 1200, "{red} of {}: {}", f.count(), f.says);
    let f = made(&format!("{two}{}", dots(400, 1.0, 0.1)), &["lod=2"]);
    let extra: serde_json::Value = serde_json::from_str(f.node("thing").extras().as_ref().unwrap().get()).unwrap();
    let from = [0, 1].map(|i| extra["lod_metres"][i].as_f64().unwrap());
    assert!(from[0] > 30.0 && from[0] < 120.0 && from[1] > from[0] && from[1] < 200.0, "{from:?} {}", f.says);
}

/// A street of 120 metres with a post every four: one piece, or squares that a game can leave out one by one.
#[test]
fn a_wide_place_is_cut_into_squares() {
    let mut t = String::from("mesh Box cube size=1\nmat Red base=1,0,0\nmat Grey base=#404040\nobj Road mesh=Box mat=Grey scale=120,4,0.2 pos=60,2,-0.1\n");
    (0..30).for_each(|i| t += &format!("obj P{i} mesh=Box mat=Red pos={},3,0.5\n", i * 4 + 2));
    let (one, all) = (made(&t, &[]), made(&t, &["cell=20", "solid=box"]));
    assert!(one.names() == ["thing"] && one.says.contains("120 m wide: cell=32"), "{}", one.says);
    let name = |i: u32| format!("thing_{i}_0");
    assert_eq!(all.names(), std::iter::once("thing".to_string()).chain((0..7).map(name)).collect::<Vec<_>>(), "{}", all.says);
    assert!(all.count() == one.count() && !all.says.contains("cell="), "{}", all.says);
    // 5 posts stand in each square, and the box to bump into of the road is in one of them
    let boxes = |i: u32| all.node(&name(i)).extras().as_ref().map_or(0, |e| e.get().matches("\"box\"").count());
    let n: Vec<usize> = (0..7).map(boxes).collect();
    assert!(n.iter().sum::<usize>() == 31 && n[..6].iter().all(|k| *k >= 5), "{n:?}");
    for i in 0..6 {
        let m = all.node(&name(i)).mesh().unwrap();
        let red = m.primitives().find(|p| p.material().name() == Some("Red")).unwrap();
        let (lo, hi) = (i as f32 * 20.0, i as f32 * 20.0 + 20.0);
        assert!(red.bounding_box().min[0] >= lo && red.bounding_box().max[0] <= hi, "{i}: {:?}", red.bounding_box());
    }
    // where nearly all of it stands in one square, squares help nothing, and the reply says so
    t.clear();
    t += "mesh Box cube size=1\nmat Red base=1,0,0\nobj Hill mesh=Box mat=Red pos=200,2,0\n";
    (0..30).for_each(|i| t += &format!("obj P{i} mesh=Box mat=Red pos={},3,0.5\n", i + 1));
    let (one, all) = (made(&t, &[]), made(&t, &["cell=32"]));
    assert!(!one.says.contains("cell=") && all.says.contains("one square holds 96 %"), "{} {}", one.says, all.says);
}

fn game(t: &str, words: &[&str], d: &Path) -> game::Game {
    let s = kiln_lang::parse(t).unwrap_or_else(|e| panic!("{e:?}"));
    game::export(&s, "thing", &How::parse(words).unwrap(), &mut Assets::new(d)).unwrap_or_else(|e| panic!("{e}"))
}

/// What a file says about itself, and the bytes beside that.
fn json(glb: &[u8]) -> (serde_json::Value, &[u8]) {
    let (j, b) = kiln_io::glb::split(glb).unwrap();
    (serde_json::from_slice(j).unwrap(), b.unwrap())
}

/// A file that asks its reader for more than plain glTF, as Kiln reads it and writes it out again plainly.
fn again(g: &game::Game, d: &Path) -> (File, ir::Scene) {
    std::fs::write(d.join("web.glb"), &g.glb).unwrap();
    let opts = kiln_io::import::ImportOpts { asset_ref: "web.glb".into(), ..Default::default() };
    let back = kiln_io::import::import_gltf(&d.join("web.glb"), &opts).unwrap();
    assert!(!back.dropped.iter().any(|x| x.contains("EXT_mesh")), "{:?}", back.dropped);
    kiln_io::export::export_glb(&back.scene, &mut Assets::new(d), &d.join("back.glb")).unwrap();
    (File { d: gltf::Gltf::from_slice(&std::fs::read(d.join("back.glb")).unwrap()).unwrap(), says: g.says.join("\n") }, back.scene)
}

/// Every corner is where it was, by less than `by` metres, and looks where it did.
fn unmoved(now: &[Skin], was: &[Skin], by: f32) {
    let place = |s: &&Skin| [0, 1].map(|k| (s.p.iter().map(|p| p[k]).sum::<f32>() / s.p.len() as f32 * 20.0).round() as i32);
    let sorted = |all| {
        let mut l: Vec<&Skin> = Vec::from_iter(all);
        l.sort_by_key(place);
        l
    };
    assert_eq!(now.len(), was.len());
    for (a, b) in sorted(now).into_iter().zip(sorted(was)) {
        assert_eq!((&a.tris, a.base, a.mr), (&b.tris, b.base, b.mr));
        // a direction in one byte a number is half a degree off, on what shines a hundredth of that
        let half = if a.mr[1] < 0.5 { 0.999_999 } else { 0.999_9 };
        for i in 0..a.p.len() {
            assert!(close(a.p[i], b.p[i], by), "{:?} was {:?}", a.p[i], b.p[i]);
            assert!(dot(a.n[i], b.n[i]) > half, "{:?} was {:?} on {:?}", a.n[i], b.n[i], a.mr);
        }
    }
}

/// A photo that a library keeps for printing is written again, one that is light already goes along as it is.
#[test]
fn a_photo_for_printing_gets_lighter() {
    let d = dir("photo");
    let grain = |x: u32, y: u32| (((x * 73 + y * 151) ^ (x * y)) % 13) as u8;
    let i = image::RgbImage::from_fn(1024, 1024, |x, y| image::Rgb([x / 8, y / 8, (x + y) / 16].map(|k| 60 + k as u8 + grain(x, y))));
    let t = "mesh P plane size=2\nmat M base=1,1,1 base_tex=a.jpg\nobj P mesh=P mat=M\n";
    let made = |good: u8, words: &[&str]| {
        let mut b = vec![];
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut b, good).encode_image(&i).unwrap();
        std::fs::write(d.join("a.jpg"), &b).unwrap();
        let g = game(t, words, &d);
        let (j, all) = json(&g.glb);
        let v = &j["bufferViews"][j["images"][0]["bufferView"].as_u64().unwrap() as usize];
        let from = v["byteOffset"].as_u64().unwrap_or(0) as usize;
        (b, all[from..from + v["byteLength"].as_u64().unwrap() as usize].to_vec(), g.says.join("\n"))
    };
    let (was, now, says) = made(99, &[]);
    assert!(now.len() * 3 < was.len() * 2 && says.contains("1 as lighter JPEG"), "{} was {}: {says}", now.len(), was.len());
    let again = image::load_from_memory(&now).unwrap().to_rgb8();
    let off = again.as_raw().iter().zip(i.as_raw()).map(|(a, b)| f64::from(a.abs_diff(*b))).sum::<f64>() / i.as_raw().len() as f64;
    assert!(off < 3.0, "{off}");
    let page = made(99, &["for=three"]).1;
    assert!(page.len() < now.len(), "{} {}", page.len(), now.len());
    let (was, now, says) = made(75, &[]);
    assert!(was == now, "{} was {}: {says}", now.len(), was.len());
    std::fs::remove_dir_all(d).ok();
}

/// `for=three`: points and directions in whole numbers, pictures without loss in a smaller kind. Nothing moves and no colour changes.
#[test]
fn a_web_page_gets_a_lighter_file() {
    let d = dir("web");
    let t = "mesh Ball sphere r=0.5 seg=128 rings=64\nmesh Box cube size=1\nmat A base=#808080 rough=0.8\nmat Chrome base=1,1,1 metal=1 rough=0.1\n\
             mat Stripes { base = mix(#c04010, #102040, step(0.5, fract(uv.x * 8))) } rough=0.9\n\
             obj Ball mesh=Ball mat=A pos=0.3,1.2,0.5\nobj Mirror mesh=Ball mat=Chrome pos=2,0,0.5 scale=0.4\nobj Table mesh=Box mat=Stripes pos=0,-2,0.5\n";
    let (plain, web) = (game(t, &[], &d), game(t, &["for=three"], &d));
    assert!(web.glb.len() * 4 < plain.glb.len() * 3, "{} was {}", web.glb.len(), plain.glb.len());
    let was = File { d: gltf::Gltf::from_slice(&plain.glb).unwrap(), says: String::new() };
    // four metres wide: a step is a tenth of a millimetre
    unmoved(&again(&web, &d).0.skins(), &was.skins(), 5.1e-5);

    let (j, all) = json(&web.glb);
    assert_eq!(j["extensionsRequired"], serde_json::json!(["KHR_mesh_quantization", "EXT_texture_webp"]));
    let i = &j["images"][0];
    assert!(i["mimeType"] == "image/webp" && was.d.images().count() == 1, "{i}");
    let v = &j["bufferViews"][i["bufferView"].as_u64().unwrap() as usize];
    let from = v["byteOffset"].as_u64().unwrap() as usize;
    let (w, h, now) = kiln_io::webp::decode(&all[from..from + v["byteLength"].as_u64().unwrap() as usize]).unwrap();
    let png = was.picture(was.d.images().next().unwrap());
    assert!((w, h) == png.dimensions() && now == *png.as_raw(), "{w}x{h}");
    // the thing itself still stands where it stood, in its own size: a script may ask for it by name
    let node = j["nodes"].as_array().unwrap().iter().find(|n| n["name"] == "thing").unwrap();
    assert!(node.get("scale").is_none() && node["children"].as_array().is_some_and(|c| c.len() == 1), "{node}");
    std::fs::remove_dir_all(d).ok();
}

/// Forty stones are one draw call there: one node with a list of places, lighter ones for far away stand at the same, and Kiln
/// reads them back as forty.
#[test]
fn copies_become_a_list_of_places() {
    let d = dir("list");
    let mut t = String::from("mesh Ball sphere r=0.5 seg=128 rings=64\nmat A base=#808080 rough=0.8\n");
    let at = |i: usize| [(i % 8) as f32 * 1.5, (i / 8) as f32 * 1.5, 0.3];
    (0..40).for_each(|i| t += &format!("obj S{i} mesh=Ball mat=A pos={},{},0.3 rot=0,{},{} scale=1,0.6,0.4\n", at(i)[0], at(i)[1], i, i * 9));
    let (plain, web) = (game(&t, &[], &d), game(&t, &["for=three", "solid=box", "lod=2"], &d));
    let was = File { d: gltf::Gltf::from_slice(&plain.glb).unwrap(), says: plain.says.join("\n") };
    assert!(was.says.contains("40 draw calls") && web.says[0].contains("1 draw call,"), "{} {}", was.says, web.says.join("\n"));
    let (now, back) = again(&web, &d);
    unmoved(&now.skins(), &was.skins(), 5e-5);
    assert_eq!(back.objects.iter().filter(|o| matches!(o.kind, ir::ObjKind::Mesh(_))).count(), 40);

    let (j, _) = json(&web.glb);
    let list = |n: &serde_json::Value| n["extensions"]["EXT_mesh_gpu_instancing"]["attributes"].clone();
    let nodes = j["nodes"].as_array().unwrap();
    let all: Vec<_> = nodes.iter().filter(|n| list(n).is_object()).collect();
    assert_eq!(all.len(), 3, "{all:?}");
    assert!(all.iter().all(|n| list(n) == list(all[0])), "{all:?}");
    let near = all.iter().find(|n| n["extensions"].get("MSFT_lod").is_some()).unwrap();
    assert_eq!(near["extensions"]["MSFT_lod"]["ids"].as_array().unwrap().len(), 2, "{near}");
    let of = list(near);
    assert_eq!(j["accessors"][of["TRANSLATION"].as_u64().unwrap() as usize]["count"], 40);
    // a game has to know where the shapes to bump into stand
    let places = near["extras"]["places"].as_array().unwrap();
    assert!(places.len() == 40 && near["extras"]["colliders"].as_array().unwrap().len() == 1, "{near}");
    for i in 0..40 {
        let [x, y, z] = at(i);
        let there = |p: &serde_json::Value| (0..3).all(|k| (p["at"][k].as_f64().unwrap() - f64::from([x, z, -y][k])).abs() < 1e-3);
        assert!(places.iter().any(there), "{i}: {places:?}");
    }
    std::fs::remove_dir_all(d).ok();
}

/// Every corner of `now` is one of `was`, the scene as `kiln export` writes it without `--game`, by less than `by` metres, and
/// nothing of that is missing.
fn made_of(now: &[Skin], was: &str, by: f32, d: &Path) {
    kiln_io::export::export_glb(&kiln_lang::parse(was).unwrap(), &mut Assets::new(d), &d.join("plain.glb")).unwrap();
    let was = File { d: gltf::Gltf::from_slice(&std::fs::read(d.join("plain.glb")).unwrap()).unwrap(), says: String::new() }.skins();
    let cell = |p: [f32; 3]| p.map(|x| (x * 20.0).floor() as i32);
    let mut grid: HashMap<[i32; 3], Vec<(usize, [f32; 3])>> = HashMap::new();
    for (i, s) in was.iter().enumerate() {
        s.p.iter().for_each(|p| grid.entry(cell(*p)).or_default().push((i, *p)));
    }
    let mut had = vec![false; was.len()];
    for p in now.iter().flat_map(|s| &s.p) {
        let c = cell(*p);
        let near = (0..27).filter_map(|k| grid.get(&[c[0] + k % 3 - 1, c[1] + k / 3 % 3 - 1, c[2] + k / 9 - 1])).flatten();
        let of: Vec<usize> = near.filter(|q| close(*p, q.1, by)).map(|q| q.0).collect();
        assert!(!of.is_empty(), "no corner was at {p:?}");
        of.iter().for_each(|i| had[*i] = true);
    }
    assert!(had.iter().all(|h| *h), "{had:?}");
}

/// Every model from a library brings its own lines for its meshes and materials, so twelve lamps have twelve of each. They are
/// one lamp for the file: one mesh for what stands under one parent, one more for the glass, which has to stay by itself.
#[test]
fn copies_from_a_library_are_one_thing() {
    let d = dir("library");
    let mut t = String::new();
    for i in 0..12 {
        t += &format!("mat Wood{i} base=#805030 rough=0.8\nmat Glass{i} base=1,1,1 rough=0.05 transmission=1\n");
        t += &format!("mesh Top{i} sphere r=0.5 seg=48 rings=24\nmesh Foot{i} cylinder r=0.2 depth=1 verts=64\nmesh Pane{i} sphere r=0.3 seg=32 rings=16\n");
        let k = 1.0 + i as f32 * 0.05;
        t += &format!("obj Lamp{i} pos={},{},0 rot=0,0,{} scale={k},{k},{k}\n", i % 4 * 3, i / 4 * 3, i * 25);
        t += &format!("obj Top{i} mesh=Top{i} mat=Wood{i} parent=Lamp{i} pos=0,0,1.5 scale=1,1,0.4\n");
        t += &format!("obj Foot{i} mesh=Foot{i} mat=Wood{i} parent=Lamp{i} pos=0,0,0.5\nobj Pane{i} mesh=Pane{i} mat=Glass{i} parent=Lamp{i} pos=0,0,1.1\n");
    }
    let web = game(&t, &["for=three"], &d);
    // eleven metres wide: a step is a fifth of a millimetre
    made_of(&again(&web, &d).0.skins(), &t, 1.5e-4, &d);

    let (j, _) = json(&web.glb);
    assert_eq!((j["meshes"].as_array().unwrap().len(), j["materials"].as_array().unwrap().len()), (2, 2), "{}", web.says.join("\n"));
    let nodes = j["nodes"].as_array().unwrap().iter().filter(|n| n.get("mesh").is_some());
    let (list, panes): (Vec<_>, Vec<_>) = nodes.partition(|n| n.get("extensions").is_some_and(|e| e.get("EXT_mesh_gpu_instancing").is_some()));
    assert_eq!((list.len(), panes.len()), (1, 12), "{list:?} {panes:?}");
    assert!(panes.iter().all(|n| n["mesh"] == panes[0]["mesh"] && n["mesh"] != list[0]["mesh"]));
    assert!(web.says[0].contains("13 draw calls"), "{}", web.says[0]);
    std::fs::remove_dir_all(d).ok();
}

/// Half of one copy has moved, and another one stands turned in something that is wider than high: those are no copies, and
/// nothing jumps.
#[test]
fn a_copy_that_differs_stays_where_it_is() {
    let d = dir("differs");
    let mut t = String::from("mat Wood base=#805030 rough=0.8\nmesh Ball sphere r=0.5 seg=64 rings=32\nobj Wide scale=1,2,1\n");
    for i in 0..6 {
        t += &format!("obj Set{i} pos={},0,0{}\n", i * 3, if i == 5 { " rot=30,0,0 parent=Wide" } else { "" });
        t += &format!("obj Low{i} mesh=Ball mat=Wood parent=Set{i} pos=0,0,0.5\nobj High{i} mesh=Ball mat=Wood parent=Set{i} pos=0,0,1.5 rot=30,0,0 scale=0.5,1,0.7\n");
    }
    let up = t.replace("obj High2 mesh=Ball mat=Wood parent=Set2 pos=0,0,1.5", "obj High2 mesh=Ball mat=Wood parent=Set2 pos=0,0.8,2.5");
    assert!(up != t);
    t += "clip Up\ntrack Up High2.pos linear 0:0,0,1.5 24:0,0.8,2.5\n";
    let web = game(&t, &["frame=24", "for=three"], &d);
    // sixteen metres wide: a step is half a millimetre
    made_of(&again(&web, &d).0.skins(), &up, 4e-4, &d);
    let list = |n: &serde_json::Value| n["extensions"]["EXT_mesh_gpu_instancing"]["attributes"]["TRANSLATION"].as_u64();
    let (j, _) = json(&web.glb);
    let mut counts: Vec<_> = j["nodes"].as_array().unwrap().iter().filter_map(list).map(|a| j["accessors"][a as usize]["count"].as_u64().unwrap()).collect();
    counts.sort();
    assert_eq!(counts, [2, 4], "{}", web.says.join("\n"));
    std::fs::remove_dir_all(d).ok();
}

/// The squares of a wide place touch along their edges, so their points stay the same numbers in the same axes.
#[test]
fn squares_of_a_web_page_leave_no_gaps() {
    let mut t = String::from("mesh Box cube size=1\nmat Red base=1,0,0\nmat Grey base=#404040\nobj Road mesh=Box mat=Grey scale=120,4,0.2 pos=60,2,-0.1\n");
    (0..30).for_each(|i| t += &format!("obj P{i} mesh=Box mat=Red pos={},3,0.5\n", i * 4 + 2));
    let d = dir("squares");
    let (plain, web) = (game(&t, &["cell=32"], &d), game(&t, &["cell=32", "for=three"], &d));
    let ((a, _), (b, _)) = (json(&plain.glb), json(&web.glb));
    let kind = |j: &serde_json::Value, what: &str| -> Vec<(u64, String)> {
        let of = |p: &serde_json::Value| p["attributes"][what].as_u64().unwrap() as usize;
        let all = j["meshes"].as_array().unwrap().iter().flat_map(|m| m["primitives"].as_array().unwrap());
        all.map(|p| &j["accessors"][of(p)]).map(|a| (a["componentType"].as_u64().unwrap(), a["max"].to_string())).collect()
    };
    assert_eq!(kind(&a, "POSITION"), kind(&b, "POSITION"));
    assert!(kind(&b, "NORMAL").iter().all(|k| k.0 == 5120), "{b}");
    std::fs::remove_dir_all(d).ok();
}

/// The reply says what weighs most and which words take less, and what one draw call for all would take away.
#[test]
fn a_heavy_file_says_what_is_heavy() {
    let mut t = String::from("mesh Box cube size=1\n");
    (0..12).for_each(|i| t += &format!("mat M{i} base={},0.5,0.2\n", i as f32 / 12.0));
    let bit = |i: usize| ((i * 7919) % 97) as f32 / 97.0;
    (0..1500).for_each(|i| t += &format!("obj B{i} mesh=Box mat=M{} pos={},{},0.5 scale={},{},1\n", i % 12, i % 40, i / 40, 0.2 + 0.5 * bit(i), 0.2 + 0.5 * bit(i + 5)));
    let d = dir("heavy");
    let all = game(&t, &[], &d);
    let says = all.says.join("\n");
    assert!(all.glb.len() > 500_000 && says.contains("weight: meshes ") && says.contains("Lighter: tris=N, small, for=three (web pages)"), "{says}");
    assert!(says.contains("one: 1 draw call instead of 12, "), "{says}");
    let web = game(&t, &["for=three", "one"], &d).says.join("\n");
    assert!(!web.contains("for=three") && !web.contains("one:"), "{web}");
    let light = game("mesh Box cube size=1\nmat A base=1,0,0\nobj A mesh=Box mat=A\n", &[], &d).says.join("\n");
    assert!(!light.contains("weight:") && !light.contains("one:"), "{light}");
    std::fs::remove_dir_all(d).ok();
}

/// Points of a ring of the body below.
const ROUND: u32 = 48;

/// The body: two metres high, two bones, a shape, a look made of nodes, and two clips as a tool bakes them, with a key for
/// everything in every frame. It bends in the middle in one, and stands and leans a little further all the time in the other.
fn body() -> ir::Scene {
    use ir::{Clip, Extras, Id, Interp, ObjKind, Prop, Track};
    let mut s = kiln_lang::parse("timeline fps=30 frames=0..30\nmat Fur { base = obj.z > 1.5 ? #f0c090 : #804020 } metal=0\n").unwrap();
    let mut p = ir::PrimData::default();
    let mut nose = ir::MorphData::default();
    for (i, j) in (0..=120).flat_map(|i| (0..ROUND).map(move |j| (i, j))) {
        let (z, (sin, cos)) = (i as f32 / 60.0, (j as f32 / ROUND as f32 * std::f32::consts::TAU).sin_cos());
        p.positions.push([0.1 * cos, 0.1 * sin, z]);
        p.normals.push([cos, sin, 0.0]);
        p.joints.push([0, 1, 0, 0]);
        p.weights.push([1.0 - hold(z), hold(z), 0.0, 0.0]);
        nose.positions.push([long(z), 0.0, 0.0]);
        if i < 120 {
            let (a, b) = (i * ROUND + j, i * ROUND + (j + 1) % ROUND);
            p.indices.extend([a, b, b + ROUND, a, b + ROUND, a + ROUND]);
        }
    }
    p.targets.push(nose);
    let (mesh, skin, fur) = (s.alloc_id(), s.alloc_id(), s.materials[0].id);
    let src = ir::MeshSrc::Inline(Box::new(ir::MeshData { prims: vec![p] }));
    s.meshes.push(ir::Mesh { id: mesh, name: "Tube".into(), src, mats: vec![fur], targets: vec!["nose".into()], extras: Extras::new() });
    let mut put = |name: &str, kind: ObjKind, parent: Option<Id>, z: f32| {
        let mut o = ir::Object::new(Id(0), name);
        (o.kind, o.parent, o.xf.pos) = (kind, parent, [0.0, 0.0, z]);
        s.add_object(o)
    };
    let hips = put("Hips", ObjKind::Empty, None, 0.0);
    let chest = put("Chest", ObjKind::Empty, Some(hips), 1.0);
    let cat = put("Cat", ObjKind::Mesh(ir::MeshInst { mesh, skin: Some(skin), morph: vec![0.0], outline: None }), None, 0.0);
    s.skins.push(ir::Skin { id: skin, name: "rig".into(), joints: vec![hips, chest], root: Some(hips), ibm: ir::Ibm::Rest });
    for (name, last) in [("Walk", 30u8), ("Idle", 60)] {
        let of = |target: Id, prop: Prop, f: &dyn Fn(f32) -> Vec<f32>| {
            let times: Vec<f32> = (0..=last).map(f32::from).collect();
            Track { target, prop, interp: Interp::Linear, values: times.iter().flat_map(|t| f(*t)).collect(), times }
        };
        let (walks, at) = (last == 30, |t: f32| if last == 30 { t } else { 0.0 });
        let turn = |a: f32| ir::math::euler_to_quat([0.0, f64::from(a), 0.0]).map(|x| x as f32).to_vec();
        let tracks = vec![
            of(hips, Prop::Pos, &|t| vec![0.0, 0.0, bob(at(t))]),
            of(hips, Prop::Quat, &|_| turn(0.0)),
            of(hips, Prop::Scale, &|_| vec![1.0; 3]),
            of(chest, Prop::Pos, &|_| vec![0.0, 0.0, 1.0]),
            of(chest, Prop::Quat, &|t| turn(if walks { bow(t) } else { t / 300.0 })),
            of(chest, Prop::Scale, &|_| vec![1.0; 3]),
            of(cat, Prop::Morph, &|t| vec![sniff(at(t))]),
        ];
        let id = s.alloc_id();
        s.clips.push(Clip { id, name: name.into(), src: None, bind: vec![], tracks, extras: Extras::new() });
    }
    s.canonical_ids();
    s
}

/// How much of a point follows the chest, and how far the shape moves it.
fn hold(z: f32) -> f32 {
    let u = ((z - 0.7) / 0.6).clamp(0.0, 1.0);
    u * u * (3.0 - 2.0 * u)
}
fn long(z: f32) -> f32 {
    (z - 1.8).max(0.0) * 0.3
}
/// The walk at a frame: how high, how far bent, how much of the shape.
fn bob(t: f32) -> f32 {
    0.03 * (t / 30.0 * 2.0 * std::f32::consts::TAU).sin()
}
fn bow(t: f32) -> f32 {
    0.7 * (t / 30.0 * std::f32::consts::TAU).sin()
}
fn sniff(t: f32) -> f32 {
    1.0 - (t / 15.0 - 1.0).abs()
}

/// All points of the body at a frame of the walk, worked out here.
fn walk(t: f32) -> Vec<V> {
    let (sin, cos) = bow(t).sin_cos();
    let one = |(i, j): (u32, u32)| {
        let (z, (s, c)) = (i as f32 / 60.0, (j as f32 / ROUND as f32 * std::f32::consts::TAU).sin_cos());
        let (x, y, w) = (0.1 * c + long(z) * sniff(t), 0.1 * s, hold(z));
        // turned round y, a metre up
        let (a, b) = (x * cos + (z - 1.0) * sin, 1.0 - x * sin + (z - 1.0) * cos);
        [x + (a - x) * w, y, z + (b - z) * w + bob(t)]
    };
    (0..=120).flat_map(|i| (0..ROUND).map(move |j| (i, j))).map(one).collect()
}

/// How far a place is from a triangle.
fn off(p: V, t: [V; 3]) -> f32 {
    let (a, b, q) = (sub(t[1], t[0]), sub(t[2], t[0]), sub(p, t[0]));
    let (aa, ab, bb, qa, qb) = (dot(a, a), dot(a, b), dot(b, b), dot(q, a), dot(q, b));
    let det = aa * bb - ab * ab;
    let (v, w) = ((bb * qa - ab * qb) / det, (aa * qb - ab * qa) / det);
    let far = |c: V| dot(sub(p, c), sub(p, c)).sqrt();
    if det > 0.0 && v >= 0.0 && w >= 0.0 && v + w <= 1.0 {
        return far(mix(t, [1.0 - v - w, v, w]));
    }
    let edge = |a: V, b: V| {
        let e = sub(b, a);
        let u = (dot(sub(p, a), e) / dot(e, e).max(1e-20)).clamp(0.0, 1.0);
        far(mix([a, b, a], [1.0 - u, u, 0.0]))
    };
    edge(t[0], t[1]).min(edge(t[1], t[2])).min(edge(t[2], t[0]))
}

/// A body keeps its bones, shapes and clips. It costs less, and nobody sees it: less than half a pixel from a metre away.
#[test]
fn a_body_moves_as_it_did() {
    let (s, d) = (body(), dir("body"));
    let mut sizes = vec![];
    for words in [&["tex=128"][..], &["tex=128", "small"], &["tex=128", "tris=700"]] {
        let g = game::export(&s, "cat", &How::parse(words).unwrap(), &mut Assets::new(&d)).unwrap();
        std::fs::write(d.join("cat.glb"), &g.glb).unwrap();
        sizes.push(g.glb.len());
        let f = File { d: gltf::Gltf::from_slice(&g.glb).unwrap(), says: g.says.join("\n") };
        assert!(f.count() < if words.len() > 1 && words[1] == "tris=700" { 701 } else { 11_520 / 3 }, "{} {}", f.count(), f.says);

        let joints: Vec<_> = f.d.skins().map(|k| k.joints().filter_map(|j| Some(j.name()?.to_string())).collect::<Vec<_>>()).collect();
        assert_eq!(joints, [["Hips", "Chest"]], "{}", f.says);
        // no scale in it, no bone that stands still, and few keys for what moves; it lasts as long as before. The shape has as many
        // as the bones: times of its own would cost more
        let mut clips = vec![];
        for a in f.d.animations() {
            let keys = a.channels().map(|c| c.sampler().input().count()).sum::<usize>();
            let last = a.channels().filter_map(|c| c.reader(|_| f.d.blob.as_deref()).read_inputs()?.last()).fold(0.0, f32::max);
            let mut on: Vec<String> = a.channels().map(|c| format!("{} {:?}", c.target().node().name().unwrap(), c.target().property())).collect();
            on.sort();
            clips.push((a.name().unwrap().to_string(), last, on, keys));
        }
        clips.sort_by(|a, b| b.0.cmp(&a.0));
        let [(moves, one, on, keys), (stands, two, still, few)] = &clips[..] else { panic!("{clips:?}") };
        assert_eq!((moves.as_str(), stands.as_str(), *one, *two), ("Walk", "Idle", 1.0, 2.0));
        assert_eq!(on, &["Cat MorphTargetWeights", "Chest Rotation", "Hips Translation"], "{clips:?}");
        assert!(*keys <= 3 * 31 && *few <= 2 * still.len(), "{clips:?}");

        // the fur is a picture of the body as it was made
        let skins = f.skins();
        for (z, base) in [(0.4, [0.216, 0.051, 0.014]), (1.45, [0.216, 0.051, 0.014]), (1.55, [0.871, 0.527, 0.279]), (1.9, [0.871, 0.527, 0.279])] {
            for turn in [0.4f32, 2.0, 3.9, 5.5] {
                let l = at(&skins, [0.0998 * turn.cos(), 0.0998 * turn.sin(), z]);
                assert!(close(l.base, base, 0.03), "{z} {turn}: {l:?}");
            }
        }

        let opts = kiln_io::import::ImportOpts { asset_ref: "cat.glb".into(), ..Default::default() };
        let mut back = kiln_io::import::import_gltf(&d.join("cat.glb"), &opts).unwrap().scene;
        back.clips.retain(|c| c.name == "Walk");
        // with 700 triangles it cannot be as good
        let by = if words.len() > 1 && words[1] == "tris=700" { 3e-3 } else { 5e-4 };
        for t in [0.0, 4.0, 7.0, 11.0, 15.0, 19.0, 23.0, 30.0] {
            let frame = format!("frame={}", t / 30.0 * back.timeline.fps);
            let g = game::export(&back, "cat", &How::parse(&[frame.as_str(), "tex=16"]).unwrap(), &mut Assets::new(&d)).unwrap();
            let now = File { d: gltf::Gltf::from_slice(&g.glb).unwrap(), says: String::new() }.skins();
            same(&now, &walk(t), by, &format!("{words:?} frame {t}"));
        }
    }
    assert!(sizes[1] < sizes[0] && sizes[2] < sizes[0], "{sizes:?}");
    std::fs::remove_dir_all(d).ok();
}

/// A door turned by keys of a scene: they go only where nobody sees it, at any frame.
#[test]
fn a_door_swings_as_it_did() {
    use ir::{Clip, Extras, Interp, Prop, Track};
    let mut s = kiln_lang::parse("timeline fps=30 frames=0..60\nmesh Leaf cube size=1\nmat W base=#884422\nobj Door mesh=Leaf mat=W\n").unwrap();
    let swing = |t: f32| 1.2 * (t * 0.1).sin() + 0.02 * (t * 0.7).sin();
    let door = s.objects.iter().find(|o| o.name == "Door").unwrap().id;
    let times: Vec<f32> = (0..=60).map(|t| t as f32).collect();
    let values = times.iter().flat_map(|t| [0.0, 0.0, swing(*t)]).collect();
    let id = s.alloc_id();
    let tracks = vec![Track { target: door, prop: Prop::Rot, interp: Interp::Linear, times: times.clone(), values }];
    s.clips.push(Clip { id, name: "Swing".into(), src: None, bind: vec![], tracks, extras: Extras::new() });
    let g = game::export(&s, "door", &How::parse(&["tex=16"]).unwrap(), &mut Assets::new(".")).unwrap();
    let d = gltf::Gltf::from_slice(&g.glb).unwrap();
    let a = d.animations().next().unwrap();
    let c = a.channels().find(|c| c.target().property() == gltf::animation::Property::Rotation).unwrap();
    let r = c.reader(|_| d.blob.as_deref());
    let at: Vec<f32> = r.read_inputs().unwrap().collect();
    let gltf::animation::util::ReadOutputs::Rotations(q) = r.read_outputs().unwrap() else { panic!("no turns") };
    // round the y axis of glTF, which is up
    let q: Vec<f32> = q.into_f32().map(|q| 2.0 * q[1].atan2(q[3])).collect();
    for t in times {
        let i = at.iter().rposition(|x| *x <= t / 30.0 + 1e-5).unwrap().min(at.len() - 2);
        let u = (t / 30.0 - at[i]) / (at[i + 1] - at[i]);
        let now = q[i] + (q[i + 1] - q[i]) * u;
        // of a door a metre wide
        assert!((now - swing(t)).abs() < 5e-4, "frame {t}: {now} was {}, {} keys", swing(t), at.len());
    }
}

/// Studios keep a body and its clips in files of their own: without a clip it still has its skeleton and its shapes, and bends as
/// well as before. `frame=` makes a still of it.
#[test]
fn a_body_without_clips_can_still_move() {
    let (mut s, d) = (body(), dir("puppet"));
    s.clips.clear();
    let g = game::export(&s, "cat", &How::parse(&["tex=16"]).unwrap(), &mut Assets::new(&d)).unwrap();
    std::fs::write(d.join("cat.glb"), &g.glb).unwrap();
    let f = File { d: gltf::Gltf::from_slice(&g.glb).unwrap(), says: g.says.join("\n") };
    assert!(f.says.contains("; 2 bones; 1 shape"), "{}", f.says);
    assert!(f.count() < 11_520 / 3, "{}", f.says);
    let joints: Vec<_> = f.d.skins().flat_map(|k| k.joints()).filter_map(|j| Some(j.name()?.to_string())).collect();
    assert_eq!(joints, ["Hips", "Chest"], "{}", f.says);

    // a clip of the game bends it: as far as the walk does where it bends most
    let opts = kiln_io::import::ImportOpts { asset_ref: "cat.glb".into(), ..Default::default() };
    let mut back = kiln_io::import::import_gltf(&d.join("cat.glb"), &opts).unwrap().scene;
    let t = 7.5;
    for o in &mut back.objects {
        if o.name == "Chest" {
            o.xf.rot = [0.0, bow(t), 0.0];
        }
        if let ir::ObjKind::Mesh(m) = &mut o.kind {
            m.morph = vec![sniff(t)];
        }
    }
    let still = |s: &ir::Scene| {
        let g = game::export(s, "cat", &How::parse(&["frame=0", "tex=16"]).unwrap(), &mut Assets::new(&d)).unwrap();
        File { d: gltf::Gltf::from_slice(&g.glb).unwrap(), says: g.says.join("\n") }
    };
    same(&still(&back).skins(), &walk(t), 5e-4, "bent by hand");
    let stone = still(&s);
    assert!(stone.d.skins().count() == 0 && stone.d.meshes().all(|m| m.primitives().all(|p| p.morph_targets().count() == 0)), "{}", stone.says);
    std::fs::remove_dir_all(d).ok();
}

/// Every point of the one lies on the other, by less than `by` metres.
fn same(now: &[Skin], was: &[V], by: f32, what: &str) {
    for p in now.iter().flat_map(|s| &s.p) {
        let near = was.iter().map(|q| dot(sub(*p, *q), sub(*p, *q))).fold(f32::MAX, f32::min).sqrt();
        assert!(near < by, "{what}: {p:?} is {near} m from every point there was");
    }
    for p in was.iter().step_by(37) {
        let near = now.iter().flat_map(|s| s.tris.iter().map(|t| off(*p, t.map(|i| s.p[i as usize])))).fold(f32::MAX, f32::min);
        assert!(near < by, "{what}: {p:?} is {near} m from the body");
    }
}

/// Weights together are exactly one, and no reader needs an extension: Godot opens no file with one that it does not know.
#[test]
fn small_numbers_say_the_same() {
    let g = game::export(&body(), "cat", &How::parse(&["tex=16", "small"]).unwrap(), &mut Assets::new(".")).unwrap();
    let f = gltf::Gltf::from_slice(&g.glb).unwrap();
    let p = f.meshes().next().unwrap().primitives().next().unwrap();
    use gltf::accessor::DataType::{F32, I16, U16};
    let of = |s: gltf::Semantic| p.get(&s).map(|a| (a.data_type(), a.normalized()));
    assert_eq!(of(gltf::Semantic::Normals), Some((F32, false)));
    assert_eq!(of(gltf::Semantic::Weights(0)), Some((U16, true)));
    assert_eq!(of(gltf::Semantic::TexCoords(0)), Some((U16, true)));
    let gltf::mesh::util::ReadWeights::U16(w) = p.reader(|_| f.blob.as_deref()).read_weights(0).unwrap() else { panic!("not two bytes") };
    let w: Vec<[u16; 4]> = w.collect();
    assert!(w.iter().all(|w| w.iter().map(|x| u32::from(*x)).sum::<u32>() == 65535));
    // a bone without a say is the first one
    let j: Vec<[u16; 4]> = p.reader(|_| f.blob.as_deref()).read_joints(0).unwrap().into_u16().collect();
    assert!(j.iter().zip(&w).all(|(j, w)| (0..4).all(|k| w[k] > 0 || j[k] == 0)) && j.iter().any(|j| j.contains(&1)));
    let turns: Vec<_> = f.animations().flat_map(|a| a.channels().collect::<Vec<_>>()).filter(|c| c.target().property() == gltf::animation::Property::Rotation).map(|c| c.sampler().output().data_type()).collect();
    assert!(!turns.is_empty() && turns.iter().all(|t| *t == I16), "{turns:?}");
    assert!(f.as_json().extensions_required.is_empty());
}

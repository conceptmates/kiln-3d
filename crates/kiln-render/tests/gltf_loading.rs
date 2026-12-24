//! glTF loading through Jolteon's loader (CPU only, no GPU): meshes without a UV map (jolteon k59) and WebP
//! textures (jolteon k60), from small `.glb` files built in memory.

use kiln_render::{GltfOptions, GltfScene, SceneSource};
use serde_json::{json, Value};

/// A `.glb` from glTF JSON and its binary chunk.
fn glb(json: &Value, bin: &[u8]) -> Vec<u8> {
    let mut j = serde_json::to_vec(json).unwrap();
    while !j.len().is_multiple_of(4) {
        j.push(b' ');
    }
    let mut b = bin.to_vec();
    while !b.len().is_multiple_of(4) {
        b.push(0);
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&((12 + 8 + j.len() + 8 + b.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(j.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&j);
    out.extend_from_slice(&(b.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&b);
    out
}

/// One triangle (`POSITION`, plus `TEXCOORD_0` when `uvs`) with material 0; returns (bin, buffer views, accessors,
/// primitive attributes).
fn triangle(uvs: Option<[[f32; 2]; 3]>) -> (Vec<u8>, Vec<Value>, Vec<Value>, Value) {
    let mut bin = Vec::new();
    for p in [[0.0f32, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]] {
        p.iter().for_each(|x| bin.extend_from_slice(&x.to_le_bytes()));
    }
    let mut views = vec![json!({"buffer": 0, "byteOffset": 0, "byteLength": 36})];
    let mut accessors = vec![json!({"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3",
        "min": [0.0, 0.0, 0.0], "max": [1.0, 1.0, 0.0]})];
    let mut attrs = json!({"POSITION": 0});
    if let Some(uv) = uvs {
        uv.iter().flatten().for_each(|x| bin.extend_from_slice(&x.to_le_bytes()));
        views.push(json!({"buffer": 0, "byteOffset": 36, "byteLength": 24}));
        accessors.push(json!({"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC2"}));
        attrs["TEXCOORD_0"] = json!(1);
    }
    (bin, views, accessors, attrs)
}

fn load(name: &str, json: &Value, bin: &[u8]) -> GltfScene {
    GltfScene::from_bytes(name, &glb(json, bin), &Value::Null, &GltfOptions::default()).unwrap()
}

/// jolteon k59: a mesh with no UV map reads Blender's UV (0,0) (glTF (0,1)) everywhere, as Blender reads a missing
/// UV attribute (Cycles `svm_node_attr_init`); Jolteon gave such meshes box-projected UVs, which tiled the shorts'
/// wall and floor images over the mesh. A mesh with TEXCOORD_0 keeps its UVs.
#[test]
fn mesh_without_uv_map_reads_blender_uv_origin() {
    for uvs in [None, Some([[0.25f32, 0.5], [0.75, 0.5], [0.25, 0.0]])] {
        let (bin, views, accessors, attrs) = triangle(uvs);
        let j = json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": views, "accessors": accessors,
            "materials": [{"pbrMetallicRoughness": {"baseColorFactor": [1.0, 1.0, 1.0, 1.0]}}],
            "meshes": [{"primitives": [{"attributes": attrs, "material": 0}]}],
            "nodes": [{"mesh": 0}], "scenes": [{"nodes": [0]}], "scene": 0
        });
        let s = load("uv", &j, &bin);
        let mesh = &s.snapshot().scene.meshes[0];
        let got: Vec<[f32; 2]> = mesh.uvs.iter().map(|u| [u.x, u.y]).collect();
        let want = uvs.map(|u| u.to_vec()).unwrap_or(vec![[0.0, 1.0]; 3]);
        assert_eq!(got, want, "uvs {uvs:?}");
        assert_eq!(mesh.tangents.len(), 3);
        assert!(mesh.tangents.iter().all(|t| t.iter().all(|x| x.is_finite())));
    }
}

/// jolteon k60: a texture whose only image is `EXT_texture_webp` (Blender's WebP export, every short's cards) decodes
/// through kiln-io's WebP decoder; Jolteon read PNG and JPEG only, so the material lost its texture.
#[test]
fn webp_texture_decodes() {
    let px: Vec<u8> = vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 0, 255, 255, 255, 255, 255, 0];
    let mut webp = Vec::new();
    image_webp::WebPEncoder::new(&mut webp).encode(&px, 2, 2, image_webp::ColorType::Rgba8).unwrap();
    let (mut bin, mut views, accessors, attrs) = triangle(Some([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]));
    views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": webp.len()}));
    bin.extend_from_slice(&webp);
    let j = json!({
        "asset": {"version": "2.0"},
        "extensionsUsed": ["EXT_texture_webp"], "extensionsRequired": ["EXT_texture_webp"],
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views, "accessors": accessors,
        "images": [{"bufferView": 2, "mimeType": "image/webp"}],
        "textures": [{"extensions": {"EXT_texture_webp": {"source": 0}}}],
        "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
        "meshes": [{"primitives": [{"attributes": attrs, "material": 0}]}],
        "nodes": [{"mesh": 0}], "scenes": [{"nodes": [0]}], "scene": 0
    });
    let s = load("webp", &j, &bin);
    let scene = &s.snapshot().scene;
    // (Jolteon's material 0 is its default material.)
    let t = scene.materials.iter().find_map(|m| m.textures.base_color).expect("base colour texture") as usize;
    let tex = &scene.textures[t];
    assert_eq!((tex.width, tex.height), (2, 2));
    assert_eq!(tex.rgba8.as_slice(), px.as_slice());
}

/// jolteon k130, k171: pictures are made smaller than 1024, but not that of a material with `extras.kiln_full` (a 360 picture),
/// and one with `extras.kiln_most` says itself how large.
#[test]
fn a_360_picture_keeps_its_size() {
    let mut file = Vec::new();
    let mut e = png::Encoder::new(&mut file, 2048, 2);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(&[90; 2048 * 2 * 3]).unwrap();
    let most = |n: u32| json!({"kiln_most": n});
    for (extras, width) in [(json!({}), 1024), (json!({"kiln_full": true}), 2048), (most(4096), 2048), (most(2048), 2048), (most(256), 256)] {
        let (mut bin, mut views, accessors, attrs) = triangle(Some([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]));
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": file.len()}));
        bin.extend_from_slice(&file);
        let j = json!({
            "asset": {"version": "2.0"},
            "buffers": [{"byteLength": bin.len()}],
            "bufferViews": views, "accessors": accessors,
            "images": [{"bufferView": 2, "mimeType": "image/png"}],
            "textures": [{"source": 0}],
            "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}, "extras": extras}],
            "meshes": [{"primitives": [{"attributes": attrs, "material": 0}]}],
            "nodes": [{"mesh": 0}], "scenes": [{"nodes": [0]}], "scene": 0
        });
        let s = load("full", &j, &bin);
        let scene = &s.snapshot().scene;
        let t = scene.materials.iter().find_map(|m| m.textures.base_color).expect("base colour texture") as usize;
        assert_eq!(scene.textures[t].width, width);
    }
}

/// The pictures of `materials` (base colour, roughness, normal; `None` where a material has none), all from one file of
/// `width` x 2 pixels that is a checker of `a` and `b`: the first pixel of each, as it is after loading.
fn checker(
    width: u32,
    a: [u8; 4],
    b: [u8; 4],
    materials: serde_json::Value,
) -> Vec<[Option<[u8; 4]>; 3]> {
    let px: Vec<u8> = (0..2 * width)
        .flat_map(|i| {
            if (i % width + i / width).is_multiple_of(2) {
                a
            } else {
                b
            }
        })
        .collect();
    let mut file = Vec::new();
    let mut e = png::Encoder::new(&mut file, width, 2);
    e.set_color(png::ColorType::Rgba);
    e.write_header().unwrap().write_image_data(&px).unwrap();
    let (mut bin, mut views, accessors, attrs) = triangle(Some([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]));
    views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": file.len()}));
    bin.extend_from_slice(&file);
    let n = materials.as_array().unwrap().len();
    let j = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views, "accessors": accessors,
        "images": [{"bufferView": 2, "mimeType": "image/png"}],
        "textures": [{"source": 0}],
        "materials": materials,
        "meshes": [{"primitives": (0..n).map(|m| json!({"attributes": attrs, "material": m})).collect::<Vec<_>>()}],
        "nodes": [{"mesh": 0}], "scenes": [{"nodes": [0]}], "scene": 0
    });
    let s = load("checker", &j, &bin);
    let scene = &s.snapshot().scene;
    let first = |t: Option<u32>| {
        let t = &scene.textures[t? as usize];
        assert_eq!(t.width, width.min(1024));
        Some([0, 1, 2, 3].map(|c| t.rgba8[c]))
    };
    // (Jolteon's material 0 is its default material.)
    let of = |m: &jolteon_ir::Material| [m.textures.base_color, m.textures.metallic_roughness, m.textures.normal].map(first);
    scene.materials.iter().skip(1).map(of).collect()
}

/// jolteon k163: a picture made smaller keeps its light: black beside white is half of it, 188 in sRGB (it was 128, a fifth).
/// Numbers are averaged as they are, unless the same picture is a colour too; one that fits is not touched.
#[test]
fn a_smaller_picture_keeps_its_light() {
    let (black, white) = ([0, 0, 0, 255], [255; 4]);
    let base = json!({"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}});
    let rough = json!({"pbrMetallicRoughness": {"metallicRoughnessTexture": {"index": 0}}});
    let half = Some([188, 188, 188, 255]);
    assert_eq!(checker(2048, black, white, json!([base])), [[half, None, None]]);
    assert_eq!(checker(2048, black, white, json!([rough])), [[None, Some([128, 128, 128, 255]), None]]);
    assert_eq!(checker(2048, black, white, json!([rough, base])), [[None, half, None], [half, None, None]]);
    assert_eq!(checker(1024, black, white, json!([base])), [[Some(black), None, None]]);
    // two slopes that lean apart: flat, and as long as before (it was 128, 128, 218)
    let normal = json!({"normalTexture": {"index": 0}});
    let flat = Some([128, 128, 255, 255]);
    assert_eq!(checker(2048, [218, 128, 218, 255], [37, 127, 218, 255], json!([normal])), [[None, None, flat]]);
}

/// jolteon k163: the see-through part of a leaf gives no colour to its edge. Where nothing is cut out, alpha means nothing.
#[test]
fn a_cut_out_edge_keeps_its_colour() {
    let (leaf, nothing) = ([40, 100, 30, 255], [255, 255, 255, 0]);
    let base = |mode: &str| json!({"alphaMode": mode, "pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}});
    for mode in ["MASK", "BLEND"] {
        assert_eq!(checker(2048, leaf, nothing, json!([base(mode)])), [[Some([40, 100, 30, 128]), None, None]]);
    }
    assert_eq!(checker(2048, leaf, nothing, json!([base("OPAQUE")])), [[Some([189, 198, 189, 128]), None, None]]);
}

/// A triangle that wears the picture `file`, called `name`.
fn wearing(name: &str, file: &[u8]) -> GltfScene {
    let (mut bin, mut views, accessors, attrs) = triangle(Some([[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]));
    views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": file.len()}));
    bin.extend_from_slice(file);
    let j = json!({
        "asset": {"version": "2.0"},
        "buffers": [{"byteLength": bin.len()}],
        "bufferViews": views, "accessors": accessors,
        "images": [{"bufferView": 2, "mimeType": "image/jpeg", "name": name}],
        "textures": [{"source": 0}],
        "materials": [{"pbrMetallicRoughness": {"baseColorTexture": {"index": 0}}}],
        "meshes": [{"primitives": [{"attributes": attrs, "material": 0}]}],
        "nodes": [{"mesh": 0}], "scenes": [{"nodes": [0]}], "scene": 0
    });
    load(name, &j, &bin)
}

/// jolteon k168: a progressive JPEG, as many on the web are, is a picture like any other. 16 x 16, red beside blue.
#[test]
fn a_progressive_jpeg_is_read() {
    let hex = "\
    ffd8ffe000104a46494600010100000100010000ffdb0043000302020302020303030304030304050805050404050a070706080c0a0c0c0b0a0b0b0d \
    0e12100d0e110e0b0b1016101113141515150c0f171816141812141514ffdb00430103040405040509050509140d0b0d141414141414141414141414 \
    1414141414141414141414141414141414141414141414141414141414141414141414141414ffc20011080010001003011100021101031101ffc400 \
    14000100000000000000000000000000000006ffc400160101010100000000000000000000000000080607ffda000c030100021003100000012121bc \
    9c4998d19b138712663fffc40014100100000000000000000000000000000020ffda00080101000105021fffc4001411010000000000000000000000 \
    0000000020ffda0008010301013f011fffc40014110100000000000000000000000000000020ffda0008010201013f011fffc4001410010000000000 \
    0000000000000000000020ffda0008010100063f021fffc40014100100000000000000000000000000000020ffda0008010100013f211fffda000c03 \
    010002000300000010f7dfffc40014110100000000000000000000000000000020ffda0008010301013f101fffc40014110100000000000000000000 \
    000000000020ffda0008010201013f101fffc40014100100000000000000000000000000000020ffda0008010100013f101fffd9 \
    ";
    let hex: Vec<u8> = hex.bytes().filter(u8::is_ascii_hexdigit).collect();
    let file: Vec<u8> = hex.chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap(), 16).unwrap()).collect();
    let s = wearing("progressive", &file);
    assert!(!s.snapshot().warnings.iter().any(|w| w.contains("picture")), "{:?}", s.snapshot().warnings);
    let scene = &s.snapshot().scene;
    let t = scene.materials.iter().find_map(|m| m.textures.base_color).expect("the picture is there") as usize;
    let t = &scene.textures[t];
    assert_eq!((t.width, t.height), (16, 16));
    let at = |x: usize| [0, 1, 2].map(|k| i32::from(t.rgba8[(8 * 16 + x) * 4 + k]));
    let near = |a: [i32; 3], b: [i32; 3]| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 12);
    assert!(near(at(2), [220, 40, 30]) && near(at(13), [30, 60, 200]), "{:?} {:?}", at(2), at(13));
}

/// jolteon k170: a PNG with 16 bits a channel, as many normal maps are, is read; one with 8 to the last bit.
#[test]
fn every_png_is_read() {
    let write = |depth: png::BitDepth, color: png::ColorType, data: &[u8]| {
        let mut file = Vec::new();
        let mut e = png::Encoder::new(&mut file, 2, 1);
        e.set_color(color);
        e.set_depth(depth);
        e.write_header().unwrap().write_image_data(data).unwrap();
        file
    };
    let deep = [255u8, 255, 0, 0, 128, 128, 1, 1, 200, 200, 64, 64];
    for (file, want) in [
        (write(png::BitDepth::Sixteen, png::ColorType::Rgb, &deep), [255, 0, 128, 255, 1, 200, 64, 255]),
        (write(png::BitDepth::Eight, png::ColorType::Rgba, &[1, 2, 3, 4, 250, 251, 252, 0]), [1, 2, 3, 4, 250, 251, 252, 0]),
        (write(png::BitDepth::Eight, png::ColorType::Grayscale, &[7, 99]), [7, 7, 7, 255, 99, 99, 99, 255]),
    ] {
        let s = wearing("png", &file);
        assert_eq!(s.snapshot().warnings.iter().find(|w| w.contains("picture")), None);
        assert_eq!(*s.snapshot().scene.textures[0].rgba8, want);
    }
}

/// jolteon k168: a picture that cannot be read is told by its name, and the rest of the scene is there.
#[test]
fn a_picture_that_cannot_be_read_is_told() {
    for (name, file, why) in [("half_a_photo", &b"\xff\xd8\xff\xe0\x00\x10JFIF"[..], "jpeg"), ("a_film", b"GIF89a..", "format")] {
        let s = wearing(name, file);
        let told: Vec<&String> = s.snapshot().warnings.iter().filter(|w| w.contains("picture")).collect();
        assert!(told.len() == 1 && told[0].contains(name) && told[0].contains(why), "{told:?}");
        assert!(s.snapshot().scene.materials.iter().all(|m| m.textures.base_color.is_none()));
    }
}

/// jolteon k172: a scene handed over in memory is the one that a packed file gives, to the last bit: pictures of all formats
/// (in files), copies in other colours, keys, a light, a camera. A name with an umlaut stays that name.
#[test]
fn the_direct_way_gives_the_same_scene() {
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("direct");
    std::fs::create_dir_all(&dir).unwrap();
    let px: Vec<u8> = (0..64 * 64 * 4u32).map(|i| if i % 4 == 3 { 255 } else { (i * 7 / 5 % 256) as u8 }).collect();
    let mut webp = Vec::new();
    image_webp::WebPEncoder::new(&mut webp).encode(&px, 64, 64, image_webp::ColorType::Rgba8).unwrap();
    std::fs::write(dir.join("a.webp"), webp).unwrap();
    let mut e = png::Encoder::new(std::fs::File::create(dir.join("b.png")).unwrap(), 64, 64);
    e.set_color(png::ColorType::Rgba);
    e.write_header().unwrap().write_image_data(&px).unwrap();
    let t = "kiln 1\nscene t\ntimeline fps=24 frames=1..9\nrender view=Standard\nworld color=1,1,1\n\
        mat a rough=0.5 base_tex=\"a.webp\" normal_tex=\"b.png\"\nmat b rough=1 base=1,0,0 base_tex=\"b.png\" base_tex_wrap=clamp\n\
        mesh p plane size=2 mat=a\nmesh c cube size=1 mat=b\nobj P mesh=p\nobj C mesh=c pos=0,0,1\nobj D mesh=c pos=2,0,1 mat=a\n\
        light L point power=100 pos=0,-3,3\ncam Cam pos=0,-8,2 rot=80,0,0\nclip Main\n  track Main C.pos linear 1:0,0,1 9:1,0,1\n";
    let mut s = kiln_lang::parse(t).unwrap_or_else(|e| panic!("{e:?}\n{t}"));
    s.materials[1].name = "Müll".into();
    let mut a = kiln_render::Assets::new(&dir);
    let opts = GltfOptions::default();
    let packed = kiln_io::export::export(&s, &mut a).unwrap();
    let old = GltfScene::from_bytes("t", &packed.glb, &packed.extras, &opts).unwrap();
    let (e, parts) = kiln_io::export::parts(&s, &mut a).unwrap();
    assert!(e.glb.is_empty() && e.extras == packed.extras && e.dropped == packed.dropped);
    let new = GltfScene::from_parts("t", parts.root, &parts.bufs, &e.extras, &opts).unwrap();
    let (old, new) = (old.snapshot(), new.snapshot());
    assert_eq!(new.scene.textures.len(), old.scene.textures.len());
    assert!(new.scene.textures.iter().all(|t| (t.width, t.height) == (64, 64)) && new.scene.textures.len() >= 3);
    assert!(new.scene.materials.iter().any(|m| m.name == "Müll"));
    // not with assert_eq: it would print all of both
    assert!(format!("{:?} {:?} {:?}", old.scene, old.dynamic, old.warnings) == format!("{:?} {:?} {:?}", new.scene, new.dynamic, new.warnings));
    // a picture that is not there is an error with its name, not a missing texture
    std::fs::remove_file(dir.join("b.png")).unwrap();
    assert!(kiln_io::export::parts(&s, &mut a).err().expect("no picture").to_string().contains("b.png"));
}

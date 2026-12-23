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

/// jolteon k130: pictures are made smaller than 1024, but not that of a material with `extras.kiln_full` (a 360 picture).
#[test]
fn a_360_picture_keeps_its_size() {
    let mut file = Vec::new();
    let mut e = png::Encoder::new(&mut file, 2048, 2);
    e.set_color(png::ColorType::Rgb);
    e.write_header().unwrap().write_image_data(&[90; 2048 * 2 * 3]).unwrap();
    for (extras, width) in [(json!({}), 1024), (json!({"kiln_full": true}), 2048)] {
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

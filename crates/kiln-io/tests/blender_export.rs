//! What Blender's glTF exporter writes for the shorts: WebP-only textures (`EXT_texture_webp`, required)
//! and `texCoord: -1`, imported without edits; the texture coordinates reach the IR, and a WebP image
//! goes into the renderer's GLB as PNG.
use kiln_io::glb::Assets;
use kiln_io::import::{import_doc, ImportOpts};
use serde_json::json;
use std::path::PathBuf;

fn webp_rgba(px: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = vec![];
    image_webp::WebPEncoder::new(&mut out)
        .encode(px, w, h, image_webp::ColorType::Rgba8)
        .unwrap();
    out
}

/// glTF with one quad, one WebP image (external file) and a material reading it with texCoord -1.
fn gltf_json() -> serde_json::Value {
    json!({
        "asset": {"version": "2.0"},
        "extensionsUsed": ["EXT_texture_webp"],
        "extensionsRequired": ["EXT_texture_webp"],
        "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "bw", "mesh": 0}],
        "meshes": [{"name": "bw", "primitives": [{"attributes": {"POSITION": 0}, "indices": 1, "material": 0}]}],
        "buffers": [{"uri": "quad.bin", "byteLength": 60}],
        "bufferViews": [{"buffer": 0, "byteLength": 48}, {"buffer": 0, "byteOffset": 48, "byteLength": 12}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 4, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]},
            {"bufferView": 1, "componentType": 5123, "count": 6, "type": "SCALAR"}
        ],
        "images": [{"name": "barnwall", "uri": "barnwall.webp", "mimeType": "image/webp"}],
        "samplers": [{}],
        "textures": [{"sampler": 0, "extensions": {"EXT_texture_webp": {"source": 0}}}],
        "materials": [{"name": "x_barnwall", "pbrMetallicRoughness": {
            "baseColorTexture": {"index": 0, "texCoord": -1}, "metallicFactor": 0}}]
    })
}

#[test]
fn webp_and_negative_texcoord_import_and_export() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("blender_export");
    std::fs::create_dir_all(&dir).unwrap();
    let px = [200u8, 100, 50, 255, 10, 20, 30, 128];
    std::fs::write(dir.join("barnwall.webp"), webp_rgba(&px, 2, 1)).unwrap();
    let mut bin = vec![];
    for v in [0f32, 0., 0., 1., 0., 0., 1., 1., 0., 0., 1., 0.] {
        bin.extend(v.to_le_bytes());
    }
    for i in [0u16, 1, 2, 0, 2, 3] {
        bin.extend(i.to_le_bytes());
    }
    std::fs::write(dir.join("quad.bin"), &bin).unwrap();
    let path = dir.join("scene.gltf");
    std::fs::write(&path, gltf_json().to_string()).unwrap();

    // plain glTF import: generic drop, coordinates marked non-UV, texture kept on UV0
    let doc = kiln_io::glb::read_doc(&path).unwrap();
    let opts = ImportOpts {
        asset_ref: "scene.gltf".into(),
        ..Default::default()
    };
    let r = import_doc(&doc, &opts).unwrap();
    let m = &r.scene.materials[0];
    assert_eq!(m.tex[0].uv, 0);
    assert_eq!(m.extras["texcoord"]["base"]["coord"], "non_uv");
    assert!(!r.dropped.iter().any(|d| d.contains("EXT_texture_webp")));
    let d = r
        .dropped
        .iter()
        .find(|d| d.starts_with("material.x_barnwall.base.texcoord"))
        .unwrap();
    assert!(d.contains("texCoord -1"), "{d}");

    // with the exporter's extras: the coordinate space is named and the drop says which
    let ex = json!({"material_texcoords": [
        {"material": "x_barnwall", "image": "barnwall.png", "coord": "UV", "missing_uv_on": ["bw"]}
    ]});
    let r = import_doc(
        &doc,
        &ImportOpts {
            extras: Some(ex),
            ..opts.clone()
        },
    )
    .unwrap();
    let tc = &r.scene.materials[0].extras["texcoord"]["base"];
    assert_eq!(tc["coord"], "uv");
    assert_eq!(tc["missing_uv_on"], json!(["bw"]));
    assert_eq!(tc["gltf_texCoord"], -1);
    let d = r
        .dropped
        .iter()
        .find(|d| d.starts_with("material.x_barnwall.base.texcoord"))
        .unwrap();
    assert!(d.contains("UV map missing"), "{d}");

    // the renderer's GLB carries the image as PNG with the same pixels
    let mut assets = Assets::new(&dir);
    let out = kiln_io::export::export(&r.scene, &mut assets).unwrap();
    let a = kiln_io::glb::split(&out.glb).unwrap();
    let j: serde_json::Value = serde_json::from_slice(a.0).unwrap();
    assert_eq!(j["images"][0]["mimeType"], "image/png");
    let bv = &j["bufferViews"][j["images"][0]["bufferView"].as_u64().unwrap() as usize];
    let (o, n) = (
        bv["byteOffset"].as_u64().unwrap_or(0) as usize,
        bv["byteLength"].as_u64().unwrap() as usize,
    );
    let png = &a.1.unwrap()[o..o + n];
    let mut dec = png::Decoder::new(std::io::Cursor::new(png))
        .read_info()
        .unwrap();
    let mut buf = vec![0; dec.output_buffer_size().unwrap()];
    dec.next_frame(&mut buf).unwrap();
    assert_eq!(&buf[..8], &px);
}

//! The CC0 asset library (`kiln_mcp::assets`) against a local Poly Haven fixture: no network.
//! The fixture is written here: `<fx>/<host>/<path>` stands for `https://<host>/<path>`.
use kiln_mcp::assets::{Lib, Net};
use kiln_mcp::tools::{Config, Server};
use serde_json::json;
use std::path::{Path, PathBuf};

const DL: &str = "https://dl.polyhaven.org/file/ph-assets";

fn put(fx: &Path, url: &str, bytes: &[u8]) -> u64 {
    let rest = url.trim_start_matches("https://").replace('?', "_");
    let p = fx.join(rest);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, bytes).unwrap();
    bytes.len() as u64
}

/// A 50 x 50 x 30 box in centimetres (Y up), as Poly Haven's metres would be 0.5 x 0.5 x 0.3.
fn box_gltf() -> (String, Vec<u8>) {
    let (w, h, d) = (50f32, 30f32, 50f32);
    let mut bin = vec![];
    let mut v = vec![];
    for i in 0..8 {
        v.push([
            if i & 1 == 0 { 0.0 } else { w },
            if i & 2 == 0 { 0.0 } else { h },
            if i & 4 == 0 { 0.0 } else { d },
        ]);
    }
    for p in &v {
        for c in p {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    let idx: [u16; 36] = [
        0, 2, 1, 1, 2, 3, 4, 5, 6, 5, 7, 6, 0, 1, 4, 1, 5, 4, 2, 6, 3, 3, 6, 7, 0, 4, 2, 2, 4, 6,
        1, 3, 5, 3, 7, 5,
    ];
    for i in idx {
        bin.extend_from_slice(&i.to_le_bytes());
    }
    let g = json!({
        "asset": {"version": "2.0"},
        "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "box_01", "mesh": 0}],
        "meshes": [{"name": "box_01", "primitives": [{"attributes": {"POSITION": 0}, "indices": 1, "material": 0}]}],
        "materials": [{"name": "box_01", "pbrMetallicRoughness": {"baseColorFactor": [0.8, 0.5, 0.3, 1.0]}}],
        "buffers": [{"uri": "box_01.bin", "byteLength": bin.len()}],
        "bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 96}, {"buffer": 0, "byteOffset": 96, "byteLength": 72}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 8, "type": "VEC3", "min": [0.0, 0.0, 0.0], "max": [w, h, d]},
            {"bufferView": 1, "componentType": 5123, "count": 36, "type": "SCALAR"}
        ]
    });
    (g.to_string(), bin)
}

fn fixture(fx: &Path) {
    let _ = std::fs::remove_dir_all(fx);
    let cat = |items: serde_json::Value| items.to_string().into_bytes();
    put(
        fx,
        "https://api.polyhaven.com/assets?t=models",
        &cat(json!({
            "box_01": {"name": "Box 01", "tags": ["crate", "box"], "categories": ["props"], "authors": {"Test Author": "All"}, "dimensions": [500, 500, 300], "download_count": 10},
            "evil_01": {"name": "Evil 01", "tags": ["box"], "categories": ["props"], "authors": {}, "dimensions": [100, 100, 100]}
        })),
    );
    put(
        fx,
        "https://api.polyhaven.com/assets?t=textures",
        &cat(json!({
            "wood_t": {"name": "Wood T", "tags": ["wood", "floor"], "categories": ["floor"], "authors": {"Tex Author": "All"}, "dimensions": [2000, 2000]},
            "bad_t": {"name": "Bad T", "tags": ["wood"], "categories": [], "authors": {}, "dimensions": [1000, 1000]}
        })),
    );
    put(
        fx,
        "https://api.polyhaven.com/assets?t=hdris",
        &cat(json!({
            "sky_t": {"name": "Sky T", "tags": ["sunset"], "categories": ["outdoor"], "authors": {"Sky Author": "All"}, "attributes": {"environment": "outdoor", "time_of_day": "sunset"}}
        })),
    );
    let (g, bin) = box_gltf();
    let gu = format!("{DL}/Models/gltf/1k/box_01/box_01_1k.gltf");
    let bu = format!("{DL}/Models/gltf/1k/box_01/box_01.bin");
    let (gn, bn) = (put(fx, &gu, g.as_bytes()), put(fx, &bu, &bin));
    put(
        fx,
        "https://api.polyhaven.com/files/box_01",
        json!({"gltf": {"1k": {"gltf": {
        "url": gu, "size": gn, "include": {"box_01.bin": {"url": bu, "size": bn}}}}}})
        .to_string()
        .as_bytes(),
    );
    // a file list pointing off Poly Haven: refused before any transfer
    put(
        fx,
        "https://api.polyhaven.com/files/evil_01",
        json!({"gltf": {"1k": {"gltf": {
        "url": "https://evil.example.com/x.gltf", "size": 10}}}})
        .to_string()
        .as_bytes(),
    );
    let jpg = [&[0xFFu8, 0xD8, 0xFF, 0xE0][..], &[0u8; 60]].concat();
    let mut files = serde_json::Map::new();
    for (k, m) in [("Diffuse", "diff"), ("arm", "arm"), ("nor_gl", "nor_gl")] {
        let u = format!("{DL}/Textures/jpg/2k/wood_t/wood_t_{m}_2k.jpg");
        let n = put(fx, &u, &jpg);
        files.insert(k.into(), json!({"2k": {"jpg": {"url": u, "size": n}}}));
    }
    put(
        fx,
        "https://api.polyhaven.com/files/wood_t",
        serde_json::Value::Object(files).to_string().as_bytes(),
    );
    // an HTML page where a JPEG should be
    let u = format!("{DL}/Textures/jpg/2k/bad_t/bad_t_diff_2k.jpg");
    let n = put(fx, &u, b"<html>not a jpeg</html>");
    put(
        fx,
        "https://api.polyhaven.com/files/bad_t",
        json!({"Diffuse": {"2k": {"jpg": {"url": u, "size": n}}}})
            .to_string()
            .as_bytes(),
    );
    let exr = [&[0x76u8, 0x2F, 0x31, 0x01][..], &[0u8; 60]].concat();
    let u = format!("{DL}/HDRIs/exr/1k/sky_t_1k.exr");
    let n = put(fx, &u, &exr);
    put(
        fx,
        "https://api.polyhaven.com/files/sky_t",
        json!({"hdri": {"1k": {"exr": {"url": u, "size": n}}}})
            .to_string()
            .as_bytes(),
    );
}

fn setup(name: &str) -> (PathBuf, PathBuf, PathBuf) {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("assets-{name}"));
    let _ = std::fs::remove_dir_all(&root);
    let (fx, cache, proj) = (root.join("fx"), root.join("cache"), root.join("proj"));
    fixture(&fx);
    std::fs::create_dir_all(&proj).unwrap();
    (fx, cache, proj)
}

fn server(proj: &Path, lib: Lib) -> Server {
    let mut c = Config::stub(proj.to_path_buf(), 0);
    c.assets = lib;
    let mut s = Server::new(c);
    let (t, e) = s.call("scene", &json!({"open": "t.kiln"}));
    assert!(!e, "{t}");
    s
}

#[test]
fn search_add_texture_hdri_and_credits() {
    let (fx, cache, proj) = setup("main");
    let mut s = server(&proj, Lib::fixture(&fx, &cache));
    let (t, e) = s.call("inspect", &json!({"what": "assets", "sel": "box"}));
    assert!(
        !e && t.starts_with("polyhaven:box_01 model \"Box 01\" 0.5x0.5x0.3 m"),
        "{t}"
    );
    let (t, _) = s.call(
        "inspect",
        &json!({"what": "assets", "sel": "hdri sunset,wood floor"}),
    );
    assert!(
        t.contains("polyhaven:sky_t hdri \"Sky T\" outdoor sunset")
            && t.contains("polyhaven:wood_t texture \"Wood T\" tile 2x2 m"),
        "{t}"
    );
    assert!(!t.contains("box_01"), "kind word filters: {t}");

    let (t, e) = s.call("edit", &json!({"kiln": "mat Wood tex=polyhaven:wood_t\nmesh slab cube size=1 mat=Wood\nobj Floor mesh=slab pos=0,0,-0.05 scale=4,4,0.1\nworld hdri=polyhaven:sky_t@1k\nadd asset=polyhaven:box_01 at=1,0\nadd asset=polyhaven:box_01 at=1,0 on=Box01 name=Top"}));
    assert!(!e, "{t}");
    // real-world size from the catalog (the file is in cm), bottom on the floor, then on the box
    assert!(t.contains("Box01: polyhaven:box_01 \"Box 01\" 0.5x0.5x0.3 m, bottom at 1,0,0, scaled x0.01 to real size"), "{t}");
    assert!(
        t.contains("Top: polyhaven:box_01 \"Box 01\" 0.5x0.5x0.3 m, bottom at 1,0,0.3,"),
        "{t}"
    );
    assert!(
        t.contains("Wood: tile 2 m, tex_repeat=2 (Floor 4 m)"),
        "{t}"
    );
    assert!(proj.join("assets/polyhaven/box_01_1k/box_01.bin").is_file());
    assert!(cache.join("polyhaven/box_01/1k/box_01_1k.gltf").is_file());
    let txt = std::fs::read_to_string(proj.join("t.kiln")).unwrap();
    assert!(
        txt.contains("hdri=\"assets/polyhaven/sky_t_1k/sky_t_1k.exr\""),
        "{txt}"
    );
    assert!(
        txt.contains(
            "base_tex=\"assets/polyhaven/wood_t_2k/wood_t_diff_2k.jpg\" base_tex_xf=0,0,0,2,2"
        ),
        "{txt}"
    );
    let st = std::fs::read_to_string(proj.join("PROJECT.kiln.md")).unwrap();
    for c in [
        "polyhaven:box_01 \"Box 01\" by Test Author, CC0 1.0",
        "polyhaven:wood_t \"Wood T\" by Tex Author",
        "polyhaven:sky_t \"Sky T\" by Sky Author",
    ] {
        assert!(st.contains(c), "{st}");
    }
    // `rm` of the model takes its meshes along; an empty `base_tex=` takes the texture off
    let (t, e) = s.call(
        "edit",
        &json!({"kiln": "rm Top\nmat Wood base_tex= base=#e6e0d6"}),
    );
    assert!(!e, "{t}");
    let txt = std::fs::read_to_string(proj.join("t.kiln")).unwrap();
    let wood = txt.lines().find(|l| l.starts_with("mat Wood")).unwrap();
    assert!(
        !wood.contains("base_tex") && wood.contains("mr_tex=") && wood.contains("base=0.7"),
        "{wood}"
    );
    assert!(
        !txt.contains("obj Top") && txt.contains("obj Box01_box_01"),
        "{txt}"
    );
    // a second add comes from the cache, even with downloads off
    let mut s = server(
        &proj,
        Lib {
            cache: cache.clone(),
            net: Net::Off,
        },
    );
    let (t, e) = s.call(
        "edit",
        &json!({"kiln": "add asset=polyhaven:box_01 at=-1,0 rot=0,0,90"}),
    );
    assert!(
        !e && t.contains("bottom at -1,0,0") && t.contains("(cached)"),
        "{t}"
    );
}

#[test]
fn refusals_and_offline() {
    let (fx, cache, proj) = setup("refuse");
    let mut s = server(&proj, Lib::fixture(&fx, &cache));
    let (t, e) = s.call(
        "edit",
        &json!({"kiln": "add asset=polyhaven:evil_01 at=0,0"}),
    );
    assert!(
        e && t.contains("refused https://evil.example.com/x.gltf"),
        "{t}"
    );
    let (t, e) = s.call("edit", &json!({"kiln": "mat M tex=polyhaven:bad_t"}));
    assert!(e && t.contains("not a .jpg file"), "{t}");
    assert!(
        std::fs::read_dir(cache.join("polyhaven/bad_t/2k"))
            .map(|d| d.count())
            .unwrap_or(0)
            == 0
    );
    let (t, e) = s.call(
        "edit",
        &json!({"kiln": "add asset=polyhaven:wood_t at=0,0"}),
    );
    assert!(e && t.contains("wood_t is a texture, not a model"), "{t}");
    let (t, e) = s.call("edit", &json!({"kiln": "add asset=sketchfab:abc at=0,0"}));
    assert!(e && t.contains("not a library asset"), "{t}");
    let (t, e) = s.call(
        "edit",
        &json!({"kiln": "obj Cam base_tex=polyhaven:wood_t"}),
    );
    assert!(e && t.contains("library assets go in"), "{t}");
    // nothing cached and no network: a clear error, at once
    let (_, empty, proj2) = setup("offline");
    let mut s = server(
        &proj2,
        Lib {
            cache: empty.clone(),
            net: Net::Fixture(empty.join("none")),
        },
    );
    let t0 = std::time::Instant::now();
    let (t, e) = s.call("inspect", &json!({"what": "assets", "sel": "sofa"}));
    assert!(
        t.contains("offline") && t0.elapsed().as_secs() < 5,
        "{t} {e}"
    );
    let mut s = server(
        &proj2,
        Lib {
            cache: empty,
            net: Net::Off,
        },
    );
    let (t, e) = s.call("edit", &json!({"kiln": "world hdri=polyhaven:sky_t"}));
    assert!(e && t.contains("downloads are off"), "{t}");
}

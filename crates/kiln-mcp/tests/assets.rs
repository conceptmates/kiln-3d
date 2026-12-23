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
            "box_01": {"name": "Box 01", "tags": ["crate", "box"], "categories": ["props"], "authors": {"Test Author": "All"}, "dimensions": [500, 500, 300], "category": "Boxes", "download_count": 10},
            "decorative_book_set_01": {"name": "Books", "tags": ["box"], "categories": ["props"], "authors": {}, "dimensions": [100, 100, 100], "category": "Boxes", "download_count": 99},
            "blend_01": {"name": "Blend 01", "tags": ["box"], "categories": ["props"], "authors": {}, "dimensions": [100, 100, 100], "category": "Boxes", "download_count": 98},
            "books_01": {"name": "Books 01", "tags": ["books"], "categories": ["props", "books"], "authors": {}, "dimensions": [1000, 100, 100]},
            "fern_01": {"name": "Fern 01", "tags": ["fern"], "categories": ["plants"], "authors": {}, "dimensions": [1000, 100, 100]},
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

/// Five cubes in a row (10, 12, 14, 16, 18 cm wide, 1 cm apart) as `books_01` and `fern_01`, and a cloth whose
/// colour maps are called `col_1`, `col_2`.
fn put_row(fx: &Path) {
    let (g, bin) = box_gltf();
    for id in ["books_01", "fern_01"] {
        let mut g: serde_json::Value = serde_json::from_str(&g).unwrap();
        let mut x = 0.0;
        let nodes: Vec<serde_json::Value> = (0..5)
            .map(|i| {
                let w = 0.10 + 0.02 * i as f64;
                let n = json!({"name": format!("b{i}"), "mesh": 0, "translation": [x, 0.0, 0.0], "scale": [w / 50.0, 0.002, 0.002]});
                x += w + 0.01;
                n
            })
            .collect();
        g["scenes"] = json!([{"nodes": [0, 1, 2, 3, 4]}]);
        g["nodes"] = json!(nodes);
        g["materials"][0]["name"] = json!("leaf");
        g["buffers"][0]["uri"] = json!(format!("{id}.bin"));
        let (u, b) = (
            format!("{DL}/Models/gltf/1k/{id}/{id}_1k.gltf"),
            format!("{DL}/Models/gltf/1k/{id}/{id}.bin"),
        );
        let n = put(fx, &u, g.to_string().as_bytes());
        let m = put(fx, &b, &bin);
        let f = json!({"gltf": {"1k": {"gltf": {"url": u, "size": n, "include": {format!("{id}.bin"): {"url": b, "size": m}}}}}});
        let api = format!("https://api.polyhaven.com/files/{id}");
        put(fx, &api, f.to_string().as_bytes());
    }
}

/// The second copy of a set or plant is not the twin of the first, the same way each time; leaves let light through.
#[test]
fn a_second_copy_varies() {
    let (fx, cache, _) = setup("vary");
    put_row(&fx);
    let run = |dir: &str| {
        let proj = fx.join(dir);
        std::fs::create_dir_all(&proj).unwrap();
        let mut s = server(&proj, Lib::fixture(&fx, &cache));
        let (t, e) = s.call(
            "edit",
            &json!({"kiln": "add asset=polyhaven:books_01 at=0,0 name=A\nadd asset=polyhaven:books_01 at=0,1 name=B\n\
                add asset=polyhaven:fern_01 at=0,2 name=F\nadd asset=polyhaven:fern_01 at=0,3 name=G\n\
                add asset=polyhaven:fern_01 at=0,4 rot=0,0,5 scale=1 name=H\n\
                add asset=polyhaven:box_01 at=0,5 name=C\nadd asset=polyhaven:box_01 at=0,6 name=D"}),
        );
        assert!(!e, "{t}");
        (t, std::fs::read_to_string(proj.join("t.kiln")).unwrap())
    };
    let (t, k) = run("one");
    let said = |n: &str| {
        let l = t.lines().find(|l| l.starts_with(&format!("{n}: poly")));
        let l = l.unwrap_or_else(|| panic!("no {n} in {t}"));
        l.split_once("; variant: ")
            .map(|x| x.1.to_string())
            .unwrap_or_default()
    };
    assert_eq!(said("A"), "");
    assert_eq!(said("B"), "new order, green");
    assert_eq!(said("F"), "");
    assert_eq!(said("G"), "turned, smaller");
    // what the agent asked for stays, and two equal boxes are no mistake
    assert_eq!([said("H"), said("C"), said("D")], ["", "", ""]);
    let line = |n: &str| {
        let l = k.lines().find(|l| l.starts_with(n));
        l.unwrap_or_else(|| panic!("no {n} in {k}")).to_string()
    };
    assert!(line("obj G ").contains("rot=0,0,137.99999") || line("obj G ").contains("rot=0,0,138"));
    assert!(line("mat F_leaf ").contains("translucency=0.4"));
    assert!(!line("mat A_leaf ").contains("translucency"));
    assert!(!line("mat A_leaf ").contains("dot(base"));
    assert!(line("mat B_leaf ").contains("dot(base"));
    // the same books, side by side, in another order
    let xs = |n: &str| -> Vec<f32> {
        let l = (0..5).map(|i| line(&format!("obj {n}_b{i} ")));
        l.map(|l| {
            l.split_whitespace()
                .find_map(|w| w.strip_prefix("pos="))
                .map_or(0.0, |p| p.split(',').next().unwrap().parse().unwrap())
        })
        .collect()
    };
    let (a, b) = (xs("A"), xs("B"));
    assert!(a.windows(2).all(|w| w[0] < w[1]), "{a:?}");
    assert!(b.windows(2).any(|w| w[0] > w[1]), "{b:?}");
    let mut row: Vec<(f32, f32)> = (0..5).map(|i| (b[i], 0.10 + 0.02 * i as f32)).collect();
    row.sort_by(|a, b| a.0.total_cmp(&b.0));
    assert!(
        row.windows(2)
            .all(|w| (w[1].0 - w[0].0 - w[0].1 - 0.01).abs() < 2e-3),
        "{row:?}"
    );
    assert_eq!(k, run("two").1, "the same every time");
}

/// `fabric_pattern_07` calls its colour maps `col_1`, `col_2`: without them a rug is one flat colour.
#[test]
fn colour_maps_with_other_names_are_used() {
    let (fx, cache, proj) = setup("col");
    let f = std::fs::read_to_string(fx.join("api.polyhaven.com/files/wood_t")).unwrap();
    std::fs::write(
        fx.join("api.polyhaven.com/files/wood_t"),
        f.replace("\"Diffuse\"", "\"col_1\""),
    )
    .unwrap();
    let mut s = server(&proj, Lib::fixture(&fx, &cache));
    let (t, e) = s.call("edit", &json!({"kiln": "mat Rug tex=polyhaven:wood_t"}));
    assert!(!e && t.contains("wood_t base+"), "{t}");
    // a colour of the agent's own wins over the dye of the sample, and is not one flat value
    let (t, e) = s.call(
        "edit",
        &json!({"kiln": "mat Sofa tex=polyhaven:wood_t base=0.5,0.2,0.1"}),
    );
    assert!(!e && t.contains("your colour made uneven"), "{t}");
    let k = std::fs::read_to_string(proj.join("t.kiln")).unwrap();
    let l = k.lines().find(|l| l.starts_with("mat Sofa ")).unwrap();
    assert!(
        l.contains("base=0.5,0.2,0.1") && l.contains("base=base*") && !l.contains("base_tex="),
        "{l}"
    );
}

fn put_blend_only(fx: &Path) {
    let f = json!({"blend": {"1k": {}}, "fbx": {"1k": {}}}).to_string();
    for id in ["blend_01", "decorative_book_set_01"] {
        put(
            fx,
            &format!("https://api.polyhaven.com/files/{id}"),
            f.as_bytes(),
        );
    }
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
    // the other catalog has it
    let (t, _) = s.call("inspect", &json!({"what": "assets", "sel": "mug"}));
    assert!(
        t.contains("no match") && t.contains("add part=mug name=Mug"),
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
    // a pipe is laid out in metres however long it is: the picture of 2 m comes once every 2 m
    let (t, e) = s.call("edit", &json!({"kiln": "geo Pole curve path=\"0,0,0 0,0,11\" shape=round:0.477\nobj Pole mat=Rind\nmat Rind tex=polyhaven:wood_t"}));
    assert!(!e && t.contains("Rind: tile 2 m, tex_repeat=0.5 (Pole geo, laid in metres)"), "{t}");
    // a smaller one that was asked for stays smaller
    let (small, e) = s.call(
        "edit",
        &json!({"kiln": "add asset=polyhaven:box_01 at=3,0 name=Small scale=0.2"}),
    );
    assert!(
        !e && small.contains("0.1x0.1x0.06 m, bottom at 3,0,0, scaled x0.01 to real size"),
        "{small}"
    );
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

/// Models without a glTF file are not offered, and the refusal names others of the same kind.
#[test]
fn a_model_without_gltf_is_not_offered() {
    let (fx, cache, proj) = setup("nogltf");
    put_blend_only(&fx);
    let mut s = server(&proj, Lib::fixture(&fx, &cache));
    let list = |s: &mut Server| {
        s.call("inspect", &json!({"what": "assets", "sel": "box"}))
            .0
    };
    let t = list(&mut s);
    assert!(
        t.contains("box_01") && !t.contains("decorative_book_set_01"),
        "{t}"
    );
    for id in ["blend_01", "decorative_book_set_01"] {
        let (t, e) = s.call(
            "edit",
            &json!({"kiln": format!("add asset=polyhaven:{id} at=0,0")}),
        );
        assert!(
            e && t.contains("has no glTF at any size") && t.contains("same kind: box_01"),
            "{t}"
        );
    }
    // once tried, it is known
    assert!(!list(&mut s).contains("blend_01"));
}

/// `obj Tub_box_01 ..` for the model Tub: with one part that is an object, with more it means the model.
#[test]
fn a_model_answers_to_its_asset_name() {
    let (fx, cache, proj) = setup("alias");
    let mut s = server(&proj, Lib::fixture(&fx, &cache));
    let mut ed = |k: &str| {
        let (t, e) = s.call("edit", &json!({ "kiln": k }));
        assert!(!e, "{t}");
    };
    ed("add asset=polyhaven:box_01 at=1,2 name=Tub\nobj Tub pos+=0,0,0.5");
    let obj = |n: &str| {
        let t = std::fs::read_to_string(proj.join("t.kiln")).unwrap();
        t.lines()
            .find(|l| l.starts_with(&format!("obj {n} ")))
            .map(String::from)
    };
    let line = |n: &str| obj(n).unwrap_or_else(|| panic!("no {n}"));
    assert!(line("Tub").contains("pos=0.75,2.25,0.5"), "{}", line("Tub"));
    ed("obj Tub_box_01 pos+=0,1,0");
    // (one part: that name is the object itself)
    assert!(obj("Tub_box").is_none());
    // a name that only starts like the asset's is a new object, and so is anything with a mesh
    ed("mesh m cube size=1\nobj Tub_box mesh=m pos=0,0,4");
    assert!(line("Tub_box").contains("mesh=m") && line("Tub_box").contains("pos=0,0,4"));
    assert!(line("Tub").contains("pos=0.75,2.25,0.5"), "{}", line("Tub"));
}

/// What a line of the same edit says about a new model counts before it is set down, and the reply tells where it is
/// (review of p2/real1, findings 16 and 46).
#[test]
fn a_new_model_stands_where_the_reply_says() {
    let (fx, cache, _) = setup("place");
    put_row(&fx);
    let run = |dir: &str, k: &str| {
        let proj = fx.join(dir);
        std::fs::create_dir_all(&proj).unwrap();
        let mut s = server(&proj, Lib::fixture(&fx, &cache));
        let (t, e) = s.call("edit", &json!({ "kiln": k }));
        assert!(!e, "{t}");
        let (b, _) = s.call("inspect", &json!({"what": "bbox"}));
        let k = std::fs::read_to_string(proj.join("t.kiln")).unwrap();
        (t, b, k)
    };
    let add = "add asset=polyhaven:box_01 at=1,1 name=Box";
    // turned on its side in the same edit, or in the add line: the same
    let (t, _, one) = run("rot", &format!("{add}\nobj Box rot=90,0,0"));
    let (_, _, two) = run("rot2", &format!("{add} rot=90,0,0"));
    assert!(t.contains("0.5x0.3x0.5 m, bottom at 1,1,0"), "{t}");
    let line = |k: &str| {
        let l = k.lines().find(|l| l.starts_with("obj Box ")).unwrap();
        l.to_string()
    };
    assert_eq!(line(&one), line(&two));
    // the line may come first, and half the size is half the size
    let (t, _, _) = run("size", &format!("obj Box scale=0.5\n{add}"));
    assert!(t.contains("0.25x0.25x0.15 m, bottom at 1,1,0"), "{t}");
    // moved: the origin of this model is its corner
    let (t, _, k) = run("move", &format!("{add}\nobj Box pos=2,1,0.5"));
    assert!(line(&k).contains("pos=2,1,0.5"), "{k}");
    assert!(t.contains("0.5x0.5x0.3 m, bottom at 2.25,0.75,0.5"), "{t}");
    // by its asset's name, before anything of it is in the scene
    let ferns = "add asset=polyhaven:fern_01 at=1,0 name=Fern";
    for (dir, k) in [
        ("alias", format!("{ferns}\nobj Fern_fern_01 pos=2,2,0")),
        ("alias2", format!("obj Fern_fern_01 pos=2,2,0\n{ferns}")),
    ] {
        let (_, _, k) = run(dir, &k);
        assert!(!k.contains("obj Fern_fern_01 "), "{k}");
        assert!(k.contains("obj Fern pos=2,2,0"), "{k}");
    }
}

/// A dyed cloth in the agent's own colour takes the colour map of the cloth before it off (finding 17).
#[test]
fn another_cloth_leaves_nothing_of_the_first() {
    let (fx, cache, proj) = setup("cloth");
    // the same files under a second name, its colour maps called `col_1`
    let api = fx.join("api.polyhaven.com");
    let f = std::fs::read_to_string(api.join("files/wood_t")).unwrap();
    std::fs::write(
        api.join("files/dyed_t"),
        f.replace("\"Diffuse\"", "\"col_1\""),
    )
    .unwrap();
    let list = api.join("assets_t=textures");
    let l = std::fs::read_to_string(&list).unwrap();
    let dyed = "\"dyed_t\":{\"name\":\"Dyed T\",\"tags\":[],\"categories\":[],\"authors\":{},\"dimensions\":[1000,1000]},";
    std::fs::write(&list, l.replacen('{', &format!("{{{dyed}"), 1)).unwrap();
    let mut s = server(&proj, Lib::fixture(&fx, &cache));
    let mut rug = |k: &str| {
        let (t, e) = s.call("edit", &json!({ "kiln": k }));
        assert!(!e, "{t}");
        let k = std::fs::read_to_string(proj.join("t.kiln")).unwrap();
        let l = k.lines().find(|l| l.starts_with("mat Rug ")).unwrap();
        (t, l.to_string())
    };
    let (_, l) = rug("mat Rug tex=polyhaven:wood_t");
    assert!(l.contains("base_tex="), "{l}");
    for _ in 0..2 {
        let (t, l) = rug("mat Rug tex=polyhaven:dyed_t base=0.4,0.1,0.1");
        assert!(!l.contains("base_tex"), "{l}");
        assert!(
            l.contains("base=0.4,0.1,0.1") && l.contains("base=base*"),
            "{l}"
        );
        assert!(l.contains("normal_tex=\"assets/polyhaven/dyed_t"), "{l}");
        assert!(t.contains("dyed_t mr+normal"), "{t}");
        // dyed by the library, then in the agent's colour again
        let (_, l) = rug("mat Rug tex=polyhaven:dyed_t");
        assert!(l.contains("base_tex=\"assets/polyhaven/dyed_t"), "{l}");
    }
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

/// A scan with a height map: its depth is not in the files, so it comes from the normal map; near the camera the
/// relief is real, and the reply says so.
#[test]
fn a_scan_brings_its_relief() {
    use image::{ImageBuffer, ImageFormat, LumaA, Rgb};
    let (fx, cache, proj) = setup("relief");
    let tau = std::f64::consts::TAU;
    let a = |x: u32| tau * 4.0 * (f64::from(x) + 0.5) / 256.0;
    let bytes = |b: std::io::Cursor<Vec<u8>>| b.into_inner();
    // four waves, 0.02 of the width deep, as grey with alpha; some scans are like that
    let mut h = std::io::Cursor::new(vec![]);
    ImageBuffer::from_fn(256, 256, |x, _| LumaA([((a(x).sin() * 0.5 + 0.5) * 65535.0) as u16, 65535]))
        .write_to(&mut h, ImageFormat::Png)
        .unwrap();
    let mut n = std::io::Cursor::new(vec![]);
    ImageBuffer::from_fn(256, 256, |x, _| {
        let s = 0.01 * tau * 4.0 * a(x).cos();
        let l = (1.0 + s * s).sqrt();
        Rgb([(-s / l * 127.5 + 127.5) as u8, 128, (127.5 / l + 127.5) as u8])
    })
    .write_to(&mut n, ImageFormat::Jpeg)
    .unwrap();
    let api = "https://api.polyhaven.com/files/wood_t";
    let list = fx.join("api.polyhaven.com/files/wood_t");
    let old = std::fs::read_to_string(&list).unwrap();
    let mut f: serde_json::Value = serde_json::from_str(&old).unwrap();
    let u = format!("{DL}/Textures/jpg/2k/wood_t/wood_t_nor_gl_2k.jpg");
    let k = put(&fx, &u, &bytes(n));
    f["nor_gl"] = json!({"2k": {"jpg": {"url": u, "size": k}}});
    let arm = |rough: u8, name: &str| {
        let mut a = std::io::Cursor::new(vec![]);
        ImageBuffer::from_pixel(64, 64, Rgb([255u8, rough, 0])).write_to(&mut a, ImageFormat::Jpeg).unwrap();
        let u = format!("{DL}/Textures/jpg/2k/{name}/{name}_arm_2k.jpg");
        let k = put(&fx, &u, &bytes(a));
        json!({"2k": {"jpg": {"url": u, "size": k}}})
    };
    f["arm"] = arm(200, "wood_t");
    let smooth = arm(110, "bare_t");
    let u = format!("{DL}/Textures/png/1k/wood_t/wood_t_disp_1k.png");
    let k = put(&fx, &u, &bytes(h));
    f["Displacement"] = json!({"1k": {"png": {"url": u, "size": k}}});
    put(&fx, api, f.to_string().as_bytes());

    let mut s = server(&proj, Lib::fixture(&fx, &cache));
    let (t, e) = s.call("edit", &json!({"kiln": "mat Wood tex=polyhaven:wood_t\nmesh slab plane size=4 mat=Wood\n\
        obj Floor mesh=slab\nobj Far mesh=slab pos=0,90,0\ncam c pos=0,-3,1.5 look_at=0,0,0"}));
    assert!(!e, "{t}");
    let line = || {
        let k = std::fs::read_to_string(proj.join("t.kiln")).unwrap();
        k.lines().find(|l| l.starts_with("mat Wood ")).unwrap().to_string()
    };
    let l = line();
    assert!(l.contains("height_tex=\"assets/polyhaven/wood_t"), "{l}");
    let deep = l.split_whitespace().find_map(|w| w.strip_prefix("relief=")).expect("relief");
    assert!((deep.parse::<f32>().unwrap() - 0.02).abs() < 0.001, "{l}");
    assert!(l.contains(" specular=0.25"), "rough soil does not shine like plastic: {l}");
    // the picture is 2 m wide
    assert!(t.contains("relief Floor: real, 40 mm deep"), "{t}");
    assert!(t.contains("relief Far: normal picture only, too far away"), "{t}");
    // another surface without a height map takes it away again
    f.as_object_mut().unwrap().remove("Displacement");
    let rough = std::mem::replace(&mut f["arm"], smooth);
    let bare = f.to_string();
    std::fs::write(fx.join("api.polyhaven.com/files/bare_t"), &bare).unwrap();
    let cat = fx.join("api.polyhaven.com/assets_t=textures");
    let c = std::fs::read_to_string(&cat).unwrap();
    let more = "\"bare_t\":{\"name\":\"Bare T\",\"tags\":[],\"categories\":[],\"authors\":{},\"dimensions\":[1000,1000]},";
    std::fs::write(&cat, c.replacen('{', &format!("{{{more}"), 1)).unwrap();
    let mut s = server(&proj, Lib::fixture(&fx, &cache.with_extension("two")));
    let (t, e) = s.call("edit", &json!({"kiln": "mat Wood tex=polyhaven:bare_t"}));
    assert!(!e && !t.contains("\nrelief "), "{t}");
    assert!(!line().contains("height_tex") && !line().contains("relief="), "{}", line());
    assert!(!line().contains("specular"), "a smooth one does: {}", line());
    f["arm"] = rough;
    // a height map of something else says so, and `relief=0` wants none
    let mut stones = std::io::Cursor::new(vec![]);
    ImageBuffer::from_fn(256, 256, |x, y| LumaA([((x / 9 * 7919 + y / 9 * 104_729) % 65_536) as u16, 65535]))
        .write_to(&mut stones, ImageFormat::Png)
        .unwrap();
    let k = put(&fx, &u, &bytes(stones));
    f["Displacement"] = json!({"1k": {"png": {"url": u, "size": k}}});
    std::fs::write(&list, f.to_string()).unwrap();
    let mut s = server(&proj, Lib::fixture(&fx, &cache.with_extension("three")));
    let (t, e) = s.call("edit", &json!({"kiln": "mat Wood tex=polyhaven:wood_t"}));
    assert!(!e && t.contains("height picture does not fit") && !line().contains("height_tex"), "{t}");
    let (t, e) = s.call("edit", &json!({"kiln": "mat Wood tex=polyhaven:wood_t relief=0"}));
    assert!(!e && !t.contains("does not fit") && !line().contains("height_tex"), "{t}");
}

/// A photo has no relief of its own: it is guessed where brightness tells it, borrowed where it does not, and a photo of
/// loose things is cut so that it repeats.
#[test]
fn a_photo_gets_the_relief_of_its_material() {
    use image::{Rgb, RgbImage};
    let (fx, cache, proj) = setup("photo");
    // round stones of three sizes that end anywhere, light falling off to the right
    let stones = |w: u32, h: u32, f: &str| {
        let i = RgbImage::from_fn(w, h, |x, y| {
            let s = |k: f32| ((x as f32 / k).sin() * (y as f32 / k + (x as f32 / 90.0).sin()).sin()).abs();
            let v = (50.0 + 60.0 * s(17.0) + 40.0 * s(7.3)) * (1.0 - 0.3 * x as f32 / w as f32);
            Rgb([v as u8, (v * 0.9) as u8, (v * 0.7) as u8])
        });
        i.save(proj.join(f)).unwrap();
    };
    stones(330, 210, "leaves.png");
    stones(200, 200, "b.png");
    let mut s = server(&proj, Lib::fixture(&fx, &cache));
    let line = |m: &str| {
        let k = std::fs::read_to_string(proj.join("t.kiln")).unwrap();
        k.lines().find(|l| l.starts_with(&format!("mat {m} "))).unwrap().to_string()
    };
    let key = |l: &str, k: &str| l.split_whitespace().find_map(|w| w.strip_prefix(&format!("{k}="))).map(|v| v.trim_matches('"').to_string());
    let size = |f: &str| image::image_dimensions(proj.join(f)).unwrap();
    let mut edit = |k: &str| {
        let (t, e) = s.call("edit", &json!({"kiln": k}));
        assert!(!e, "{t}");
        t
    };
    // litter: guessed, and cut
    let t = edit("mesh p plane size=2\nobj Ground mesh=p mat=Litter\nmat Litter tex=leaves.png size=1.2");
    println!("{t}");
    assert!(t.contains("edges cut so that it repeats") && t.contains("relief read from light and dark (leaves)"), "{t}");
    let l = line("Litter");
    let of = |k: &str| key(&l, k).unwrap_or_else(|| panic!("{k}: {l}"));
    // one height mask cut all of them: a sixth less each way
    for k in ["base_tex", "normal_tex", "height_tex"] {
        assert_eq!(size(&of(k)), (275, 175), "{k}");
    }
    assert!(of("relief").parse::<f32>().unwrap() > 0.005 && of("rough") == "0.8", "{l}");
    // it shows five sixths of the 1.2 m now
    for k in ["base_tex_xf", "normal_tex_xf", "height_tex_xf"] {
        assert!(of(k).ends_with(",2,2"), "{k}: {l}");
    }
    // bark and a wall of found stones have no rows either
    edit("mat Bark tex=leaves.png\nmat StoneWall tex=leaves.png");
    for m in ["Bark", "StoneWall"] {
        assert!(line(m).contains("_tile.jpg") && line(m).contains("relief="), "{}", line(m));
    }
    // bricks lie as they lie; the same photo is two materials
    let t = edit("mat Brick tex=b.png\nmat Oak tex=b.png");
    assert!(!t.contains("edges cut") && t.contains("(brick)") && t.contains("(wood)"), "{t}");
    let (b, o) = (key(&line("Brick"), "normal_tex").unwrap(), key(&line("Oak"), "normal_tex").unwrap());
    assert!(b != o && size(&b) == (200, 200), "{b} {o}");
    assert!(line("Brick").contains(" specular=0.25") && !line("Oak").contains("specular"), "{} {}", line("Brick"), line("Oak"));
    // what the user gave stays; no word, no guess; `relief=0` leaves it flat
    for l in ["mat Brick tex=b.png relief=0", "mat Poster tex=b.png", "mat Oak tex=b.png unlit=true"] {
        let t = edit(l);
        let l = line(l.split(' ').nth(1).unwrap());
        assert!(!t.contains("relief read") && !l.contains("normal_tex") && !l.contains("height_tex"), "{l}: {t}");
    }
    assert!(line("Brick").contains("rough=0.92"), "flat is not shiny: {}", line("Brick"));
    // concrete is no higher where it is brighter: from a scan, or not at all
    let t = edit("mat Concrete tex=b.png");
    assert!(t.contains("no relief: a photo of concrete does not show it"), "{t}");
    assert!(!line("Concrete").contains("normal_tex"), "{t}");
    let from = std::fs::read_to_string(fx.join("api.polyhaven.com/files/wood_t")).unwrap();
    std::fs::write(fx.join("api.polyhaven.com/files/concrete_floor_02"), from).unwrap();
    let cat = fx.join("api.polyhaven.com/assets_t=textures");
    let c = std::fs::read_to_string(&cat).unwrap();
    let more = "\"concrete_floor_02\":{\"name\":\"Concrete Floor 02\",\"tags\":[],\"categories\":[],\"authors\":{},\"dimensions\":[1000,1000]},";
    std::fs::write(&cat, c.replacen('{', &format!("{{{more}"), 1)).unwrap();
    let mut s = server(&proj, Lib::fixture(&fx, &cache.with_extension("two")));
    let (t, e) = s.call("edit", &json!({"kiln": "mat Concrete tex=b.png"}));
    assert!(!e && t.contains("relief and gloss borrowed from polyhaven:concrete_floor_02"), "{t}");
    let l = line("Concrete");
    assert!(l.contains("base_tex=\"assets/web/") && l.contains("normal_tex=\"assets/polyhaven/concrete_floor_02") && !l.contains("height_tex"), "{l}");
}

/// Poly Haven's glTF points to a JPEG, the opacity is a file of its own. A pane and a leaf get it, whether the glTF calls them
/// see-through or not, the frame that shares the pane's colour stays whole, a model stored without the opacity gets it with the
/// next `add`, and nothing is made twice.
#[test]
fn what_is_see_through_arrives_see_through() {
    let (fx, cache, proj) = setup("seethrough");
    let (g, bin) = box_gltf();
    let jpg = |f: &dyn Fn(u32) -> [u8; 3]| {
        let mut v = std::io::Cursor::new(vec![]);
        image::RgbImage::from_fn(64, 64, |x, _| image::Rgb(f(x / 8))).write_to(&mut v, image::ImageFormat::Jpeg).unwrap();
        v.into_inner()
    };
    // uv of the box's corners: x runs over the picture
    let mut bin = bin;
    for i in 0..8 {
        for c in [(i & 1) as f32, ((i >> 1) & 1) as f32 * 0.5 + ((i >> 2) & 1) as f32 * 0.25] {
            bin.extend_from_slice(&c.to_le_bytes());
        }
    }
    type Pic<'a> = &'a dyn Fn(u32) -> [u8; 3];
    let (smooth, dull): (Pic, Pic) = (&|_| [255, 30, 0], &|_| [255, 160, 0]);
    let (pane, leaf): (Pic, Pic) = (&|_| [50; 3], &|x| if x % 2 == 0 { [0; 3] } else { [255; 3] });
    let lists = [("box_01", "glass_opacity", "glass_opacity", "BLEND", smooth, pane), ("fern_01", "Alpha", "alpha", "OPAQUE", dull, leaf)].map(|(id, key, file, told, mr, opacity)| {
        let pic = |what: &str| format!("{id}_{}_1k.jpg", file.replace("opacity", what).replace("alpha", what));
        let mut g: serde_json::Value = serde_json::from_str(&g).unwrap();
        g["images"] = json!([{"uri": format!("textures/{}", pic("diff"))}, {"uri": format!("textures/{}", pic("arm"))}]);
        g["textures"] = json!([{"source": 0}, {"source": 1}]);
        let pbr = json!({"baseColorTexture": {"index": 0}, "metallicRoughnessTexture": {"index": 1}});
        g["materials"] = json!([{"name": "frame", "pbrMetallicRoughness": {"roughnessFactor": 0.5}}, {"name": "pane", "alphaMode": told, "pbrMetallicRoughness": pbr}]);
        g["bufferViews"].as_array_mut().unwrap().push(json!({"buffer": 0, "byteOffset": 168, "byteLength": 64}));
        g["accessors"].as_array_mut().unwrap().push(json!({"bufferView": 2, "componentType": 5126, "count": 8, "type": "VEC2"}));
        let mut part = g["meshes"][0]["primitives"][0].clone();
        part["material"] = json!(1);
        part["attributes"]["TEXCOORD_0"] = json!(2);
        g["meshes"][0]["primitives"].as_array_mut().unwrap().push(part);
        g["buffers"][0] = json!({"uri": format!("{id}.bin"), "byteLength": bin.len()});
        let file = |dir: &str, f: &str, b: &[u8]| {
            let u = format!("{DL}/Models/{dir}/1k/{id}/{f}");
            let n = put(&fx, &u, b);
            json!({"url": u, "size": n})
        };
        let mut main = file("gltf", &format!("{id}_1k.gltf"), g.to_string().as_bytes());
        main["include"] = json!({format!("{id}.bin"): file("gltf", &format!("{id}.bin"), &bin)});
        main["include"][format!("textures/{}", pic("diff"))] = file("jpg", &pic("diff"), &jpg(&|_| [40; 3]));
        main["include"][format!("textures/{}", pic("arm"))] = file("jpg", &pic("arm"), &jpg(mr));
        let before = json!({"gltf": {"1k": {"gltf": main}}});
        let mut after = before.clone();
        after[key] = json!({"1k": {"jpg": file("jpg", &pic(if key == "Alpha" { "alpha" } else { "opacity" }), &jpg(opacity))}});
        (id, before, after)
    });
    let list = |id: &str, f: &serde_json::Value| {
        put(&fx, &format!("https://api.polyhaven.com/files/{id}"), f.to_string().as_bytes());
        let _ = std::fs::remove_file(cache.join(format!("polyhaven/{id}/files.json")));
    };
    let mut s = server(&proj, Lib::fixture(&fx, &cache));
    let mut add = |n: &str| {
        let (t, e) = s.call("edit", &json!({"kiln": format!("add asset=polyhaven:box_01 at=0,0 name=Lamp{n}\nadd asset=polyhaven:fern_01 at=0,2 name=Fern{n}")}));
        assert!(!e, "{t}");
        std::fs::read_to_string(proj.join("t.kiln")).unwrap()
    };
    let line = |k: &str, n: &str| k.lines().find(|l| l.starts_with(&format!("mat {n} "))).unwrap_or_else(|| panic!("no {n} in {k}")).to_string();
    // a store from before
    lists.iter().for_each(|(id, before, _)| list(id, before));
    assert!(line(&add("1"), "Lamp1_pane").contains("diff_1k.jpg"));
    lists.iter().for_each(|(id, _, after)| list(id, after));
    let k = add("2");
    let (lamp, fern) = (line(&k, "Lamp2_pane"), line(&k, "Fern2_pane"));
    assert!(lamp.contains("alpha=blend") && lamp.contains("glass_diff_1k_pane.png"), "{lamp}");
    // 50 of 255 of itself: five times the shine is the 4 % of glass
    assert!(lamp.contains("specular_color=5.1") && !lamp.contains("metal=1"), "{lamp}");
    assert!(fern.contains("alpha=mask") && fern.contains("fern_01_diff_1k_cut.png"), "{fern}");
    assert!(!line(&k, "Lamp2_frame").contains("alpha="), "{k}");
    let alpha = |p: &str, x| image::open(proj.join("assets/polyhaven").join(p)).unwrap().to_rgba8().get_pixel(x, 9)[3];
    assert!(alpha("box_01_1k/textures/box_01_glass_diff_1k_pane.png", 9).abs_diff(50) < 4);
    let leaf = "fern_01_1k/textures/fern_01_diff_1k_cut.png";
    assert_eq!([alpha(leaf, 4), alpha(leaf, 12)], [0, 255]);
    let made = || std::fs::metadata(cache.join("polyhaven/fern_01/1k/textures/fern_01_diff_1k_cut.png")).unwrap().modified().unwrap();
    let first = made();
    add("3");
    assert_eq!(first, made());
}

/// A scene from before: its lantern has black panes and nothing in the file says why. The reply does, once, and what it says
/// to do works.
#[test]
fn an_old_solid_model_says_how_to_repair_it() {
    let (fx, cache, proj) = setup("solid");
    let dir = "assets/polyhaven/wooden_lantern_01_1k";
    let old = format!(
        "kiln 1\nscene t\nmat W base=1,1,1\nmat P base=1,1,1 rough=0.1\nmesh a from \"{dir}/wooden_lantern_01_1k.gltf#Body\" mat=W,P\n\
         mesh f from \"assets/polyhaven/fern_02_1k/fern_02_1k.gltf#Fern\" mat=W\nmesh c cube mat=W\n\
         obj Lantern pos=1,2,0\nobj Body mesh=a parent=Lantern\nobj Fern mesh=f\nobj Box mesh=c\n"
    );
    let open = |text: &str| {
        std::fs::write(proj.join("t.kiln"), text).unwrap();
        let mut c = Config::stub(proj.clone(), 0);
        c.assets = Lib::fixture(&fx, &cache);
        let mut s = Server::new(c);
        let (t, e) = s.call("scene", &json!({"open": "t.kiln"}));
        assert!(!e, "{t}");
        (s, t)
    };
    let (mut s, t) = open(&old);
    let (glass, leaves) = ("! Lantern: the glass is solid, from an older Kiln; add it again (same name) to repair it", "! Fern: leaves, wire or holes are solid");
    assert!(t.contains(glass) && t.contains(leaves) && !t.contains("Box:"), "{t}");
    let (t, _) = s.call("edit", &json!({"kiln": "obj Box pos=0,3,0"}));
    assert!(t.starts_with("ok") && !t.contains("solid"), "once: {t}");
    // a new line with the old mesh
    let (t, _) = s.call("edit", &json!({"kiln": "obj Lamp mesh=a"}));
    assert!(t.contains("! Lamp: the glass is solid") && !t.contains("Lantern"), "{t}");
    // a pane cleared by hand is no old one, a repaired model neither
    for new in [old.replace("rough=0.1", "rough=0.1 alpha=blend"), old.replace("rough=0.1", "transmission=1"), old.replace("_1k.gltf#Body", "_1k_cut.gltf#Body")] {
        let (_, t) = open(&new);
        assert!(!t.contains("Lantern: the glass") && t.contains(leaves), "{t}");
    }
}

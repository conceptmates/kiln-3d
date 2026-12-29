//! `kiln export --game bake=light`: the light on a game file is that of Kiln's own picture. Needs a GPU (skips without one unless
//! `KILN_REQUIRE_GPU=1`).

use kiln_io::game::{export_with, How};
use kiln_render::{Assets, Denoise, RenderRequest, Session};
use serde_json::Value;

/// A white room with one red wall, a box and a lamp, seen from above without perspective: 100 pixels a metre.
const ROOM: &str = "kiln 1\nscene room\nrender res=400x400 view=Standard exposure=0.5\nworld color=0,0,0 strength=0\n\
    mat White base=0.8,0.8,0.8 rough=1 specular=0\nmat Red base=0.75,0.05,0.04 rough=1 specular=0\nmat Blue base=0.1,0.2,0.6 rough=1 specular=0\n\
    mesh Box cube size=1\nobj Floor mesh=Box mat=White pos=0,0,-0.1 scale=4.4,4.4,0.2\nobj Top mesh=Box mat=White pos=0,0,2.7 scale=4.4,4.4,0.2\n\
    obj Left mesh=Box mat=Red pos=-2.1,0,1.3 scale=0.2,4.4,2.8\nobj Right mesh=Box mat=White pos=2.1,0,1.3 scale=0.2,4.4,2.8\n\
    obj Back mesh=Box mat=White pos=0,2.1,1.3 scale=4,0.2,2.8\nobj Front mesh=Box mat=White pos=0,-2.1,1.3 scale=4,0.2,2.8\n\
    obj Thing mesh=Box mat=Blue pos=0.8,0.6,0.4 scale=0.6,0.6,0.8 rot=0,0,30\nlight Lamp area size=0.8,0.8 power=40 pos=0,0,2.5\n\
    cam Above ortho=4 pos=0,0,2.3 rot=0,0,0\n";

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            kiln_skip::skip(format!("{e}"));
            None
        }
    }
}

/// Numbers of an accessor, all of them.
fn numbers(j: &Value, bin: &[u8], a: &Value) -> Vec<f32> {
    let a = &j["accessors"][a.as_u64().unwrap() as usize];
    let v = &j["bufferViews"][a["bufferView"].as_u64().unwrap() as usize];
    let at = |x: &Value| x["byteOffset"].as_u64().unwrap_or(0) as usize;
    let (from, n) = (at(a) + at(v), a["count"].as_u64().unwrap() as usize);
    let k = match a["type"].as_str().unwrap() { "VEC3" => 3, "VEC2" => 2, _ => 1 };
    let size = match a["componentType"].as_u64().unwrap() { 5123 => 2, _ => 4 };
    let step = v["byteStride"].as_u64().map_or(k * size, |s| s as usize);
    let one = |i: usize, c: usize| {
        let b = &bin[from + i * step + c * size..];
        match a["componentType"].as_u64().unwrap() {
            5126 => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
            5125 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as f32,
            5123 => f32::from(u16::from_le_bytes([b[0], b[1]])),
            t => panic!("numbers of type {t}"),
        }
    };
    (0..n).flat_map(|i| (0..k).map(move |c| (i, c))).map(|(i, c)| one(i, c)).collect()
}

/// The colour on the picture of the file at a place of the floor, 0 to 1 as stored.
fn floor(j: &Value, bin: &[u8], [x, y]: [f32; 2]) -> [f32; 3] {
    let p = &j["meshes"][0]["primitives"][0];
    let (pos, uv, ix) = (numbers(j, bin, &p["attributes"]["POSITION"]), numbers(j, bin, &p["attributes"]["TEXCOORD_0"]), numbers(j, bin, &p["indices"]));
    let m = &j["materials"][p["material"].as_u64().unwrap() as usize];
    let t = m["pbrMetallicRoughness"]["baseColorTexture"]["index"].as_u64().unwrap() as usize;
    let i = &j["images"][j["textures"][t]["source"].as_u64().unwrap() as usize];
    let v = &j["bufferViews"][i["bufferView"].as_u64().unwrap() as usize];
    let from = v["byteOffset"].as_u64().unwrap_or(0) as usize;
    let pic = image::load_from_memory(&bin[from..from + v["byteLength"].as_u64().unwrap() as usize]).unwrap().to_rgb8();
    for t in ix.as_chunks::<3>().0 {
        let c = t.map(|i| i as usize);
        // y is up in the file
        let q = c.map(|i| [pos[i * 3], -pos[i * 3 + 2], pos[i * 3 + 1]]);
        if q.iter().any(|q| q[2].abs() > 1e-3) {
            continue;
        }
        let e = |a: [f32; 3], b: [f32; 3], x: f32, y: f32| (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
        let all = e(q[0], q[1], q[2][0], q[2][1]);
        let w = [e(q[1], q[2], x, y) / all, e(q[2], q[0], x, y) / all, e(q[0], q[1], x, y) / all];
        if all.abs() > 1e-9 && w.iter().all(|w| *w >= -1e-4) {
            let at: [f32; 2] = std::array::from_fn(|k| (0..3).map(|i| w[i] * uv[c[i] * 2 + k]).sum());
            let px = pic.get_pixel((at[0] * pic.width() as f32) as u32, (at[1] * pic.height() as f32) as u32).0;
            return px.map(|v| f32::from(v) / 255.0);
        }
    }
    panic!("no floor at {x} {y}");
}

#[test]
fn the_floor_of_a_room_is_that_of_the_picture() {
    let Some(mut s) = session() else { return };
    let scene = kiln_lang::parse(ROOM).unwrap_or_else(|e| panic!("{e:?}"));
    s.load(&scene, &mut Assets::new(".")).unwrap();
    let req = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(400, 400, 256) };
    let own = s.render(&req).unwrap();
    let mut noise = 0.0;
    let mut trace = |scene: &kiln_ir::Scene, frame: f64, b: &kiln_io::game::Beams, a: &mut Assets| {
        let seen = s.along(scene, frame, b, a, 20.0).map_err(|e| e.to_string())?;
        noise = seen.px.iter().map(|p| f64::from(p.1)).sum::<f64>() / seen.px.len() as f64;
        Ok(seen)
    };
    let g = export_with(&scene, "room", &How::parse(&["bake=light"]).unwrap(), &mut Assets::new("."), Some(&mut trace)).unwrap();
    assert!(noise > 0.0, "nothing is known of the noise");
    let (j, bin) = kiln_io::glb::split(&g.glb).unwrap();
    let (j, bin): (Value, _) = (serde_json::from_slice(j).unwrap(), bin.unwrap());
    let says = g.says.join("\n");
    let picture = |x: f32, y: f32| -> [f32; 3] {
        let (a, b) = ((200.0 + x * 100.0) as i32, (200.0 - y * 100.0) as i32);
        let px = (-3..=3).flat_map(|i| (-3..=3).map(move |k| ((b + k) * 400 + a + i) as usize * 4));
        let sum = px.fold([0.0; 3], |s: [f32; 3], p| std::array::from_fn(|c| s[c] + f32::from(own.rgba[p + c])));
        sum.map(|v| v / 49.0 / 255.0)
    };
    let mut worst = 0.0f32;
    for (x, y) in (0..4).flat_map(|i| (0..5).map(move |k| (-1.8 + i as f32 * 0.6, -1.8 + k as f32 * 0.9))) {
        let (a, b) = (floor(&j, bin, [x, y]), picture(x, y));
        let off = (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max);
        worst = worst.max(off);
        assert!(off < 0.03, "{x} {y}: {a:?} not {b:?}\n{says}");
    }
    // the red wall throws its colour on the floor beside it
    let (red, far) = (floor(&j, bin, [-1.85, 0.0]), floor(&j, bin, [1.85, -0.5]));
    assert!(red[0] / red[1] > far[0] / far[1] + 0.1, "{red:?} {far:?}");
    println!("worst of 20 places: {worst:.4}\n{says}");
}

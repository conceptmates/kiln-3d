//! The beams of lamps: `spread=` and `soft=` of an area light and the soft edge of a spot, as in Cycles. Needs a GPU; run it through the GPU lock.
use kiln_render::{Assets, RenderRequest, Session};

const W: u32 = 96;

fn session() -> Option<Session> {
    match Session::new() {
        Ok(s) => Some(s),
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => {
            kiln_skip::skip(e);
            None
        }
    }
}

/// A grey floor under `light`, 2 m above it, from straight above: 16 pixels are a metre. Red of the pixels `at` right of the middle.
fn floor<const N: usize>(s: &mut Session, light: &str, req: &RenderRequest, at: [u32; N]) -> [u8; N] {
    let text = format!(
        "kiln 1\nscene s\nrender res=96x96 view=Standard\nworld color=0,0,0\nmat Grey base=0.5,0.5,0.5 rough=1 spec=0\n\
         mesh floor plane size=20\nobj Floor mesh=floor mat=Grey\ncam C pos=0,0,10 rot=0,0,0 ortho=6\nlight L {light} pos=0,0,2\n"
    );
    let id = s.load(&kiln_lang::parse(&text).unwrap(), &mut Assets::new(".")).unwrap();
    s.reset_history();
    let f = s.render(req).unwrap();
    s.unload(id).unwrap();
    at.map(|d| f.rgba[((W / 2) * W + W / 2 + d) as usize * 4])
}

fn engines() -> [(&'static str, RenderRequest); 2] {
    [("fast", RenderRequest::fast_final(W, W, 32)), ("pt", RenderRequest { denoise: kiln_ir::Denoise::Off, ..RenderRequest::pt(W, W, 64) })]
}

#[test]
fn a_narrow_area_light_lights_only_its_cone() {
    let Some(mut s) = session() else { return };
    for shape in ["shape=rectangle size=0.4,0.2", "shape=disk size=0.3"] {
        for (engine, req) in engines() {
            let mut row = |spread: f32| floor(&mut s, &format!("area {shape} power=1.5 spread={spread}"), &req, [0, 14, 24, 36]);
            let (open, half, narrow) = (row(180.0), row(90.0), row(30.0));
            // 30 degrees reach 0.54 + 0.2 m from the middle, 90 degrees 2 + 0.2 m; the picks are 0, 0.9, 1.5 and 2.25 m out
            assert!(narrow[1..].iter().all(|v| *v <= 1), "{engine} {shape} 30: {narrow:?}");
            assert!(half[1] > 20 && half[3] <= 1, "{engine} {shape} 90: {half:?}");
            assert!(open[3] > 5, "{engine} {shape} 180: {open:?}");
            assert!(narrow[0] > half[0] && half[0] > open[0], "{engine} {shape}: {narrow:?} {half:?} {open:?}");
        }
    }
}

#[test]
fn the_edge_of_a_spot_is_the_one_of_cycles() {
    let Some(mut s) = session() else { return };
    let linear = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    let at = [10u32, 14, 16];
    for (engine, req) in engines() {
        let mut row = |blend: f32| floor(&mut s, &format!("spot power=60 cone=60 radius=0 blend={blend}"), &req, at).map(linear);
        let (hard, soft) = (row(0.0), row(0.5));
        for (i, d) in at.into_iter().enumerate() {
            let r = (f64::from(d) + 0.5) / 16.0;
            let (cos, edge) = (2.0 / r.hypot(2.0), 30f64.to_radians().cos());
            let t = ((cos - edge) / ((1.0 - edge) * 0.5)).clamp(0.0, 1.0);
            let want = t * t * (3.0 - 2.0 * t);
            let got = soft[i] / hard[i];
            assert!((got - want).abs() < 0.04, "{engine} {r} m: {got:.3}, {want:.3} in Cycles");
        }
    }
}

#[test]
fn a_soft_lamp_fades_to_its_edge_at_the_same_power() {
    let Some(mut s) = session() else { return };
    // the lamp in a mirror under it (1.5 m = 24 pixels from its middle to its edge), and the light it gives to a grey floor
    let lamp = |s: &mut Session, shape: &str, power: u32, soft: f32, floor: &str, req: &RenderRequest| {
        let text = format!(
            "kiln 1\nscene s\nrender res=96x96 view=Standard\nworld color=0,0,0 reflect=0\nmat Grey {floor}\nmesh floor plane size=20\n\
             obj Floor mesh=floor mat=Grey\ncam C pos=0,0,10 rot=0,0,0 ortho=6\nlight L area shape={shape} size=3,3 power={power} soft={soft} pos=0,0,12\n"
        );
        let id = s.load(&kiln_lang::parse(&text).unwrap(), &mut Assets::new(".")).unwrap();
        s.reset_history();
        let f = s.render(req).unwrap();
        s.unload(id).unwrap();
        // the four pixels at each distance: one alone is noisy in a mirror
        [0u32, 21, 27].map(|d| {
            let (lo, hi) = (W / 2 - 1 - d, W / 2 + d);
            let px = |x: u32, y: u32| u32::from(f.rgba[(y * W + x) as usize * 4]);
            ((px(hi, W / 2) + px(lo, W / 2) + px(W / 2, hi) + px(W / 2, lo) + 2) / 4) as u8
        })
    };
    let (_, pt) = &engines()[1];
    for shape in ["rectangle", "disk"] {
        let mirror = "base=1,1,1 metal=1 rough=0";
        let (hard, soft) = (lamp(&mut s, shape, 8, 0.0, mirror, pt), lamp(&mut s, shape, 8, 0.6, mirror, pt)); // dim enough for a white mirror
        assert!(hard[0].abs_diff(hard[1]) < 20 && hard[2] < hard[0] / 4, "{shape}: {hard:?}");
        assert!(soft[0] > hard[0] && soft[1] <= soft[0] / 2 + 8 && soft[2] <= hard[2], "{shape}: {soft:?}, even {hard:?}");
        for (engine, req) in engines() {
            let grey = "base=0.5,0.5,0.5 rough=1 spec=0 emit=0,0,0";
            let (hard, soft) = (lamp(&mut s, shape, 20, 0.0, grey, &req), lamp(&mut s, shape, 20, 0.6, grey, &req));
            assert!(hard[0] > 5 && hard[0].abs_diff(soft[0]) <= 2, "{engine} {shape}: {hard:?} {soft:?}");
        }
    }
}

/// A lamp of 2 mm behind a card draws a sharp edge: an area light like a spot of that size.
#[test]
fn a_small_lamp_draws_a_sharp_edge() {
    let Some(mut s) = session() else { return };
    for (engine, req) in engines() {
        let mut edge = |light: &str| {
            let text = format!(
                "kiln 1\nscene s\nrender res=96x96 view=Standard\nworld color=0,0,0\nmat Grey base=0.5,0.5,0.5 rough=1 spec=0\n\
                 mesh floor plane size=20\nobj Floor mesh=floor mat=Grey\nmesh card plane size=1\nobj Card mesh=card pos=0.5,0,1.7 camera=off mat=Grey\n\
                 cam C pos=0,0,1 rot=0,0,0 ortho=0.6\nlight L {light} pos=0,0,2\n"
            );
            let id = s.load(&kiln_lang::parse(&text).unwrap(), &mut Assets::new(".")).unwrap();
            s.reset_history();
            let f = s.render(&req).unwrap();
            s.unload(id).unwrap();
            let row: Vec<f32> = (0..W).map(|x| f32::from(f.rgba[((W / 2) * W + x) as usize * 4])).collect();
            let lit = row[..20].iter().sum::<f32>() / 20.0;
            assert!(lit > 40.0 && row[W as usize - 5] < 0.1 * lit, "{engine} {light}: {row:?}");
            row.iter().filter(|v| **v > 0.15 * lit && **v < 0.85 * lit).count()
        };
        let spot = edge("spot power=20 cone=90 radius=0.001");
        for light in ["area power=6 size=0.002", "area power=6 shape=disk size=0.002"] {
            let n = edge(light);
            assert!(n <= spot + 1, "{engine} {light}: {n} pixels wide, the spot {spot}");
        }
    }
}

/// One still of `lines`, red as in the file.
fn still(s: &mut Session, lines: &str, req: &RenderRequest) -> Vec<f32> {
    let id = s.load(&kiln_lang::parse(&format!("kiln 1\nscene s\nrender res=96x96 view=Standard\n{lines}")).unwrap(), &mut Assets::new(".")).unwrap();
    s.reset_history();
    let f = s.render(req).unwrap();
    s.unload(id).unwrap();
    f.rgba.chunks(4).map(|p| f32::from(p[0])).collect()
}

/// A lamp hides nothing in a mirror: beside its beam and at its soft edge the world behind it shows, as in Cycles.
#[test]
fn a_lamp_is_no_black_card_in_a_mirror() {
    let Some(mut s) = session() else { return };
    let (_, pt) = &engines()[1];
    // the camera sees by way of the mirror what stands at 0,2,2, seen from 45 degrees below
    let mut at = |lamp: &str, pixels: [u32; 2]| {
        let p = still(
            &mut s,
            &format!(
                "world color=0.2,0.2,0.2\nmat M base=1,1,1 metal=1 rough=0\nmesh floor plane size=20\nobj Floor mesh=floor mat=M\n\
                 cam C pos=0,-3,3 rot=45,0,0 ortho=3\n{lamp}\n"
            ),
            pt,
        );
        pixels.map(|x| p[((W / 2) * W + x) as usize])
    };
    let world = at("", [48, 48])[0];
    assert!(world > 80.0, "{world}");
    for shape in ["rectangle", "disk"] {
        let lamp = |more: &str| format!("light L area shape={shape} size=1.5,1.5 power=8 pos=0,2,2 rot=0,0,0 {more}");
        let open = at(&lamp(""), [48, 48])[0];
        assert!(open > world + 40.0, "{shape}: {open}, the world {world}");
        let beside = at(&lamp("spread=30"), [48, 48])[0];
        assert!((beside - world).abs() < 4.0, "{shape} spread=30: {beside}, the world {world}");
        let [middle, rim] = at(&lamp("soft=0.9"), [48, 48 + 23]);
        assert!(middle > world + 40.0 && rim >= world - 2.0 && rim < middle - 20.0, "{shape} soft: {middle} {rim}, the world {world}");
    }
}

/// Fog in the beam of a narrow lamp is as bright in fast as in pt (the middle of the lamp alone gave four times as much).
#[test]
fn fog_under_a_narrow_lamp_is_as_bright_in_both_engines() {
    let Some(mut s) = session() else { return };
    let mut bad = vec![];
    for lamp in ["spread=30", "spread=60", "soft=0.8", ""] {
        let sums = engines().map(|(_, req)| {
            let p = still(
                &mut s,
                &format!(
                    "world color=0,0,0 fog=0.05\nmesh b cube size=0.1\nobj Far mesh=b pos=0,40,0\n\
                     cam C pos=0,-10,0 rot=90,0,0 ortho=3\nlight L area size=1,1 power=60 pos=0,0,1.5 {lamp}\n"
                ),
                &req,
            );
            // a square of light half a metre to a metre and a half under the lamp
            let mut v = vec![];
            for y in 32..64 {
                for x in 40..56 {
                    let c = f64::from(p[y * W as usize + x]) / 255.0;
                    v.push(if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) });
                }
            }
            v.iter().sum::<f64>() / v.len() as f64
        });
        assert!(sums[1] > 0.002 && sums[1] < 0.9, "{lamp}: {sums:?}");
        if (sums[0] / sums[1] - 1.0).abs() > 0.2 {
            bad.push(format!("[{lamp}] fast {:.4}, pt {:.4}", sums[0], sums[1]));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("; "));
}

/// A wall behind lamps that shine away from it is as clean as without them: pt spends its samples on the lamps that light it.
#[test]
fn lamps_that_shine_away_add_no_grain() {
    let Some(mut s) = session() else { return };
    let (_, pt) = &engines()[1];
    // mean and spread of the red in the middle of the wall, half a metre behind the lamps
    let mut wall = |lamps: &str| {
        let p = still(
            &mut s,
            &format!(
                "world color=0,0,0\nmat Grey base=0.5,0.5,0.5 rough=1 spec=0\nmesh floor plane size=20\nobj Wall mesh=floor mat=Grey\n\
                 cam C pos=0,0,10 rot=0,0,0 ortho=0.4\nlight Key area size=1,1 power=60 pos=3,0,4 rot=0,37,0\n{lamps}\n"
            ),
            pt,
        );
        let mean = p.iter().sum::<f32>() / p.len() as f32;
        (mean, (p.iter().map(|x| (x - mean).powi(2)).sum::<f32>() / p.len() as f32).sqrt())
    };
    let (mean, grain) = wall("");
    for lamp in ["spot power=60 cone=75", "spot power=60 cone=75 radius=0.05", "spot power=60 cone=75 radius=0.4", "area size=0.3,0.3 power=60", "area size=0.3,0.3 power=60 spread=40"] {
        let (m, g) = wall(&format!("light A {lamp} pos=-0.4,0,0.5 rot=180,0,0\nlight B {lamp} pos=0.4,0,0.5 rot=180,0,0"));
        assert!((m - mean).abs() < 1.0, "{lamp}: {m}, without {mean}");
        assert!(g < 2.0 * grain + 0.5, "{lamp}: grain {g}, without {grain}");
    }
}

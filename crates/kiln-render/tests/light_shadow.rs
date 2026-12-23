//! `light X shadow=off`: the light passes through everything, as with Blender's `use_shadow` off. `light X only=A`: it is
//! for A alone, as with Blender's light linking. Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`); run it
//! alone on the graphics card.

use kiln_render::{Assets, Denoise, RenderRequest, Session};

const N: u32 = 48;

const GREY: &str = "mat m base=0.5,0.5,0.5 rough=1 specular=0\nobj Floor mesh=floor mat=m";

/// Mean linear brightness of the middle of a floor under `light`, with or without a black lid between the two.
fn floor(s: &mut Session, req: &RenderRequest, what: &str, light: &str, lid: bool) -> f64 {
    let lid = if lid { "obj Lid mesh=lid mat=black pos=0,0,1.5 camera=false" } else { "" };
    let t = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=0,0,0 strength=0 reflect=0\n\
         mat black base=0,0,0 rough=1 specular=0\nmesh floor plane size=6\nmesh lid plane size=1.5\n{what}\n{lid}\n\
         {light}\ncam C pos=0,0,4 rot=0,0,0\n"
    );
    s.load(&kiln_lang::parse(&t).unwrap(), &mut Assets::new(".")).unwrap();
    let f = s.render(req).unwrap();
    let (mut sum, r) = (0.0, N / 2 - 4..N / 2 + 4);
    for y in r.clone() {
        for x in r.clone() {
            let v = f64::from(f.rgba[((y * N + x) * 4 + 1) as usize]) / 255.0;
            sum += if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        }
    }
    sum / 64.0
}

#[test]
fn a_light_without_shadow_passes_a_lid() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) };
    for (mode, req) in [("pt", pt), ("fast", RenderRequest::fast_final(N, N, 16))] {
        for light in [
            "light L sun strength=2",
            "light L point power=80 pos=0,0,3 radius=0.05",
            "light L spot power=80 pos=0,0,3 angle=90",
            "light L area power=40 size=0.4,0.4 pos=0,0,3",
        ] {
            let open = floor(&mut s, &req, GREY, light, false);
            let shadow = floor(&mut s, &req, GREY, light, true);
            let off = floor(&mut s, &req, GREY, &format!("{light} shadow=off"), true);
            eprintln!("{mode} {light}: open {open:.3}, under a lid {shadow:.3}, shadow=off {off:.3}");
            assert!(open > 0.05 && shadow < 0.1 * open, "{mode} {light}: {open:.3} {shadow:.3}");
            assert!((off / open - 1.0).abs() < 0.03, "{mode} {light}: {open:.3} against {off:.3}");
        }
    }
}

/// Skin, fur and toon surfaces take their light in places of their own in the shaders.
#[test]
fn a_light_without_shadow_reaches_skin_fur_and_toon() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let pt = RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 512) };
    for (mode, req) in [("pt", pt), ("fast", RenderRequest::fast_final(N, N, 32))] {
        for (what, t) in [
            ("skin", "mat m base=0.8,0.5,0.4 rough=1 specular=0 subsurface=1 subsurface_radius=0.02,0.01,0.005\nobj Floor mesh=floor mat=m"),
            ("fur", "mat m base=0,0,0 rough=1 specular=0\nmat h base=0.7,0.6,0.5 rough=0.4\nobj Floor mesh=floor mat=m scale=0.2,0.2,1\n\
                     strands Floor count=60000 length=0.05 width=0.004 mat=h"),
            ("toon", "ramp r linear 0:0,0,0 1:1,1,1\nmat m base=0.8,0.8,0.8 toon=r\nobj Floor mesh=floor mat=m"),
        ] {
            let light = "light L point power=400 pos=0,0,3 radius=0.05";
            let open = floor(&mut s, &req, t, light, false);
            let shadow = floor(&mut s, &req, t, light, true);
            let off = floor(&mut s, &req, t, &format!("{light} shadow=off"), true);
            eprintln!("{mode} {what}: open {open:.4}, under a lid {shadow:.4}, shadow=off {off:.4}");
            assert!(open > 0.05 && shadow < 0.15 * open, "{mode} {what}: {open:.4} {shadow:.4}");
            // no light is lost in the surface's own shadow either: `off` may be brighter where fur shades itself
            assert!(off / open > 0.97 && off / open < if what == "fur" { 3.0 } else { 1.03 }, "{mode} {what}: {open:.4} {off:.4}");
        }
    }
}

/// `light X only=A`: it lights A as before and nothing else, not even over a bounce ray that finds the lamp; others still
/// shadow it. Skin, fur, toon and mirrors take their light in places of their own, and a scene of many objects merges those
/// that stand still.
#[test]
fn a_light_for_one_object_leaves_the_others_dark() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    // more than a session keeps apart: what stands still and has a mesh of its own is merged, the floor too
    let mut many = format!("{GREY}\nmesh c cube size=0.1");
    for i in 0..4100 {
        many += &format!("\nobj C{i} mesh=c mat=black pos={},{},0", 0.2 * f64::from(i % 64) - 6.4, 9.0 + 0.2 * f64::from(i / 64));
    }
    for i in 0..4 {
        many += &format!("\nmesh d{i} cube size=0.1\nobj D{i} mesh=d{i} mat=black pos={i},-9,0");
    }
    let mut bad = vec![];
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 256) }), ("fast", RenderRequest::fast_final(N, N, 32))] {
        for (what, t) in [
            ("floor", GREY),
            ("floor among many", many.as_str()),
            ("metal", "mat m base=0.1,0.1,0.1 metal=1 rough=0.3\nobj Floor mesh=floor mat=m"),
            ("skin", "mat m base=0.8,0.5,0.4 rough=1 specular=0 subsurface=1 subsurface_radius=0.02,0.01,0.005\nobj Floor mesh=floor mat=m"),
            ("fur", "mat m base=0,0,0 rough=1 specular=0\nmat h base=0.7,0.6,0.5 rough=0.4\nobj Floor mesh=floor mat=m scale=0.2,0.2,1\n\
                     strands Floor count=60000 length=0.05 width=0.004 mat=h"),
            ("toon", "ramp r linear 0:0,0,0 1:1,1,1\nmat m base=0.8,0.8,0.8 toon=r\nobj Floor mesh=floor mat=m"),
        ] {
            let t = format!("{t}\nobj Up pos=0,0,0\nobj Other parent=Up mesh=lid mat=black pos=0,0,-5");
            let light = "light L area power=60 size=0.5,0.5 pos=0,0,3";
            let mut look = |only: &str, lid: bool| floor(&mut s, &req, &t, &format!("{light}{only}"), lid);
            let (open, its, not, both, under) =
                (look("", false), look(" only=Floor", false), look(" only=Up", false), look(" only=Up,Floor", false), look(" only=Floor", true));
            eprintln!("{mode} {what}: {open:.4}, only=Floor {its:.4}, only=Up {not:.4}, both {both:.4}, under a lid {under:.4}");
            let same = |a: f64| (a / open - 1.0).abs() < 0.03;
            if !(open > 0.05 && same(its) && same(both) && not < 0.002 && under < 0.15 * open) {
                bad.push(format!("{mode} {what}"));
            }
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

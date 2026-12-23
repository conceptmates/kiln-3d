//! Gaussian splats next to meshes, in both of Kiln's modes. Needs a GPU (skips without one unless `KILN_REQUIRE_GPU=1`);
//! run it alone on the card.

use kiln_io::{convert, import::ImportOpts};
use kiln_render::{Assets, Denoise, RenderRequest, Session};

const N: u32 = 64;

/// Place (right, up, away from the viewer), size, display colour, opacity.
type Splat = ([f32; 3], f32, [f32; 3], f32);

/// Flat round splats as a training tool writes them: y points down, z away from the viewer.
fn ply(splats: &[Splat]) -> Vec<u8> {
    let names = "x y z f_dc_0 f_dc_1 f_dc_2 opacity scale_0 scale_1 scale_2 rot_0 rot_1 rot_2 rot_3";
    let mut b = format!("ply\nformat binary_little_endian 1.0\nelement vertex {}\n", splats.len());
    names.split(' ').for_each(|n| b += &format!("property float {n}\n"));
    let mut b = (b + "end_header\n").into_bytes();
    for ([x, up, away], size, rgb, alpha) in splats {
        let dc = rgb.map(|c| (c - 0.5) / 0.282_094_8);
        let a = (alpha / (1.0 - alpha).max(1e-6)).ln();
        let v = [*x, -up, *away, dc[0], dc[1], dc[2], a, size.ln(), size.ln(), -7.0, 1.0, 0.0, 0.0, 0.0];
        b.extend(v.iter().flat_map(|x| x.to_le_bytes()));
    }
    b
}

fn linear(v: f64) -> f64 {
    if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
}

/// Left: a soft splat over nothing, and one in front of another. Right: a splat between two glowing boxes. Every pixel is
/// what the bell curves say, with the splats' own object moved and scaled.
#[test]
fn splats_hide_and_are_hidden() {
    let mut s = match Session::new() {
        Ok(s) => s,
        Err(e) if std::env::var("KILN_REQUIRE_GPU").is_ok_and(|v| v == "1") => panic!("{e}"),
        Err(e) => return kiln_skip::skip(format!("{e}")),
    };
    let dir = std::env::temp_dir().join(format!("kiln-splats-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (red, green, wall) = ([0.8, 0.2, 0.1], [0.1, 0.9, 0.3], [0.9, 0.8, 0.3]);
    // twice as large as they are shown, and half a metre too low
    let at = |x: f32, z: f32, y: f32| [2.0 * x, 2.0 * (z - 0.5), 2.0 * y];
    let list: [Splat; 4] = [
        (at(-0.5, -0.5, 0.0), 0.4, red, 0.9),
        (at(-0.5, 0.5, 0.5), 0.6, red, 0.99),
        (at(-0.5, 0.5, 0.0), 0.6, green, 0.5),
        (at(0.5, 0.0, 0.0), 0.5, wall, 0.95),
    ];
    std::fs::write(dir.join("scan.ply"), ply(&list)).unwrap();
    let o = ImportOpts { base: Some(dir.clone()), ..ImportOpts::default() };
    let r = convert::import_file(&dir.join("scan.ply"), &o, convert::How::default()).unwrap();
    let kiln_ir::MeshSrc::Ref(file) = &r.scene.meshes[0].src else { panic!() };
    let text = format!(
        "kiln 1\nscene t\nrender res={N}x{N} view=Standard\nworld color=0,0,0 reflect=0\nmat W base=1,1,1,0 alpha=blend\n\
         mat F base=0,0,0 specular=0 emit=0,0.6,0\nmat B base=0,0,0 specular=0 emit=0,0,0.7\nmesh scan from \"{file}\" mat=W\nmesh b cube size=1\n\
         obj Scan mesh=scan pos=0,0,0.5 scale=0.5\nobj Front mesh=b mat=F pos=0.5,-1,0.5 scale=1,0.1,1\nobj Back mesh=b mat=B pos=0.5,1,0 scale=1,0.1,2\n\
         cam C pos=0,-5,0 rot=90,0,0 ortho=2\n"
    );
    let scene = kiln_lang::parse(&text).unwrap();
    // what the picture should be at the middle of a pixel, linear
    let want = |x: u32, y: u32| -> [f64; 3] {
        let (px, py) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
        let bell = |cx: f64, cz: f64, size: f64, a: f64| {
            let q = ((px - 32.0 - 32.0 * cx).powi(2) + (py - 32.0 + 32.0 * cz).powi(2)) / ((32.0 * size).powi(2) + 0.2);
            if q < 9.0 { a * (-0.5 * q).exp() } else { 0.0 }
        };
        let over = |list: &[(f64, [f32; 3])], behind: [f64; 3]| -> [f64; 3] {
            let (mut c, mut tr) = ([0.0f64; 3], 1.0f64);
            for (a, rgb) in list {
                (0..3).for_each(|i| c[i] += tr * a * f64::from(rgb[i]));
                tr *= 1.0 - a;
            }
            std::array::from_fn(|i| linear(c[i] / (1.0 - tr).max(1e-9)) * (1.0 - tr) + tr * behind[i])
        };
        match (x < 32, y < 32) {
            (true, false) => over(&[(bell(-0.5, -0.5, 0.2, 0.9), red)], [0.0; 3]),
            (true, true) => over(&[(bell(-0.5, 0.5, 0.3, 0.5), green), (bell(-0.5, 0.5, 0.3, 0.99), red)], [0.0; 3]),
            (false, true) => [0.0, 0.6, 0.0],
            (false, false) => over(&[(bell(0.5, 0.0, 0.25, 0.95), wall)], [0.0, 0.0, 0.7]),
        }
    };
    for (mode, req) in [("pt", RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(N, N, 64) }), ("fast", RenderRequest::fast_final(N, N, 16))] {
        s.load(&scene, &mut Assets::new(&dir)).unwrap();
        let f = s.render(&req).unwrap();
        let mut worst = (0.0f64, 0, 0, [0.0; 3], [0.0; 3]);
        for y in 0..N {
            // where no other splat reaches, and off the edges of the boxes
            for x in (4..24).chain(36..62).filter(|_| (2..24).contains(&y) || (45..62).contains(&y)) {
                let i = ((y * N + x) * 4) as usize;
                let got: [f64; 3] = std::array::from_fn(|c| linear(f64::from(f.rgba[i + c]) / 255.0));
                let w = want(x, y);
                let d = (0..3).map(|c| (got[c] - w[c]).abs()).fold(0.0, f64::max);
                if d > worst.0 {
                    worst = (d, x, y, got, w);
                }
            }
        }
        eprintln!("{mode}: off by {:.4} at {},{}: {:.3?} instead of {:.3?}", worst.0, worst.1, worst.2, worst.3, worst.4);
        assert!(worst.0 < 0.02, "{mode}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

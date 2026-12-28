//! Test pictures for the tuning of a film: samples that are kept, put together and finished as the film's frames are. Needs a GPU
//! (skips without one unless `KILN_REQUIRE_GPU=1`).

use kiln_render::{Assets, Denoise, Frame, RenderRequest, Session, Tile};

const W: u32 = 320;
const H: u32 = 192;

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

/// A box over a floor; `extra` adds lines (tracks, another camera, a compositor).
fn room(extra: &str) -> String {
    format!(
        "kiln 1\nscene trial\ntimeline fps=30 frames=0..29\nrender res={W}x{H} view=Standard shutter=0.5\n\
         world color=0.2,0.22,0.25 strength=1\nmat grey base=0.5,0.5,0.5 rough=0.8\n\
         mat red base=0.7,0.12,0.08 rough=0.3\nmesh floor plane size=12\nmesh box cube size=0.6\n\
         obj Floor mesh=floor mat=grey\nobj Box mesh=box pos=0,0,0.3 mat=red\n\
         obj Post mesh=box pos=-0.8,1.2,0.6 scale=0.3,0.3,2 mat=red\nlight Sun sun strength=2 rot=40,0,30\n\
         light Lamp area size=1,1 power=60 pos=1.5,-1,2.5 rot=0,30,0\ncam C pos=0,-4.2,1.5 rot=78,0,0\n{extra}\n"
    )
}

fn load(s: &mut Session, text: &str) {
    let scene = kiln_lang::parse(text).unwrap_or_else(|e| panic!("{e:?}"));
    s.load(&scene, &mut Assets::new(".")).unwrap();
}

const BOX: &str = "clip move\ntrack move Box.pos linear 0:-2,0,0.3 10:2,0,0.3";
const CAM: &str = "clip dolly\ntrack dolly C.pos linear 0:-1.5,-4.2,1.5 10:1.5,-4.2,1.5";
const COMP: &str = "comp g glare type=bloom quality=high threshold=0.5\ncomp up exposure ev=0.5";

fn raw(spp: u32) -> RenderRequest {
    RenderRequest { denoise: Denoise::Off, ..RenderRequest::pt(W, H, spp) }
}

/// Root of the mean square of the difference inside `area` and beside it, on the picture as shown.
fn off(a: &Frame, b: &Frame, area: &[Tile]) -> [f64; 2] {
    let mut sum = [[0.0f64; 2]; 2];
    for (i, (p, q)) in a.rgba.chunks(4).zip(b.rgba.chunks(4)).enumerate() {
        let (x, y) = (i as u32 % W, i as u32 / W);
        let inside = area.iter().any(|t| (t.x..t.x + t.w).contains(&x) && (t.y..t.y + t.h).contains(&y));
        let to = &mut sum[usize::from(!inside)];
        to[0] += (0..3).map(|c| (f64::from(p[c]) - f64::from(q[c])).powi(2)).sum::<f64>() / 3.0;
        to[1] += 1.0;
    }
    sum.map(|s| (s[0] / s[1].max(1.0)).sqrt())
}

#[test]
fn a_frame_of_the_film_comes_out_of_its_own_samples() {
    let Some(mut s) = session() else { return };
    // the program for pieces, compiled before anything is timed
    s.warm_tiles(0).unwrap();
    let mut kinds = vec![Denoise::Off];
    kinds.extend(s.oidn().is_ok().then_some(Denoise::Oidn));
    for (name, extra) in [("still", ""), ("box", BOX), ("camera", CAM), ("comp", &format!("{BOX}\n{COMP}"))] {
        load(&mut s, &room(extra));
        s.set_frame(5).unwrap();
        for &denoise in &kinds {
            let req = RenderRequest { denoise, ..RenderRequest::pt(W, H, 12) };
            let film = s.render(&req).unwrap();
            let blur = s.last_motion().map(|m| m.poses);
            assert_eq!(blur.is_some(), name != "still");
            let (same, sum, took) = s.render_raw(&req).unwrap();
            assert!(same.rgba == film.rgba && s.last_motion().map(|m| m.poses) == blur, "{name} {denoise:?}");
            let (again, t) = s.finish_raw(&req, &sum, &[], true).unwrap();
            eprintln!("{name} {denoise:?}: the frame {took:.4?}, finished alone {t:.4?}, {blur:?} moments");
            assert!(again.rgba == film.rgba, "{name} {denoise:?}: {:?}", off(&again, &film, &[]));
            // no rays, no moments of the shutter
            assert!(s.last_motion().is_none() && t.trace < 0.1 * took.trace + 0.0005, "{t:?} {took:?}");
            assert!(took.wall >= took.trace + took.denoise && took.trace > 0.0, "{took:?}");
            // the film goes on as if nothing had been
            assert!(s.render(&req).unwrap().rgba == film.rgba && s.last_motion().map(|m| m.poses) == blur);
        }
    }
}

#[test]
fn pieces_get_the_samples_of_the_whole_picture() {
    let Some(mut s) = session() else { return };
    let area = [Tile { x: 32, y: 64, w: 96, h: 96 }, Tile { x: 192, y: 32, w: 64, h: 64 }, Tile { x: 300, y: 160, w: 20, h: 32 }];
    let truth = |s: &mut Session| s.trace_raw(&raw(1024), 99, &[]).unwrap().0;
    for extra in ["", BOX, CAM] {
        load(&mut s, &room(extra));
        s.set_frame(5).unwrap();
        let film = s.render(&raw(12)).unwrap();
        for spp in [4, 24] {
            let (whole, _) = s.trace_raw(&raw(spp), 7, &[]).unwrap();
            let (part, took) = s.trace_raw(&raw(spp), 7, &area).unwrap();
            assert_eq!((part.spp(), part.size(), part.area()), (spp, [W, H], &area[..]));
            assert!(part == whole.cut(&area).unwrap(), "{extra} {spp}");
            assert!(s.trace_raw(&raw(spp), 8, &area).unwrap().0 != part, "other random numbers");
            assert!(took.denoise < 0.001, "{took:?}");
        }
        // 8 samples everywhere and 24 more in the pieces are as good there as 32 at once
        let truth = truth(&mut s);
        let mut show = |sum: &_, add: &[&_], with| s.finish_raw(&raw(8), sum, add, with).unwrap().0;
        let clean = show(&truth, &[], true);
        let (ground, _) = s.trace_raw(&raw(8), 1, &[]).unwrap();
        let (more, _) = s.trace_raw(&raw(24), 2, &area).unwrap();
        let (once, _) = s.trace_raw(&raw(32), 3, &[]).unwrap();
        let mut show = |sum: &_, add: &[&_], with| s.finish_raw(&raw(8), sum, add, with).unwrap().0;
        let [few, joined, alone, at_once] = [(&ground, vec![], true), (&ground, vec![&more], true), (&ground, vec![&more], false), (&once, vec![], true)]
            .map(|(g, add, with)| off(&show(g, &add, with), &clean, &area));
        eprintln!("8 samples {few:.2?}, 24 more in the pieces {joined:.2?}, those alone {alone:.2?}, 32 at once {at_once:.2?}");
        assert!(joined[0] < 1.15 * at_once[0] && joined[0] < 0.75 * few[0] && joined[1] == few[1], "{joined:?} {at_once:?} {few:?}");
        assert!(alone[0] > joined[0] && alone[0] < 1.4 * at_once[0] && alone[1] == few[1], "{alone:?}");
        assert!(s.render(&raw(12)).unwrap().rgba == film.rgba, "the film goes on as before");
    }
}

#[test]
fn what_cannot_be_tried_says_so_and_changes_nothing() {
    let Some(mut s) = session() else { return };
    load(&mut s, &room(&format!("{BOX}\n{COMP}")));
    s.set_frame(5).unwrap();
    s.set_shutter(Some(0.25));
    let film = s.render(&raw(8)).unwrap();
    let (sum, _) = s.trace_raw(&raw(8), 1, &[]).unwrap();
    let piece = [Tile { x: 0, y: 0, w: 32, h: 32 }];
    let (part, _) = s.trace_raw(&raw(8), 1, &piece).unwrap();
    let small = RenderRequest { width: W / 2, ..raw(8) };
    for bad in [
        s.trace_raw(&raw(8), 1, &[Tile { x: W - 8, ..piece[0] }]).err(),
        s.trace_raw(&raw(8), 1, &[piece[0], piece[0]]).err(),
        s.trace_raw(&RenderRequest::fast(W, H), 1, &[]).err(),
        s.trace_raw(&RenderRequest { denoise: Denoise::Kiln, ..raw(8) }, 1, &[]).err(),
        s.finish_raw(&small, &sum, &[], true).err(),
        s.finish_raw(&raw(8), &part, &[], true).err(),
        s.map(&raw(8), &part, 32).err(),
    ] {
        eprintln!("{}", bad.expect("an error"));
    }
    assert!(s.render(&raw(8)).unwrap().rgba == film.rgba);
    // a scout and the maps leave no trace either, nor does what is asked ahead
    s.scout(&raw(8)).unwrap();
    s.map(&raw(8), &sum, 32).unwrap();
    s.ahead(&(0..30).collect::<Vec<_>>(), &raw(8)).unwrap();
    assert!(s.render(&raw(8)).unwrap().rgba == film.rgba);
    load(&mut s, &room("comp out mix in=render b=1,0,0,1 fac=mask:Box"));
    let e = s.trace_raw(&raw(8), 1, &[]).unwrap_err().to_string();
    assert!(e.contains("layers"), "{e}");
}

#[test]
fn rows_tell_what_the_film_will_do() {
    let Some(mut s) = session() else { return };
    // a box that crosses and stops, a camera that drives, then a cut to one that stands, and a lamp that jumps
    let film = room(
        "cam D pos=2,-4,1.5 rot=78,0,25\nshot one frames=0..14 cam=C\nshot two frames=15..29 cam=D\nclip go\n\
         track go Box.pos linear 0:-2,0,0.3 6:1,0,0.3\ntrack go C.pos linear 0:0,-4.2,1.5 8:0,-4.2,1.5 14:0.6,-4.2,1.5\n\
         track go Lamp.power step 0:60 22:90",
    );
    load(&mut s, &film);
    let rows = s.ahead(&(0..30).collect::<Vec<_>>(), &raw(24)).unwrap();
    assert_eq!(rows.iter().map(|r| r.frame).collect::<Vec<_>>(), (0..30).collect::<Vec<_>>());
    for f in [2i64, 4, 7, 10, 12, 16, 25] {
        s.render_frame(f, &raw(24)).unwrap();
        let (row, m) = (rows[f as usize], s.last_motion());
        eprintln!("{row:?} {m:?}");
        match m {
            Some(m) => {
                assert!((row.open - m.motion_px).abs() < 0.1 * m.motion_px + 0.3, "{row:?} {m:?}");
                assert!(jolteon_gpu::kiln_motion_split(24, row.poses).0.abs_diff(m.poses) < 2, "{row:?} {m:?}");
            }
            None => assert!(row.poses == 1 && row.open == 0.0, "{row:?}"),
        }
    }
    let at = |f: fn(&kiln_render::Ahead) -> bool| rows.iter().filter(|r| f(r)).map(|r| r.frame).collect::<Vec<_>>();
    assert_eq!(at(|r| r.things_move), (0..6).collect::<Vec<_>>());
    assert_eq!(at(|r| r.camera_moves), (8..14).collect::<Vec<_>>());
    assert_eq!(at(|r| r.lamps_change), [21]);
    // the cut is a jump of the camera, but nothing that the shutter sees
    assert!(rows[14].goes[0] > 1.0 && (rows[14].goes[1] - 25.0).abs() < 4.0 && rows[14].way == 0.0, "{:?}", rows[14]);
    assert!((rows[10].goes[0] - 0.1).abs() < 1e-3 && rows[10].goes[1] < 0.01, "{:?}", rows[10]);
    // a frame has its own grain where the camera moves, a moment between two frames too, and the usual one where it stands
    let mut shot = |f: i64, at: Option<f64>, goes: bool| {
        s.set_grain(at, goes).unwrap();
        s.render_frame(f, &raw(24)).unwrap().rgba
    };
    let [plain, own, later] = [None, Some(10.0), Some(10.25)].map(|at| shot(10, at, false));
    assert!(own != plain && later != plain && later != own && shot(10, Some(10.0), false) == own);
    // unless one says that it goes: a bone or a constraint may lead it
    let plain = shot(4, None, false);
    assert!(shot(4, Some(4.0), false) == plain && shot(4, Some(4.0), true) != plain);
}

#[test]
fn a_tuned_picture_takes_fewer_moments() {
    let Some(mut s) = session() else { return };
    load(&mut s, &room(BOX));
    // the box goes about 65 px in this time: 32 or 64 moments are wanted
    s.set_shutter(Some(1.5));
    let [usual, tuned] = [false, true].map(|fewer| {
        s.render_frame(5, &RenderRequest { fewer, ..raw(24) }).unwrap();
        s.last_motion().unwrap().poses
    });
    assert!(tuned >= 24 && usual == 2 * tuned, "{usual} {tuned}");
}

#[test]
fn a_map_finds_the_fast_thing_and_a_scout_the_dark() {
    let Some(mut s) = session() else { return };
    load(&mut s, &room(BOX));
    s.set_frame(5).unwrap();
    let (sum, _) = s.trace_raw(&raw(8), 1, &[]).unwrap();
    let [fine, way] = s.map(&raw(8), &sum, 32).unwrap();
    assert!([&fine, &way].iter().all(|m| m.len() == 60 && m.iter().all(|v| v.is_finite() && *v >= 0.0)));
    // the box is in the middle of the picture and goes from left to right; nothing else moves
    let row = |m: &[f32], y: usize| m[y * 10..(y + 1) * 10].to_vec();
    eprintln!("fine {fine:.3?}\nway {way:.1?}");
    assert!((0..6).any(|y| row(&way, y)[4..6].iter().all(|v| *v > 8.0)) && (0..6).all(|y| row(&way, y)[0] == 0.0 && row(&way, y)[9] == 0.0));
    let day = s.scout(&raw(8)).unwrap().expect("light");
    // whatever was drawn before it
    s.set_grain(Some(5.0), true).unwrap();
    assert_eq!(s.scout(&raw(8)).unwrap(), Some(day));
    let night = RenderRequest { exposure_ev: Some(-12.0), ..raw(8) };
    assert!(day > 0.0 && s.scout(&night).unwrap().is_none(), "{day}");
}

/// The denoiser scales a picture by its brightness. Numbers that say how far this depends on the samples.
#[test]
fn the_scale_of_the_denoiser_hardly_depends_on_the_samples() {
    let Some(mut s) = session() else { return };
    // by day, and at night with one small lamp
    let day = room(BOX);
    let night = day.replace("color=0.2,0.22,0.25", "color=0.002,0.002,0.003").replace("sun strength=2", "sun strength=0").replace("size=1,1 power=60", "size=0.1,0.1 power=4");
    for (name, text) in [("day", day), ("night", night)] {
        load(&mut s, &text);
        s.set_frame(5).unwrap();
        let scale = |s: &mut Session, spp, seed| s.trace_raw(&raw(spp), seed, &[]).unwrap().0.denoiser_scale().unwrap();
        let best = scale(&mut s, 1024, 5);
        let all: Vec<(u32, f32)> = [8, 16, 24, 64, 256].into_iter().map(|n| (n, scale(&mut s, n, 1) / best)).collect();
        eprintln!("{name}: scale {best:.3} with 1024 samples; {all:.4?} of it");
        assert!(all.iter().all(|a| (a.1 - 1.0).abs() < 0.03), "{name}: {all:?}");
    }
}

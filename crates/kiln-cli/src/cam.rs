//! `kiln cam`: what the cameras of a scene show, better places for them, and what goes wrong while they play.
use kiln_io::{glb::Assets, shots, views};
use kiln_ir::{ObjKind, Scene};
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "usage: kiln cam <scene.kiln> [Camera]            one line a camera: subject, what is cut or hides it, a fix
       kiln cam <scene.kiln> [Camera] check      what goes wrong over the timeline
       kiln cam <scene.kiln> [Camera] places     other places for a camera with shot=, best first (up to 9)
       kiln cam <scene.kiln> [Camera] sheet [-o sheet.png]   the same as one picture
       kiln cam <scene.kiln> [Camera] use <N>    write place N into the camera's line";

pub fn run(raw: &[String]) -> ExitCode {
    if raw.is_empty() || raw.iter().any(|a| a == "-h" || a == "--help") {
        println!("{USAGE}");
        return if raw.is_empty() { ExitCode::from(2) } else { ExitCode::SUCCESS };
    }
    match go(raw) {
        Ok(t) => {
            println!("{t}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("kiln cam: {e}");
            ExitCode::from(2)
        }
    }
}

fn go(raw: &[String]) -> Result<String, String> {
    let path = &raw[0];
    let s = crate::load(path).map_err(|_| "the scene has errors".to_string())?;
    let mut rest = raw[1..].iter().map(String::as_str).peekable();
    let words = ["check", "places", "sheet", "use"];
    let cams: Vec<&kiln_ir::Object> = s.objects.iter().filter(|o| matches!(o.kind, ObjKind::Camera(_))).collect();
    let named = match rest.peek() {
        Some(n) if !words.contains(n) => {
            let n = rest.next().unwrap_or_default();
            let names = || cams.iter().map(|c| c.name.as_str()).collect::<Vec<_>>().join(" ");
            Some(*cams.iter().find(|c| c.name == n).ok_or_else(|| format!("no camera '{n}'; there is {}", names()))?)
        }
        _ => None,
    };
    let dir = Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let mut assets = Assets::new(dir);
    let io = |e: kiln_io::Error| e.to_string();
    let word = rest.next();
    if matches!(word, None | Some("check")) {
        let id = named.map(|c| c.id);
        let (l, none) = match word {
            None => (views::report(&s, id, &mut assets).map_err(io)?, "no camera has a subject"),
            _ => (views::check(&s, id, &mut assets).map_err(io)?, "ok: nothing goes wrong"),
        };
        return Ok(if l.is_empty() { none.into() } else { l.join("\n") });
    }
    let shot = |o: &kiln_ir::Object| matches!(&o.kind, ObjKind::Camera(c) if c.shot.is_some());
    let cam = named.or_else(|| cams.iter().copied().find(|c| shot(c))).filter(|c| shot(c));
    let cam = cam.ok_or("places are found for a camera with a shot, e.g. cam Hero shot=closeup of=Rabbit")?;
    let all = shots::places_of(&s, cam.id, 9, &mut assets).map_err(io)?;
    match word {
        Some("use") => {
            let n = rest.next().and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=all.len()).contains(n));
            let n = n.ok_or_else(|| format!("which one? 1 to {}", all.len()))?;
            let p = &all[n - 1];
            let said = |e: kiln_lang::filetext::Denied| { let (code, msg, hint) = e.says(path); format!("{code}: {msg}; {hint}") };
            let _one = kiln_lang::filetext::hold(Path::new(path)).map_err(said)?;
            let seen = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            let (text, line) = rewrite(&seen, &cam.name, p.asks).ok_or("its line was not found in the file")?;
            let new = kiln_lang::seq::parse_scene(&text).map_err(|e| format!("not written: {:?}", e.first()))?;
            kiln_lang::filetext::replace(Path::new(path), &seen, &text).map_err(said)?;
            // the solver starts from what the line asks for now; it may still go on to a freer place
            let id = new.objects.iter().find(|o| o.name == cam.name).map(|o| o.id).ok_or("the camera is gone")?;
            let now = shots::places_of(&new, id, 1, &mut assets).map_err(io)?;
            let off = now.first().map_or(0.0, |q| (0..3).map(|k| (q.pos[k] - p.pos[k]).powi(2)).sum::<f64>().sqrt());
            Ok(if off > 0.1 * p.focus.max(0.1) { format!("{line}\nit stands {off:.2} m from place {n}: something is still in the way there") } else { line })
        }
        w => {
            let list = all.iter().enumerate().map(|(i, p)| text(&s, i + 1, p)).collect::<Vec<_>>().join("\n");
            if w == Some("sheet") {
                let out = match (rest.next(), rest.next()) {
                    (Some("-o"), Some(f)) => f.to_string(),
                    _ => format!("{}-{}-places.png", path.trim_end_matches(".kiln"), cam.name),
                };
                kiln_mcp::backend::may_write(Path::new(&out), false).map_err(|e| kiln_mcp::out::errors(&[e.into()]))?;
                sheet(&s, cam.id, &all, &mut assets, Path::new(&out))?;
                return Ok(format!("{list}\n{out}: 1 to {}; kiln cam {path} {} use <N>", all.len(), cam.name));
            }
            Ok(list)
        }
    }
}

fn text(s: &Scene, n: usize, p: &shots::Solved) -> String {
    let by = p.blocker.and_then(|b| s.object(b)).map_or(String::new(), |o| format!(" ({} hides it)", o.name));
    let by = if p.visible < 0.95 { by } else { String::new() };
    let side = if p.moved == [0.0; 2] { "as asked".into() } else { format!("{:+}° around {:+}° up", p.moved[0], p.moved[1]) };
    format!("{n}: {side}, {:.0}% high, {:.0}% seen{by}{}", 100.0 * p.fill[1], 100.0 * p.visible, if p.cost >= 3.0 { ", tight" } else { "" })
}

/// The text with `side=` and `angle=` set in the line of the camera `name`, and that line.
fn rewrite(text: &str, name: &str, [side, angle]: [f64; 2]) -> Option<(String, String)> {
    use kiln_lang::edit;
    // every other line stays byte for byte, also its line end
    let mut lines: Vec<String> = text.split_inclusive('\n').map(String::from).collect();
    let mine = |l: &&mut String| {
        let t = edit::tokens(l);
        let named = |t: &edit::Tok| t.text.trim_matches('"').replace("\\\"", "\"") == name;
        t.first().is_some_and(|t| matches!(t.text.as_str(), "cam" | "camera")) && t.get(1).is_some_and(named) && t.iter().any(|t| t.text.starts_with("shot"))
    };
    let whole = lines.iter_mut().find(mine)?;
    let l = whole.trim_end_matches(['\n', '\r']).to_string();
    let end = whole[l.len()..].to_string();
    // the note behind a line stays there
    let note = l.char_indices().scan(false, |q, (i, c)| { *q ^= c == '"'; Some((i, c, *q)) }).find(|(i, c, q)| *c == '#' && !q && (*i == 0 || l[..*i].ends_with([' ', '\t'])));
    let (own, note) = note.map_or((l.as_str(), ""), |(i, ..)| l.split_at(i));
    let gap = &own[own.trim_end().len()..];
    let set = format!("cam {} side={} angle={}", edit::name(name), edit::short(side), edit::short(angle));
    let new = edit::patch_line(own.trim_end(), &set).ok()?;
    let l = if note.is_empty() { new } else { format!("{new}{gap}{note}") };
    *whole = format!("{l}{end}");
    Some((lines.concat(), l))
}

#[cfg(feature = "render")]
fn sheet(s: &Scene, cam: kiln_ir::Id, all: &[shots::Solved], assets: &mut Assets, out: &Path) -> Result<(), String> {
    use kiln_ir::math::quat_to_mat3;
    let say = |e: kiln_render::RenderError| e.to_string();
    let mut s = s.clone();
    s.timeline.shots.clear();
    s.objects.iter_mut().filter(|o| o.id != cam && matches!(o.kind, ObjKind::Camera(_))).for_each(|o| o.kind = ObjKind::Empty);
    let mut r = kiln_render::Session::new().map_err(say)?;
    r.load(&s, assets).map_err(say)?;
    let frame = all.first().map_or(s.timeline.start, |p| p.frame);
    r.set_frame(i64::from(frame)).map_err(say)?;
    let base = *r.scene_camera().map_err(say)?;
    let (w, h) = (f64::from(s.render.res[0].max(1)), f64::from(s.render.res[1].max(1)));
    let k = 384.0 / w.max(h);
    let req = kiln_render::RenderRequest::fast_final(((w * k) as u32).max(16), ((h * k) as u32).max(16), 16);
    let mut tiles = vec![];
    for p in all {
        let m = quat_to_mat3(p.quat);
        let mut c = base;
        let at = |a: [f64; 3]| kiln_render::Vec3::new(a[0] as f32, a[1] as f32, a[2] as f32);
        c.pos = at(p.pos);
        c.target = at(std::array::from_fn(|i| p.pos[i] - m[i][2]));
        c.up = at(std::array::from_fn(|i| m[i][1]));
        c.focus_distance = p.focus as f32;
        r.set_camera_override(Some(c));
        let f = r.render(&req).map_err(say)?;
        let mut t = kiln_oracle::Image { w: f.width, h: f.height, rgba: f.rgba };
        kiln_mcp::preview::number(&mut t, tiles.len() + 1);
        tiles.push(t);
    }
    let png = kiln_mcp::preview::sheet(&tiles, 384);
    std::fs::write(out, kiln_mcp::backend::png_bytes(&png)).map_err(|e| e.to_string())
}

#[cfg(not(feature = "render"))]
fn sheet(_: &Scene, _: kiln_ir::Id, _: &[shots::Solved], _: &mut Assets, _: &Path) -> Result<(), String> {
    Err("this kiln was built without `render`; `places` lists them".into())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_place_goes_into_the_line() {
        let t = "kiln 1\ncam Hero shot=full of=It side=left lens=35\ncam B shot=full of=It # hero \"shot\"\ncam \"My Cam\" shot = full of = It\n";
        let (t, l) = super::rewrite(t, "Hero", [65.0, 14.0]).unwrap();
        assert_eq!(l, "cam Hero shot=full of=It lens=35 side=65 angle=14");
        assert!(t.contains(&l));
        let (_, l) = super::rewrite(&t, "B", [-170.0, 4.0]).unwrap();
        assert_eq!(l, "cam B shot=full of=It side=-170 angle=4 # hero \"shot\"");
        let (_, l) = super::rewrite(&t, "My Cam", [10.0, 4.0]).unwrap();
        assert_eq!(l, "cam \"My Cam\" shot=full of=It side=10 angle=4");
        let t = "# top\r\ncam B shot=full of=It\t# hero\r\nobj  It # last";
        let (t, _) = super::rewrite(t, "B", [10.0, 4.0]).unwrap();
        assert_eq!(t, "# top\r\ncam B shot=full of=It side=10 angle=4\t# hero\r\nobj  It # last");
    }
}

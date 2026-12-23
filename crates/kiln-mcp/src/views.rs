//! What the cameras an edit touched show now (`kiln_io::views`), so the agent need not render to know.
use crate::text::{kv, tokens, unquote};
use kiln_io::{glb::Assets, shots, stage::Film, views};
use kiln_ir::{math::quat_to_euler, shot::Blur, Camera, Id, ObjKind, Scene};
use std::path::Path;

/// Words that place a camera with numbers.
const PLACE: [&str; 5] = ["pos", "rot", "aim", "target", "look_at"];
/// Words of a shot.
pub const SHOT: [&str; 8] = ["shot", "of", "over", "side", "angle", "place", "dutch", "when"];

/// `cam X pos=…` on a camera that a shot places: from here on it stands where the edit says. The statement with the rest of what
/// the shot did written out (place, aim at its subject, lens, blur); [`crate::text::merge`] then takes the shot's words off the line.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh m cube size=1\nobj Box mesh=m\ncam C shot=portrait of=Box\n").unwrap();
/// let f = |st: &str| kiln_mcp::views::by_hand(st, &s, std::path::Path::new("."));
/// assert_eq!(f("cam C pos=0,-5,1"), "cam C pos=0,-5,1 aim=Box lens=85 blur=strong sharp=Box");
/// assert_eq!(f("cam C pos=0,-5,1 target=0,0,0 lens=35 fstop=4"), "cam C pos=0,-5,1 target=0,0,0 lens=35 fstop=4");
/// assert!(f("cam C aim=0,0,0").contains(" pos="));
/// assert_eq!(f("cam C lens=50"), "cam C lens=50");
/// // other names of the same keys, and steps from where the shot put it
/// assert_eq!(f("cam C location=0,-5,1"), f("cam C pos=0,-5,1"));
/// let z = |st: &str| f(st).split("pos=").nth(1).unwrap().split([',', ' ']).nth(2).unwrap().parse::<f64>().unwrap();
/// assert!((z("cam C pos+=0,0,2") - z("cam C rotation=80,0,0") - 2.0).abs() < 1e-6);
/// assert!(!f("cam C rot+=0,0,5").contains('+'));
/// ```
pub fn by_hand(st: &str, s: &Scene, dir: &Path) -> String {
    let t = tokens(st);
    let key = |k: &str| kiln_lang::edit::canon_key("cam", k.trim_end_matches('+')).unwrap_or_else(|| k.into());
    let has = |k: &[&str]| t.iter().any(|t| kv(&t.text).is_some_and(|(n, _)| k.contains(&key(n).as_str())));
    if t.first().is_none_or(|t| crate::text::keyword(&t.text) != "cam") || has(&["shot"]) || !has(&PLACE) {
        return st.into();
    }
    let name = t.get(1).map(|t| unquote(&t.text)).unwrap_or_default();
    let found = s.objects.iter().find_map(|o| match &o.kind {
        ObjKind::Camera(c) if o.name == name => Some((o, c, c.shot.as_ref()?)),
        _ => None,
    });
    let Some((o, c, shot)) = found else { return st.into() };
    let subject = shot.of.first().and_then(|i| s.object(*i)).map(|o| crate::text::quote(&o.name));
    let n = |v: f64| kiln_oracle::report::num(v, 3);
    // where it stands, in the axes of what carries it
    let at = kiln_io::stage::Stage::new(s, &mut Assets::quick(dir)).ok().and_then(|g| {
        let v = shots::solve_on(&g, Some(o.id), &mut Assets::quick(dir)).ok()?.0.pop()?;
        let (pos, quat) = shots::local(&g.s, &v, &g.tracks);
        Some(shots::Solved { pos, quat, ..v })
    });
    // `location=` is pos=, and a step goes on from where the shot put it
    let word = |t: &crate::text::Tok| -> String {
        let Some((k, v)) = kv(&t.text) else { return t.text.clone() };
        let (name, d) = (key(k), v.split(',').map(|x| x.trim().parse::<f64>()).collect::<Result<Vec<_>, _>>());
        let from = match (name.as_str(), &at) {
            ("pos", Some(a)) => a.pos,
            ("rot", Some(a)) => quat_to_euler(a.quat).map(f64::to_degrees),
            _ => return t.text.clone(),
        };
        match d {
            Ok(d) if d.len() == 3 && k.ends_with('+') => format!("{name}={}", [0, 1, 2].map(|i| n(from[i] + d[i])).join(",")),
            _ if k.ends_with('+') => t.text.clone(),
            _ => format!("{name}={v}"),
        }
    };
    let st = t.iter().map(word).collect::<Vec<_>>().join(" ");
    let mut add = vec![];
    if !has(&["pos"]) {
        if let Some(v) = &at {
            add.push(format!("pos={}", v.pos.map(n).join(",")));
        }
    }
    if !has(&PLACE[1..]) {
        match (&subject, &at) {
            (Some(o), _) => add.push(format!("aim={o}")),
            (None, Some(v)) => add.push(format!("rot={}", quat_to_euler(v.quat).map(|v| n(v.to_degrees())).join(","))),
            _ => {}
        }
    }
    if !has(&["lens", "fov"]) {
        add.push(format!("lens={}", n(f64::from(c.lens))));
    }
    if let (Some(o), Some(b), false) = (&subject, c.works_out(), has(&["blur", "sharp", "fstop", "focus", "focus_obj"])) {
        if c.blur.is_none() && b != Blur::None {
            add.push(format!("blur={}", Blur::NAMES[b as usize]));
        }
        if c.sharp.is_none() && c.dof.is_none() {
            add.push(format!("sharp={o}"));
        }
    }
    [vec![st], add].concat().join(" ")
}

/// Cameras reported after one edit.
const CAMS: usize = 3;
/// Problems over the timeline named for one of them.
const LINES: usize = 2;
/// Frames looked at for them.
const FRAMES: usize = 60;

/// The shot of a camera among `changed` that has nothing to film: `(camera, why)`.
pub fn unfilmed(s: &Scene, dir: &Path, changed: &[Id]) -> Option<(String, String)> {
    let shot = |o: &&kiln_ir::Object| matches!(&o.kind, ObjKind::Camera(c) if c.shot.is_some()) && changed.contains(&o.id);
    s.objects.iter().find(shot)?;
    let bad = Film::new(s, &mut Assets::quick(dir)).ok()?.bad;
    let (id, why) = bad.into_iter().find(|b| changed.contains(&b.0))?;
    Some((s.object(id)?.name.clone(), why))
}

/// A line for each camera that was edited, or whose shot shows something that was; for one that travels also what goes
/// wrong on the way.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nmesh m cube size=1\nobj Box mesh=m\ncam C shot=product of=Box\n").unwrap();
/// let id = |n: &str| s.objects.iter().find(|o| o.name == n).unwrap().id;
/// for n in ["C", "Box"] {
///     let t = kiln_mcp::views::lines(&s, std::path::Path::new("."), &[id(n)]);
///     assert!(t.starts_with("\nC: product Box ") && t.contains(" f/") && t.contains("Box yes"), "{t}");
/// }
/// assert_eq!(kiln_mcp::views::lines(&s, std::path::Path::new("."), &[]), "");
/// ```
pub fn lines(s: &Scene, dir: &Path, touched: &[Id]) -> String {
    let hit = |i: &Id| touched.contains(i);
    let about = |id: Id, c: &Camera| {
        hit(&id)
            || c.shot.as_ref().is_some_and(|s| s.of.iter().chain(&s.over).any(hit))
            || s.clips.iter().any(|k| hit(&k.id) && k.tracks.iter().any(|t| t.target == id))
    };
    let cams = s.objects.iter().filter(|o| matches!(&o.kind, ObjKind::Camera(c) if about(o.id, c)));
    let cams: Vec<_> = cams.collect();
    if cams.is_empty() {
        return String::new();
    }
    let mut assets = Assets::quick(dir);
    let film = match Film::new(s, &mut assets) {
        Ok(f) => f,
        Err(e) => return format!("\n! cameras: {e}"),
    };
    let moves = !film.all.is_empty() || kiln_io::rig::animated(&film.stage.s);
    let mut all = vec![];
    for o in cams.iter().take(CAMS) {
        all.extend(views::report_on(&film, Some(o.id), &mut assets).unwrap_or_default());
        if moves {
            // what is so in every frame stands in the line above
            let [a, b] = kiln_io::stage::cut_of(s, o.id);
            let ever = format!("{} f{a}..{b}: ", o.name);
            let new = |l: &String| l.strip_prefix(&ever).is_none_or(|l| l.starts_with("it ") || l.starts_with("the horizon"));
            all.extend(views::check_on(&film, Some(o.id), FRAMES, &mut assets).unwrap_or_default().into_iter().filter(new).take(LINES));
        }
    }
    if cams.len() > CAMS {
        let more: Vec<_> = cams[CAMS..].iter().take(5).map(|o| o.name.as_str()).collect();
        let dots = if cams.len() > CAMS + more.len() { ", .." } else { "" };
        all.push(format!("+{} cameras left out ({}{dots}); all of them: kiln cam <scene>", cams.len() - CAMS, more.join(", ")));
    }
    if film.stage.waits && !all.is_empty() {
        all.push(views::WAITS.into());
    }
    all.into_iter().map(|l| format!("\n{l}")).collect()
}

//! `add photo=<link|file> name=Coast far=4000`: one real photo as what is far away, a coast, a mountain, a city. It becomes a flat
//! picture ([`kiln_io::backdrop`]) that stands as far away as the photo's things did, as large as the photo's lens saw them, with
//! its horizon at the height of the camera. Its own sky stays, since that is the one its light and its haze belong to, and goes on
//! upwards as far as the camera sees; `sky=cut` takes it away so that the sky of the scene shows.
//!
//! It writes ordinary lines: a mesh, a material and an object, all of that name. The picture gives light of its own, so it looks as
//! the photo did, water and mirrors see it, and fog lies before it as before everything; it throws no shadow.
use crate::out::ToolError;
use crate::parts::Kv;
use crate::text::quote;
use crate::web::{Credit, Net};
use kiln_io::backdrop::{level, sheet, skyline};
use kiln_io::{far, photo};
use kiln_ir::{Id, LightKind, ObjKind, Scene};
use kiln_oracle::geo::RayOpts;
use kiln_oracle::report::num;
use kiln_oracle::Geo;
use std::path::Path;

const USAGE: &str = "add photo=<link or file> name=Coast far=4000; also horizon=0.62 lens=35 mirror=true sky=cut turn=10 px=4096";

/// Millimetres, when the photo does not say: a phone, and what most views are taken with.
const LENS: f64 = 28.0;
/// How far away it stands, metres.
const FAR: f64 = 4000.0;

/// One `add photo=`.
#[derive(Clone, Debug, PartialEq)]
pub struct Ask {
    from: String,
    name: String,
    far: Option<f64>,
    horizon: Option<f64>,
    lens: Option<f64>,
    mirror: bool,
    cut: bool,
    turn: f64,
    px: usize,
    credit: Credit,
}

fn bad(m: impl Into<String>) -> ToolError {
    ToolError::new("E_EDIT", m, USAGE)
}

/// The words of an `add photo=`.
///
/// ```
/// let kv = |t: &str| t.split(' ').map(|x| x.split_once('=').unwrap()).map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
/// assert!(kiln_mcp::backdrop::asked(&kv("photo=a.jpg name=Coast far=4000 horizon=0.6")).is_ok());
/// assert!(kiln_mcp::backdrop::asked(&kv("photo=a.jpg horizon=60")).is_err());
/// assert!(kiln_mcp::backdrop::asked(&kv("photo=a.jpg scale=2")).is_err());
/// ```
pub fn asked(kv: &Kv) -> Result<Ask, ToolError> {
    let mut a = Ask { from: String::new(), name: "Backdrop".into(), far: None, horizon: None, lens: None, mirror: false, cut: false, turn: 0.0, px: 4096, credit: Credit::default() };
    for (k, v) in kv {
        let num = |lo: f64, hi: f64, what: &str| match v.trim_end_matches("mm").trim_end_matches('m').parse::<f64>() {
            Ok(x) if (lo..=hi).contains(&x) => Ok(x),
            _ => Err(bad(format!("{k}={v}: {what}"))),
        };
        match k.as_str() {
            "photo" => a.from = v.clone(),
            "name" => a.name = v.clone(),
            "far" | "dist" => a.far = Some(num(10.0, 200_000.0, "metres to what the photo shows, 10 to 200000")?),
            "horizon" => a.horizon = Some(num(-0.5, 1.5, "where eye level is in the photo: 0 its upper edge, 1 its lower edge")?),
            "lens" => a.lens = Some(num(8.0, 2000.0, "mm, as on a 35 mm camera: 28 wide, 100 near")?),
            "mirror" | "flip" => a.mirror = !matches!(v.as_str(), "false" | "0" | "off" | "no"),
            "sky" => match v.as_str() {
                "keep" | "auto" => a.cut = false,
                "cut" => a.cut = true,
                _ => return Err(bad(format!("sky={v}: cut shows the sky of the scene over the land; without it the photo keeps its own"))),
            },
            "turn" => a.turn = num(-180.0, 180.0, "degrees to the picture's right")?,
            "px" => a.px = num(256.0, 8192.0, "pixels across, 256 to 8192")? as usize,
            "by" => a.credit.by = v.clone(),
            "licence" | "license" => a.credit.licence = v.clone(),
            "page" => a.credit.page = v.clone(),
            _ => return Err(bad(format!("'{k}' in add photo="))),
        }
    }
    Ok(a)
}

/// Where the camera stands and what it sees over its first shot, level with the ground.
struct Seen {
    eye: [f64; 3],
    /// Where it looks, level, and its right.
    ahead: [f64; 3],
    right: [f64; 3],
    /// How far to the side the picture goes for a metre ahead.
    half: f64,
    /// The view itself, to tell what is in the picture.
    view: far::Sheet,
    frames: [i32; 2],
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// `low`: the scene as it is drawn.
fn seen(low: &Scene, at: f64, geo_assets: &mut kiln_io::glb::Assets) -> Result<Seen, ToolError> {
    let t = &low.timeline;
    let cam = low.active_camera(t.start);
    // the first shot; of a long one, enough of its frames
    let end = (t.start..=t.end.max(t.start)).take_while(|f| low.active_camera(*f) == cam).last().unwrap_or(t.start);
    let step = ((end - t.start) / 200 + 1) as usize;
    let mut frames: Vec<i32> = (t.start..=end).step_by(step).collect();
    if frames.last() != Some(&end) {
        frames.push(end);
    }
    let moves = far::Moves::new(low, geo_assets);
    let res = low.render.res;
    let mut plan = |frames: &[i32]| far::plan(low, &moves, frames, res, (at / 2.0) as f32, geo_assets);
    // a camera that turns round: how it stands at the start
    let (f, frames) = match plan(&frames) {
        Ok(f) => (f, [t.start, end]),
        Err(_) => (plan(&[t.start]).map_err(|e| ToolError::new("E_EDIT", format!("add photo=: {e}"), "a camera first: the photo is put where it looks"))?, [t.start; 2]),
    };
    let n = f.fwd[0].hypot(f.fwd[1]);
    if n < 0.3 {
        return Err(ToolError::new("E_EDIT", "add photo=: the camera looks straight down or up", "it stands upright, far away: a camera that sees the horizon"));
    }
    let ahead = [f.fwd[0] / n, f.fwd[1] / n, 0.0];
    let right = [ahead[1], -ahead[0], 0.0];
    let corner = |x: f64, y: f64| {
        let d: [f64; 3] = std::array::from_fn(|i| f.fwd[i] + x * f.half[0] * f.right[i] + y * f.half[1] * f.up[i]);
        dot(d, right).abs() / dot(d, ahead).max(0.05)
    };
    let half = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].iter().map(|(x, y)| corner(*x, *y)).fold(0.0, f64::max);
    Ok(Seen { eye: f.eye, ahead, right, half, view: f, frames })
}

/// Writes lines into a scene.
pub type Upsert<'a> = dyn Fn(&Scene, &[String]) -> Result<Scene, ToolError> + 'a;

/// Put the photo of `a` into `s`; `low` and `geo`: `s` as it is drawn in its first frame. The reply.
pub fn apply(
    s: &mut Scene,
    (low, geo): (&Scene, &Geo),
    a: &Ask,
    net: &Net,
    dir: &Path,
    upsert: &Upsert,
) -> Result<String, ToolError> {
    let old = s.objects.iter().find(|o| o.name == a.name).map(|o| o.id);
    let ours = |id: Id| s.object(id).is_some_and(|o| o.backdrop());
    if old.is_some_and(|id| !ours(id)) {
        return Err(bad(format!("{} is there already and is no photo: another name=", a.name)));
    }
    let mut assets = kiln_io::glb::Assets::new(dir);
    let c = seen(low, a.far.unwrap_or(FAR), &mut assets)?;
    let far = a.far.unwrap_or(FAR);

    let (file, new, whole, own) = crate::web::whole(&a.from, &a.credit, net, dir)?;
    let was = [whole.w, whole.h];
    let p = photo::smaller(&whole, a.px).unwrap_or(whole);
    let line = skyline(&p);
    let cut = line.as_ref().filter(|_| a.cut);
    let view = if s.render.view.is_empty() { "Standard" } else { s.render.view.as_str() };
    // its size: what the lens saw, and at least the picture's width
    let (w, h) = (p.w as f64, p.h as f64);
    let true_lens = a.lens.or(own.map(f64::from)).unwrap_or(LENS);
    let mut f = true_lens / 36.0 * w.max(h);
    let need = (c.half.atan() + a.turn.to_radians().abs()).min(1.4).tan() * 1.02;
    let larger = if a.lens.is_some() { 1.0 } else { (need * 2.0 * f / w).max(1.0) };
    f /= larger;
    let horizon = a.horizon.unwrap_or(0.5);
    let pitch = ((horizon - 0.5) * h / f).atan();
    let (sin, cos) = a.turn.to_radians().sin_cos();
    let ahead: [f64; 3] = std::array::from_fn(|i| c.ahead[i] * cos + c.right[i] * sin);
    let right = [ahead[1], -ahead[0], 0.0];
    let fwd = [ahead[0] * pitch.cos(), ahead[1] * pitch.cos(), pitch.sin()];
    let up = [-ahead[0] * pitch.sin(), -ahead[1] * pitch.sin(), pitch.cos()];
    // a point of the photo, 0..1 from its upper left corner, for a metre ahead
    let at = |x: f64, y: f64| -> [f64; 3] { std::array::from_fn(|i| fwd[i] + (x - 0.5) * w / f * right[i] + (0.5 - y) * h / f * up[i]) };
    // its own sky goes on to the upper edge of the view, all over the shot, and of what still water shows of it
    let seen_at = |y: f64| (0..=8).map(|i| at(f64::from(i) / 8.0, y)).any(|d| c.view.shows(d) || c.view.shows([d[0], d[1], -d[2]]));
    let more = if cut.is_some() { 0.0 } else { (0..30).map(|i| 0.05 * f64::from(i)).find(|m| !seen_at(0.08 - m)).unwrap_or(1.5) };
    let made = sheet(&p, cut, a.mirror, view, (more as f32, line.as_ref()));
    let png = photo::png(&made.picture).map_err(|e| ToolError::new("E_EDIT", e, ""))?;
    let id = png.iter().fold(png.len() as u64, |h, x| (h ^ u64::from(*x)).wrapping_mul(0x0100_0000_01b3));
    let to = Path::new(&file).with_file_name(format!("far_{id:016x}.png")).to_string_lossy().replace('\\', "/");
    if !dir.join(&to).is_file() {
        crate::backend::write_file(&dir.join(&to), &png).map_err(|e| ToolError::new("E_EDIT", e.msg, "check that the scene folder can be written"))?;
    }

    let top = f64::from(made.top);
    let mid = at(0.5, (top + 1.0) / 2.0);
    let pos: [f64; 3] = std::array::from_fn(|i| c.eye[i] + far * mid[i]);
    let yaw = (-ahead[0]).atan2(ahead[1]).to_degrees();

    // an edge in the picture that nothing hides
    let skip = old.and_then(|i| geo.inst(i));
    let open = |d: [f64; 3]| {
        let len = dot(d, d).sqrt();
        c.view.shows(d) && geo.ray(c.eye.map(|x| x as f32), d.map(|x| (x / len) as f32), (far * len) as f32, RayOpts { skip, ..Default::default() }).is_none()
    };
    let over = |y: f64| (0..32).filter(|i| open(at((f64::from(*i) + 0.5) / 32.0, y))).count();
    let upper = cut.is_none() && over(top + 0.06) > 0;
    // cut out, it is seen in water and mirrors in fast mode too; only a soft edge that shows has to be blended
    let alpha = if upper { "blend" } else { "mask" };

    let n = quote(&a.name);
    let strength = f64::from(made.times) * 2f64.powf(-f64::from(s.render.exposure));
    let q = quote(&to);
    let lines = [
        format!("mesh {n} plane size=1"),
        format!("mat {n} base=0,0,0 emit=1,1,1 emit_strength={} emit_tex={q} base_tex={q} alpha={alpha} rough=1 specular=0 x={{\"kiln_full\":true}}", num(strength, 4)),
        format!(
            "obj {n} mesh={n} mat={n} pos={} rot={},0,{} scale={},{},1 shadow=false",
            pos.map(|x| num(x, 3)).join(","), num(90.0 + pitch.to_degrees(), 4), num(yaw, 4), num(far * w / f, 3), num(far * h * (1.0 - top) / f, 3)
        ) + " x={\"kiln_far\":true}",
    ];
    *s = upsert(s, &lines)?;
    for o in &mut s.objects {
        if let ObjKind::Camera(k) = &mut o.kind {
            // the whole sheet, its corners too
            k.clip[1] = k.clip[1].max((far * 2.5) as f32);
        }
    }

    // how the photo is used
    let down = if a.from.contains("://") { crate::assets::size_note(new) } else { String::new() };
    let mut said = format!("{}: photo {}x{}{down}, ", a.name, was[0], was[1]);
    said += &match (a.lens, own) {
        (Some(l), _) => format!("lens {} mm", num(l, 0)),
        (_, Some(l)) => format!("lens {} mm from the file", num(l.into(), 0)),
        _ => format!("lens {LENS} mm is a guess (lens=)"),
    };
    if larger > 1.06 {
        said += &format!(", shown {} times larger to fill the view (lens={} is life size)", num(larger, 2), num(true_lens, 0));
    }
    said += &match cut {
        Some(l) if !l.clean() => format!(
            "; its sky is cut; ! look at the edge: {}; without sky=cut it keeps its own",
            if l.clear < 0.9 { "land and sky run into each other (mist, clouds)" } else if l.steps >= l.torn { "a far ridge may have gone with the sky" } else { "it is torn (trees, twigs)" }
        ),
        Some(l) if l.doubt => "; its sky is cut; ! something pale over the land may have gone with it, look".into(),
        Some(_) => "; its sky is cut, that of the scene shows".to_string(),
        None if a.cut => "; no line between land and sky was found, nothing is cut".into(),
        // light and water still have the scene's
        None => match made.sky.map(|c| round_about(c).map(|x| num(x * 2f64.powf(-f64::from(s.render.exposure)), 2)).join(",")) {
            Some(c) => {
                let w = &s.world;
                let off = if w.hdri.is_some() { "hdri=none " } else if w.sky.is_some() { "sky=false " } else { "" };
                format!("; with its own sky (sky=cut: the scene's); `world {off}color={c}` gives water and shade the light of it")
            }
            None => String::new(),
        },
    };
    said += &match (a.horizon, line.as_ref().and_then(|l| level(&p, l))) {
        (Some(_), _) => String::new(),
        (None, Some(y)) => format!("; eye level taken at its middle: horizon={} if the level edge there is water or flat land", num(y.into(), 2)),
        (None, None) => "; eye level taken at its middle: horizon=0.6 if it is lower in the photo (0 top, 1 bottom)".into(),
    };
    // the view now has the right depth: how much it slides
    let slides = c.view.over * c.view.at() / far;
    let least = 2.0 * c.view.need;
    let [f0, f1] = c.frames;
    said += &format!("; {} m away", num(far, 0));
    if f1 > f0 {
        said += &format!(", slides {} px over f{f0}..f{f1} as a thing there does", num(slides, 1));
        if slides > far::SLIDE {
            said += &format!(" (from far={} not seen)", num(least.ceil(), 0));
        }
    }
    let per = f64::from(low.render.res[0]) / (2.0 * c.view.half[0]);
    if f < 0.7 * per {
        said += &format!("; ! soft: {} of its pixels for one of the film, a larger photo is sharper", num(f / per, 2));
    }

    if over(1.0) > 0 {
        said += "\n! its lower edge is in the picture: ground or water has to reach over it, or a smaller horizon=";
    }
    if upper {
        said += "\n! its upper edge is in the picture, the sky of the scene begins there: a photo with more sky, or a longer lens on the camera";
    }
    if (0..32).any(|i| [0.0, 1.0].iter().any(|x| open(at(*x, horizon.clamp(0.0, 1.0) * 0.9 + f64::from(i) / 320.0)))) {
        said += "\n! its side is in the picture: a smaller lens=, or none";
    }
    if let Some(t) = sun(low, geo, &c) {
        said += &t;
    }
    Ok(said + &crate::web::credit_note(&a.credit))
}

/// The light from all round, from that of the sky in the photo: the rest of it is paler, and no brighter than what lights a white
/// wall white.
fn round_about(sky: [f32; 3]) -> [f64; 3] {
    let c = sky.map(f64::from);
    let grey = 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
    c.map(|x| (x + grey) / 2.0 / grey.max(1.0))
}

/// Where the sun of the scene stands, as the camera sees it: the photo has to be lit from there too.
fn sun(low: &Scene, geo: &Geo, c: &Seen) -> Option<String> {
    let of = |o: &&kiln_ir::Object| o.visible && matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Sun && l.power > 0.0);
    let m = geo.world.get(&low.objects.iter().find(of)?.id)?;
    let d = [m[0][2], m[1][2], m[2][2]];
    let side = dot(d, c.right).atan2(dot(d, c.ahead)).to_degrees();
    Some(match side.abs() {
        x if d[2].abs() > 0.94 * dot(d, d).sqrt() || x > 155.0 => return None,
        x if x < 25.0 => "; the sun of the scene stands behind it: the photo should be taken against the light".into(),
        _ => {
            let (here, there) = if side > 0.0 { ("right", "left") } else { ("left", "right") };
            format!("; the sun of the scene comes from the {here}: mirror=true if the photo is lit from the {there}")
        }
    })
}

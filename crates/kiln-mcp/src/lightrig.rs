//! `add lights=interior window=<Obj>[,<Obj>] [lamps=<Obj>,..] [sun=W] [fill=W/m2] [lamp=W]`: the
//! daylight set-up of a room in one line (P2 room: agents spent ~20 of 60 calls placing it by hand).
//!
//! - a sun outside the first window, shining in at 35° down and 25° to the side the room lies;
//! - an area light the size of each window just inside it, facing in (the sky's soft light);
//! - a warm point light in each floor_lamp / table_lamp part and each `lamps=` object;
//! - refractive window glass becomes a thin clear pane: path tracers send no direct sunlight
//!   through refractive glass;
//! - a plain sky colour when the world has no HDRI.
//!
//! It writes ordinary `light` / `mat` / `world` lines, so every value can be edited afterwards, and
//! a second call updates the same lights.
use crate::out::ToolError;
use kiln_ir::{Id, LightKind, ObjKind, Scene};

type Bb = ([f32; 3], [f32; 3]);

const USAGE: &str =
    "add lights=interior window=<object in the opening> [lamps=A,B] [sun=15] [fill=35] [lamp=40]";

/// The lines of one `add lights=` (`bb`: world box of an object at the first frame, `cam`: world
/// position of the active camera), plus a reply note.
pub fn lines(
    s: &Scene,
    kv: &[(String, String)],
    bb: &dyn Fn(Id) -> Option<Bb>,
    cam: Option<[f32; 3]>,
) -> Result<(Vec<String>, String), ToolError> {
    let bad = |m: String| ToolError::new("E_EDIT", m, USAGE);
    let (mut windows, mut lamps): (Vec<String>, Vec<String>) = (vec![], vec![]);
    let (mut sun_w, mut fill, mut lamp_w) = (15f32, 35f32, 40f32);
    let list = |v: &str| -> Vec<String> {
        v.split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect()
    };
    for (k, v) in kv {
        let num = || {
            v.parse::<f32>()
                .ok()
                .filter(|x| x.is_finite() && *x >= 0.0)
                .ok_or_else(|| bad(format!("bad {k}={v}")))
        };
        match k.as_str() {
            "lights" if matches!(v.as_str(), "interior" | "room" | "daylight") => {}
            "lights" => return Err(bad(format!("no light set-up '{v}'"))),
            "window" | "windows" => windows = list(v),
            "lamps" => lamps = list(v),
            "sun" => sun_w = num()?,
            "fill" => fill = num()?,
            "lamp" => lamp_w = num()?,
            _ => return Err(bad(format!("'{k}' in add lights="))),
        }
    }
    let part = |id: Id| -> Option<&str> {
        let ObjKind::Mesh(m) = &s.object(id)?.kind else {
            return None;
        };
        s.mesh(m.mesh)?.extras.get("part")?.as_str()
    };
    let has_part = |id: Id, names: &[&str]| {
        part(id).is_some_and(|p| names.contains(&p.split('?').next().unwrap_or(p)))
    };
    let named = |pick: &[&str]| -> Vec<String> {
        s.objects
            .iter()
            .filter(|o| o.visible && has_part(o.id, pick))
            .map(|o| o.name.clone())
            .collect()
    };
    if windows.is_empty() {
        windows = named(&["window_frame"]);
    }
    for l in named(&["floor_lamp", "table_lamp"]) {
        if !lamps.contains(&l) {
            lamps.push(l);
        }
    }
    let find = |n: &str| -> Result<(Id, Bb), ToolError> {
        let o = s
            .objects
            .iter()
            .find(|o| o.name == n)
            .ok_or_else(|| bad(format!("no object '{n}'")))?;
        let b = bb(o.id).ok_or_else(|| bad(format!("{n} has no mesh")))?;
        Ok((o.id, b))
    };
    if windows.is_empty() {
        return Err(bad("which window? no window_frame part in the scene".into()));
    }
    let n = |x: f32| kiln_oracle::report::num(x as f64, 3);
    let p3 = |p: [f32; 3]| format!("{},{},{}", n(p[0]), n(p[1]), n(p[2]));
    let rot = |from: [f32; 3], to: [f32; 3]| {
        let r = crate::aim::rot_to(from.map(f64::from), to.map(f64::from));
        format!("{},{},{}", r[0], r[1], r[2])
    };
    let q = crate::text::quote;
    // where the room is: the camera, else the middle of all meshes
    let mid = cam.unwrap_or_else(|| {
        let v: Vec<Bb> = s.objects.iter().filter_map(|o| bb(o.id)).collect();
        [0, 1, 2].map(|k| {
            let lo = v.iter().map(|b| b.0[k]).fold(f32::MAX, f32::min);
            let hi = v.iter().map(|b| b.1[k]).fold(f32::MIN, f32::max);
            (lo + hi) * 0.5
        })
    });
    let mut out = vec![];
    let mut did = vec![];
    for (i, w) in windows.iter().enumerate() {
        let (id, (lo, hi)) = find(w)?;
        let c = [0, 1, 2].map(|k| (lo[k] + hi[k]) * 0.5);
        let d = [0, 1, 2].map(|k| hi[k] - lo[k]);
        // the pane's normal is the thinner horizontal axis; in = towards the room
        let a = usize::from(d[1] <= d[0]);
        let side = 1 - a;
        let sg = if mid[a] >= c[a] { 1.0 } else { -1.0 };
        let mut inn = [0f32; 3];
        inn[a] = sg;
        if i == 0 {
            let to = if mid[side] >= c[side] { 1.0 } else { -1.0 };
            let (el, az) = (35f32.to_radians(), 25f32.to_radians());
            let mut dir = [0f32; 3];
            dir[a] = sg * el.cos() * az.cos();
            dir[side] = to * el.cos() * az.sin();
            dir[2] = -el.sin();
            let from = [0, 1, 2].map(|k| c[k] - dir[k] * 6.0);
            // reuse the scene's only sun
            let suns: Vec<&str> = s
                .objects
                .iter()
                .filter(|o| matches!(&o.kind, ObjKind::Light(l) if l.kind == LightKind::Sun))
                .map(|o| o.name.as_str())
                .collect();
            let name = if let [one] = suns.as_slice() {
                one
            } else {
                "Sun"
            };
            out.push(format!(
                "light {} sun strength={} angle=1.5 temp=5200 pos={} rot={}",
                q(name),
                n(sun_w),
                p3(from),
                rot(from, c)
            ));
            did.push(format!("{name} through {w}"));
        }
        let mut at = c;
        at[a] = if sg > 0.0 { hi[a] } else { lo[a] } + sg * 0.04;
        out.push(format!(
            "light {} area shape=rectangle size={},{} power={} temp=7000 pos={} rot={}",
            q(&format!("{w}_fill")),
            n(d[side]),
            n(d[2]),
            n((fill * d[side] * d[2]).max(1.0)),
            p3(at),
            rot(at, [0, 1, 2].map(|k| at[k] + inn[k]))
        ));
        did.push(format!("{w}_fill"));
        let mats: Vec<Id> = match s.object(id) {
            Some(o) if !o.mats.is_empty() => o.mats.clone(),
            Some(o) => match &o.kind {
                ObjKind::Mesh(m) => s.mesh(m.mesh).map(|m| m.mats.clone()).unwrap_or_default(),
                _ => vec![],
            },
            None => vec![],
        };
        for m in s
            .materials
            .iter()
            .filter(|m| mats.contains(&m.id) && m.transmission > 0.5)
        {
            out.push(format!(
                "mat {} transmission=0 base={},{},{},0.04 alpha=blend",
                q(&m.name),
                n(m.base[0]),
                n(m.base[1]),
                n(m.base[2])
            ));
            did.push(format!("{} = thin pane", m.name));
        }
    }
    for l in &lamps {
        let (_, (lo, hi)) = find(l)?;
        let h = hi[2] - lo[2];
        // inside the shade, under the bulb
        let at = [
            (lo[0] + hi[0]) * 0.5,
            (lo[1] + hi[1]) * 0.5,
            hi[2] - (0.45 * h).min(0.24),
        ];
        out.push(format!(
            "light {} point power={} temp=2700 radius=0.03 pos={}",
            q(&format!("{l}_light")),
            n(lamp_w),
            p3(at)
        ));
        did.push(format!("{l}_light"));
    }
    if s.world.hdri.is_none() {
        out.push("world color=0.55,0.72,1 strength=1".into());
    }
    let mine: Vec<String> = out
        .iter()
        .filter_map(|l| l.strip_prefix("light "))
        .filter_map(|l| {
            crate::text::tokens(l)
                .first()
                .map(|t| crate::text::unquote(&t.text))
        })
        .collect();
    let rest: Vec<&str> = s
        .objects
        .iter()
        .filter(|o| matches!(o.kind, ObjKind::Light(_)) && !mine.contains(&o.name))
        .map(|o| o.name.as_str())
        .collect();
    let mut note = format!("lights: {}", did.join(", "));
    if !rest.is_empty() {
        note += &format!(
            "; also lit by {} (rm it if it was the start light)",
            rest.join(" ")
        );
    }
    Ok((out, note))
}

//! What the line of a lamp leaves open, filled in once the whole edit stands: a new lamp without `rot=` or `aim=` points at
//! what the camera shows, a new area lamp without `size=` is 0.4 of its distance wide, `power=auto` makes white look white
//! there. Then what is wrong with it: it lights nothing in view, or as much as another one.
//!
//! All of it happens in the edit and is written into the file; a scene that is opened stays as it is.
use crate::meter::{self, Target};
use crate::out::ToolError;
use crate::pattern::{at, dot, num, r3, sub, Now};
use crate::text;
use kiln_ir::{Id, Light, LightKind, ObjKind, Object, Scene};
use std::collections::HashMap;

/// W/m² at the thing for `power=auto`: a white surface there is just white.
pub const WHITE: f64 = 3.0;
/// Two lamps nearer to each other than this part give a flat picture.
const SAME: f64 = 0.2;
/// More lamps than this are a row or a crowd, not a lit portrait.
const FEW: usize = 3;

/// One lamp of an edit and what its lines say of it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Ask {
    /// Line of the edit.
    pub no: usize,
    pub name: String,
    /// It is not in the scene before the edit.
    new: bool,
    placed: bool,
    turned: bool,
    sized: bool,
    auto: bool,
    /// Something that changes how much light arrives.
    stronger: bool,
}

impl Ask {
    /// It says `power=auto`.
    pub fn auto(&self) -> bool {
        self.auto
    }
}

/// The lamps the `light` lines of an edit speak of; `power=auto` is taken out of the lines, which the scene language does not know.
///
/// ```
/// let was = kiln_lang::parse("kiln 1\nscene s\nlight Old area\n").unwrap();
/// let mut st = vec![(1, "light Key area pos=0,-4,2 power=auto".to_string()), (2, "light Old aim=0,0,0".into())];
/// let a = kiln_mcp::lamp::taken(&mut st, &was);
/// assert_eq!(st[0].1, "light Key area pos=0,-4,2");
/// assert_eq!(a.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["Key", "Old"]);
/// ```
pub fn taken(stmts: &mut [(usize, String)], was: &Scene) -> Vec<Ask> {
    let mut out: Vec<Ask> = vec![];
    // what else turns a lamp: `con Lamp track_to`, `track Lamp.rot`, `move Lamp ..`
    let mut held: Vec<String> = vec![];
    for (no, st) in stmts.iter_mut() {
        if text::is_code(st) {
            continue;
        }
        let toks = text::tokens(st);
        let (Some(kw), Some(name)) = (toks.first().map(|t| text::keyword(&t.text)), toks.get(1).map(|t| text::unquote(&t.text))) else {
            continue;
        };
        if matches!(kw.as_str(), "con" | "track" | "key" | "move" | "ik") {
            held.push(name.split('.').next().unwrap_or(&name).to_string());
        }
        if kw != "light" {
            continue;
        }
        let i = out.iter().position(|a| a.name == name).unwrap_or_else(|| {
            let new = !was.objects.iter().any(|o| o.name == name);
            out.push(Ask { no: *no, name, new, ..Ask::default() });
            out.len() - 1
        });
        let a = &mut out[i];
        let mut cut = false;
        for t in &toks[2..] {
            let Some((k, v)) = text::kv(&t.text) else { continue };
            match k.trim_end_matches(['+', '*']) {
                "pos" | "position" | "at" => (a.placed, a.stronger) = (true, true),
                "rot" | "rotation" | "quat" | "parent" | "aim" | "target" | "look_at" | "lookat" | "lookAt" => a.turned = true,
                "size" | "scale" => a.sized = true,
                "power" | "energy" | "strength" if v.eq_ignore_ascii_case("auto") => (a.auto, cut) = (true, true),
                "power" | "energy" | "strength" => a.stronger = true,
                _ => {}
            }
        }
        if cut {
            let auto = |t: &&text::Tok| {
                text::kv(&t.text).is_some_and(|(k, v)| matches!(k, "power" | "energy" | "strength") && v.eq_ignore_ascii_case("auto"))
            };
            *st = toks.iter().filter(|t| !auto(t)).map(|t| t.text.clone()).collect::<Vec<_>>().join(" ");
        }
    }
    for a in &mut out {
        a.turned |= held.contains(&a.name);
    }
    out
}

/// Does [`apply`] or [`wrong`] have something to do?
pub fn busy(asks: &[Ask]) -> bool {
    asks.iter().any(|a| a.new || a.auto || a.stronger || a.turned)
}

/// Fill in what the lines of `asks` left open, for the thing `t`; the words for the reply. `world` gets where the lamps stand now.
pub fn apply(s: &mut Scene, low: &mut Scene, world: &mut HashMap<Id, kiln_ir::math::Mat4>, t: &Target, asks: &[Ask]) -> Result<Vec<String>, ToolError> {
    let mut said = vec![];
    let mid = t.mid();
    for a in asks {
        let Some(o) = s.objects.iter().find(|o| o.name == a.name) else { continue };
        let (id, mut xf, ObjKind::Light(mut l)) = (o.id, o.xf, o.kind.clone()) else { continue };
        let Some(m) = world.get(&id).copied() else { continue };
        let q = sub(mid, at(&m));
        let far = dot(q, q).sqrt();
        let mut did = vec![];
        if a.new && a.placed && !a.turned && l.kind != LightKind::Point && !l.sky && far > 1e-3 {
            xf.rot = crate::aim::rot_to(at(&m), mid).map(|d| kiln_lang::num::deg_to_rad((d * 100.0).round() / 100.0 + 0.0));
            did.push(format!("aimed at {}", t.name));
        }
        if a.new && a.placed && !a.sized && l.kind == LightKind::Area && far > 1e-3 {
            let w = r3(0.4 * far);
            l.size = [w as f32; 2];
            did.push(format!("size={w}"));
        }
        // a lamp without a parent stands where its own line puts it
        let m = if o.parent.is_none() { xf.matrix() } else { m };
        if a.auto {
            if l.sky {
                l.power = kiln_ir::LUX_PER_W_M2;
            } else {
                let one = if l.kind == LightKind::Sun { kiln_ir::LUX_PER_W_M2 } else { 1.0 };
                let gives = meter::level(&Light { power: one, ..l.clone() }, &m, mid);
                if gives <= 0.0 {
                    let why = format!("light {}: power=auto, but it gives no light at {}", a.name, t.name);
                    return Err(ToolError::new("E_EDIT", why, format!("light {} aim={} power=auto", text::quote(&a.name), aimable(s, t))).at(a.no, 1));
                }
                l.power = (r3(WHITE / gives) as f32) * one;
            }
            did.push(crate::look::power_kv(s, &a.name, l.power));
        }
        if did.is_empty() {
            continue;
        }
        said.push(format!("light {}: {}", a.name, did.join(", ")));
        world.insert(id, m);
        for s in [&mut *s, &mut *low] {
            if let Some(o) = s.object_mut(id) {
                (o.xf, o.kind) = (xf, ObjKind::Light(l.clone()));
            }
        }
    }
    Ok(said)
}

/// What `aim=` can take for `t`: its name, or its middle.
fn aimable(s: &Scene, t: &Target) -> String {
    if s.objects.iter().any(|o| o.name == t.name) {
        return text::quote(&t.name);
    }
    t.mid().map(|x| num(r3(x))).join(",")
}

/// `!` for lamps of this edit: one that lights nothing in view, one from the front that is as strong at `t` as another one there. `roles`: lamps that
/// `add lights=` has set, which are as strong as they should be.
pub fn wrong(s: &Scene, n: &Now, t: &Target, asks: &[Ask], roles: &[String]) -> Vec<String> {
    let mut out = vec![];
    let keyed = |id: Id| n.anim.tracks.contains_key(&id);
    let shines = |o: &Object| o.visible && !keyed(o.id) && matches!(&o.kind, ObjKind::Light(l) if l.power > 0.0);
    // one camera that stands: another one may see what this one does not
    let cams: Vec<Id> = s.objects.iter().filter(|o| matches!(o.kind, ObjKind::Camera(_))).map(|o| o.id).collect();
    let still = cams.len() == 1 && !keyed(cams[0]) && s.object(cams[0]).is_some_and(|c| c.parent.is_none());
    let mut dark = vec![];
    for a in asks {
        let Some(o) = s.objects.iter().find(|o| o.name == a.name).filter(|o| shines(o)) else { continue };
        let Some(r) = n.cam.filter(|_| still).and_then(|c| kiln_oracle::lands(n.low, n.geo, c, o.id, 24)) else { continue };
        if r.n == 0 || r.lit > 0 || r.away > 0 || matches!(&o.kind, ObjKind::Light(l) if l.sky) {
            continue;
        }
        let q = text::quote(&a.name);
        let why = match r.by.first() {
            _ if r.left_out == r.n => "nothing of its only= is in view".to_string(),
            Some(b) if r.by.iter().map(|b| b.1).sum::<usize>() > r.outside => format!("{} is in its way", n.geo.insts[b.0].name),
            _ => format!("it points past all of it: light {q} aim={}", aimable(s, t)),
        };
        out.push(format!("! {} lights nothing the camera sees: {why}", a.name));
        dark.push(o.id);
    }
    let all: Vec<_> = meter::read(n, t).into_iter().filter(|r| !dark.contains(&r.id)).collect();
    let most = all.iter().map(|r| r.got()).fold(0.0, f64::max);
    let count: Vec<_> = all.iter().filter(|r| r.got() > most / 8.0 && r.got() > 0.0).collect();
    if count.len() > FEW {
        return out;
    }
    // from behind a lamp draws an edge, as strong as it likes
    let front = |r: &meter::Read| r.side.abs() < 100.0;
    let mut told: Vec<&str> = vec![];
    for a in asks.iter().filter(|a| (a.new || a.auto || a.stronger) && !roles.contains(&a.name)) {
        let Some(me) = count.iter().find(|r| r.name == a.name && !keyed(r.id) && front(r)) else { continue };
        let near = |r: &&&meter::Read| r.id != me.id && front(r) && (r.got() - me.got()).abs() < SAME * r.got().max(me.got()) && !told.contains(&r.name.as_str());
        let Some(other) = count.iter().find(near) else { continue };
        let p = crate::look::power_kv(s, &me.name, r3(f64::from(me.light.power) / 4.0) as f32);
        out.push(format!(
            "! {} gives {} as much light as {} ({} and {} W/m2), which looks flat: light {} {p}",
            me.name, t.name, other.name, num(r3(me.got())), num(r3(other.got())), text::quote(&me.name)
        ));
        told.push(&a.name);
    }
    out
}

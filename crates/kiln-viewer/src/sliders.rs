//! The sliders of the selected object: a lamp's power and colour, a camera's lens and focus, a surface's material.
//! Which numbers there are, their `.kiln` keys, and where they lie in the picture. No GPU here.

use crate::hud;
use kiln_ir::{AreaShape, Change, Id, LightKind, ObjKind, Object, Prop, Scene};
use kiln_mcp::text::quote;

/// One number of a lamp, a camera or a material.
#[derive(Clone, Debug, PartialEq)]
pub struct Slider {
    /// `light`, `cam` or `mat`, and its name.
    pub word: &'static str,
    pub name: String,
    pub label: &'static str,
    key: &'static str,
    /// Which number of a colour.
    part: usize,
    /// In the unit of the `.kiln` line.
    pub value: f64,
    pub lo: f64,
    pub hi: f64,
    /// Equal steps multiply (power, focal length, distance).
    log: bool,
}

/// `(label, key, part, lowest, highest, log)`.
type Row = (&'static str, &'static str, usize, f64, f64, bool);

const COLOR: [Row; 3] = [
    ("red", "color", 0, 0.0, 1.0, false),
    ("green", "color", 1, 0.0, 1.0, false),
    ("blue", "color", 2, 0.0, 1.0, false),
];
const MAT: [Row; 7] = [
    ("red", "base", 0, 0.0, 1.0, false),
    ("green", "base", 1, 0.0, 1.0, false),
    ("blue", "base", 2, 0.0, 1.0, false),
    ("rough", "rough", 0, 0.0, 1.0, false),
    ("metal", "metal", 0, 0.0, 1.0, false),
    ("coat", "clearcoat", 0, 0.0, 1.0, false),
    ("glass", "transmission", 0, 0.0, 1.0, false),
];
const GLOW: Row = ("glow", "emit_strength", 0, 0.1, 1000.0, true);

fn find<'a>(s: &'a mut Scene, name: &str) -> Option<&'a mut Object> {
    s.objects.iter_mut().find(|o| o.name == name)
}

/// The number in the scene and how many of its units one unit of the line is.
fn field<'a>(
    s: &'a mut Scene,
    word: &str,
    name: &str,
    key: &str,
    part: usize,
) -> Option<(&'a mut f32, f64)> {
    let deg = 1f64.to_radians();
    if word == "mat" {
        let m = s.materials.iter_mut().find(|m| m.name == name)?;
        return Some((
            match key {
                "base" => &mut m.base[part],
                "rough" => &mut m.rough,
                "metal" => &mut m.metal,
                "clearcoat" => &mut m.clearcoat,
                "transmission" => &mut m.transmission,
                "emit_strength" => &mut m.emit_strength,
                _ => return None,
            },
            1.0,
        ));
    }
    match &mut find(s, name)?.kind {
        ObjKind::Light(l) => Some(match key {
            "power" => (&mut l.power, 1.0),
            "strength" => (&mut l.power, f64::from(kiln_ir::LUX_PER_W_M2)),
            "color" => (&mut l.color[part], 1.0),
            "radius" => (&mut l.radius, 1.0),
            "size" => (&mut l.size[part], 1.0),
            "cone" => (&mut l.cone, deg),
            "blend" => (&mut l.blend, 1.0),
            _ => return None,
        }),
        ObjKind::Camera(c) => Some(match key {
            "lens" => (&mut c.lens, 1.0),
            "fstop" => (&mut c.dof.as_mut()?.fstop, 1.0),
            "focus" => (&mut c.dof.as_mut()?.focus, 1.0),
            _ => return None,
        }),
        _ => None,
    }
}

/// Three digits that count.
fn short(v: f64) -> f64 {
    if v == 0.0 {
        return 0.0;
    }
    let k = 10f64.powi(2 - v.abs().log10().floor() as i32);
    // no more than a thousandth: a slider has no finer steps
    let k = k.min(1000.0);
    (v * k).round() / k + 0.0
}

/// The sliders of the object `name`; empty for things without any. A material is the first one of the object.
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nlight L point power=50\ncam C lens=35\nobj E\n").unwrap();
/// let labels = |n: &str| kiln_viewer::sliders::of(&s, n).iter().map(|x| x.label).collect::<Vec<_>>();
/// assert_eq!(labels("L"), ["power", "red", "green", "blue", "radius"]);
/// assert_eq!(labels("C"), ["lens"]);
/// assert!(labels("E").is_empty());
/// ```
pub fn of(s: &Scene, name: &str) -> Vec<Slider> {
    let Some(o) = s.objects.iter().find(|o| o.name == name) else {
        return vec![];
    };
    let mut rows: Vec<Row> = vec![];
    let mut on = name;
    let word = match &o.kind {
        ObjKind::Light(l) => {
            match l.kind {
                LightKind::Sun => rows.push(("strength", "strength", 0, 0.01, 100.0, true)),
                _ => rows.push(("power", "power", 0, 0.1, 10000.0, true)),
            }
            rows.extend(COLOR);
            match (l.kind, l.shape) {
                (LightKind::Point | LightKind::Spot, _) => {
                    rows.push(("radius", "radius", 0, 0.0, 2.0, false))
                }
                (LightKind::Area, AreaShape::Rectangle | AreaShape::Ellipse) => {
                    rows.push(("wide", "size", 0, 0.01, 20.0, true));
                    rows.push(("high", "size", 1, 0.01, 20.0, true));
                }
                (LightKind::Area, _) => rows.push(("size", "size", 0, 0.01, 20.0, true)),
                (LightKind::Sun, _) => {}
            }
            if l.kind == LightKind::Spot {
                rows.push(("cone", "cone", 0, 1.0, 179.0, false));
                rows.push(("soft", "blend", 0, 0.0, 1.0, false));
            }
            "light"
        }
        ObjKind::Camera(c) => {
            rows.push(("lens", "lens", 0, 8.0, 300.0, true));
            if let Some(d) = &c.dof {
                rows.push(("f-stop", "fstop", 0, 0.5, 32.0, true));
                if d.focus_obj.is_none() {
                    rows.push(("focus", "focus", 0, 0.05, 200.0, true));
                }
            }
            "cam"
        }
        _ => {
            let Some(m) = s
                .obj_mats(o)
                .first()
                .and_then(|id| s.materials.iter().find(|m| m.id == *id))
            else {
                return vec![];
            };
            if m.volume.is_some() {
                return vec![];
            }
            rows.extend(MAT);
            if m.emit != [0.0; 3] {
                rows.push(GLOW);
            }
            // the graph's channels are not the line's numbers, unless it reads them (`rough = rough*n`)
            if let Some(g) = &m.graph {
                let reads = |key: &str| {
                    g.nodes.iter().any(|n| n.kind.strip_prefix("mat_") == Some(key))
                };
                rows.retain(|r| g.out(r.1).is_none() || reads(r.1));
            }
            on = &m.name;
            "mat"
        }
    };
    // `field` is the one place that knows where a number is
    let mut own = Scene::new("");
    match word {
        "mat" => own
            .materials
            .extend(s.materials.iter().find(|m| m.name == on).cloned()),
        _ => own.objects.push(o.clone()),
    }
    let mut out = vec![];
    for (label, key, part, lo, hi, log) in rows {
        let Some((v, unit)) = field(&mut own, word, on, key, part) else {
            continue;
        };
        let value = f64::from(*v) / unit;
        out.push(Slider {
            word,
            name: on.into(),
            label,
            key,
            part,
            value,
            lo,
            hi,
            log,
        });
    }
    out
}

impl Slider {
    /// Where the value is on the slider, 0..1.
    pub fn frac(&self) -> f64 {
        let f = match self.log {
            true => (self.value.max(self.lo) / self.lo).ln() / (self.hi / self.lo).ln(),
            false => (self.value - self.lo) / (self.hi - self.lo),
        };
        f.clamp(0.0, 1.0)
    }

    /// The value at `f` (0..1) of the slider.
    pub fn at(&self, f: f64) -> f64 {
        let f = f.clamp(0.0, 1.0);
        short(match self.log {
            true => self.lo * (self.hi / self.lo).powf(f),
            false => self.lo + (self.hi - self.lo) * f,
        })
    }

    /// The value in `s` now.
    pub fn read(&self, s: &mut Scene) -> Option<f64> {
        field(s, self.word, &self.name, self.key, self.part).map(|(v, unit)| f64::from(*v) / unit)
    }

    /// `v` and the value `s` has are the same number of a slider.
    pub fn same(&self, s: &mut Scene, v: f64) -> bool {
        self.read(s)
            .is_some_and(|x| (x - v).abs() <= 1e-4 * v.abs().max(0.01))
    }

    /// Set the value in `s`; the change the renderer has to show.
    pub fn set(&self, s: &mut Scene, v: f64) -> Option<Change> {
        let (x, unit) = field(s, self.word, &self.name, self.key, self.part)?;
        *x = (v * unit) as f32;
        let area = |o: &mut Object| match &mut o.kind {
            ObjKind::Light(l) if self.label == "size" => l.size[1] = l.size[0],
            _ => {}
        };
        let id = |s: &mut Scene| -> Option<Id> {
            let o = find(s, &self.name)?;
            area(o);
            Some(o.id)
        };
        Some(match self.word {
            "mat" => Change::Material(s.materials.iter().find(|m| m.name == self.name)?.id),
            "light" => Change::Light(id(s)?),
            _ => Change::Camera(id(s)?),
        })
    }

    /// The `.kiln` line that sets it to `v`; a colour is written whole.
    pub fn line(&self, s: &Scene, v: f64) -> Option<String> {
        let mut own = Scene::new("");
        own.materials
            .extend(s.materials.iter().find(|m| m.name == self.name).cloned());
        own.objects
            .extend(s.objects.iter().find(|o| o.name == self.name).cloned());
        let n = match (self.key, self.label) {
            ("base" | "color", _) => 3,
            ("size", "wide" | "high") => 2,
            _ => 1,
        };
        let mut vals = vec![];
        for part in 0..n {
            let (x, unit) = field(
                &mut own,
                self.word,
                &self.name,
                self.key,
                if n == 1 { self.part } else { part },
            )?;
            let x = if n == 1 || part == self.part {
                v
            } else {
                f64::from(*x) / unit
            };
            vals.push(((x * 1e4).round() / 1e4).to_string());
        }
        Some(format!(
            "{} {} {}={}",
            self.word,
            quote(&self.name),
            self.key,
            vals.join(",")
        ))
    }

    /// The property a track moves, when one can.
    pub fn prop(&self) -> Option<Prop> {
        Some(match self.key {
            "power" | "strength" => Prop::Power,
            "color" => Prop::Color,
            "lens" => Prop::Lens,
            "fstop" => Prop::Fstop,
            "focus" => Prop::Focus,
            "radius" => Prop::Radius,
            "size" => Prop::Size,
            "cone" => Prop::Cone,
            _ => return None,
        })
    }

    /// The value as the panel shows it.
    pub fn text(&self) -> String {
        short(self.value).to_string()
    }
}

/// Where the panel is: rows of `label [bar] value` at the right edge.
#[derive(Clone, Copy, Debug)]
pub struct Panel {
    x: usize,
    y: usize,
    w: usize,
    row: usize,
    scale: usize,
}

impl Panel {
    /// The panel for a picture of `w` x `h`, below the HUD's lines.
    pub fn new(w: usize, h: usize) -> Panel {
        let scale = hud::scale_for(h);
        let width = 256 * scale;
        Panel {
            x: w.saturating_sub(width),
            y: 52 * scale,
            w: width,
            row: 14 * scale,
            scale,
        }
    }

    fn bar(&self) -> (usize, usize) {
        (self.x + 80 * self.scale, self.w - 136 * self.scale)
    }

    /// The row and the place on its bar (0..1) at pixel `p`; `None` outside the panel.
    ///
    /// ```
    /// let p = kiln_viewer::sliders::Panel::new(960, 540);
    /// assert_eq!(p.hit([10.0, 80.0], 3), None);
    /// let (row, f) = p.hit([960.0 - 256.0 + 80.0 + 60.0, 52.0 + 14.0 * 2.0 + 5.0], 3).unwrap();
    /// assert_eq!((row, f), (1, 0.5));
    /// ```
    pub fn hit(&self, p: [f64; 2], rows: usize) -> Option<(usize, f64)> {
        let (x, y) = (p[0] - self.x as f64, p[1] - (self.y + self.row) as f64);
        if x < 0.0 || x >= self.w as f64 || y < 0.0 || y >= (rows * self.row) as f64 {
            return None;
        }
        Some(((y / self.row as f64) as usize, self.along(p[0])))
    }

    /// The place on a bar (0..1) at pixel column `x`.
    pub fn along(&self, x: f64) -> f64 {
        let (at, len) = self.bar();
        ((x - at as f64) / len.max(1) as f64).clamp(0.0, 1.0)
    }

    /// Draw it.
    pub fn draw(&self, dst: &mut [u32], w: usize, h: usize, rows: &[Slider]) {
        let Some(first) = rows.first() else { return };
        let (k, pad) = (self.scale, 4 * self.scale);
        hud::shade(
            dst,
            w,
            h,
            self.x,
            self.y,
            self.w,
            self.row * (rows.len() + 1) + pad,
            90,
        );
        let title: String = format!("{} {}", first.word, first.name)
            .chars()
            .take(30)
            .collect();
        hud::text(
            dst,
            w,
            h,
            self.x + pad,
            self.y + pad,
            k,
            hud::PICKED,
            &title,
        );
        let (at, len) = self.bar();
        for (i, r) in rows.iter().enumerate() {
            let y = self.y + self.row * (i + 1) + pad;
            hud::text(dst, w, h, self.x + pad, y, k, 0xf0f0f0, r.label);
            hud::fill(dst, w, h, at, y + 3 * k, len, 2 * k, 0x606060);
            let on = (len as f64 * r.frac()) as usize;
            hud::fill(dst, w, h, at, y + 3 * k, on, 2 * k, 0xc0c0c0);
            hud::fill(
                dst,
                w,
                h,
                (at + on).saturating_sub(k),
                y,
                3 * k,
                8 * k,
                hud::PICKED,
            );
            hud::text(dst, w, h, at + len + 2 * pad, y, k, 0xf0f0f0, &r.text());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "kiln 1\nscene s\nmat Red base=0.7,0.05,0.04 clearcoat=1\nmesh b cube mat=Red\nobj Box mesh=b\n\
        light Sun sun strength=3\nlight Area area power=100 size=2\ncam C lens=50 fstop=2.8 focus=4\n";

    #[test]
    fn every_slider_reads_sets_and_writes_the_same_number() {
        let s = kiln_lang::parse(S).unwrap();
        for name in ["Box", "Sun", "Area", "C"] {
            let rows = of(&s, name);
            assert!(!rows.is_empty(), "{name}");
            for r in rows {
                assert!(
                    (r.at(r.frac()) - r.value).abs() <= 0.006 * r.value.max(0.1),
                    "{r:?}"
                );
                let to = r.at(0.4);
                let mut a = s.clone();
                r.set(&mut a, to).unwrap();
                assert!(r.same(&mut a, to), "{r:?}");
                // the line means the same, everything else as it was
                let line = r.line(&s, to).unwrap();
                let key = line.split(' ').nth(2).unwrap();
                let old = S
                    .lines()
                    .find(|l| l.split(' ').take(2).eq(line.split(' ').take(2)))
                    .unwrap();
                let mut kept: Vec<&str> = old.split(' ').collect();
                kept.retain(|w| w.split('=').next() != key.split('=').next());
                let b = kiln_lang::parse(&S.replace(old, &format!("{} {key}", kept.join(" "))))
                    .unwrap();
                let d = kiln_ir::diff(&a, &b);
                let mut b = b;
                assert!(r.same(&mut b, to), "{line}");
                assert!(d.changes.len() <= 1, "{line}: {d:?}");
            }
        }
    }

    #[test]
    fn a_material_shows_the_numbers_that_count() {
        let labels = |mat: &str| {
            let t = format!("kiln 1\nscene s\n{mat}\nmesh b cube mat=M\nobj Box mesh=b\n");
            let s = kiln_lang::parse(&t).unwrap();
            of(&s, "Box").iter().map(|r| r.label).collect::<Vec<_>>()
        };
        let rest = ["metal", "coat", "glass"];
        let own = labels("mat M { base = noise(obj).color; rough = noise(obj) }");
        assert_eq!(own, rest);
        let read = labels("mat M { base = noise(obj).color; rough = rough*noise(obj) } rough=0.4");
        assert_eq!(read, ["rough", "metal", "coat", "glass"]);
        assert!(labels("mat M volume=0.5").is_empty());
    }

    #[test]
    fn what_can_have_keys_says_so() {
        let s = kiln_lang::parse("kiln 1\nscene s\nlight S spot power=9 radius=0.1 cone=40\nlight A area size=2\n").unwrap();
        let prop = |n: &str, l: &str| of(&s, n).iter().find(|r| r.label == l).unwrap().prop();
        assert_eq!(prop("S", "radius"), Some(Prop::Radius));
        assert_eq!(prop("S", "cone"), Some(Prop::Cone));
        assert_eq!(prop("A", "size"), Some(Prop::Size));
    }
}

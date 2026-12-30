//! Letters of a font as solid shapes, in lines or along a path.
use crate::flat::{self, Region, P2};
use crate::path::{self, add, cross, dot, len, mul, sub, unit, Kind, D3};
use crate::shape::Shape;
use crate::{Args, Made, Part, World};
use std::path::{Path as File, PathBuf};
use ttf_parser::{Face, GlyphId, OutlineBuilder};

/// The outline of a glyph, in font units.
#[derive(Default)]
struct Pen {
    rings: Vec<Vec<P2>>,
    at: P2,
}

/// Steps of a curve in a letter.
const STEPS: usize = 6;

impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = [f64::from(x), f64::from(y)];
        self.rings.push(vec![self.at]);
    }
    fn line_to(&mut self, x: f32, y: f32) {
        self.at = [f64::from(x), f64::from(y)];
        if let Some(r) = self.rings.last_mut() {
            r.push(self.at);
        }
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let (a, b, c) = (self.at, [f64::from(x1), f64::from(y1)], [f64::from(x), f64::from(y)]);
        let third = |p: P2| std::array::from_fn(|k| (p[k] + 2.0 * b[k]) / 3.0);
        self.cubic(a, third(a), third(c), c);
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let p = |x: f32, y: f32| [f64::from(x), f64::from(y)];
        self.cubic(self.at, p(x1, y1), p(x2, y2), p(x, y));
    }
    fn close(&mut self) {}
}

impl Pen {
    fn cubic(&mut self, a: P2, b: P2, c: P2, d: P2) {
        let mut v = vec![];
        path::cubic([a, b, c, d].map(|p| [p[0], p[1], 0.0]), STEPS, &mut v);
        if let Some(r) = self.rings.last_mut() {
            r.extend(v.iter().map(|p| [p[0], p[1]]));
        }
        self.at = d;
    }
}

/// The file of a font: a path from `dir`, or the name of an installed one; `None`: a bold sans.
pub fn find_font(name: Option<&str>, dir: &File) -> Result<PathBuf, String> {
    if let Some(p) = name.map(|n| dir.join(n)).filter(|p| p.is_file()) {
        return Ok(p);
    }
    let home = std::env::home_dir().unwrap_or_default();
    let mut files = vec![];
    for r in ["/usr/share/fonts", "/usr/local/share/fonts", "/System/Library/Fonts", "/Library/Fonts", "C:/Windows/Fonts"] {
        walk(File::new(r), &mut files, 0);
    }
    for r in [".local/share/fonts", ".fonts", "Library/Fonts", "AppData/Local/Microsoft/Windows/Fonts"] {
        walk(&home.join(r), &mut files, 0);
    }
    let plain = |s: &str| s.to_lowercase().replace([' ', '-', '_'], "").trim_end_matches(".ttf").trim_end_matches(".otf").to_string();
    let wanted = match name {
        Some(n) => vec![plain(n), plain(n) + "regular"],
        None => ["DejaVuSans-Bold", "LiberationSans-Bold", "Arial Bold", "arialbd", "Helvetica", "DejaVuSans", "FreeSansBold"].map(plain).to_vec(),
    };
    files.sort();
    wanted
        .iter()
        .find_map(|w| files.iter().find(|f| f.file_stem().is_some_and(|s| plain(&s.to_string_lossy()) == *w)))
        .cloned()
        .ok_or_else(|| format!("font {}: not found; font= takes a .ttf or .otf file next to the scene, or a name like DejaVuSans", name.unwrap_or("(a bold sans)")))
}

fn walk(d: &File, out: &mut Vec<PathBuf>, depth: u32) {
    for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() && depth < 5 {
            walk(&p, out, depth + 1);
        } else if p.extension().is_some_and(|e| ["ttf", "otf", "ttc"].iter().any(|k| e.eq_ignore_ascii_case(k))) {
            out.push(p);
        }
    }
}

struct Letter {
    x: f64,
    wide: f64,
    shapes: Vec<Region>,
}

/// The letters of a line from x = 0 on, the em is 1; and its width.
fn line(f: &Face, t: &str, spacing: f64, missing: &mut Vec<char>) -> (Vec<Letter>, f64) {
    let em = f64::from(f.units_per_em());
    let (mut x, mut last, mut out) = (0.0, None, vec![]);
    let kern = |a: GlyphId, b: GlyphId| {
        let t = f.tables().kern?;
        t.subtables.into_iter().filter(|s| s.horizontal && !s.variable).find_map(|s| s.glyphs_kerning(a, b))
    };
    for c in t.chars() {
        let id = f.glyph_index(c).unwrap_or_else(|| {
            if !missing.contains(&c) {
                missing.push(c);
            }
            GlyphId(0)
        });
        x += last.and_then(|l| kern(l, id)).map_or(0.0, |k| f64::from(k) / em);
        let mut pen = Pen::default();
        f.outline_glyph(id, &mut pen);
        let rings: Vec<Vec<P2>> = pen.rings.iter().map(|r| r.iter().map(|p| p.map(|v| v / em)).collect()).collect();
        let wide = f64::from(f.glyph_hor_advance(id).unwrap_or(0)) / em;
        out.push(Letter { x, wide, shapes: flat::clean(&rings, false) });
        x += wide * spacing;
        last = Some(id);
    }
    let end = out.last().map_or(0.0, |l| l.x + l.wide);
    (out, end)
}

pub(crate) fn text(a: &Args, w: &World) -> Result<Made, String> {
    let t = a.text("text").filter(|t| !t.trim().is_empty()).ok_or("text= is needed: what it says")?;
    let t = t.replace("\\n", "\n");
    if t.chars().count() > 5000 {
        return Err("text: 5000 letters at most".into());
    }
    let size = a.num("size", 0.3, 1e-4..=1e4)?;
    let depth = a.num("depth", 0.05, 0.0..=1e4)?;
    let bevel = a.num("bevel", 0.0, 0.0..=1e4)?;
    let spacing = a.num("spacing", 1.0, 0.1..=10.0)?;
    let apart = a.num("line", 1.2, 0.1..=10.0)?;
    let offset = a.num("offset", 0.0, -1e6..=1e6)?;
    let align = match a.text("align").unwrap_or("center") {
        "left" => 0.0,
        "center" | "centre" => 0.5,
        "right" => 1.0,
        o => return Err(format!("align={o}: left, center or right")),
    };
    let kind = a.kind(Kind::Smooth)?;
    let p = match a.text("path") {
        Some(s) => Some(path::space(s, kind, a.on("closed", false)?, a.res()?, w.object)?),
        None => None,
    };
    let bytes = (w.file)(&format!("font:{}", a.text("font").unwrap_or("")))?;
    let f = Face::parse(&bytes, 0).map_err(|e| format!("font: {e}"))?;
    let mut missing = vec![];
    let mut m = Shape::default();
    for (row, l) in t.lines().enumerate() {
        let (letters, wide) = line(&f, l, spacing, &mut missing);
        let down = -(row as f64) * apart;
        let Some(p) = &p else {
            for g in &letters {
                for r in &g.shapes {
                    let r: Region = r.iter().map(|r| r.iter().map(|q| [(q[0] + g.x - wide * align) * size, (q[1] + down) * size]).collect()).collect();
                    flat::raise(&r, depth, bevel, &mut m);
                }
            }
            continue;
        };
        let at = p.lengths();
        let start = (at[at.len() - 1] - wide * size) * align + offset;
        let face = front(&p.pts);
        for g in &letters {
            // a letter stays whole and stands on the middle of its place
            let half = g.wide / 2.0;
            let (o, t) = p.at(&at, start + (g.x + half) * size);
            let (right, up) = stand(t, face);
            let out = cross(right, up);
            let mut one = Shape::default();
            for r in &g.shapes {
                let r: Region = r.iter().map(|r| r.iter().map(|q| [(q[0] - half) * size, (q[1] + down) * size]).collect()).collect();
                flat::raise(&r, depth, bevel, &mut one);
            }
            let first = m.pos.len() as u32;
            m.pos.extend(one.pos.iter().map(|q| add(o, add(mul(right, q[0]), add(mul(up, q[2]), mul(out, -q[1]))))));
            m.tri.extend(one.tri.iter().map(|t| t.map(|c| (c.0 + first, c.1))));
        }
    }
    let notes = if missing.is_empty() { vec![] } else { vec![format!("the font has no {}", missing.iter().map(|c| format!("'{c}'")).collect::<Vec<_>>().join(" "))] };
    Ok(Made { parts: vec![Part { prim: m.prim(), color: None }], notes })
}

/// The side a flat, upright path is read from (its normal, towards -y or -x); `None` for any other path.
fn front(p: &[D3]) -> Option<D3> {
    let a = p[0];
    let far = p.iter().copied().max_by(|x, y| len(sub(*x, a)).total_cmp(&len(sub(*y, a))))?;
    let d = unit(sub(far, a));
    let off = |q: &D3| {
        let v = sub(*q, a);
        sub(v, mul(d, dot(v, d)))
    };
    let side = p.iter().map(off).max_by(|x, y| len(*x).total_cmp(&len(*y)))?;
    if len(side) < 1e-6 * len(sub(far, a)) {
        return None;
    }
    let n = unit(cross(d, side));
    let flat = p.iter().all(|q| dot(sub(*q, a), n).abs() < 1e-4 * len(sub(far, a)));
    let sign = if n[1].abs() > 1e-6 { -n[1].signum() } else { -n[0].signum() };
    (flat && n[2].abs() < 0.2).then(|| mul(n, sign))
}

/// Right and up of a letter on a path that goes along `t`.
fn stand(t: D3, face: Option<D3>) -> (D3, D3) {
    let up = match face {
        // on an arch the feet stay on the line all the way round
        Some(f) => unit(cross(f, t)),
        None => {
            let z = [0.0, 0.0, 1.0];
            let u = sub(z, mul(t, t[2]));
            if len(u) > 1e-3 {
                unit(u)
            } else {
                [0.0, 1.0, 0.0]
            }
        }
    };
    (t, up)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{size, volume};

    fn make(args: &[(&str, &str)]) -> Result<Made, String> {
        let v: Vec<_> = args.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let w = World {
            object: &|_| None,
            file: &|f| {
                let n = f.strip_prefix("font:").filter(|n| !n.is_empty());
                std::fs::read(find_font(n, File::new("."))?).map_err(|e| e.to_string())
            },
        };
        crate::build(&crate::node("text", &v), &w)
    }

    #[test]
    fn letters_have_holes_depth_and_a_place() {
        if find_font(None, File::new(".")).is_err() {
            eprintln!("skipped: no sans font is installed");
            return;
        }
        let m = make(&[("text", "OI"), ("size", "1"), ("depth", "0.2"), ("bevel", "0.02")]).unwrap();
        let v = volume(&m);
        let [a, b] = size(&m);
        assert!(v > 0.02 && v < 0.2, "{v}");
        assert!((a[1] + 0.2).abs() < 1e-5 && b[1].abs() < 1e-5, "front at -depth: {a:?} {b:?}");
        assert!(b[2] > 0.6 && b[2] < 0.85 && a[2] > -0.1 && (a[0] + b[0]).abs() < 0.1, "{a:?} {b:?}");
        // two lines, the second one below
        assert!(size(&make(&[("text", "A\\nB"), ("size", "1")]).unwrap())[0][2] < -1.1);
        // over an arch: the letters in the middle are the highest and all look to -y
        let m = make(&[("text", "HHHHH"), ("size", "0.4"), ("depth", "0.1"), ("path", "-1,0,0 0,0,1 1,0,0")]).unwrap();
        let [a, b] = size(&m);
        assert!(b[2] > 1.2 && a[1] > -0.11 && b[1] < 0.01, "{a:?} {b:?}");
        volume(&m);
        // round a post, seen from outside
        let ring = make(&[("text", "HHH"), ("size", "0.4"), ("depth", "0.1"), ("path", "0,-1,0 1,0,0 0,1,0 -1,0,0"), ("closed", "1")]).unwrap();
        assert!(ring.parts[0].prim.positions.iter().all(|p| p[0].hypot(p[1]) > 0.9 && p[2] > -0.05));
        assert!(make(&[("text", "x"), ("font", "NoSuchFont")]).unwrap_err().contains("NoSuchFont"));
    }
}

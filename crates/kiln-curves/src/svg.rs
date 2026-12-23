//! SVG: path data, and the shapes of a file as solids in their colours.
use crate::flat::{self, Region, P2};
use crate::path::{self, Path, D3, MAX_POINTS};
use crate::shape::Shape;
use crate::{Args, Made, Part, World};
use i_overlay::mesh::float::stroke::offset::StrokeOffset;
use i_overlay::mesh::float::style::{LineCap, LineJoin, StrokeStyle};
use std::collections::HashMap;

/// Steps of a curve.
const STEPS: usize = 12;
/// Shapes a file may have, `use` counted.
const MAX_SHAPES: usize = 20_000;

/// The lines of SVG path data (`M0,0 C..`), as written: y is not turned round.
///
/// ```
/// let p = kiln_curves::svg::data("M0 0h2v1H0z m5,0 l1,1").unwrap();
/// assert_eq!((p.len(), p[0].closed, p[0].pts.len()), (2, true, 4));
/// assert_eq!(p[1].pts, [[5.0, 0.0, 0.0], [6.0, 1.0, 0.0]]);
/// assert!(kiln_curves::svg::data("M0,0 L1").unwrap_err().contains("L"));
/// ```
pub fn data(s: &str) -> Result<Vec<Path>, String> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut out: Vec<Path> = vec![];
    let mut cur: Vec<D3> = vec![];
    let (mut at, mut start, mut ctrl) = ([0.0f64; 2], [0.0f64; 2], None::<(P2, char)>);
    let mut cmd = ' ';
    let mut total = 0;
    let skip = |i: &mut usize| {
        while *i < b.len() && (b[*i].is_ascii_whitespace() || b[*i] == b',') {
            *i += 1;
        }
    };
    let number = |i: &mut usize, flag: bool, cmd: char| -> Result<f64, String> {
        skip(i);
        let a = *i;
        if flag && a < b.len() && matches!(b[a], b'0' | b'1') {
            *i += 1;
            return Ok(f64::from(b[a] - b'0'));
        }
        if *i < b.len() && matches!(b[*i], b'+' | b'-') {
            *i += 1;
        }
        let (mut dot, mut exp) = (false, false);
        while *i < b.len() {
            match b[*i] {
                b'0'..=b'9' => {}
                b'.' if !dot && !exp => dot = true,
                b'e' | b'E' if !exp && *i > a => {
                    exp = true;
                    if *i + 1 < b.len() && matches!(b[*i + 1], b'+' | b'-') {
                        *i += 1;
                    }
                }
                _ => break,
            }
            *i += 1;
        }
        let bad = || format!("path data: a number is missing after {cmd} (character {})", a + 1);
        s.get(a..*i).and_then(|t| t.parse().ok()).filter(|v: &f64| v.is_finite()).ok_or_else(bad)
    };
    let mut end = |cur: &mut Vec<D3>, closed: bool| {
        if cur.len() > 1 {
            out.push(Path { pts: std::mem::take(cur), closed });
        }
        cur.clear();
    };
    let d3 = |p: P2| [p[0], p[1], 0.0];
    loop {
        skip(&mut i);
        let Some(c) = b.get(i).map(|c| *c as char) else { break };
        if c.is_ascii_alphabetic() {
            cmd = c;
            i += 1;
        } else if matches!(cmd, ' ' | 'z' | 'Z') {
            return Err(format!("path data: a letter like M or L is missing before '{c}' (character {})", i + 1));
        }
        let rel = cmd.is_ascii_lowercase();
        let from = if rel { at } else { [0.0; 2] };
        let mut n = |flag| number(&mut i, flag, cmd);
        let point = |n: &mut dyn FnMut(bool) -> Result<f64, String>| -> Result<P2, String> { Ok([from[0] + n(false)?, from[1] + n(false)?]) };
        if cur.is_empty() && !matches!(cmd, 'M' | 'm' | 'z' | 'Z') {
            cur.push(d3(at));
        }
        let before = ctrl.take();
        let mirror = |kind: char| match before {
            Some((c, k)) if k == kind => [2.0 * at[0] - c[0], 2.0 * at[1] - c[1]],
            _ => at,
        };
        match cmd.to_ascii_uppercase() {
            'M' => {
                let p = point(&mut n)?;
                end(&mut cur, false);
                (at, start) = (p, p);
                cur.push(d3(p));
                cmd = if rel { 'l' } else { 'L' };
            }
            'L' => {
                at = point(&mut n)?;
                cur.push(d3(at));
            }
            'H' => {
                at[0] = from[0] + n(false)?;
                cur.push(d3(at));
            }
            'V' => {
                at[1] = from[1] + n(false)?;
                cur.push(d3(at));
            }
            k @ ('C' | 'S') => {
                let a = if k == 'C' { point(&mut n)? } else { mirror('C') };
                let (b, p) = (point(&mut n)?, point(&mut n)?);
                path::cubic([at, a, b, p].map(d3), STEPS, &mut cur);
                (at, ctrl) = (p, Some((b, 'C')));
            }
            k @ ('Q' | 'T') => {
                let a = if k == 'Q' { point(&mut n)? } else { mirror('Q') };
                let p = point(&mut n)?;
                let third = |e: P2| std::array::from_fn(|k| (e[k] + 2.0 * a[k]) / 3.0);
                path::cubic([at, third(at), third(p), p].map(d3), STEPS, &mut cur);
                (at, ctrl) = (p, Some((a, 'Q')));
            }
            'A' => {
                let (rx, ry, turn, large, sweep) = (n(false)?, n(false)?, n(false)?, n(true)? != 0.0, n(true)? != 0.0);
                let p = point(&mut n)?;
                arc(at, p, [rx, ry], turn, large, sweep, &mut cur);
                at = p;
            }
            'Z' => {
                end(&mut cur, true);
                at = start;
            }
            c => return Err(format!("path data: no command '{c}' (character {i})")),
        }
        total += 1;
        if total * STEPS > MAX_POINTS * 10 {
            return Err("path data: too long".into());
        }
    }
    end(&mut cur, false);
    Ok(out)
}

/// An elliptic arc (SVG 1.1, F.6).
fn arc(a: P2, b: P2, r: P2, turn: f64, large: bool, sweep: bool, out: &mut Vec<D3>) {
    let (mut rx, mut ry) = (r[0].abs(), r[1].abs());
    if rx < 1e-12 || ry < 1e-12 || a == b {
        out.push([b[0], b[1], 0.0]);
        return;
    }
    let (s, c) = turn.to_radians().sin_cos();
    let (dx, dy) = ((a[0] - b[0]) / 2.0, (a[1] - b[1]) / 2.0);
    let (x, y) = (c * dx + s * dy, c * dy - s * dx);
    let k = (x / rx).powi(2) + (y / ry).powi(2);
    if k > 1.0 {
        (rx, ry) = (rx * k.sqrt(), ry * k.sqrt());
    }
    let d = (rx * y).powi(2) + (ry * x).powi(2);
    let m = (((rx * ry).powi(2) - d) / d).max(0.0).sqrt() * if large == sweep { -1.0 } else { 1.0 };
    let (cx, cy) = (m * rx * y / ry, -m * ry * x / rx);
    let mid = [c * cx - s * cy + (a[0] + b[0]) / 2.0, s * cx + c * cy + (a[1] + b[1]) / 2.0];
    let ang = |px: f64, py: f64| ((py - cy) / ry).atan2((px - cx) / rx);
    let (t0, t1) = (ang(x, y), ang(-x, -y));
    let mut dt = t1 - t0;
    let tau = std::f64::consts::TAU;
    if sweep && dt < 0.0 {
        dt += tau;
    } else if !sweep && dt > 0.0 {
        dt -= tau;
    }
    let n = (dt.abs() / 0.13).ceil().max(1.0) as usize;
    for i in 1..n {
        let (st, ct) = (t0 + dt * i as f64 / n as f64).sin_cos();
        out.push([mid[0] + c * rx * ct - s * ry * st, mid[1] + s * rx * ct + c * ry * st, 0.0]);
    }
    out.push([b[0], b[1], 0.0]);
}

/// An element of the file.
#[derive(Default)]
struct El {
    name: String,
    at: HashMap<String, String>,
    kids: Vec<El>,
    text: String,
}

fn parse(b: &[u8]) -> Result<El, String> {
    use quick_xml::events::Event;
    let mut r = quick_xml::Reader::from_reader(b);
    let mut stack = vec![El::default()];
    let open = |e: &quick_xml::events::BytesStart| {
        let local = |n: &[u8]| String::from_utf8_lossy(n.rsplit(|c| *c == b':').next().unwrap_or(n)).into_owned();
        let mut el = El { name: local(e.name().as_ref()), ..Default::default() };
        for a in e.attributes().with_checks(false).flatten() {
            el.at.insert(local(a.key.as_ref()), String::from_utf8_lossy(&a.value).replace("&quot;", "\"").replace("&amp;", "&"));
        }
        el
    };
    let mut buf = vec![];
    loop {
        match r.read_event_into(&mut buf) {
            Ok(Event::Start(e)) => {
                if stack.len() > 200 {
                    return Err("nested too deep".into());
                }
                stack.push(open(&e));
            }
            Ok(Event::Empty(e)) => {
                let el = open(&e);
                stack.last_mut().ok_or("broken")?.kids.push(el);
            }
            Ok(Event::End(_)) => {
                let el = stack.pop().ok_or("broken")?;
                stack.last_mut().ok_or("an end tag without a start")?.kids.push(el);
            }
            Ok(Event::Text(t)) => stack.last_mut().ok_or("broken")?.text += &String::from_utf8_lossy(&t),
            Ok(Event::CData(t)) => stack.last_mut().ok_or("broken")?.text += &String::from_utf8_lossy(&t),
            Ok(Event::Eof) => break,
            Ok(_) => {}
            Err(e) => return Err(format!("not a sound XML file: {e}")),
        }
        buf.clear();
    }
    if stack.len() > 1 {
        return Err(format!("the file ends inside <{}>", stack[stack.len() - 1].name));
    }
    let root = stack.remove(0);
    root.kids.into_iter().find(|k| k.name == "svg").ok_or_else(|| "no <svg> in it".into())
}

type M = [f64; 6];

fn times(a: M, b: M) -> M {
    [
        a[0] * b[0] + a[2] * b[1],
        a[1] * b[0] + a[3] * b[1],
        a[0] * b[2] + a[2] * b[3],
        a[1] * b[2] + a[3] * b[3],
        a[0] * b[4] + a[2] * b[5] + a[4],
        a[1] * b[4] + a[3] * b[5] + a[5],
    ]
}

fn numbers(s: &str) -> Vec<f64> {
    s.split([',', ' ', '\n', '\t', '\r']).filter(|x| !x.is_empty()).filter_map(|x| x.parse().ok()).collect()
}

fn transform(s: &str) -> M {
    let mut m = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    for part in s.split(')') {
        let Some((f, v)) = part.split_once('(') else { continue };
        let v = numbers(v);
        let g = |i: usize| v.get(i).copied();
        let t = match (f.trim_matches(|c: char| !c.is_alphabetic()), v.len()) {
            ("matrix", 6) => [v[0], v[1], v[2], v[3], v[4], v[5]],
            ("translate", 1..) => [1.0, 0.0, 0.0, 1.0, v[0], g(1).unwrap_or(0.0)],
            ("scale", 1..) => [v[0], 0.0, 0.0, g(1).unwrap_or(v[0]), 0.0, 0.0],
            ("rotate", 1..) => {
                let (s, c) = v[0].to_radians().sin_cos();
                let (x, y) = (g(1).unwrap_or(0.0), g(2).unwrap_or(0.0));
                [c, s, -s, c, x - c * x + s * y, y - s * x - c * y]
            }
            ("skewX", 1..) => [1.0, 0.0, v[0].to_radians().tan(), 1.0, 0.0, 0.0],
            ("skewY", 1..) => [1.0, v[0].to_radians().tan(), 0.0, 1.0, 0.0, 0.0],
            _ => continue,
        };
        m = times(m, t);
    }
    m
}

/// A length; units other than px are close to what a browser makes of them.
fn length(s: &str) -> Option<f64> {
    let s = s.trim();
    let e = s.find(|c: char| !(c.is_ascii_digit() || "+-.".contains(c))).unwrap_or(s.len());
    let k = match &s[e..] {
        "mm" => 96.0 / 25.4,
        "cm" => 96.0 / 2.54,
        "in" => 96.0,
        "pt" => 96.0 / 72.0,
        "pc" => 16.0,
        _ => 1.0,
    };
    s[..e].parse::<f64>().ok().map(|v| v * k)
}

const NAMES: &[(&str, u32)] = &[
    ("black", 0), ("white", 0xffffff), ("red", 0xff0000), ("lime", 0xff00), ("green", 0x8000), ("blue", 0xff), ("navy", 0x80),
    ("yellow", 0xffff00), ("orange", 0xffa500), ("gold", 0xffd700), ("purple", 0x800080), ("pink", 0xffc0cb), ("hotpink", 0xff69b4),
    ("magenta", 0xff00ff), ("fuchsia", 0xff00ff), ("cyan", 0xffff), ("aqua", 0xffff), ("teal", 0x8080), ("olive", 0x808000),
    ("maroon", 0x800000), ("brown", 0xa52a2a), ("gray", 0x808080), ("grey", 0x808080), ("silver", 0xc0c0c0), ("lightgray", 0xd3d3d3),
    ("lightgrey", 0xd3d3d3), ("darkgray", 0xa9a9a9), ("darkgrey", 0xa9a9a9), ("dimgray", 0x696969), ("crimson", 0xdc143c),
    ("tomato", 0xff6347), ("coral", 0xff7f50), ("salmon", 0xfa8072), ("darkred", 0x8b0000), ("firebrick", 0xb22222),
    ("darkorange", 0xff8c00), ("chocolate", 0xd2691e), ("tan", 0xd2b48c), ("beige", 0xf5f5dc), ("ivory", 0xfffff0),
    ("khaki", 0xf0e68c), ("darkgreen", 0x6400), ("forestgreen", 0x228b22), ("limegreen", 0x32cd32), ("seagreen", 0x2e8b57),
    ("yellowgreen", 0x9acd32), ("turquoise", 0x40e0d0), ("skyblue", 0x87ceeb), ("lightblue", 0xadd8e6), ("steelblue", 0x4682b4),
    ("dodgerblue", 0x1e90ff), ("royalblue", 0x4169e1), ("darkblue", 0x8b), ("midnightblue", 0x191970), ("slateblue", 0x6a5acd),
    ("indigo", 0x4b0082), ("violet", 0xee82ee), ("orchid", 0xda70d6), ("plum", 0xdda0dd), ("lavender", 0xe6e6fa),
    ("slategray", 0x708090), ("whitesmoke", 0xf5f5f5), ("snow", 0xfffafa),
];

fn color(s: &str) -> Option<[f32; 3]> {
    let s = s.trim().to_lowercase();
    let c = if let Some(h) = s.strip_prefix('#') {
        let v = u32::from_str_radix(h.get(..h.len().min(6))?, 16).ok()?;
        match h.len() {
            3 | 4 => {
                let v = u32::from_str_radix(&h[..3], 16).ok()?;
                [v >> 8, (v >> 4) & 15, v & 15].map(|x| x * 17)
            }
            6 | 8 => [v >> 16, (v >> 8) & 255, v & 255],
            _ => return None,
        }
    } else if let Some(v) = s.strip_prefix("rgb").and_then(|t| t.split_once('(')) {
        let v: Vec<f64> = v
            .1
            .trim_end_matches(')')
            .split([',', ' ', '/'])
            .filter(|x| !x.is_empty())
            .filter_map(|x| x.strip_suffix('%').map_or_else(|| x.parse().ok(), |x| x.parse::<f64>().ok().map(|v| v * 2.55)))
            .collect();
        [*v.first()?, *v.get(1)?, *v.get(2)?].map(|x| x.round().clamp(0.0, 255.0) as u32)
    } else {
        let v = NAMES.iter().find(|n| n.0 == s)?.1;
        [v >> 16, (v >> 8) & 255, v & 255]
    };
    Some(c.map(|x| {
        let x = x as f32 / 255.0;
        if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
    }))
}

#[derive(Clone)]
struct Style {
    fill: Option<[f32; 3]>,
    stroke: Option<[f32; 3]>,
    width: f64,
    even_odd: bool,
    current: [f32; 3],
    cap: String,
    join: String,
}

struct Reader<'a> {
    ids: HashMap<&'a str, &'a El>,
    css: Vec<(String, String)>,
    /// Bottom to top.
    layers: Vec<([f32; 3], Vec<Region>)>,
    notes: Vec<String>,
    points: usize,
}

impl<'a> Reader<'a> {
    fn note(&mut self, n: &str) {
        if !self.notes.iter().any(|x| x == n) {
            self.notes.push(n.into());
        }
    }

    fn index(&mut self, e: &'a El) {
        if let Some(i) = e.at.get("id") {
            self.ids.insert(i, e);
        }
        if e.name == "style" {
            for rule in e.text.split('}') {
                if let Some((names, body)) = rule.split_once('{') {
                    self.css.extend(names.split(',').map(|n| (n.trim().to_string(), body.to_string())));
                }
            }
        }
        e.kids.iter().for_each(|k| self.index(k));
    }

    /// What an element says about itself: attributes, then rules, then `style=`.
    fn says(&self, e: &El, key: &str) -> Option<String> {
        let within = |body: &str| {
            let v = body.split(';').filter_map(|d| d.split_once(':')).rfind(|d| d.0.trim() == key)?;
            Some(v.1.replace("!important", "").trim().to_string())
        };
        let class: Vec<&str> = e.at.get("class").map(|c| c.split_whitespace().collect()).unwrap_or_default();
        let hit = |s: &str| match s.split_at_checked(1) {
            Some((".", c)) => class.contains(&c),
            Some(("#", i)) => e.at.get("id").is_some_and(|x| x == i),
            _ => s == e.name,
        };
        e.at.get("style")
            .and_then(|s| within(s))
            .or_else(|| self.css.iter().rev().filter(|r| hit(&r.0)).find_map(|r| within(&r.1)))
            .or_else(|| e.at.get(key).cloned())
    }

    fn paint(&mut self, s: &str, st: &Style, was: Option<[f32; 3]>) -> Option<[f32; 3]> {
        match s.trim() {
            "none" | "transparent" => None,
            "inherit" => was,
            "currentColor" | "currentcolor" => Some(st.current),
            u if u.starts_with("url(") => {
                self.note("gradients and patterns are one colour");
                let id = u.trim_start_matches("url(").split(')').next()?.trim_matches(|c| "\"'#".contains(c));
                let mut e = self.ids.get(id).copied()?;
                for _ in 0..8 {
                    if e.kids.iter().any(|k| k.name == "stop") {
                        break;
                    }
                    e = self.ids.get(e.at.get("href")?.trim_start_matches('#')).copied()?;
                }
                let c: Vec<_> = e.kids.iter().filter(|k| k.name == "stop").filter_map(|k| color(&self.says(k, "stop-color")?)).collect();
                (!c.is_empty()).then(|| std::array::from_fn(|i| c.iter().map(|c| c[i]).sum::<f32>() / c.len() as f32))
            }
            c => color(c).or_else(|| {
                self.note(&format!("colour '{c}' is not known, black instead"));
                Some([0.0; 3])
            }),
        }
    }

    fn walk(&mut self, e: &'a El, m: M, st: &Style, depth: usize) -> Result<(), String> {
        if depth > 64 || self.layers.len() > MAX_SHAPES || self.points > 4_000_000 {
            return Err("too many shapes, or a <use> of itself".into());
        }
        if matches!(e.name.as_str(), "defs" | "clipPath" | "mask" | "symbol" | "style" | "linearGradient" | "radialGradient" | "pattern" | "marker" | "filter" | "title" | "desc" | "metadata")
            && !(e.name == "symbol" && depth > 0 && st.join == "use")
        {
            return Ok(());
        }
        let off = |k: &str| self.says(e, k).and_then(|v| v.parse::<f64>().ok()) == Some(0.0);
        if self.says(e, "display").as_deref() == Some("none") || self.says(e, "visibility").as_deref() == Some("hidden") || off("opacity") {
            return Ok(());
        }
        let (no_fill, no_stroke) = (off("fill-opacity"), off("stroke-opacity"));
        let mut st = st.clone();
        if st.join == "use" {
            st.join.clear();
        }
        if let Some(c) = self.says(e, "color").and_then(|c| color(&c)) {
            st.current = c;
        }
        if let Some(f) = self.says(e, "fill") {
            st.fill = self.paint(&f, &st, st.fill);
        }
        if let Some(f) = self.says(e, "stroke") {
            st.stroke = self.paint(&f, &st, st.stroke);
        }
        if let Some(w) = self.says(e, "stroke-width").and_then(|w| length(&w)) {
            st.width = w;
        }
        if let Some(r) = self.says(e, "fill-rule") {
            st.even_odd = r == "evenodd";
        }
        for (k, v) in [("stroke-linecap", &mut st.cap), ("stroke-linejoin", &mut st.join)] {
            if let Some(x) = self.says(e, k) {
                *v = x;
            }
        }
        if no_fill {
            st.fill = None;
        }
        if no_stroke {
            st.stroke = None;
        }
        if self.says(e, "clip-path").is_some_and(|c| c != "none") || self.says(e, "mask").is_some_and(|c| c != "none") {
            self.note("clip paths and masks are left out");
        }
        let m = e.at.get("transform").map_or(m, |t| times(m, transform(t)));
        let l = |k: &str| e.at.get(k).and_then(|v| length(v));
        let g = |k: &str| l(k).unwrap_or(0.0);
        let lines = match e.name.as_str() {
            "svg" | "g" | "a" | "switch" | "symbol" => {
                for k in &e.kids {
                    self.walk(k, m, &st, depth + 1)?;
                }
                return Ok(());
            }
            "use" => {
                let to = e.at.get("href").map(|h| h.trim_start_matches('#'));
                if let Some(t) = to.and_then(|t| self.ids.get(t).copied()) {
                    // tells `walk` that a <symbol> is wanted now
                    st.join = "use".into();
                    self.walk(t, times(m, [1.0, 0.0, 0.0, 1.0, g("x"), g("y")]), &st, depth + 1)?;
                }
                return Ok(());
            }
            "path" => data(e.at.get("d").map_or("", |d| d))?,
            "rect" => {
                let (x, y, w, h) = (g("x"), g("y"), g("width"), g("height"));
                if w <= 0.0 || h <= 0.0 {
                    return Ok(());
                }
                let rx = l("rx").or(l("ry")).unwrap_or(0.0).clamp(0.0, w / 2.0);
                let ry = l("ry").or(l("rx")).unwrap_or(0.0).clamp(0.0, h / 2.0);
                let (r, b) = (x + w, y + h);
                if rx > 0.0 && ry > 0.0 {
                    data(&format!(
                        "M{} {y} H{} A{rx} {ry} 0 0 1 {r} {} V{} A{rx} {ry} 0 0 1 {} {b} H{} A{rx} {ry} 0 0 1 {x} {} V{} A{rx} {ry} 0 0 1 {} {y} Z",
                        x + rx, r - rx, y + ry, b - ry, r - rx, x + rx, b - ry, y + ry, x + rx
                    ))?
                } else {
                    data(&format!("M{x} {y} H{r} V{b} H{x} Z"))?
                }
            }
            "circle" | "ellipse" => {
                let (x, y) = (g("cx"), g("cy"));
                let (rx, ry) = if e.name == "circle" { (g("r"), g("r")) } else { (g("rx"), g("ry")) };
                if rx <= 0.0 || ry <= 0.0 {
                    return Ok(());
                }
                data(&format!("M{} {y} A{rx} {ry} 0 0 1 {} {y} A{rx} {ry} 0 0 1 {} {y} Z", x - rx, x + rx, x - rx))?
            }
            "line" => vec![Path { pts: vec![[g("x1"), g("y1"), 0.0], [g("x2"), g("y2"), 0.0]], closed: false }],
            "polyline" | "polygon" => {
                let v = numbers(e.at.get("points").map_or("", |p| p));
                let pts: Vec<D3> = v.as_chunks::<2>().0.iter().map(|p| [p[0], p[1], 0.0]).collect();
                vec![Path { pts, closed: e.name == "polygon" }]
            }
            "text" => {
                self.note("text is left out: turn it into paths, or use `geo X text`");
                return Ok(());
            }
            "image" => {
                self.note("pictures are left out");
                return Ok(());
            }
            _ => return Ok(()),
        };
        let flat2 = |p: &Path| -> Vec<P2> { p.pts.iter().map(|p| [p[0], p[1]]).collect() };
        self.points += lines.iter().map(|p| p.pts.len()).sum::<usize>();
        // y up from here on
        let put = |r: &[P2]| -> Vec<P2> { r.iter().map(|p| [m[0] * p[0] + m[2] * p[1] + m[4], -(m[1] * p[0] + m[3] * p[1] + m[5])]).collect() };
        if let Some(c) = st.fill {
            let rings: Vec<Vec<P2>> = lines.iter().map(|p| put(&flat2(p))).collect();
            self.layers.push((c, flat::clean(&rings, st.even_odd)));
        }
        if let Some(c) = st.stroke.filter(|_| st.width > 0.0) {
            if self.says(e, "stroke-dasharray").is_some_and(|d| d != "none") {
                self.note("dashed lines are whole");
            }
            let mut rings = vec![];
            for p in lines.iter().filter(|p| p.pts.len() > 1) {
                let cap = || match st.cap.as_str() {
                    "round" => LineCap::Round(0.2),
                    "square" => LineCap::Square,
                    _ => LineCap::Butt,
                };
                let style = StrokeStyle::new(st.width).start_cap(cap()).end_cap(cap()).line_join(match st.join.as_str() {
                    "round" => LineJoin::Round(0.2),
                    "bevel" => LineJoin::Bevel,
                    _ => LineJoin::Miter(0.5),
                });
                rings.extend(flat2(p).stroke(style, p.closed).into_iter().flatten().map(|r| put(&r)));
            }
            // a mirrored transform turns every ring round, all alike
            self.layers.push((c, flat::clean(&rings, false)));
        }
        Ok(())
    }
}

pub(crate) fn svg(a: &Args, w: &World) -> Result<Made, String> {
    let name = a.text("file").ok_or("file= is needed: the .svg file")?;
    let size = a.num("size", 1.0, 1e-4..=1e5)?;
    let depth = a.num("depth", 0.05, 0.0..=1e5)?;
    let bevel = a.num("bevel", 0.0, 0.0..=1e5)?;
    let bytes = (w.file)(name)?;
    if bytes.starts_with(&[0x1f, 0x8b]) {
        return Err(format!("{name}: a packed .svgz; unpack it first"));
    }
    let root = parse(&bytes).map_err(|e| format!("{name}: {e}"))?;
    let mut r = Reader { ids: HashMap::new(), css: vec![], layers: vec![], notes: vec![], points: 0 };
    r.index(&root);
    let st = Style { fill: Some([0.0; 3]), stroke: None, width: 1.0, even_odd: false, current: [0.0; 3], cap: String::new(), join: String::new() };
    r.walk(&root, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0], &st, 0).map_err(|e| format!("{name}: {e}"))?;

    let (mut lo, mut hi) = ([f64::MAX; 2], [f64::MIN; 2]);
    for p in r.layers.iter().flat_map(|l| &l.1).flatten().flatten() {
        for k in 0..2 {
            (lo[k], hi[k]) = (lo[k].min(p[k]), hi[k].max(p[k]));
        }
    }
    if lo[0] > hi[0] {
        return Err(format!("{name}: no shapes in it{}", r.notes.iter().map(|n| format!("; {n}")).collect::<String>()));
    }
    // as high as asked for, on the ground, in the middle
    let k = size / (hi[1] - lo[1]).max((hi[0] - lo[0]) * 1e-3);
    let mid = (lo[0] + hi[0]) / 2.0;
    for p in r.layers.iter_mut().flat_map(|l| &mut l.1).flatten().flatten() {
        *p = [(p[0] - mid) * k, (p[1] - lo[1]) * k];
    }
    // what lies on top cuts away what is below: one flat face, no two faces at one place
    let mut over: Vec<Region> = vec![];
    let mut colors: Vec<([f32; 3], Vec<Vec<P2>>)> = vec![];
    for (c, shape) in r.layers.iter().rev() {
        let (seen, both) = flat::split(shape, &over);
        over = both;
        let rings = seen.into_iter().flatten();
        match colors.iter_mut().find(|x| x.0 == *c) {
            Some(x) => x.1.extend(rings),
            None => colors.push((*c, rings.collect())),
        }
    }
    let parts = colors.iter().rev().map(|(c, rings)| {
        let mut m = Shape::default();
        flat::clean(rings, false).iter().for_each(|r| flat::raise(r, depth, bevel, &mut m));
        Part { prim: m.prim(), color: Some(*c) }
    });
    Ok(Made { parts: parts.collect(), notes: r.notes })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{size, volume};

    fn make(svg: &str, args: &[(&str, &str)]) -> Result<Made, String> {
        let mut v = vec![("file".to_string(), "a.svg".to_string())];
        v.extend(args.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let w = World { object: &|_| None, file: &|_| Ok(svg.as_bytes().to_vec()) };
        crate::build(&crate::node("svg", &v), &w)
    }

    #[test]
    fn a_logo_in_two_colours() {
        let m = make(
            r##"<?xml version="1.0"?><!-- a --><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 10"><style>.a, .b { fill: #ff0000 }</style>
            <defs><circle id="dot" r="2"/></defs>
            <rect class="a" width="20" height="10"/><g transform="translate(5 5)" fill="white"><use href="#dot"/><use href="#dot" x="10"/></g>
            <text>no</text></svg>"##,
            &[("size", "1"), ("depth", "0.1")],
        )
        .unwrap();
        assert_eq!(m.parts.iter().map(|p| p.color.unwrap()).collect::<Vec<_>>(), [[1.0, 0.0, 0.0], [1.0; 3]]);
        assert_eq!(size(&m), [[-1.0, -0.1, 0.0], [1.0, 0.0, 1.0]]);
        // red with two holes, and two white dots in them
        let one = |i: usize| volume(&Made { parts: vec![m.parts[i].clone()], notes: vec![] });
        let dots = 2.0 * std::f64::consts::PI * 0.04 * 0.1;
        assert!((one(1) - dots).abs() < 1e-3 && (one(0) + one(1) - 0.2).abs() < 1e-4, "{} {}", one(0), one(1));
        assert!(m.notes[0].contains("text is left out"));
    }

    #[test]
    fn strokes_arcs_and_mirrors() {
        // a ring drawn as a line, mirrored
        let m = make(r#"<svg><path transform="scale(-1,1)" d="M-5,0a5 5 0 1010 0a5 5 0 10-10 0z" style="fill:none;stroke:rgb(0,0,255);stroke-width:2"/></svg>"#, &[("size", "12"), ("depth", "1")]).unwrap();
        let v = volume(&m);
        assert!((v - std::f64::consts::PI * 20.0).abs() < 0.4, "{v}");
        assert_eq!(m.parts[0].color, Some([0.0, 0.0, 1.0]));
        for (s, want) in [
            ("<svg><rect", "XML"),
            ("<svg><g></svg>", "XML"),
            ("<html/>", "no <svg>"),
            ("<svg/>", "no shapes"),
            ("<svg><path d='M0 0 L5'/></svg>", "after L"),
            ("<svg><g id='a'><use href='#a'/></g></svg>", "use"),
        ] {
            let e = make(s, &[]).unwrap_err();
            assert!(e.starts_with("a.svg: ") && e.contains(want), "{s}: {e}");
        }
    }
}

// SPDX-FileCopyrightText: 2026 Hyperbond Studio Pte. Ltd.
// SPDX-License-Identifier: GPL-2.0-or-later
//! The pictures `kiln ref` draws: how far things stand, a colour graph, and where two pictures differ, with small letters on them.
use crate::frames::{Graph, BINS, TINTS};
use kiln_io::seen::Shown;

pub type Rgb = [u8; 3];
const PAPER: Rgb = [24, 24, 28];
const INK: Rgb = [235, 235, 235];
const FAINT: Rgb = [70, 70, 78];

/// A picture to draw on.
#[derive(Clone, Debug)]
pub struct Page {
    pub w: usize,
    pub h: usize,
    pub px: Vec<Rgb>,
}

/// 5 x 7 dots, a row a number: 0-9, A-Z, then the signs of [`SIGNS`].
const LETTERS: [[u8; 7]; 36] = [
    [14, 17, 19, 21, 25, 17, 14],
    [4, 12, 4, 4, 4, 4, 14],
    [14, 17, 1, 2, 4, 8, 31],
    [31, 2, 4, 2, 1, 17, 14],
    [2, 6, 10, 18, 31, 2, 2],
    [31, 16, 30, 1, 1, 17, 14],
    [6, 8, 16, 30, 17, 17, 14],
    [31, 1, 2, 4, 8, 8, 8],
    [14, 17, 17, 14, 17, 17, 14],
    [14, 17, 17, 15, 1, 2, 12],
    [14, 17, 17, 31, 17, 17, 17],
    [30, 17, 17, 30, 17, 17, 30],
    [14, 17, 16, 16, 16, 17, 14],
    [30, 17, 17, 17, 17, 17, 30],
    [31, 16, 16, 30, 16, 16, 31],
    [31, 16, 16, 30, 16, 16, 16],
    [14, 17, 16, 23, 17, 17, 14],
    [17, 17, 17, 31, 17, 17, 17],
    [14, 4, 4, 4, 4, 4, 14],
    [7, 2, 2, 2, 2, 18, 12],
    [17, 18, 20, 24, 20, 18, 17],
    [16, 16, 16, 16, 16, 16, 31],
    [17, 27, 21, 21, 17, 17, 17],
    [17, 25, 21, 19, 17, 17, 17],
    [14, 17, 17, 17, 17, 17, 14],
    [30, 17, 17, 30, 16, 16, 16],
    [14, 17, 17, 17, 21, 18, 13],
    [30, 17, 17, 30, 20, 18, 17],
    [15, 16, 16, 14, 1, 1, 30],
    [31, 4, 4, 4, 4, 4, 4],
    [17, 17, 17, 17, 17, 17, 14],
    [17, 17, 17, 17, 17, 10, 4],
    [17, 17, 17, 21, 21, 27, 17],
    [17, 17, 10, 4, 10, 17, 17],
    [17, 17, 10, 4, 4, 4, 4],
    [31, 1, 2, 4, 8, 16, 31],
];
const SIGNS: [(char, [u8; 7]); 12] = [
    ('.', [0, 0, 0, 0, 0, 12, 12]),
    (',', [0, 0, 0, 0, 12, 4, 8]),
    ('-', [0, 0, 0, 31, 0, 0, 0]),
    ('+', [0, 4, 4, 31, 4, 4, 0]),
    ('%', [24, 25, 2, 4, 8, 19, 3]),
    ('/', [1, 1, 2, 4, 8, 16, 16]),
    (':', [0, 12, 12, 0, 12, 12, 0]),
    ('=', [0, 0, 31, 0, 31, 0, 0]),
    ('#', [10, 10, 31, 10, 31, 10, 10]),
    ('(', [2, 4, 8, 8, 8, 4, 2]),
    (')', [8, 4, 2, 2, 2, 4, 8]),
    ('|', [4, 4, 4, 4, 4, 4, 4]),
];

fn dots(c: char) -> [u8; 7] {
    match c.to_digit(36) {
        Some(i) => LETTERS[i as usize],
        None => SIGNS.iter().find(|s| s.0 == c).map_or([0; 7], |s| s.1),
    }
}

impl Page {
    pub fn new(w: usize, h: usize) -> Page {
        Page { w, h, px: vec![PAPER; w * h] }
    }

    pub fn dot(&mut self, x: i64, y: i64, c: Rgb) {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            self.px[y as usize * self.w + x as usize] = c;
        }
    }

    pub fn fill(&mut self, x: usize, y: usize, w: usize, h: usize, c: Rgb) {
        for y in y..(y + h).min(self.h) {
            self.px[y * self.w..][x.min(self.w)..(x + w).min(self.w)].fill(c);
        }
    }

    pub fn line(&mut self, a: [f64; 2], b: [f64; 2], c: Rgb) {
        let n = (b[0] - a[0]).abs().max((b[1] - a[1]).abs()).ceil().max(1.0) as usize;
        for i in 0..=n {
            let t = i as f64 / n as f64;
            self.dot((a[0] + (b[0] - a[0]) * t).round() as i64, (a[1] + (b[1] - a[1]) * t).round() as i64, c);
        }
    }

    /// Letters `k` times 5 x 7 dots large; on a dark ground when they stand on a picture.
    pub fn text(&mut self, x: usize, y: usize, k: usize, t: &str, c: Rgb, ground: bool) {
        if ground {
            self.fill(x.saturating_sub(k), y.saturating_sub(k), wide(t, k) + k, 9 * k, [0, 0, 0]);
        }
        for (i, ch) in t.chars().enumerate() {
            for (r, row) in dots(ch).iter().enumerate() {
                for col in (0..5).filter(|col| row >> (4 - col) & 1 == 1) {
                    self.fill(x + (i * 6 + col) * k, y + r * k, k, k, c);
                }
            }
        }
    }

    /// Another picture, its upper left corner at `x`, `y`.
    pub fn put(&mut self, x: usize, y: usize, p: &Page) {
        for r in 0..p.h.min(self.h.saturating_sub(y)) {
            let n = p.w.min(self.w.saturating_sub(x));
            self.px[(y + r) * self.w + x..][..n].copy_from_slice(&p.px[r * p.w..][..n]);
        }
    }

    /// As a JPEG; from about 85 on small letters stay readable.
    pub fn jpeg(&self, quality: u8) -> Result<Vec<u8>, String> {
        let mut out = vec![];
        let e = jpeg_encoder::Encoder::new(&mut out, quality);
        e.encode(self.px.as_flattened(), self.w as u16, self.h as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| format!("jpeg: {e}"))?;
        Ok(out)
    }
}

/// How wide letters are.
pub fn wide(t: &str, k: usize) -> usize {
    t.chars().count() * 6 * k
}

/// A picture at exactly this size.
pub fn picture(s: &Shown, w: usize, h: usize) -> Page {
    let small = s.clone().fit(w.max(1));
    let px = (0..w * h).map(|i| small.px[(i / w * small.h / h) * small.w + i % w * small.w / w]).collect();
    Page { w, h, px }
}

fn mix(stops: &[Rgb], t: f32) -> Rgb {
    let t = t.clamp(0.0, 1.0) * (stops.len() - 1) as f32;
    let i = (t as usize).min(stops.len() - 2);
    let f = t - i as f32;
    [0, 1, 2].map(|k| (f32::from(stops[i][k]) * (1.0 - f) + f32::from(stops[i + 1][k]) * f) as u8)
}

/// Near is bright and yellow, far is dark and blue.
const DEPTH: [Rgb; 6] = [[255, 240, 170], [255, 166, 64], [222, 64, 74], [132, 40, 140], [52, 48, 150], [14, 20, 62]];
/// The same, a little off, plainly another colour.
const APART: [Rgb; 5] = [[18, 22, 60], [40, 110, 190], [240, 220, 90], [230, 80, 40], [255, 230, 240]];

/// The nearest and the farthest of these distances, without the few that stand out.
pub fn reach(z: &[f32]) -> [f32; 2] {
    let mut v: Vec<f32> = z.iter().copied().filter(|x| x.is_finite()).collect();
    v.sort_unstable_by(f32::total_cmp);
    [0.01, 0.99].map(|q| v.get(((v.len().max(1) - 1) as f32 * q) as usize).copied().unwrap_or(1.0).max(1e-6))
}

/// How far things stand: what is as near as `from[0]` is bright, what is as far as `from[1]` dark, sky black. The number in the middle of
/// each of the 3 x 4 fields is the one in `fields`.
pub fn depth(z: &[f32], zw: usize, zh: usize, w: usize, h: usize, fields: &[Option<f32>; 12], from: [f32; 2]) -> Page {
    let [a, b] = from.map(f32::ln);
    let mut p = Page::new(w, h);
    for (i, c) in p.px.iter_mut().enumerate() {
        let x = z[(i / w * zh / h) * zw + i % w * zw / w];
        *c = if x.is_finite() { mix(&DEPTH, (x.ln() - a) / (b - a).max(1e-3)) } else { [0, 0, 0] };
    }
    for (i, f) in fields.iter().enumerate() {
        let t = f.map_or("SKY".into(), short);
        let (x, y) = ((2 * (i % 4) + 1) * w / 8, (2 * (i / 4) + 1) * h / 6);
        p.text(x.saturating_sub(wide(&t, 2) / 2), y.saturating_sub(7), 2, &t, INK, true);
    }
    p
}

/// A length for small room.
pub fn short(x: f32) -> String {
    if x >= 9.95 { format!("{x:.0}") } else if x >= 0.995 { format!("{x:.1}") } else { format!("{x:.2}") }
}

/// Where and how much two pictures differ: `far` is a Lab distance a pixel; from 30 on it is the end of the scale.
pub fn apart(far: &[f32], fw: usize, fh: usize, w: usize, h: usize) -> Page {
    let px = (0..w * h).map(|i| mix(&APART, far[(i / w * fh / h) * fw + i % w * fw / w] / 30.0)).collect();
    Page { w, h, px }
}

/// Lab back to what is shown, for the ground of the tint plot.
fn shown(l: f32, a: f32, b: f32) -> Rgb {
    let y = (l + 16.0) / 116.0;
    let f = |t: f32| if t > 0.206_893 { t.powi(3) } else { (t - 16.0 / 116.0) / 7.787 };
    let (x, y, z) = (f(y + a / 500.0) * 0.9505, f(y), f(y - b / 200.0) * 1.089);
    let rgb = [3.2406 * x - 1.5372 * y - 0.4986 * z, -0.9689 * x + 1.8758 * y + 0.0415 * z, 0.0557 * x - 0.204 * y + 1.057 * z];
    rgb.map(|v| {
        let v = v.clamp(0.0, 1.0);
        ((if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) * 255.0) as u8
    })
}

/// Size of a colour graph.
pub const GRAPH: [usize; 2] = [480, 270];

/// The colour graph of `real`: left how much of the picture has each brightness (grey) and each red, green and blue, dark to light;
/// right which tints, grey in the middle; under it the main colours with their share. With `mine` its brightness is a white line, its
/// tints are white, and between them stands the curve that would bring it to the real one.
pub fn graph(real: &Graph, mine: Option<&Graph>, colors: &[(f32, Rgb)]) -> Page {
    let [w, h] = GRAPH;
    let mut p = Page::new(w, h);
    let (x0, y0) = (8, 18);
    let side = 170;
    let (cw, ch) = (if mine.is_some() { 128 } else { w - side - 30 }, 170);
    let shares = |g: &Graph, k: usize| {
        let all = g.curves[k].iter().sum::<u32>().max(1) as f64;
        // roots, so that little shows too
        g.curves[k].map(|n| (f64::from(n) / all * BINS as f64 / 6.0).sqrt().min(1.0))
    };
    p.fill(x0, y0, cw, ch, [12, 12, 14]);
    (1..4).for_each(|i| p.fill(x0 + cw * i / 4, y0, 1, ch, [40, 40, 46]));
    let at = |i: usize, v: f64| [x0 as f64 + (i as f64 + 0.5) * cw as f64 / BINS as f64, (y0 + ch - 1) as f64 - v * (ch - 2) as f64];
    let l = shares(real, 0);
    for x in 0..cw {
        let v = l[x * BINS / cw];
        let n = (v * (ch - 2) as f64) as usize;
        p.fill(x0 + x, y0 + ch - n, 1, n, [86, 86, 92]);
    }
    for (k, c) in [(1, [255, 90, 80]), (2, [90, 220, 100]), (3, [90, 140, 255])] {
        let v = shares(real, k);
        (1..BINS).for_each(|i| p.line(at(i - 1, v[i - 1]), at(i, v[i]), c));
    }
    if let Some(m) = mine {
        let v = shares(m, 0);
        for i in 1..BINS {
            let (a, b) = (at(i - 1, v[i - 1]), at(i, v[i]));
            p.line(a, b, INK);
            p.line([a[0], a[1] - 1.0], [b[0], b[1] - 1.0], INK);
        }
    }
    p.text(x0, 5, 1, if mine.is_some() { "LIGHT: GREY REAL" } else { "LIGHT (GREY), RED, GREEN, BLUE: DARK TO LIGHT" }, INK, false);
    if let Some(m) = mine {
        // where each tenth of ours should lie
        let x1 = x0 + cw + 10;
        p.fill(x1, y0, cw, ch, [12, 12, 14]);
        p.line([x1 as f64, (y0 + ch) as f64], [(x1 + cw) as f64, y0 as f64], FAINT);
        for (k, c) in [(0, INK), (1, [255, 90, 80]), (2, [90, 220, 100]), (3, [90, 140, 255])] {
            let to = |q: f64| [x1 as f64 + m.under(k, q) * cw as f64, (y0 + ch) as f64 - real.under(k, q) * ch as f64];
            (1..20).for_each(|i| p.line(to(f64::from(i) / 20.0 - 0.025), to(f64::from(i) / 20.0 + 0.025), c));
        }
        p.text(x1, 5, 1, "OURS TO REAL", INK, false);
        p.text(x0 + 2, y0 + 2, 1, "WHITE OURS", INK, false);
    }
    let x2 = w - side - 8;
    let step = side as f64 / TINTS as f64;
    let most = f64::from(*real.tints.iter().max().unwrap_or(&1)).max(1.0);
    let other = mine.map(|m| (m, f64::from(*m.tints.iter().max().unwrap_or(&1)).max(1.0)));
    for y in 0..side {
        for x in 0..side {
            let i = (y as f64 / step) as usize * TINTS + (x as f64 / step) as usize;
            let t = |x: usize| (x as f32 / side as f32 * 2.0 - 1.0) * crate::frames::TINT;
            let v = (f64::from(real.tints[i]) / most).powf(0.25);
            let full = shown(68.0, t(x), -t(y));
            let mut c = [0, 1, 2].map(|k| (12.0 + (f64::from(full[k]) - 12.0) * v) as u8);
            // ours: white dots, every second pixel, so that both stay visible
            if let Some((m, top)) = other {
                if (x + y) % 3 == 0 && f64::from(m.tints[i]) / top > 0.004 {
                    c = INK;
                }
            }
            p.dot((x2 + x) as i64, (y0 + y) as i64, c);
        }
    }
    p.fill(x2 + side / 2, y0, 1, side, FAINT);
    p.fill(x2, y0 + side / 2, side, 1, FAINT);
    p.text(x2, 5, 1, if mine.is_some() { "TINTS (WHITE: OURS)" } else { "TINTS, GREY IN THE MIDDLE" }, INK, false);
    // colours one beside the other, as wide as there is of them, but wide enough for their name
    let n = colors.len().clamp(1, 7);
    let room = w - 16 - 46 * n;
    let sum: f32 = colors.iter().take(n).map(|c| c.0).sum::<f32>().max(1e-3);
    let mut x = 8;
    for (s, c) in colors.iter().take(n) {
        let cw = 46 + (room as f32 * s / sum) as usize;
        p.fill(x, 196, cw, 44, *c);
        p.text(x + 1, 246, 1, &format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2]), INK, false);
        p.text(x + 1, 257, 1, &format!("{:.0}%", s * 100.0), INK, false);
        x += cw;
    }
    p
}

/// Rows of pictures with a line of words over each, on as many pages as are needed so that each stays readable.
pub fn pages(rows: &[(String, Vec<Page>)]) -> Vec<Page> {
    const GAP: usize = 6;
    const HEAD: usize = 20;
    const TALL: usize = 1500;
    let high = |r: &(String, Vec<Page>)| HEAD + r.1.iter().map(|p| p.h).max().unwrap_or(0) + GAP;
    let mut out = vec![];
    let mut i = 0;
    while i < rows.len() {
        let mut n = 1;
        while i + n < rows.len() && rows[i..=i + n].iter().map(high).sum::<usize>() <= TALL {
            n += 1;
        }
        let part = &rows[i..i + n];
        let w = part.iter().map(|r| r.1.iter().map(|p| p.w + GAP).sum::<usize>()).max().unwrap_or(1) - GAP;
        let mut page = Page::new(w, part.iter().map(high).sum());
        let mut y = 0;
        for r in part {
            page.text(4, y + 3, 2, &r.0, INK, false);
            let mut x = 0;
            for p in &r.1 {
                page.put(x, y + HEAD, p);
                x += p.w + GAP;
            }
            y += high(r);
        }
        out.push(page);
        i += n;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frames::Labs;

    #[test]
    fn letters_stand_where_they_are_written() {
        let mut p = Page::new(40, 12);
        p.text(2, 2, 1, "1T", [255, 0, 0], false);
        let on = |x: usize, y: usize| p.px[y * 40 + x] == [255, 0, 0];
        // the foot of the 1 and the bar of the T
        assert!(on(3, 8) && on(4, 8) && on(5, 8) && !on(2, 8) && (8..13).all(|x| on(x, 2)) && !on(8, 3));
        assert_eq!(wide("1T", 2), 24);
        assert!("SHOT 3: 1.5 M, +-10% (#1/2) = A|B".chars().all(|c| c == ' ' || dots(c) != [0; 7]));
    }

    #[test]
    fn near_is_bright_sky_is_black_and_numbers_stand_on_it() {
        let z: Vec<f32> = (0..160 * 90).map(|i| if i / 160 < 30 { f32::NAN } else { 1.0 + (90 - i / 160) as f32 * 0.2 }).collect();
        let mut f = [Some(2.4); 12];
        f[..4].fill(None);
        let p = depth(&z, 160, 90, 480, 270, &f, reach(&z));
        let sum = |x: usize, y: usize| p.px[y * 480 + x].iter().map(|c| u32::from(*c)).sum::<u32>();
        assert!(sum(4, 4) == 0 && sum(4, 268) > sum(4, 120) && sum(4, 100) > 0, "{} {} {}", sum(4, 4), sum(4, 268), sum(4, 100));
        assert_eq!([short(0.42), short(2.41), short(14.4)], ["0.42", "2.4", "14"]);
    }

    #[test]
    fn a_graph_is_drawn_with_and_without_ours() {
        let l = Labs::default();
        let mut g = Graph::default();
        (0..3000).for_each(|i| {
            let c = [(i % 256) as u8, (i % 200) as u8, 90];
            g.add(c, l.of(c));
        });
        let colors = [(0.7, [200, 40, 40]), (0.3, [20, 60, 200])];
        let (a, b) = (graph(&g, None, &colors), graph(&g, Some(&g), &colors));
        assert!(a.px != b.px && [a.w, a.h] == GRAPH && a.px[220 * 480 + 20] == [200, 40, 40]);
        let rows: Vec<_> = (0..8).map(|i| (format!("SHOT {i}"), vec![a.clone(), b.clone()])).collect();
        let v = pages(&rows);
        assert!(v.len() == 2 && v.iter().all(|p| p.h <= 1500 && p.w == 966), "{}", v.len());
        assert_eq!(&v[0].jpeg(86).unwrap()[..2], [0xff, 0xd8]);
    }
}

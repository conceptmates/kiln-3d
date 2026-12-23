//! A path: points, objects, Bezier, NURBS or SVG path data, as a fine line.

pub type D3 = [f64; 3];

pub fn add(a: D3, b: D3) -> D3 {
    std::array::from_fn(|i| a[i] + b[i])
}
pub fn sub(a: D3, b: D3) -> D3 {
    std::array::from_fn(|i| a[i] - b[i])
}
pub fn mul(a: D3, s: f64) -> D3 {
    a.map(|x| x * s)
}
pub fn dot(a: D3, b: D3) -> f64 {
    (0..3).map(|i| a[i] * b[i]).sum()
}
pub fn cross(a: D3, b: D3) -> D3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
pub fn len(a: D3) -> f64 {
    dot(a, a).sqrt()
}
/// Length 1, or zero.
pub fn unit(a: D3) -> D3 {
    let l = len(a);
    if l > 1e-300 {
        mul(a, 1.0 / l)
    } else {
        [0.0; 3]
    }
}

/// Points a path or an outline may have.
pub const MAX_POINTS: usize = 100_000;

/// How the line goes between the points.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Smooth,
    Poly,
    Bezier,
    Nurbs,
}

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s {
            "smooth" => Kind::Smooth,
            "poly" => Kind::Poly,
            "bezier" => Kind::Bezier,
            "nurbs" => Kind::Nurbs,
            _ => return None,
        })
    }
}

/// A fine line. When `closed`, the last point is not the first one again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Path {
    pub pts: Vec<D3>,
    pub closed: bool,
}

fn is_svg(s: &str) -> bool {
    let mut c = s.trim_start().chars();
    matches!(c.next(), Some('M' | 'm')) && c.find(|c| !c.is_whitespace()).is_some_and(|c| c.is_ascii_digit() || "-.+".contains(c))
}

fn is_points(s: &str) -> bool {
    s.trim_start().starts_with(|c: char| c.is_ascii_digit() || "-+.".contains(c))
}

/// The objects a `path=` names.
///
/// ```
/// assert_eq!(kiln_curves::path::names("A, Pole 2,C"), ["A", "Pole 2", "C"]);
/// assert!(kiln_curves::path::names("0,0,1 1,0,1").is_empty() && kiln_curves::path::names("M0 0 L1 1").is_empty());
/// ```
pub fn names(s: &str) -> Vec<String> {
    if is_svg(s) || is_points(s) {
        return vec![];
    }
    s.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect()
}

/// Numbers in groups: `x,y x,y` with `dims` numbers each.
fn groups(s: &str, dims: std::ops::RangeInclusive<usize>) -> Result<Vec<Vec<f64>>, String> {
    let mut out = vec![];
    for w in s.split([' ', ';', '\n', '\t']).filter(|w| !w.is_empty()) {
        let v: Option<Vec<f64>> = w.split(',').map(|x| x.parse().ok().filter(|x: &f64| x.is_finite())).collect();
        let v = v.filter(|v| dims.contains(&v.len()));
        out.push(v.ok_or_else(|| {
            let want = ["", "x", "x,y", "x,y,z", "x,y,z,weight"][*dims.start()];
            format!("'{w}': points are {want}, with a space between two of them")
        })?);
        if out.len() > MAX_POINTS {
            return Err("too many points".into());
        }
    }
    Ok(out)
}

/// A path in space.
///
/// ```
/// use kiln_curves::path::{space, Kind};
/// let p = space("0,0,0 1,0,0 1,1,0", Kind::Smooth, false, 4, &|_| None).unwrap();
/// assert_eq!((p.pts.len(), p.pts[4]), (9, [1.0, 0.0, 0.0]));
/// ```
pub fn space(s: &str, kind: Kind, closed: bool, res: usize, object: &dyn Fn(&str) -> Option<D3>) -> Result<Path, String> {
    if is_svg(s) {
        return one(crate::svg::data(s)?, closed);
    }
    let pts: Vec<[f64; 4]> = if is_points(s) {
        let dims = if kind == Kind::Nurbs { 3..=4 } else { 3..=3 };
        groups(s, dims)?.iter().map(|v| [v[0], v[1], v[2], v.get(3).copied().unwrap_or(1.0)]).collect()
    } else {
        names(s)
            .iter()
            .map(|n| object(n).map(|p| [p[0], p[1], p[2], 1.0]).ok_or_else(|| format!("path: no object '{n}'")))
            .collect::<Result<_, _>>()?
    };
    line(&pts, kind, closed, res)
}

/// A line in a plane (`x,y`; z = 0): an outline, or the side of a lathe.
pub fn plane(s: &str, kind: Kind, closed: bool, res: usize) -> Result<Path, String> {
    if is_svg(s) {
        return one(crate::svg::data(s)?, closed);
    }
    if !is_points(s) {
        return Err(format!("'{s}': points \"x,y x,y ..\" or SVG path data \"M0,0 L1,0 ..\""));
    }
    let v = groups(s, 2..=2)?;
    let pts: Vec<[f64; 4]> = v.iter().map(|v| [v[0], v[1], 0.0, 1.0]).collect();
    line(&pts, kind, closed, res)
}

fn one(mut v: Vec<Path>, closed: bool) -> Result<Path, String> {
    if v.len() != 1 {
        return Err(format!("the path data has {} lines, one is needed", v.len()));
    }
    let mut p = v.remove(0);
    p.closed |= closed;
    finish(p.pts, p.closed)
}

fn line(p: &[[f64; 4]], kind: Kind, closed: bool, res: usize) -> Result<Path, String> {
    if p.len() < 2 {
        return Err("a path needs two points or more".into());
    }
    if p.len() * res > MAX_POINTS {
        return Err("too many points: lower res=".into());
    }
    let xyz: Vec<D3> = p.iter().map(|p| [p[0], p[1], p[2]]).collect();
    let pts = match kind {
        Kind::Poly => xyz,
        Kind::Smooth => smooth(&xyz, closed, res),
        Kind::Bezier => bezier(&xyz, closed, res)?,
        Kind::Nurbs => nurbs(p, closed, res)?,
    };
    finish(pts, closed)
}

/// Drop points on top of each other.
fn finish(mut pts: Vec<D3>, closed: bool) -> Result<Path, String> {
    let far = pts.iter().flatten().fold(0.0f64, |m, v| m.max(v.abs()));
    let same = |a: D3, b: D3| len(sub(a, b)) <= far * 1e-9;
    pts.dedup_by(|a, b| same(*a, *b));
    let ends = pts.len() > 1 && same(pts[0], pts[pts.len() - 1]);
    if ends {
        pts.pop();
    }
    if pts.len() < 2 {
        return Err("all points of the path are at one place".into());
    }
    Ok(Path { closed: (closed || ends) && pts.len() > 2, pts })
}

/// Through all points (Catmull-Rom with the knots of the centripetal kind: no loops). A point given twice is a corner.
fn smooth(p: &[D3], closed: bool, res: usize) -> Vec<D3> {
    let same = |a: D3, b: D3| len(sub(a, b)) < 1e-12;
    let cut = (1..p.len()).find(|i| same(p[*i - 1], p[*i]));
    if let Some(i) = cut {
        // a closed line starts at its corner
        if closed {
            let q: Vec<D3> = p[i..].iter().chain(&p[..i]).copied().collect();
            return smooth(&q, false, res);
        }
        let mut v = smooth(&p[..i], false, res);
        v.extend(smooth(&p[i..], false, res));
        return v;
    }
    let n = p.len();
    if n < 3 {
        return p.to_vec();
    }
    let at = |i: isize| -> D3 {
        if closed {
            p[i.rem_euclid(n as isize) as usize]
        } else if i < 0 {
            sub(mul(p[0], 2.0), p[1])
        } else if i >= n as isize {
            sub(mul(p[n - 1], 2.0), p[n - 2])
        } else {
            p[i as usize]
        }
    };
    let mut out = vec![];
    for i in 0..if closed { n } else { n - 1 } as isize {
        let q = [at(i - 1), at(i), at(i + 1), at(i + 2)];
        let mut t = [0.0; 4];
        for k in 1..4 {
            t[k] = t[k - 1] + len(sub(q[k], q[k - 1])).sqrt().max(1e-9);
        }
        let mix = |a: D3, b: D3, ta: f64, tb: f64, x: f64| add(mul(a, (tb - x) / (tb - ta)), mul(b, (x - ta) / (tb - ta)));
        for s in 0..res {
            let x = t[1] + (t[2] - t[1]) * s as f64 / res as f64;
            let a: [D3; 3] = std::array::from_fn(|k| mix(q[k], q[k + 1], t[k], t[k + 1], x));
            let b: [D3; 2] = std::array::from_fn(|k| mix(a[k], a[k + 1], t[k], t[k + 2], x));
            out.push(if s == 0 { q[1] } else { mix(b[0], b[1], t[1], t[2], x) });
        }
    }
    if !closed {
        out.push(p[n - 1]);
    }
    out
}

/// Points of one cubic without its start.
pub fn cubic(p: [D3; 4], res: usize, out: &mut Vec<D3>) {
    for i in 1..=res {
        let (t, u) = (i as f64 / res as f64, 1.0 - i as f64 / res as f64);
        let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        out.push(std::array::from_fn(|k| (0..4).map(|j| p[j][k] * w[j]).sum()));
    }
}

fn bezier(p: &[D3], closed: bool, res: usize) -> Result<Vec<D3>, String> {
    let n = p.len();
    if n < 3 || (n % 3 != 1 && !(closed && n.is_multiple_of(3))) {
        return Err(format!("as=bezier with {n} points: point handle handle point handle handle point .. are 4, 7, 10 .. (closed=1: 6, 9 ..)"));
    }
    let mut out = vec![p[0]];
    for i in 0..n / 3 {
        cubic(std::array::from_fn(|k| p[(3 * i + k) % n]), res, &mut out);
    }
    Ok(out)
}

/// Cubic B-spline with weights, uniform knots; it starts and ends at the first and last point.
fn nurbs(p: &[[f64; 4]], closed: bool, res: usize) -> Result<Vec<D3>, String> {
    if let Some(p) = p.iter().find(|p| p[3] <= 0.0) {
        return Err(format!("weight {}: above 0", p[3]));
    }
    let mut c: Vec<[f64; 4]> = p.iter().map(|p| [p[0] * p[3], p[1] * p[3], p[2] * p[3], p[3]]).collect();
    if closed && c.len() < 3 {
        return Err("closed=1 needs three points".into());
    }
    let deg = if closed { 3 } else { 3.min(c.len() - 1) };
    if closed {
        for i in 0..deg {
            c.push(c[i]);
        }
    }
    let n = c.len();
    let knot = |i: usize| {
        if closed {
            i as f64
        } else {
            (i.clamp(deg, n) - deg) as f64
        }
    };
    let eval = |span: usize, x: f64| -> D3 {
        let mut d: Vec<[f64; 4]> = (0..=deg).map(|j| c[span - deg + j]).collect();
        for r in 1..=deg {
            for j in (r..=deg).rev() {
                let i = span - deg + j;
                let (a, b) = (knot(i), knot(i + deg - r + 1));
                let t = (x - a) / (b - a);
                d[j] = std::array::from_fn(|k| d[j - 1][k] * (1.0 - t) + d[j][k] * t);
            }
        }
        let v = d[deg];
        [v[0] / v[3], v[1] / v[3], v[2] / v[3]]
    };
    let mut out = vec![];
    for span in deg..n {
        let (a, b) = (knot(span), knot(span + 1));
        for s in 0..res {
            out.push(eval(span, a + (b - a) * s as f64 / res as f64));
        }
    }
    if !closed {
        out.push(eval(n - 1, knot(n)));
    }
    Ok(out)
}

impl Path {
    /// Length from the start to each point; a closed path has one more, back at the start.
    pub fn lengths(&self) -> Vec<f64> {
        let mut out = vec![0.0];
        let n = self.pts.len();
        for i in 1..n + usize::from(self.closed) {
            out.push(out[i - 1] + len(sub(self.pts[i % n], self.pts[i - 1])));
        }
        out
    }

    /// Point and direction after `s` metres; before the start and past the end it goes on straight.
    pub fn at(&self, lengths: &[f64], s: f64) -> (D3, D3) {
        let n = self.pts.len();
        let all = lengths[lengths.len() - 1];
        let s = if self.closed { s.rem_euclid(all) } else { s };
        let i = lengths.partition_point(|l| *l <= s).clamp(1, lengths.len() - 1);
        let (a, b) = (self.pts[i - 1], self.pts[i % n]);
        let d = unit(sub(b, a));
        (add(a, mul(d, s - lengths[i - 1])), d)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str, k: Kind, closed: bool) -> Result<Path, String> {
        space(s, k, closed, 8, &|_| None)
    }

    #[test]
    fn lines_go_where_they_should() {
        let b = p("0,0,0 0,0,1 1,0,1 1,0,0", Kind::Bezier, false).unwrap();
        assert_eq!((b.pts.len(), b.pts[4]), (9, [0.5, 0.0, 0.75]));
        // three points with the right weight are a quarter circle
        let w = std::f64::consts::FRAC_1_SQRT_2;
        let q = p(&format!("1,0,0,1 1,1,0,{w} 0,1,0,1"), Kind::Nurbs, false).unwrap();
        assert!(q.pts.iter().all(|p| (len(*p) - 1.0).abs() < 1e-9), "{:?}", q.pts);
        assert_eq!((q.pts[0], *q.pts.last().unwrap()), ([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]));
        // a closed one has no seam
        let c = p("1,0,0 0,1,0 -1,0,0 0,-1,0", Kind::Nurbs, true).unwrap();
        assert!(c.closed && c.pts.len() == 32);
        let step = |a: usize, b: usize| len(sub(c.pts[a], c.pts[b]));
        assert!((step(31, 0) - step(0, 1)).abs() < 1e-3);
        // a point given twice is a corner
        let s = p("0,0,0 1,0,0 1,0,0 1,1,0", Kind::Smooth, false).unwrap();
        assert_eq!(s.pts, [[0.0; 3], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]]);
        for (t, k, want) in [
            ("0,0,0", Kind::Poly, "two points"),
            ("1,1,1 1,1,1", Kind::Poly, "one place"),
            ("0,0 1,1", Kind::Poly, "x,y,z"),
            ("0,0,0 1,1,1 2,2,2", Kind::Bezier, "4, 7, 10"),
            ("0,0,0,-1 1,1,1 2,2,2", Kind::Nurbs, "weight -1"),
            ("Nobody,A", Kind::Poly, "no object 'Nobody'"),
        ] {
            let e = p(t, k, false).unwrap_err();
            assert!(e.contains(want), "{t}: {e}");
        }
    }
}

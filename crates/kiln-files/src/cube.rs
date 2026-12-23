//! `.cube` colour tables (Adobe Cube LUT 1.0, and the 1D plus 3D files of DaVinci Resolve).

/// A colour table: display colours in, display colours out.
#[derive(Clone, Debug, PartialEq)]
pub struct Cube {
    /// Cells along one side, 2 to 65.
    pub size: usize,
    /// Red fastest, `size³` colours, for inputs from 0 to 1.
    pub rgb: Vec<[f32; 3]>,
}

/// Cells of a table that is made from a 1D file.
const FROM_1D: usize = 65;

fn mix(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t)
}

struct Table {
    n: usize,
    /// Input range of each channel.
    lo: [f32; 3],
    hi: [f32; 3],
    v: Vec<[f32; 3]>,
}

impl Table {
    fn pos(&self, c: [f32; 3]) -> [f32; 3] {
        std::array::from_fn(|k| ((c[k] - self.lo[k]) / (self.hi[k] - self.lo[k])).clamp(0.0, 1.0) * (self.n - 1) as f32)
    }
    /// Each channel by its own curve.
    fn one(&self, c: [f32; 3]) -> [f32; 3] {
        let p = self.pos(c);
        std::array::from_fn(|k| {
            let i = (p[k] as usize).min(self.n - 2);
            let (a, b) = (self.v[i][k], self.v[i + 1][k]);
            a + (b - a) * (p[k] - i as f32)
        })
    }
    /// Tetrahedral, as the renderer does it.
    fn three(&self, c: [f32; 3]) -> [f32; 3] {
        let p = self.pos(c);
        let i = p.map(|x| (x as usize).min(self.n - 2));
        let f: [f32; 3] = std::array::from_fn(|k| p[k] - i[k] as f32);
        let mut order = [0, 1, 2];
        order.sort_by(|a, b| f[*b].total_cmp(&f[*a]));
        let at = |i: [usize; 3]| self.v[(i[2] * self.n + i[1]) * self.n + i[0]];
        let (mut i, mut o, mut left) = (i, [0.0f32; 3], 1.0);
        for k in order {
            let v = at(i);
            o = std::array::from_fn(|c| o[c] + v[c] * (left - f[k]));
            left = f[k];
            i[k] += 1;
        }
        let v = at(i);
        std::array::from_fn(|c| o[c] + v[c] * left)
    }
}

/// Read a `.cube` file.
///
/// ```
/// let c = kiln_files::cube::read("TITLE \"swap\"\nLUT_3D_SIZE 2\n0 0 0\n0 0 1\n0 1 0\n0 1 1\n1 0 0\n1 0 1\n1 1 0\n1 1 1\n").unwrap();
/// assert_eq!(c.at([1.0, 0.25, 0.0]), [0.0, 0.25, 1.0]);
/// let e = kiln_files::cube::read("LUT_3D_SIZE 2\n0 0 0\n").unwrap_err();
/// assert!(e.contains("8 lines"), "{e}");
/// ```
pub fn read(text: &str) -> Result<Cube, String> {
    let (mut n1, mut n3) = (None, None);
    let (mut lo, mut hi) = ([0.0f32; 3], [1.0f32; 3]);
    let (mut r1, mut r3) = (None, None);
    let mut rows: Vec<[f32; 3]> = vec![];
    for (no, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let bad = |want: &str| format!("line {}: {want}, got `{}`", no + 1, line.chars().take(60).collect::<String>());
        let mut w = line.split_whitespace();
        let key = w.next().unwrap_or("");
        let nums = |w: std::str::SplitWhitespace| -> Result<Vec<f32>, String> {
            w.map(|x| x.parse::<f32>().ok().filter(|x| x.is_finite())).collect::<Option<_>>().ok_or_else(|| bad("numbers wanted"))
        };
        let three = |w| -> Result<[f32; 3], String> { nums(w)?.try_into().map_err(|_| bad("three numbers wanted")) };
        let range = |w| -> Result<[f32; 2], String> { nums(w)?.try_into().map_err(|_| bad("two numbers wanted")) };
        let size = |mut w: std::str::SplitWhitespace, most: usize| {
            w.next().and_then(|x| x.parse().ok()).filter(|n| (2..=most).contains(n)).ok_or_else(|| bad(&format!("a size from 2 to {most} wanted")))
        };
        match key {
            "TITLE" => {}
            "LUT_1D_SIZE" => n1 = Some(size(w, 65536)?),
            "LUT_3D_SIZE" => n3 = Some(size(w, 256)?),
            "DOMAIN_MIN" => lo = three(w)?,
            "DOMAIN_MAX" => hi = three(w)?,
            "LUT_1D_INPUT_RANGE" => r1 = Some(range(w)?),
            "LUT_3D_INPUT_RANGE" => r3 = Some(range(w)?),
            k if k.starts_with(|c: char| c.is_ascii_alphabetic()) => {} // other programs' notes
            _ => rows.push(three(line.split_whitespace())?),
        }
    }
    let want = n1.unwrap_or(0) + n3.map_or(0, |n: usize| n.pow(3));
    if want == 0 {
        return Err("no LUT_3D_SIZE or LUT_1D_SIZE line; this is not a .cube file".into());
    }
    if rows.len() != want {
        return Err(format!("{} lines of colours, {want} lines are needed", rows.len()));
    }
    let mut table = |n: usize, r: Option<[f32; 2]>| -> Result<Table, String> {
        let (lo, hi) = r.map_or((lo, hi), |r| ([r[0]; 3], [r[1]; 3]));
        if (0..3).any(|k| hi[k] <= lo[k]) {
            return Err("the input range ends before it starts".into());
        }
        Ok(Table { n, lo, hi, v: rows.drain(..n).collect() })
    };
    let curve = n1.map(|n| table(n, r1)).transpose()?;
    let block = match n3 {
        Some(n) => {
            let mut t = table(n.pow(3), r3)?;
            t.n = n;
            Some(t)
        }
        None => None,
    };
    let plain = |t: &Table| t.lo == [0.0; 3] && t.hi == [1.0; 3] && t.n <= FROM_1D;
    match (curve, block) {
        (None, Some(t)) if plain(&t) => Ok(Cube { size: t.n, rgb: t.v }),
        (c, b) => {
            // one table that does it all
            let n = FROM_1D;
            let of = |i: usize| i as f32 / (n - 1) as f32;
            let rgb = (0..n * n * n)
                .map(|i| {
                    let x = [of(i % n), of(i / n % n), of(i / n / n)];
                    let x = c.as_ref().map_or(x, |t| t.one(x));
                    b.as_ref().map_or(x, |t| t.three(x))
                })
                .collect();
            Ok(Cube { size: n, rgb })
        }
    }
}

impl Cube {
    /// The colour for `c`.
    pub fn at(&self, c: [f32; 3]) -> [f32; 3] {
        Table { n: self.size, lo: [0.0; 3], hi: [1.0; 3], v: self.rgb.clone() }.three(c)
    }

    /// The table mixed with "no change": 1 = all of it.
    pub fn mixed(mut self, t: f32) -> Cube {
        let n = self.size;
        let of = |i: usize| i as f32 / (n - 1) as f32;
        for (i, v) in self.rgb.iter_mut().enumerate() {
            *v = mix([of(i % n), of(i / n % n), of(i / n / n)], *v, t);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curves_ranges_and_both_in_one() {
        let near = |a: [f32; 3], b: [f32; 3]| assert!((0..3).all(|k| (a[k] - b[k]).abs() < 1e-3), "{a:?} instead of {b:?}");
        // a curve for each channel
        let c = read("LUT_1D_SIZE 3\n0 0 1\n0.25 0.5 0.5\n1 1 0\n").unwrap();
        near(c.at([0.25, 0.25, 0.25]), [0.125, 0.25, 0.75]);
        near(c.clone().mixed(0.0).at([0.3, 0.6, 0.9]), [0.3, 0.6, 0.9]);
        near(c.mixed(0.5).at([0.5, 0.5, 1.0]), [0.375, 0.5, 0.5]);
        // a table for inputs up to 2
        let id: String = (0..8).map(|i| format!("{} {} {}\n", i & 1, i >> 1 & 1, i >> 2)).collect();
        near(read(&format!("LUT_3D_SIZE 2\nDOMAIN_MAX 2 2 2\n{id}")).unwrap().at([1.0, 0.5, 0.0]), [0.5, 0.25, 0.0]);
        // Resolve: first the curve, then the table
        let both = format!("LUT_1D_SIZE 2\nLUT_1D_INPUT_RANGE 0 1\nLUT_3D_SIZE 2\nLUT_3D_INPUT_RANGE 0 1\n1 1 1\n0 0 0\n{id}");
        near(read(&both).unwrap().at([1.0, 0.25, 0.0]), [0.0, 0.75, 1.0]);
    }

    #[test]
    fn mistakes_name_the_line() {
        for (t, want) in [
            ("hello", "not a .cube"),
            ("LUT_3D_SIZE 1\n", "line 1"),
            ("LUT_3D_SIZE 2\n0 0\n", "line 2"),
            ("LUT_3D_SIZE 2\n0 0 nan\n", "line 2"),
            ("LUT_1D_SIZE 2\nDOMAIN_MIN 1 1 1\n0 0 0\n1 1 1\n", "ends before"),
        ] {
            let e = read(t).unwrap_err();
            assert!(e.contains(want), "{t}: {e}");
        }
    }
}

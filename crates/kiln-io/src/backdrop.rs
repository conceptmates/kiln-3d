//! A photo of far things as a backdrop: where its sky ends, whether the sky can be cut away, and the picture for the sheet.
//!
//! - [`skyline`] looks for the one line over the whole width that parts sky from land best: two sets of colours and how fine
//!   they are drawn, learned from the picture itself (what is at the top, what is at the bottom), and a line that may not tear.
//! - [`sheet`] makes the picture: colours that the film shows as the photo shows them, and the sky see-through. Where both mix
//!   (an edge, leaves) the share of the sky goes out of the colour as well, so no rim of it stays. With its own sky it can go on
//!   over the upper edge of the photo: the sky mirrored, and soon only its soft colours.
use crate::photo::Photo;
use rayon::prelude::*;

type P = [f32; 3];

/// Columns the line is looked for in.
const WIDE: usize = 320;

/// Where the land of a photo ends, and how well that is seen.
#[derive(Clone, Debug, PartialEq)]
pub struct Skyline {
    /// The first row of the land in each of the columns, 0 to 1 from the top.
    pub at: Vec<f32>,
    /// The share of the columns with a step of colour at the line, of the pixels whose colour says the same as the line, and
    /// how far the line jumps, in heights of the picture.
    pub clear: f32,
    pub agree: f32,
    pub torn: f32,
    /// Where the line goes straight up or down and the picture has no edge there, in heights of it: the end of a far ridge that
    /// went with the sky.
    pub steps: f32,
    /// Something pale stands over the line that may be land as well.
    pub doubt: bool,
    /// The colours just over and just under the line in each column.
    over: Vec<P>,
    under: Vec<P>,
}

impl Skyline {
    /// Good enough to cut along: tried on 35 photos. Mist, clouds that hang in the hills and snow under a white sky are not.
    pub fn clean(&self) -> bool {
        self.clear > 0.88 && self.agree > 0.95 && self.torn < 0.2 && self.steps < STEPS
    }
}

/// Most of [`Skyline::steps`] in a line that is cut along.
const STEPS: f32 = 0.04;

fn far(a: P, b: P) -> f32 {
    (0..3).map(|k| (a[k] - b[k]).abs()).fold(0.0, f32::max)
}

/// The photo made smaller, 0 to 1: each new pixel is the mean of what it covers.
fn small(p: &Photo, w: usize, h: usize) -> Vec<P> {
    let part = |i: usize, n: usize, of: usize| (i * of / n, ((i + 1) * of).div_ceil(n).min(of));
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let ((x0, x1), (y0, y1)) = (part(i % w, w, p.w), part(i / w, h, p.h));
            let mut s = [0u64; 3];
            for y in y0..y1 {
                p.px[y * p.w + x0..y * p.w + x1].iter().for_each(|c| (0..3).for_each(|k| s[k] += u64::from(c[k])));
            }
            s.map(|v| v as f32 / (255 * (x1 - x0) * (y1 - y0)) as f32)
        })
        .collect()
}

/// The mean of the square of `2 r + 1` pixels around each.
fn smooth(a: &[f32], w: usize, r: usize) -> Vec<f32> {
    let h = a.len() / w;
    let n = (2 * r + 1) as f32;
    let at = |i: isize, most: usize| i.clamp(0, most as isize - 1) as usize;
    let r = r as isize;
    let across: Vec<f32> = (0..a.len()).into_par_iter().map(|i| (-r..=r).map(|d| a[i / w * w + at((i % w) as isize + d, w)]).sum::<f32>() / n).collect();
    (0..a.len()).into_par_iter().map(|i| (-r..=r).map(|d| across[at((i / w) as isize + d, h) * w + i % w]).sum::<f32>() / n).collect()
}

/// How often things of a kind are seen: numbers in boxes, blurred by one box each way.
fn often(bin: &[usize], weight: &[f32], shape: [usize; 3]) -> Vec<f32> {
    let mut h = vec![0.0f32; shape.iter().product()];
    bin.iter().zip(weight).for_each(|(b, w)| h[*b] += w);
    for (axis, step) in [(0, shape[1] * shape[2]), (1, shape[2]), (2, 1)] {
        let was = h.clone();
        for (i, v) in h.iter_mut().enumerate() {
            let k = i / step % shape[axis];
            let side = if k > 0 { was[i - step] } else { 0.0 } + if k + 1 < shape[axis] { was[i + step] } else { 0.0 };
            *v = (2.0 * was[i] + side) / 4.0;
        }
    }
    let all = weight.iter().sum::<f32>().max(1e-6);
    h.iter_mut().for_each(|v| *v /= all);
    h
}

/// Where the sky of `p` ends; `None` for a picture too small or too flat to tell.
pub fn skyline(p: &Photo) -> Option<Skyline> {
    let (w, h) = (WIDE, (WIDE * p.h).div_ceil(p.w));
    if p.w < 2 * WIDE || !(24..=2 * WIDE).contains(&h) {
        return None;
    }
    let s = small(p, w, h);
    // how finely each place is drawn: land has grain, sky and clouds are soft
    let (bw, bh) = (4 * w, 4 * h);
    let big = small(p, bw.min(p.w), bh.min(p.h));
    let (bw, bh) = (bw.min(p.w), bh.min(p.h));
    let mut fine = vec![0.0f32; bw * bh];
    for k in 0..3 {
        let one: Vec<f32> = big.iter().map(|c| c[k]).collect();
        smooth(&one, bw, 2).iter().zip(&one).zip(&mut fine).for_each(|((a, b), f)| *f += (a - b).abs() / 3.0);
    }
    let grain: Vec<f32> = (0..w * h)
        .map(|i| {
            let ((x0, x1), (y0, y1)) = ((i % w * bw / w, (i % w + 1) * bw / w), (i / w * bh / h, (i / w + 1) * bh / h));
            (y0..y1).flat_map(|y| &fine[y * bw + x0..y * bw + x1]).sum::<f32>() / ((x1 - x0) * (y1 - y0)).max(1) as f32
        })
        .collect();
    let grain = smooth(&grain, w, 1);
    const SHAPE: [usize; 3] = [16, 21, 17];
    const GRAINS: usize = 18;
    let bin: Vec<usize> = s
        .iter()
        .map(|c| {
            let l = (c[0] + c[1] + c[2]) / 3.0;
            let put = |v: f32, n: usize| (v.max(0.0) as usize).min(n - 1);
            (put(l * 14.0, SHAPE[0]) * SHAPE[1] + put((c[2] - c[0]) * 20.0 + 10.0, SHAPE[1])) * SHAPE[2] + put((c[1] - l) * 30.0 + 8.0, SHAPE[2])
        })
        .collect();
    let gbin: Vec<usize> = grain.iter().map(|g| (((g + 0.002).log2() + 9.0) * 2.0).clamp(0.0, (GRAINS - 1) as f32) as usize).collect();
    // the step of colour from the rows over a row to those under it
    let row = |y: isize, x: usize| s[y.clamp(0, h as isize - 1) as usize * w + x];
    let three = |y: isize, x: usize| -> P { std::array::from_fn(|k| (0..3).map(|d| row(y + d, x)[k]).sum::<f32>() / 3.0) };
    let step: Vec<f32> = (0..w * h)
        .map(|i| {
            let (y, x) = ((i / w) as isize, i % w);
            let (a, b) = (three(y - 3, x), three(y, x));
            (0..3).map(|k| (a[k] - b[k]).abs()).sum()
        })
        .collect();
    let find = |top: f32, bottom: f32| -> (Vec<usize>, Vec<f32>) {
        let y = |i: usize| (i / w) as f32 / h as f32;
        let mut sky: Vec<f32> = (0..w * h).map(|i| ((top - y(i)) / 0.08).clamp(0.0, 1.0)).collect();
        let mut land: Vec<f32> = (0..w * h).map(|i| ((y(i) - bottom) / 0.04).clamp(0.0, 1.0)).collect();
        let mut line = vec![0; w];
        let mut says = vec![0.0f32; w * h];
        for _ in 0..6 {
            let of = |weight: &[f32]| (often(&bin, weight, SHAPE), often(&gbin, weight, [1, 1, GRAINS]));
            let ((cs, gs), (cl, gl)) = (of(&sky), of(&land));
            for (i, v) in says.iter_mut().enumerate() {
                let (b, g) = (bin[i], gbin[i]);
                let d = ((cs[b] + 2e-4) / (cl[b] + 2e-4)).ln() + ((gs[g] + 3e-3) / (gl[g] + 3e-3)).ln();
                *v = d.clamp(-6.0, 6.0) + (0.35 - y(i)) * 2.0;
            }
            line = best(&says, &step, w, h);
            let (mut a, mut b) = (0, 0);
            for i in 0..w * h {
                let up = i / w < line[i % w];
                (sky[i], land[i]) = if up { (1.0, 0.0) } else { (0.0, 1.0) };
                if up { a += 1 } else { b += 1 }
            }
            if a.min(b) < 2 * w {
                break;
            }
        }
        (line, says)
    };
    let judged = |(line, says): &(Vec<usize>, Vec<f32>)| judge(&s, says, line, w, h);
    let mut found = find(0.12, 0.7);
    let mut l = judged(&found);
    if l.clear < 0.5 {
        // a line in the middle of nowhere: the land is a strip at the bottom of a high sky
        let second = find(0.45, 0.93);
        let m = judged(&second);
        if m.clear > l.clear {
            (found, l) = (second, m);
        }
    }
    // one ridge behind the other
    let mut doubt = false;
    while l.clean() {
        let [any, open] = pale(&s, &mut found, w);
        doubt = open;
        let m = judged(&found);
        if !any || !m.clean() {
            break;
        }
        l = m;
    }
    if notches(&s, &mut found.0, w) {
        l = judged(&found);
    }
    Some(Skyline { doubt, ..l })
}

/// Fills narrow notches in the land that show the same as the land beside them: where a far ridge meets a near one.
fn notches(s: &[P], line: &mut [usize], w: usize) -> bool {
    const SIDE: usize = 6;
    let was = line.to_vec();
    let top = |from: usize, to: usize| (from..to).min_by_key(|x| was[*x]);
    for x in 1..w - 1 {
        let Some((a, b)) = top(x.saturating_sub(SIDE), x).zip(top(x + 1, (x + 1 + SIDE).min(w))) else { continue };
        let to = was[a].max(was[b]);
        let alike = |q: usize| (to + 1..was[x]).all(|y| far(s[y * w + x], s[y * w + q]) < 0.07);
        if to + 2 <= was[x] && alike(a) && alike(b) {
            line[x] = to;
        }
    }
    was != line
}

/// A far ridge in the haze has nearly the colours of the sky and may have gone with it. It is darker in blue than all that is
/// over it, at once and down to the line; under a cloud the blue comes back. One that comes down to the line, or goes out of the
/// picture, moves under the line. Were there any, and was there one that did not end?
fn pale(s: &[P], (line, says): &mut (Vec<usize>, Vec<f32>), w: usize) -> [bool; 2] {
    const DROP: f32 = 0.06;
    let mean = |y: std::ops::Range<usize>, x: usize| {
        let (a, b) = (x.saturating_sub(1), (x + 2).min(w));
        let n = (y.len() * (b - a)) as f32;
        y.map(|y| s[y * w + a..y * w + b].iter().map(|c| c[2]).sum::<f32>()).sum::<f32>() / n
    };
    let drop = |y: usize, x: usize| mean(y - 3..y, x) - mean(y + 1..y + 4, x);
    let edge: Vec<Option<usize>> = (0..w)
        .map(|x| {
            let end = line[x].saturating_sub(2);
            (4..end.saturating_sub(4))
                .map(|y| (y, drop(y, x)))
                .filter(|(y, d)| *d > DROP && (y + 1..end).all(|v| mean(v..v + 1, x) < mean(y - 3..*y, x) - 0.5 * d))
                .max_by(|a, b| a.1.total_cmp(&b.1))
                .map(|e| e.0)
        })
        .collect();
    // hard as rock and much less red, and not as a cloud or the glow of an evening ends (tried on 34 photos)
    let ridge = |run: &[usize], x: usize| {
        let col = |v: usize, q: usize, k: usize| s[v * w + q][k];
        let (mut red, mut hard): (Vec<f32>, Vec<f32>) = run
            .iter()
            .zip(x..)
            .map(|(y, q)| {
                let d = |k: usize| (1..4).map(|i| col(y - i, q, k) - col(y + i, q, k)).sum::<f32>() / 3.0;
                let one = (y - 2..y + 2).map(|v| col(v, q, 2) - col(v + 1, q, 2)).fold(0.0, f32::max);
                (d(0), one / d(2).max(0.01))
            })
            .unzip();
        let mid = |v: &mut [f32]| *v.select_nth_unstable_by(run.len() / 2, f32::total_cmp).1;
        mid(&mut red) > 0.25 && mid(&mut hard) > 0.62
    };
    let mut any = [false; 2];
    let mut x = 0;
    while x < w {
        let mut run: Vec<usize> = edge[x].into_iter().collect();
        while let Some(y) = edge.get(x + run.len()).copied().flatten().filter(|y| run.last().is_some_and(|l| l.abs_diff(*y) <= 3)) {
            run.push(y);
        }
        let next = x + run.len().max(1);
        if run.len() >= 16 && ridge(&run, x) {
            // on to where it ends, though it gets paler
            let go = |mut q: usize, mut y: usize, way: isize| -> Option<Vec<usize>> {
                let mut out = vec![];
                loop {
                    let Some(n) = q.checked_add_signed(way).filter(|n| *n < w) else { return Some(out) };
                    q = n;
                    if y + 5 >= line[q] {
                        return Some(out);
                    }
                    let (d, at) = (y.saturating_sub(2).max(4)..=(y + 3).min(line[q] - 4)).map(|k| (drop(k, q), k)).max_by(|a, b| a.0.total_cmp(&b.0))?;
                    if d < 0.3 * DROP {
                        return None;
                    }
                    y = at;
                    out.push(y);
                }
            };
            let ends = go(x, run[0], -1).zip(go(next - 1, run[run.len() - 1], 1));
            any[usize::from(ends.is_none())] = true;
            if let Some((left, right)) = ends {
                let from = x - left.len();
                for (q, up) in left.into_iter().rev().chain(run).chain(right).enumerate().map(|(i, y)| (from + i, y)) {
                    (up..line[q]).for_each(|y| says[y * w + q] = -1.0);
                    line[q] = line[q].min(up);
                }
            }
        }
        x = next;
    }
    any
}

/// The line that costs least: what is over it should look like sky, what is under it like land, a step of colour helps, and to
/// go up or down costs a little.
fn best(says: &[f32], step: &[f32], w: usize, h: usize) -> Vec<usize> {
    const JUMP: f32 = 1.2;
    let cost = |x: usize| -> Vec<f32> {
        let mut sum = 0.0;
        (0..=h)
            .map(|y| {
                if y > 0 {
                    sum -= says[(y - 1) * w + x];
                }
                if y > 0 && y < h { sum - 20.0 * step[y * w + x].min(0.6) } else { sum }
            })
            .collect()
    };
    let mut now = cost(0);
    let mut from: Vec<Vec<usize>> = Vec::with_capacity(w);
    for x in 1..w {
        let mut at: Vec<usize> = (0..=h).collect();
        for (a, b) in (1..=h).map(|k| (k, k - 1)).chain((0..h).rev().map(|k| (k, k + 1))) {
            if now[b] + JUMP < now[a] {
                (now[a], at[a]) = (now[b] + JUMP, at[b]);
            }
        }
        now.iter_mut().zip(cost(x)).for_each(|(n, c)| *n += c);
        from.push(at);
    }
    let mut k = (0..=h).min_by(|a, b| now[*a].total_cmp(&now[*b])).unwrap_or(0);
    let mut line = vec![k];
    for at in from.iter().rev() {
        k = at[k];
        line.push(k);
    }
    line.reverse();
    line
}

fn judge(s: &[P], says: &[f32], line: &[usize], w: usize, h: usize) -> Skyline {
    // the mean of up to `n` rows from `from` on, over a few columns
    let mean = |x: usize, side: usize, rows: std::ops::Range<isize>| -> P {
        let (mut t, mut n) = ([0.0f32; 3], 0.0);
        for q in x.saturating_sub(side)..(x + side + 1).min(w) {
            for d in rows.clone() {
                let y = line[q] as isize + d;
                if (0..h as isize).contains(&y) {
                    (0..3).for_each(|k| t[k] += s[y as usize * w + q][k]);
                    n += 1.0;
                }
            }
        }
        if n > 0.0 { t.map(|v| v / n) } else { s[line[x].min(h - 1) * w + x] }
    };
    let clear = (0..w).filter(|x| line[*x] > 1 && line[*x] + 1 < h && far(mean(*x, 0, -4..-1), mean(*x, 0, 1..4)) > 0.08).count() as f32 / w as f32;
    let agree = (0..w * h).filter(|i| (says[*i] > 0.0) == (i / w < line[i % w])).count() as f32 / (w * h) as f32;
    let jump = |v: &&[usize]| v[0].abs_diff(v[1]) as f32 > 0.03 * h as f32;
    let torn = line.windows(2).filter(jump).map(|v| v[0].abs_diff(v[1])).sum::<usize>() as f32 / h as f32;
    // beside each step of three rows and more: two columns of what is called sky, and two of what is called land
    let two = |y: usize, x: isize, way: isize| -> P {
        let at = |d: isize| s[y * w + (x + d * way).clamp(0, w as isize - 1) as usize];
        std::array::from_fn(|k| (at(1)[k] + at(2)[k]) / 2.0)
    };
    let steps = line.windows(2).enumerate().filter(|(_, v)| v[0].abs_diff(v[1]) >= 3).map(|(x, v)| {
        (v[0].min(v[1])..v[0].max(v[1])).filter(|y| far(two(*y, x as isize + 1, -1), two(*y, x as isize, 1)) < 0.07).count()
    });
    let steps = steps.sum::<usize>() as f32 / h as f32;
    let (over, under) = (0..w).map(|x| (mean(x, 2, -5..-1), mean(x, 2, 1..4))).unzip();
    Skyline { at: line.iter().map(|y| *y as f32 / h as f32).collect(), clear, agree, torn, steps, doubt: false, over, under }
}

/// A long level edge under the skyline, 0 to 1 from the top: the shore of a lake, the sea, the end of a plain. Or a roof: it is
/// a hint, not an answer.
pub fn level(p: &Photo, l: &Skyline) -> Option<f32> {
    let (w, h) = (WIDE, (WIDE * p.h).div_ceil(p.w));
    let s = small(p, w, h);
    let row = |y: usize, x: usize| -> P { std::array::from_fn(|k| (0..3).map(|d| s[(y + d).min(h - 1) * w + x][k]).sum::<f32>() / 3.0) };
    let mut found: Option<(f32, f32)> = None;
    for turn in -6i32..=6 {
        for y in h / 5..h * 95 / 100 {
            let on = |x: usize| (y as f32 + (0.25 * turn as f32).to_radians().tan() * (x as f32 - w as f32 / 2.0)).round() as usize;
            let under: Vec<P> = (0..w).map(|x| row(on(x) + 1, x)).collect();
            let mid: P = std::array::from_fn(|k| {
                let mut v: Vec<f32> = under.iter().map(|c| c[k]).collect();
                *v.select_nth_unstable_by(w / 2, f32::total_cmp).1
            });
            // a step all along, and one colour under it
            let n = (0..w).filter(|x| on(*x) >= 4 && on(*x) as f32 + 1.0 >= l.at[*x] * h as f32 && far(row(on(*x) - 4, *x), under[*x]) > 0.045 && far(under[*x], mid) < 0.09).count();
            let part = n as f32 / w as f32;
            if part >= 0.8 && found.is_none_or(|f| part > f.0) {
                found = Some((part, y as f32 / h as f32));
            }
        }
    }
    found.map(|f| f.1)
}

/// A skyline that is one straight line over most of the width is the horizon itself: the sea, a plain, a field. How high it is
/// in the middle (0 to 1 from the top), how many degrees it falls to the right, and the part of the width that lies on it.
pub fn horizon(p: &Photo, l: &Skyline) -> Option<[f32; 3]> {
    let w = l.at.len();
    let high = p.h as f32 / p.w as f32 * w as f32;
    // in columns, from the middle
    let at: Vec<[f32; 2]> = l.at.iter().enumerate().map(|(x, y)| [x as f32 - (w - 1) as f32 / 2.0, y * high]).collect();
    let on = |a: f32, b: f32, near: f32| at.iter().filter(|p| (p[1] - a - b * p[0]).abs() <= near).collect::<Vec<_>>();
    let mut best = (0, 0.0, 0.0);
    for i in (0..w).step_by(6) {
        for j in (i + w / 3..w).step_by(6) {
            let b = (at[j][1] - at[i][1]) / (at[j][0] - at[i][0]);
            let a = at[i][1] - b * at[i][0];
            let n = on(a, b, 1.5).len();
            if b.abs() < 0.12 && n > best.0 {
                best = (n, a, b);
            }
        }
    }
    let (n, mut a, mut b) = best;
    if (n as f32) < 0.6 * w as f32 {
        return None;
    }
    for _ in 0..3 {
        let v = on(a, b, 1.5);
        let n = v.len().max(1) as f32;
        let [mx, my] = [0, 1].map(|k| v.iter().map(|p| p[k]).sum::<f32>() / n);
        b = v.iter().map(|p| (p[0] - mx) * (p[1] - my)).sum::<f32>() / v.iter().map(|p| (p[0] - mx).powi(2)).sum::<f32>().max(1.0);
        a = my - b * mx;
    }
    Some([a / high, b.atan().to_degrees(), n as f32 / w as f32])
}

/// The picture for the sheet.
#[derive(Clone, Debug, PartialEq)]
pub struct Sheet {
    pub picture: Photo,
    /// What its colours are to be multiplied by.
    pub times: f32,
    /// The part of the photo it is, from the top, 0 to 1; under 0 where its sky goes on over the edge.
    pub top: f32,
    /// The mean light of the photo's own sky, where that is on the sheet.
    pub sky: Option<P>,
}

/// `p`, mirrored or not, for a film with this `view`: with the sky cut along `sky`, or whole with a soft upper edge and `more` heights of sky
/// over it, for which `land` says where the sky ends.
pub fn sheet(p: &Photo, sky: Option<&Skyline>, mirror: bool, view: &str, (more, land): (f32, Option<&Skyline>)) -> Sheet {
    let (w, h) = (p.w, p.h);
    // the rows over the highest land are sky only
    let room = 4.0 / WIDE as f32 * w as f32 / h as f32;
    let top = sky.map_or(0.0, |l| (l.at.iter().copied().fold(1.0, f32::min) - room).max(0.0));
    let from = (top * h as f32) as usize;
    let cell = w as f32 / WIDE as f32;
    // the values of a column, between the middles of the columns of the line
    let along = |x: usize| {
        let f = ((x as f32 + 0.5) / cell - 0.5).clamp(0.0, (WIDE - 1) as f32);
        (f as usize, (f as usize + 1).min(WIDE - 1), f.fract())
    };
    let mix = |a: P, b: P, t: f32| -> P { std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t) };
    let ease = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    let band = 2.2 * cell;
    let up = if sky.is_some() { 0 } else { (more.max(0.0) * h as f32) as usize };
    let soft = |row: usize| ease(row as f32 / (0.08 * h as f32));
    let mut seen = if up > 0 { on(p, land, mirror, up) } else { vec![] };
    seen.iter_mut().enumerate().for_each(|(i, s)| s.1 = soft(i / w));
    let own: Vec<(P, f32)> = (from * w..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (if mirror { w - 1 - i % w } else { i % w }, i / w);
            let c = p.px[y * w + x];
            let c: P = [c[0], c[1], c[2]].map(|v| f32::from(v) / 255.0);
            let Some(l) = sky else { return (c, soft(y + up)) };
            let (a, b, t) = along(x);
            let down = y as f32 + 0.5 - (l.at[a] + (l.at[b] - l.at[a]) * t) * h as f32;
            if down > band {
                return (c, 1.0);
            }
            let (over, under) = (mix(l.over[a], l.over[b], t), mix(l.under[a], l.under[b], t));
            if down < -band {
                return (under, 0.0);
            }
            // where between the sky and the land is this colour? Near alike, only the line knows
            let d: P = std::array::from_fn(|k| under[k] - over[k]);
            let d2: f32 = d.iter().map(|v| v * v).sum();
            let share = (0..3).map(|k| (c[k] - over[k]) * d[k]).sum::<f32>() / d2.max(1e-4);
            let by_line = ease(0.5 + down / 3.0);
            let sure = ease((d2.sqrt() - 0.08) / 0.12);
            let mut v = by_line + (((share - 0.12) / 0.6).clamp(0.0, 1.0) - by_line) * sure;
            v *= ease((down + band) / (0.4 * band));
            // the line is right to about one cell: only below that is it surely land
        v += (1.0 - v) * ease((down - 0.5 * band) / (0.5 * band));
            let pure = if v < 0.05 { under } else { std::array::from_fn(|k| ((c[k] - (1.0 - v) * over[k]) / v).clamp(0.0, 1.0)) };
            (mix(under, pure, ease(v / 0.3)), v)
        })
        .collect();
    seen.extend(own);
    let h = h - from + up;
    let light = crate::pano::lights_of(w, h, seen.iter().map(|s| s.0).collect(), view);
    let mut top_of: Vec<f32> = light.iter().zip(&seen).step_by(7).filter(|(_, s)| s.1 > 0.5).map(|(c, _)| c[0].max(c[1]).max(c[2])).collect();
    let times = match top_of.len() {
        0 => 1.0,
        n => top_of.select_nth_unstable_by(((n - 1) as f64 * 0.999) as usize, f32::total_cmp).1.clamp(0.05, 16.0),
    };
    // over the highest land, or the upper tenth
    let end = land.map_or(0.1, |l| l.at.iter().copied().fold(1.0, f32::min)).clamp(0.02, 1.0);
    let own = &light[up * w..(up * w + ((end * p.h as f32) as usize).max(1) * w).min(light.len())];
    let sky = sky.is_none().then(|| std::array::from_fn(|k| (own.iter().map(|c| f64::from(c[k])).sum::<f64>() / own.len() as f64) as f32));
    let px = light
        .par_iter()
        .zip(&seen)
        .enumerate()
        .map(|(i, (c, s))| {
            // a little noise instead of steps
            let n = ((i as u32).wrapping_mul(0x9e37_79b9) ^ (i as u32 >> 7).wrapping_mul(0x85eb_ca6b)) >> 16;
            let n = n as f32 / 65536.0;
            let [r, g, b] = c.map(|x| (jolt(x / times) * 255.0 + n) as u8);
            [r, g, b, (s.1 * 255.0 + 0.5) as u8]
        })
        .collect();
    Sheet { picture: Photo { w, h, px, cut: true, plain: false }, times, top: (from as f32 - up as f32) / p.h as f32, sky }
}

/// `up` rows of sky over the photo: the photo mirrored at its upper edge, which goes over into its soft colours there, and those
/// go on as they change towards the edge.
fn on(p: &Photo, land: Option<&Skyline>, mirror: bool, up: usize) -> Vec<(P, f32)> {
    let (w, h) = (p.w, p.h);
    let end = land.map_or(0.05, |l| l.at.iter().copied().fold(1.0, f32::min)) - 0.02;
    // rows that are sky for sure
    let sky = ((end.clamp(0.01, 0.5) * h as f32) as usize).max(1);
    let deep = (sky / 2).clamp(1, (h / 12).max(1));
    const N: usize = 64;
    let mean = |from: usize| -> Vec<P> {
        let one = Photo { w, h: deep, px: p.px[from * w..(from + deep) * w].to_vec(), cut: false, plain: true };
        let s = small(&one, N, 1);
        let mut out = vec![[0.0; 3]; N];
        for k in 0..3 {
            let c: Vec<f32> = s.iter().map(|c| c[k]).collect();
            smooth(&smooth(&c, N, 5), N, 5).iter().zip(&mut out).for_each(|(v, o)| o[k] = *v);
        }
        out
    };
    let (edge, under) = (mean(0), mean(if 2 * deep <= sky { deep } else { 0 }));
    (0..up * w)
        .into_par_iter()
        .map(|i| {
            let (x, d) = (if mirror { w - 1 - i % w } else { i % w }, up - 1 - i / w);
            let f = ((x as f32 + 0.5) / w as f32 * N as f32 - 0.5).clamp(0.0, (N - 1) as f32);
            let (a, b, t) = (f as usize, (f as usize + 1).min(N - 1), f.fract());
            let far = d as f32 / h as f32;
            let go = 0.15 * h as f32 / deep as f32 * (1.0 - (-far / 0.15).exp());
            let c = p.px[d.min(sky - 1) * w + x];
            let k = (d as f32 / (sky as f32).min(0.25 * h as f32)).min(1.0);
            let k = k * k * (3.0 - 2.0 * k);
            let of = |k: usize| {
                let (e, u) = (edge[a][k] + (edge[b][k] - edge[a][k]) * t, under[a][k] + (under[b][k] - under[a][k]) * t);
                (e + ((e - u) * go).clamp(-0.12, 0.12)).clamp(0.0, 1.0)
            };
            (std::array::from_fn(|n| of(n) * k + f32::from(c[n]) / 255.0 * (1.0 - k)), 1.0)
        })
        .collect()
}

fn jolt(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x <= 0.003_130_8 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A hill with a rough face under a smooth sky that gets paler downwards.
    fn hill(sky: P, land: P) -> Photo {
        let (w, h) = (1280usize, 800usize);
        let px = (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                let grain = ((x as u32 / 2).wrapping_mul(7919) ^ (y as u32 / 2).wrapping_mul(104_729)).wrapping_mul(2_654_435_761) >> 24;
                let c = if y >= ridge(x) { land.map(|v| v * (0.6 + 0.8 * grain as f32 / 255.0)) } else { sky.map(|v| v + 0.15 * y as f32 / h as f32) };
                let [r, g, b] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0) as u8);
                [r, g, b, 255]
            })
            .collect();
        Photo { w, h, px, cut: false, plain: true }
    }

    fn ridge(x: usize) -> usize {
        (420.0 - 160.0 * (x as f32 / 200.0).sin()) as usize
    }

    #[test]
    fn the_sky_goes_and_leaves_no_rim() {
        let p = hill([0.3, 0.5, 0.8], [0.35, 0.3, 0.2]);
        let l = skyline(&p).unwrap();
        assert!(l.clean(), "{} {} {}", l.clear, l.agree, l.torn);
        let s = sheet(&p, Some(&l), false, "Standard", (0.0, None));
        let from = p.h - s.picture.h;
        assert!((s.top * 800.0 - from as f32).abs() < 1.0 && from > 200);
        for x in (8..1272).step_by(16) {
            let at = |y: usize| s.picture.px[(y - from) * p.w + x];
            let (up, down) = (at(ridge(x) - 7), at(ridge(x) + 7));
            assert!(up[3] < 30 && down[3] > 225, "{x}: {up:?} {down:?}");
            // no blue is left in what stays
            assert!((ridge(x) - 6..ridge(x) + 6).map(at).filter(|c| c[3] > 40).all(|c| c[2] <= c[0].saturating_add(12)), "{x}");
        }
        // the other way round
        let m = sheet(&p, Some(&l), true, "Standard", (0.0, None));
        assert_eq!(m.picture.px[400 * 1280].map(|v| v / 4), s.picture.px[400 * 1280 + 1279].map(|v| v / 4));
    }

    #[test]
    fn a_far_ridge_in_the_haze_stays() {
        let mut p = hill([0.55, 0.65, 0.8], [0.35, 0.3, 0.2]);
        // it comes out from behind the hill and goes out of the picture
        let far = |x: usize| (476 - (x.max(700) - 700) * 45 / 100).max(230);
        for i in 0..p.px.len() {
            let (x, y) = (i % p.w, i / p.w);
            if x > 700 && (far(x)..ridge(x)).contains(&y) {
                p.px[i] = [75, 120, 165, 255];
            }
        }
        let l = skyline(&p).unwrap();
        assert!(l.clean() && !l.doubt, "{l:?}");
        let s = sheet(&p, Some(&l), false, "Standard", (0.0, None));
        let from = p.h - s.picture.h;
        let at = |x: usize, y: usize| s.picture.px[(y - from) * p.w + x][3];
        assert!(far(1250) + 60 < ridge(1250), "the test itself");
        assert!(at(1250, far(1250) + 8) > 225 && at(1250, far(1250) - 8) < 30);
    }

    #[test]
    fn a_sky_that_looks_like_the_land_is_not_cut() {
        let mut p = hill([0.8, 0.82, 0.85], [0.35, 0.3, 0.2]);
        // mist hangs over the ridge
        for i in 0..p.px.len() {
            let (x, y) = (i % p.w, i / p.w);
            let t = ((y as f32 - 150.0) / 500.0).clamp(0.0, 1.0);
            let land = p.px[i];
            if y >= ridge(x) {
                p.px[i] = std::array::from_fn(|k| if k == 3 { 255 } else { (f32::from(land[k]) * t * t + 225.0 * (1.0 - t * t)) as u8 });
            }
        }
        assert!(skyline(&p).is_none_or(|l| !l.clean()));
    }

    #[test]
    fn the_photo_looks_as_it_was() {
        let p = hill([0.3, 0.5, 0.8], [0.35, 0.3, 0.2]);
        let s = sheet(&p, None, false, "AgX", (0.0, None));
        let want = crate::pano::light_of(std::array::from_fn(|k| f32::from(p.px[700 * p.w + 9][k]) / 255.0), "AgX");
        let got = s.picture.px[700 * p.w + 9];
        for k in 0..3 {
            let v = f32::from(got[k]) / 255.0;
            let v = if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) } * s.times;
            assert!((v / want[k] - 1.0).abs() < 0.05, "{v} {}", want[k]);
        }
        assert!(s.picture.px[5][3] < 20 && got[3] == 255);
    }

    #[test]
    fn a_notch_is_filled_and_a_valley_is_not() {
        let (w, h) = (40, 30);
        let land = |x: usize| if (18..22).contains(&x) { 20 } else { 10 };
        for (gap, want) in [([0.2, 0.3, 0.5], 10), ([0.8, 0.85, 0.9], 20)] {
            let s: Vec<P> = (0..w * h).map(|i| if i / w < 10 { [0.8, 0.85, 0.9] } else if i / w < land(i % w) { gap } else { [0.2, 0.3, 0.5] }).collect();
            let mut line: Vec<usize> = (0..w).map(land).collect();
            assert_eq!(notches(&s, &mut line, w), want == 10);
            assert_eq!(line[20], want);
        }
    }

    #[test]
    fn a_ridge_that_ends_in_nothing_is_not_cut() {
        let p = hill([0.3, 0.5, 0.8], [0.35, 0.3, 0.2]);
        let l = skyline(&p).unwrap();
        assert!(l.steps < 0.01, "{l:?}");
        // the same line with a piece of land given to the sky
        let (w, h) = (WIDE, 200);
        let line: Vec<usize> = l.at.iter().enumerate().map(|(x, y)| if x > 250 { 180 } else { (y * h as f32) as usize }).collect();
        let j = judge(&small(&p, w, h), &vec![1.0; w * h], &line, w, h);
        assert!(j.steps > 2.0 * STEPS, "{}", j.steps);
    }

    #[test]
    fn the_sky_goes_on_over_the_edge() {
        let p = hill([0.3, 0.5, 0.8], [0.35, 0.3, 0.2]);
        let l = skyline(&p).unwrap();
        let s = sheet(&p, None, false, "Standard", (0.5, Some(&l)));
        assert!(s.picture.h == 1200 && (s.top + 0.5).abs() < 1e-4);
        let at = |y: usize| s.picture.px[y * p.w + 640];
        // no seam, blue to the top, land where it was
        assert!((0..3).all(|k| at(399)[k].abs_diff(at(401)[k]) <= 3), "{:?} {:?}", at(399), at(401));
        assert!((70..400).map(at).all(|c| c[3] == 255 && c[2] > c[0] && at(400)[2].abs_diff(c[2]) < 40) && at(3)[3] < 10);
        let whole = sheet(&p, None, false, "Standard", (0.0, None)).picture;
        let sky = s.sky.unwrap();
        assert!(sky[2] > 1.5 * sky[0] && (0.4..0.9).contains(&sky[2]), "{sky:?}");
        assert_eq!(at(1100), whole.px[700 * p.w + 640].map(|v| v));
    }

    #[test]
    fn a_straight_skyline_is_the_horizon() {
        // the sea, a little tilted, rocks before it on the right
        let (w, h) = (640, 480);
        let up = |x: usize| 190.0 + 0.03 * (x as f32 - 320.0) - if x > 470 { 0.5 * (x - 470) as f32 } else { 0.0 };
        let px = (0..w * h).map(|i| if ((i / w) as f32) < up(i % w) { [170, 190, 220, 255] } else { [40, 60, 70, 255] }).collect();
        let p = Photo { w, h, px, cut: false, plain: true };
        let [y, fall, part] = horizon(&p, &skyline(&p).unwrap()).unwrap();
        assert!((y - 190.0 / 480.0).abs() < 0.006 && (fall - 1.72).abs() < 0.2 && part > 0.65, "{y} {fall} {part}");
        let p = hill([170, 190, 220].map(|x: u8| f32::from(x) / 255.0), [0.2, 0.25, 0.2]);
        assert_eq!(horizon(&p, &skyline(&p).unwrap()), None);
    }

    #[test]
    fn finds_a_shore() {
        let mut p = hill([0.3, 0.5, 0.8], [0.35, 0.3, 0.2]);
        let w = p.w;
        p.px[640 * w..].fill([40, 90, 110, 255]);
        let l = skyline(&p).unwrap();
        assert!((level(&p, &l).unwrap() - 0.8).abs() < 0.02);
        let bare = hill([0.3, 0.5, 0.8], [0.35, 0.3, 0.2]);
        assert_eq!(level(&bare, &l), None);
    }
}

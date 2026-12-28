//! Which squares of a picture are judged: the two noisiest places, the finest detail, and one by chance.
use crate::see::Sizes;

/// A square of a picture, px.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub side: u32,
}

/// Scores are told for squares of so many px, row by row; what is left over at the right and at the bottom does not count.
pub fn unit(size: [u32; 2]) -> u32 {
    Sizes::of(size[0].max(size[1]) as usize).unit as u32
}

/// The squares of the scores under the judged middle of a place.
fn under(size: [u32; 2], p: Rect) -> impl Iterator<Item = usize> {
    let (u, across) = (unit(size), (size[0] / unit(size)) as usize);
    let [x, y, n] = [p.x, p.y, p.side].map(|v| (v / u) as usize);
    (y + n / 4..y + n - n / 4).flat_map(move |y| (x + n / 4..x + n - n / 4).map(move |x| y * across + x))
}

/// How many times the mean score of the whole picture each place has. What is lost grows with the score, so the whole loses
/// what the places lose, divided by this.
pub fn shares(size: [u32; 2], scores: &[f32], places: &[Rect]) -> Vec<f64> {
    let mean = |v: &mut dyn Iterator<Item = f32>| {
        let (sum, n) = v.fold((0.0, 0.0), |s, v| (s.0 + f64::from(v), s.1 + 1.0));
        sum / f64::max(n, 1.0)
    };
    let all = mean(&mut scores.iter().copied());
    places.iter().map(|p| if all > 0.0 { mean(&mut under(size, *p).filter_map(|i| scores.get(i).copied())) / all } else { 1.0 }).collect()
}

/// At most four squares that do not overlap; the second does not touch the first. `first` and `second` say how much the
/// first two are worth looking at, `fine` where the finest hair or leaf is. With `blocks` of so many px each square lies
/// inside one of them: patterns made by code are worked out for whole blocks.
pub fn choose(size: [u32; 2], first: &[f32], second: &[f32], fine: &[f32], key: u64, blocks: Option<u32>) -> Vec<Rect> {
    let (u, whole) = (unit(size), Sizes::of(size[0].max(size[1]) as usize).piece() as u32);
    let (across, down, n) = ((size[0] / u) as usize, (size[1] / u) as usize, (whole / u) as usize);
    let inside = |at: usize| blocks.is_none_or(|b| at as u32 * u / b == (at as u32 * u + whole - 1) / b);
    let at: Vec<(usize, usize)> = (0..(down + 1).saturating_sub(n)).flat_map(|y| (0..(across + 1).saturating_sub(n)).map(move |x| (x, y))).filter(|p| inside(p.0) && inside(p.1)).collect();
    let rect = |(x, y): (usize, usize)| Rect { x: x as u32 * u, y: y as u32 * u, side: whole };
    let score = |v: &[f32], p: (usize, usize)| -> f32 { under(size, rect(p)).filter_map(|i| v.get(i)).sum() };
    let mut got: Vec<(usize, usize)> = Vec::new();
    for k in 0..4 {
        let gap = usize::from(k == 1);
        let free = at.iter().enumerate().filter(|(_, p)| got.iter().all(|q| p.0.abs_diff(q.0).max(p.1.abs_diff(q.1)) >= n + gap));
        let worth = |i: usize, p: (usize, usize)| match k {
            0 => score(first, p),
            1 => score(second, p),
            2 => score(fine, p),
            _ => (crate::dice(key, i as u64) >> 40) as f32,
        };
        let best = free.map(|(i, p)| (worth(i, *p), *p)).reduce(|a, b| if b.0 > a.0 { b } else { a });
        got.extend(best.map(|b| b.1));
    }
    got.into_iter().map(rect).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_places() {
        let (w, h) = (60usize, 33usize);
        let hot = |x: usize, y: usize| -> Vec<f32> { (0..w * h).map(|i| 1.0 / (1.0 + (i % w).abs_diff(x) as f32 + (i / w).abs_diff(y) as f32)).collect() };
        let (a, b) = (hot(30, 15), hot(5, 5));
        let p = choose([1920, 1080], &a, &a, &b, 1, None);
        assert_eq!((p.len(), p[2]), (4, Rect { x: 0, y: 0, side: 384 }));
        assert!((p[0].x + 192).abs_diff(30 * 32) <= 32 && (p[0].y + 192).abs_diff(15 * 32) <= 32, "{p:?}");
        for (i, a) in p.iter().enumerate() {
            assert!(a.x + a.side <= 1920 && a.y + a.side <= 1080);
            assert!(p[..i].iter().all(|b| a.x.abs_diff(b.x).max(a.y.abs_diff(b.y)) >= 384 + u32::from(i == 1) * 32));
        }
        assert_eq!(p, choose([1920, 1080], &a, &a, &b, 1, None));
        let s = shares([1920, 1080], &a, &p);
        assert!(s[0] > 3.0 && s[2] < 1.0 && shares([1920, 1080], &vec![0.7; w * h], &p).iter().all(|s| (s - 1.0).abs() < 1e-6), "{s:?}");
        assert!((2..9).any(|key| choose([1920, 1080], &a, &a, &b, key, None)[3] != p[3]), "by chance");
        let p = choose([1920, 1080], &a, &a, &b, 1, Some(512));
        assert!(p.len() == 4 && p.iter().all(|r| r.x / 512 == (r.x + 383) / 512 && r.y / 512 == (r.y + 383) / 512), "{p:?}");
        assert_eq!(choose([960, 540], &[], &[], &[], 1, None).len(), 4);
        assert!(choose([1080, 1920], &[], &[], &[], 1, None).iter().all(|r| r.side == 384 && r.x <= 696), "upright");
        assert!(choose([320, 90], &[], &[], &[], 1, None).is_empty() && choose([64, 64], &[], &[], &[], 1, None).is_empty());
    }
}

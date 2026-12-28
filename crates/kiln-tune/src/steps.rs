//! Where the samples may change inside a take without anybody seeing it. A change is a step at one frame, from one tested
//! value to another; the values in between are never slid through, because the poses would jump with them.
use crate::knobs::Set;
use crate::stretch::{Row, Stretch};

/// More px than this in the open shutter hide any step.
const WHIP: f32 = 300.0;
/// Brightness of two settings may differ by so much at a step that nothing hides, L.
const LIGHT: f64 = 0.15;

/// A stretch and what its test asked for.
#[derive(Clone, Debug)]
pub struct Want<'a> {
    pub stretch: &'a Stretch,
    pub set: Set,
    /// Mean brightness of this setting against plain, L.
    pub light: f64,
}

/// Frames with one setting, and the stretch they belong to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run {
    pub frames: [i32; 2],
    pub set: Set,
    pub of: usize,
}

/// `rows` of all frames, `black` = frames seen black. No frame gets fewer samples than its stretch asked for. How much of the film is
/// drawn already is not asked: steps that have begun go on.
pub fn plan(want: &[Want], rows: &[Row], black: &[i32], fps: f64) -> Vec<Run> {
    let mut spp: Vec<u32> = want.iter().map(|w| w.set.spp()).collect();
    let second = fps.ceil().max(1.0) as i32;
    // a step at `f` lies before the first frame from there on; an edit may leave frames out
    let at = |f: i32| rows.partition_point(|r| r.frame < f);
    // between the frame before and this one the grain stands still, a new count would make it jump
    let stands = |f: i32| at(f).checked_sub(1).is_some_and(|i| !rows[i].camera_moves);
    let hidden = |f: i32| rows[at(f).saturating_sub(1)..].iter().take(2).any(|r| black.contains(&r.frame) || r.open >= WHIP);

    // from the border between i and i + 1: where values begin, or nothing when there is no good place
    let bridge = |i: usize, spp: &[u32]| -> Option<Vec<(i32, u32)>> {
        let (a, b) = (spp[i], spp[i + 1]);
        let (first, cheap) = (want[i + 1].stretch.frames[0], if a < b { i } else { i + 1 });
        let room = want[cheap].stretch.len() / 2;
        // the first frame of a camera that begins to move shows what the one before it does: the step comes after it
        let late = i32::from(a > b && stands(first));
        let (first, room) = (first + late, room - late);
        let side = if cheap == i { -1 } else { 1 };
        if let Some(f) = (0..=second.min(room)).map(|k| first + side * k).find(|f| hidden(*f) && !stands(*f)) {
            return Some(vec![(f, b)]);
        }
        if (want[i].light - want[i + 1].light).abs() > LIGHT {
            return None;
        }
        // halves keep the poses
        let (most, least) = (a.max(b), a.min(b));
        let mut values = vec![most];
        while values[values.len() - 1] > 2 * least {
            values.push(values[values.len() - 1] / 2);
        }
        let holds = (values.len() - 1) as i32 * second;
        if holds > room {
            return None;
        }
        values.remove(0);
        let steps: Vec<(i32, u32)> = if a > b {
            values.push(b);
            values.iter().enumerate().map(|(k, v)| (first + k as i32 * second, *v)).collect()
        } else {
            values.reverse();
            values.push(b);
            let n = values.len() as i32;
            values.iter().enumerate().map(|(k, v)| (first - (n - 1 - k as i32) * second, *v)).collect()
        };
        (!steps.iter().any(|s| stands(s.0))).then_some(steps)
    };

    // a border without a good place: the cheaper one takes the dearer value. Values only rise, so this ends
    let borders: Vec<usize> = (1..want.len()).filter(|i| want[i - 1].stretch.take == want[*i].stretch.take).map(|i| i - 1).collect();
    while let Some(i) = borders.iter().copied().find(|i| spp[*i] != spp[i + 1] && bridge(*i, &spp).is_none()) {
        let most = spp[i].max(spp[i + 1]);
        (spp[i], spp[i + 1]) = (most, most);
    }

    let mut out: Vec<Run> = Vec::new();
    for (i, w) in want.iter().enumerate() {
        let [from, to] = w.stretch.frames;
        // where which value begins: my own, what the border before me sends in, and what I must reach at my end
        let mut marks = vec![(from, spp[i])];
        let mut put = |steps: Vec<(i32, u32)>| marks.extend(steps.into_iter().filter(|s| (from..=to).contains(&s.0)));
        if i > 0 && borders.contains(&(i - 1)) && spp[i - 1] != spp[i] {
            if let Some(steps) = bridge(i - 1, &spp) {
                // the old value goes on until the first of them
                if steps[0].0 > from {
                    put(vec![(from, spp[i - 1])]);
                }
                put(steps);
            }
        }
        if borders.contains(&i) && spp[i + 1] != spp[i] {
            put(bridge(i, &spp).unwrap_or_default());
        }
        marks.sort_by_key(|m| m.0);
        for (k, (f, v)) in marks.iter().enumerate() {
            let last = marks.get(k + 1).map_or(to, |m| m.0 - 1);
            if last < *f {
                continue;
            }
            let set = w.set.with("spp", *v as f32);
            match out.last_mut().filter(|r| r.of == i && r.set == set) {
                Some(r) => r.frames[1] = last,
                None => out.push(Run { frames: [*f, last], set, of: i }),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::knobs::poses;
    use crate::stretch::tests::row;

    fn s(from: i32, to: i32, take: usize) -> Stretch {
        Stretch { frames: [from, to], take, camera_moves: true, lamps_change: false, way: 10.0 }
    }

    fn runs(parts: &[(Stretch, u32)], rows: &[Row], black: &[i32], light: f64) -> Vec<(i32, u32)> {
        let want: Vec<Want> = parts.iter().enumerate().map(|(i, (s, n))| Want { stretch: s, set: Set::plain().with("spp", *n as f32), light: light * i as f64 }).collect();
        let out = plan(&want, rows, black, 30.0);
        // every frame once, and never fewer samples than its stretch asked for
        assert!(out.windows(2).all(|r| r[0].frames[1] + 1 == r[1].frames[0]) && out.iter().all(|r| r.frames[0] <= r.frames[1] && r.set.spp() >= parts[r.of].1), "{out:?}");
        assert_eq!((out[0].frames[0], out[out.len() - 1].frames[1]), (parts[0].0.frames[0], parts[parts.len() - 1].0.frames[1]));
        // no step where the camera stands, except at a cut
        for w in out.windows(2).filter(|w| w[0].set != w[1].set && parts[w[0].of].0.take == parts[w[1].of].0.take) {
            assert!(rows.iter().find(|r| r.frame + 1 == w[1].frames[0]).is_some_and(|r| r.camera_moves));
        }
        let mut v: Vec<(i32, u32)> = out.iter().map(|r| (r.frames[0], r.set.spp())).collect();
        v.dedup_by_key(|v| v.1);
        v
    }

    #[test]
    fn steps_go_by_halves_in_the_cheaper_stretch() {
        let rows: Vec<Row> = (1..=600).map(|f| row(f, 10.0)).collect();
        let two = |a, b| [(s(1, 300, 0), a), (s(301, 600, 0), b)];
        assert_eq!(runs(&two(24, 16), &rows, &[], 0.0), [(1, 24), (301, 16)]);
        assert_eq!(runs(&two(64, 16), &rows, &[], 0.0), [(1, 64), (301, 32), (331, 16)]);
        assert_eq!(runs(&two(12, 48), &rows, &[], 0.0), [(1, 12), (271, 24), (301, 48)]);
        assert_eq!(runs(&two(8, 64), &rows, &[], 0.0), [(1, 8), (241, 16), (271, 32), (301, 64)]);
        // too short for its middle values: all of it is dear
        assert_eq!(runs(&[(s(1, 540, 0), 64), (s(541, 600, 0), 8)], &rows, &[], 0.0), [(1, 64)]);
        // the poses stay, or go from 64 to 48 once
        for v in [[64, 32], [32, 16], [48, 24], [24, 12], [24, 16], [16, 12]] {
            assert!(v.iter().all(|n| [48, 64].contains(&poses(*n, 64, 1.0))));
        }
    }

    #[test]
    fn hidden_places_brightness_cuts_and_a_standing_camera() {
        let mut rows: Vec<Row> = (1..=600).map(|f| row(f, 10.0)).collect();
        let two = |a, b, take| [(s(1, 300, 0), a), (s(301, 600, take), b)];
        assert_eq!(runs(&two(64, 8, 1), &rows, &[], 1.0), [(1, 64), (301, 8)], "a cut hides all");
        assert_eq!(runs(&two(64, 8, 0), &rows, &[312], 1.0), [(1, 64), (312, 8)], "a blink too");
        assert_eq!(runs(&two(24, 16, 0), &rows, &[], 0.2), [(1, 24)], "brighter by 0.2 L is seen");
        rows[289].open = 400.0;
        assert_eq!(runs(&two(8, 64, 0), &rows, &[], 1.0), [(1, 8), (291, 64)], "a whip turn, near the border");
        rows[289].open = 5.0;
        rows[280..320].iter_mut().for_each(|r| r.camera_moves = false);
        assert_eq!(runs(&two(24, 16, 0), &rows, &[], 0.0), [(1, 24)], "standing");
        rows.iter_mut().for_each(|r| r.camera_moves = r.frame > 300);
        assert_eq!(runs(&two(64, 24, 0), &rows, &[], 0.0), [(1, 64), (302, 32), (332, 24)], "it begins to move");
    }

    /// An edit that plays its scene three times as fast shows every third frame: what the frame before did still counts.
    #[test]
    fn frames_that_are_left_out() {
        let third = |stands: bool| (1..=600).step_by(3).map(|f| Row { camera_moves: !stands, ..row(f, 10.0) }).collect::<Vec<_>>();
        let want = [Want { stretch: &s(1, 300, 0), set: Set::plain().with("spp", 24.0), light: 0.0 }, Want { stretch: &s(301, 600, 0), set: Set::plain().with("spp", 16.0), light: 0.0 }];
        let values = |rows: &[Row]| plan(&want, rows, &[], 30.0).iter().map(|r| (r.frames[0], r.set.spp())).collect::<Vec<_>>();
        assert_eq!(values(&third(false)), [(1, 24), (301, 16)]);
        assert_eq!(values(&third(true)), [(1, 24), (301, 24)], "the camera stands");
        let mut whip = third(true);
        whip.iter_mut().filter(|r| (310..320).contains(&r.frame)).for_each(|r| (r.open, r.camera_moves) = (400.0, true));
        assert_eq!(values(&whip)[1..], [(301, 24), (311, 16)], "it turns fast");
    }

    #[test]
    fn many_made_up_films() {
        for key in 0..300 {
            let die = |n: u64, of: usize| (crate::dice(key, n) % of as u64) as usize;
            let mut parts = Vec::new();
            let (mut from, mut take) = (1, 0);
            for i in 0..2 + die(0, 8) as u64 {
                let n = 60 + die(10 + i, 200) as i32;
                take += usize::from(die(50 + i, 4) == 0);
                parts.push((s(from, from + n - 1, take), [8, 12, 16, 24, 32, 48, 64][die(90 + i, 7)]));
                from += n;
            }
            let mut rows: Vec<Row> = (1..from).map(|f| row(f, 10.0)).collect();
            rows.iter_mut().for_each(|r| {
                r.camera_moves = die(1000 + r.frame as u64 / 40, 5) > 0;
                r.open = if die(9000 + r.frame as u64, 60) == 0 { 500.0 } else { 5.0 };
            });
            // `runs` checks what must always hold
            runs(&parts, &rows, &[die(3, 500) as i32], 0.02);
        }
    }
}

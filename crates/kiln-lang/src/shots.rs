//! `shot= of= over= angle= side= dutch= place= when=` of a `cam` line ([`kiln_ir::shot`]).
use super::*;
use kiln_ir::shot::{Place, Recipe, Shot, Size, ANGLES, SIDES};

const HINT: &str = "cam Hero shot=closeup of=Rabbit angle=low side=left lens=85";

/// Recipes and sizes as people write them.
fn word(w: &str) -> Option<(Size, Option<Recipe>)> {
    use Size::*;
    let r = match w {
        "head_and_shoulders" => Some(Recipe::Portrait),
        "vista" | "scenery" => Some(Recipe::Landscape),
        "point_of_view" | "first_person" => Some(Recipe::Pov),
        "packshot" | "pack_shot" => Some(Recipe::Product),
        "plan" | "top_down" | "birds_eye" | "overhead" => Some(Recipe::Top),
        _ => Recipe::NAMES.iter().position(|n| *n == w).map(|i| Recipe::ALL[i]),
    };
    if r.is_some() {
        return Some((Size::default(), r));
    }
    let size = match w {
        "ews" | "xws" | "extreme_long" | "establishing" => ExtremeWide,
        "ws" | "ls" | "long" => Wide,
        "fs" | "full_body" | "full_shot" => Full,
        "mws" | "mls" | "cowboy" | "american" => MediumWide,
        "ms" | "mid" | "waist" | "two" | "two_shot" => Medium,
        "mcu" | "bust" | "over" | "ots" | "over_the_shoulder" | "over_shoulder" => MediumCloseup,
        "cu" | "close" | "close_up" => Closeup,
        "ecu" | "xcu" | "extreme_close" | "extreme_close_up" | "detail" => ExtremeCloseup,
        _ => Size::ALL[Size::NAMES.iter().position(|n| *n == w)?],
    };
    Some((size, None))
}

pub(super) fn keys(c: &mut C<'_>, st: &St) -> Option<Shot> {
    // without shot= these would be read and forgotten
    if !c.has("shot") {
        let words = ["of", "over", "side", "angle", "place", "dutch", "when"];
        if let Some((col, k)) = words.into_iter().find_map(|k| c.kv.get(k).map(|t| (t.col, k))) {
            c.errs.push(Error::new(st.no, col, format!("{k}= does nothing without shot="), "shot=full of=Fox side=left; by hand: pos= aim="));
            words.iter().for_each(|k| drop(c.kv.remove(*k)));
            return None;
        }
    }
    let at = c.kv.get("shot").map(|t| (t.col, t.text.to_lowercase().replace('-', "_")));
    let names = c.names;
    let what = c.get("shot", |t, no| {
        let w = t.text.to_lowercase().replace('-', "_");
        let all = || [&Size::NAMES[..], &["two_shot", "over_shoulder"], &Recipe::NAMES].concat().join(" ");
        word(&w).ok_or_else(|| Error::new(no, t.col, format!("unknown shot '{}'", t.text), all()))
    });
    let (size, recipe) = what.unwrap_or_default();
    let base = Shot::new(size, recipe);
    let of = c.get("of", |t, no| split(t, if split(t, ',').len() > 1 { ',' } else { '/' }).iter().map(|p| C::resolve(names, p, no, Kind::Object, "obj")).collect::<Result<Vec<_>, _>>());
    let mut s = Shot {
        of: of.unwrap_or_default(),
        over: c.rf("over", Kind::Object),
        dutch: c.num("dutch").unwrap_or(0.0),
        place: c.en("place", &Place::NAMES).map_or(base.place, |i| Place::ALL[i]),
        at: c.int("when").map(|v| v as i32),
        ..base
    };
    let mut turn = |k: &str, names: &[(&str, f32)]| {
        c.get(k, |t, no| match names.iter().find(|n| n.0 == t.text.to_lowercase().replace('-', "_")) {
            Some(n) => Ok(n.1),
            None => p_num(t, no).map_err(|e| Error {
                hint: format!("degrees, or {}", names.iter().map(|n| n.0).collect::<Vec<_>>().join(" ")),
                ..e
            }),
        })
    };
    s.side = turn("side", &SIDES).unwrap_or(s.side);
    s.angle = turn("angle", &ANGLES).unwrap_or(s.angle);
    let (col, word) = at?;
    let two = matches!(word.as_str(), "two" | "two_shot");
    let shoulder = matches!(word.as_str(), "over" | "ots" | "over_the_shoulder" | "over_shoulder");
    let bad = match s.of.len() {
        0 if recipe == Some(Recipe::Landscape) => None,
        0 => Some("a shot needs of=, what it shows"),
        1 if two => Some("a two-shot needs two: of=Fox/Rabbit"),
        1 | 2 if shoulder && s.over.is_none() => Some("over whose shoulder? over=Fox"),
        1 | 2 => None,
        _ => Some("a shot shows one or two things"),
    };
    if let Some(b) = bad {
        c.errs.push(Error::new(st.no, col, b, HINT));
        return None;
    }
    Some(s)
}

pub(crate) fn print(s: &Shot, name: &dyn Fn(Id) -> String) -> Vec<(String, String)> {
    use crate::num::fmt_f32;
    let word = match (s.recipe, s.size) {
        (Some(r), _) => r.name(),
        (_, Size::MediumCloseup) if s.over.is_some() => "over_shoulder",
        (_, Size::Medium) if s.of.len() == 2 && s.over.is_none() => "two_shot",
        (_, n) => n.name(),
    };
    let mut kv: Vec<(String, String)> = vec![("shot".into(), word.into())];
    if !s.of.is_empty() {
        kv.push(("of".into(), s.of.iter().map(|i| name(*i)).collect::<Vec<_>>().join("/")));
    }
    let base = Shot::new(s.size, s.recipe);
    let mut put = |k: &str, v: String| kv.push((k.into(), v));
    if let Some(o) = s.over {
        put("over", name(o));
    }
    let named = |v: f32, names: &[(&str, f32)]| names.iter().find(|n| n.1 == v).map_or_else(|| fmt_f32(v), |n| n.0.into());
    if s.angle != base.angle {
        put("angle", named(s.angle, &ANGLES));
    }
    if s.side != base.side {
        put("side", named(s.side, &SIDES));
    }
    if s.dutch != 0.0 {
        put("dutch", fmt_f32(s.dutch));
    }
    if s.place != base.place {
        put("place", Place::NAMES[s.place as usize].into());
    }
    if let Some(f) = s.at {
        put("when", f.to_string());
    }
    kv
}

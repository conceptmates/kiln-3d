//! Changing and removing simulation lines and camera moves. `body`, `cloth`, `joint`, `particles` and `physics` stand once
//! for each thing and have a [`Key`]. `force`, `rule`, `wave` and `move` may stand several times, so an edit line is matched to the
//! line of the same kind on the same thing ([`same`]); before, it was added beside it and both counted.
use crate::text::{self, Key, Tok};
use kiln_lang::keys::{shape, Shape, SHAPES};
use std::collections::HashMap;

type Lines = [(String, Option<usize>)];

pub use kiln_lang::keys::part;

fn frames(line: &str) -> Option<(f64, f64)> {
    let t = text::tokens(line);
    let v = t.iter().find_map(|t| match text::kv(&t.text) {
        Some(("frames", v)) => Some(v.to_string()),
        _ => None,
    })?;
    let (a, b) = v.split_once("..")?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

/// The line an edit line changes: the first of its kind on the same thing that this edit has not touched yet. Moves at
/// another time are another move. So one edit with two `force P attract` lines makes two, and a later one changes the first.
pub fn same(st: &str, lines: &Lines) -> Option<usize> {
    let mut p = part(st)?;
    let at = frames(st);
    // the only coat of a thing needs no `near=` to be meant
    if p.0 == "strands" && p.2.is_empty() {
        let all = lines.iter().filter_map(|l| part(&l.0));
        let mut own = all.filter(|x| (&x.0, &x.1) == (&p.0, &p.1));
        if let (Some(one), None) = (own.next(), own.next()) {
            p = one;
        }
    }
    let mut like = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.1.is_none() && part(&l.0).as_ref() == Some(&p))
        .map(|(i, l)| (i, frames(&l.0)));
    like.find(|(_, f)| match (at, f) {
        (Some(a), Some(b)) => a.0 <= b.1 && b.0 <= a.1,
        _ => true,
    })
    .map(|(i, _)| i)
}

/// The old line with the edit in it. A rule is a formula: the new one takes its place.
pub fn merge(old: &str, st: &str) -> Result<String, String> {
    match part(st) {
        Some((kw, ..)) if kw == "rule" => Ok(st.to_string()),
        _ => text::merge(old, st),
    }
}

/// What one thing has once and loses with it (rig lines: [`crate::rigedit`]).
fn once(w: &str) -> bool {
    shape(w) == Some(Shape::On) && !matches!(w, "bone" | "ik")
}

fn clear(i: usize, no: usize, lines: &mut Lines) {
    lines[i].0.clear();
    lines[i].1 = Some(no);
}

/// `rm body Ball`, `rm force P [vortex]`, `rm rule P [size]`, `rm move Cam [orbit]`, `rm wave Sea [2]`, `rm physics`:
/// `true` when `args[*i]` was such a word and a line went.
pub(crate) fn rm(
    w: &str,
    args: &[Tok],
    i: &mut usize,
    no: usize,
    lines: &mut Lines,
    index: &mut HashMap<Key, usize>,
) -> bool {
    if w == "physics" {
        if let Some(j) = index.remove(&Key::Single(w.into())) {
            clear(j, no, lines);
            *i += 1;
            return true;
        }
    }
    let Some(n) = args.get(*i + 1).map(|t| text::unquote(&t.text)) else {
        return false;
    };
    if once(w) {
        let Some(j) = index.remove(&Key::Rig(w.into(), n.clone(), String::new())) else {
            return false;
        };
        clear(j, no, lines);
        if w == "water" {
            // without their sea these say nothing
            rest(&n, |w| matches!(w, "wave" | "float"), no, lines, index);
        }
        *i += 2;
        return true;
    }
    let mut all: Vec<(usize, String)> = lines
        .iter()
        .enumerate()
        .filter_map(|(j, l)| Some((j, part(&l.0)?)))
        .filter(|(_, p)| p.0 == w && p.1 == n)
        .map(|(j, p)| (j, p.2))
        .collect();
    if all.is_empty() {
        return false;
    }
    if w == "wave" {
        // waves go by their order
        all.iter_mut().enumerate().for_each(|(k, a)| a.1 = (k + 1).to_string());
    }
    let sub = args.get(*i + 2).map(|t| t.text.to_lowercase());
    let sub = sub.filter(|s| all.iter().any(|a| a.1 == *s));
    *i += if sub.is_some() { 3 } else { 2 };
    for (j, s) in all {
        if sub.as_ref().is_none_or(|x| *x == s) {
            clear(j, no, lines);
        }
    }
    true
}

/// What stands beside the lines a thing has once: those it may have several of, and what holds something to it
/// (`joint Lamp to=n`, `float Boat on=n`); `of` says which words.
fn rest(n: &str, of: impl Fn(&str) -> bool, no: usize, lines: &mut Lines, index: &mut HashMap<Key, usize>) {
    for j in 0..lines.len() {
        let t = text::tokens(&lines[j].0);
        let kw = t.first().map_or("", |t| t.text.as_str());
        let key = match kw {
            "joint" => "to",
            "float" => "on",
            _ => "",
        };
        let holds = |t: &Tok| text::kv(&t.text).is_some_and(|(k, v)| k == key && text::unquote(v) == n);
        let to = !key.is_empty() && of(kw) && t.iter().any(holds);
        if to {
            if let Some(k) = text::key(&t) {
                index.remove(&k);
            }
        }
        if to || part(&lines[j].0).is_some_and(|p| of(&p.0) && p.1 == n) {
            clear(j, no, lines);
        }
    }
}

/// Object `n` goes: so does what makes it fall, hang, spray or move, joints that hold something to it, and what floats on it.
pub(crate) fn rm_obj(n: &str, no: usize, lines: &mut Lines, index: &mut HashMap<Key, usize>) {
    for w in SHAPES.iter().map(|s| s.0).filter(|w| once(w)) {
        if let Some(j) = index.remove(&Key::Rig(w.into(), n.into(), String::new())) {
            clear(j, no, lines);
        }
    }
    rest(n, |_| true, no, lines, index);
}

/// A line for each particle system that the world's wind blows past: without drag nothing holds on to the air.
///
/// ```
/// let s = |p: &str| kiln_lang::parse(&format!("scene x\nphysics wind=2,0,0\nobj P\nparticles P rate=9 {p}")).unwrap();
/// assert!(kiln_mcp::simedit::calm(&s(""))[0].starts_with("! particles P: "));
/// assert!(kiln_mcp::simedit::calm(&s("drag=1")).is_empty() && kiln_mcp::simedit::calm(&s("wind=0")).is_empty());
/// ```
pub fn calm(s: &kiln_ir::Scene) -> Vec<String> {
    let blows = s.physics.as_ref().is_some_and(|p| p.wind != [0.0; 3]);
    let of = |o: &kiln_ir::Object| {
        let p = o.phys.as_ref()?.particles.as_ref()?;
        (blows && p.wind != 0.0 && p.drag == [0.0; 2]).then(|| {
            format!(
                "! particles {}: the wind does not move them without drag= (drag=1), or say wind=0",
                text::quote(&o.name)
            )
        })
    };
    s.objects.iter().filter_map(of).collect()
}

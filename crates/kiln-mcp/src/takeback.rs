//! `undo` while somebody else works in the same file: the caller's change goes, the other one stays.
use crate::text::{key, kv, tokens, Key};
use std::collections::HashSet;

/// The lines of a printed scene by what they are about, in order.
struct Lines(Vec<(String, Vec<String>)>);

impl Lines {
    fn of(text: &str) -> Self {
        let mut all: Vec<(String, Vec<String>)> = vec![];
        let mut at = std::collections::HashMap::new();
        for l in kiln_lang::code::fold(&kiln_lang::filetext::plain(text))
            .lines()
            .filter(|l| !l.trim().is_empty())
        {
            let id = about(l);
            let i = *at.entry(id.clone()).or_insert_with(|| {
                all.push((id, vec![]));
                all.len() - 1
            });
            all[i].1.push(l.to_string());
        }
        Lines(all)
    }

    fn get(&self, id: &str) -> &[String] {
        self.0.iter().find(|x| x.0 == id).map_or(&[], |x| &x.1)
    }
}

/// What a line is about, as `rm` would write it.
fn about(l: &str) -> String {
    let t = tokens(l);
    match (kiln_lang::keys::part(l), key(&t)) {
        (Some((kw, on, which)), _) => format!("{kw} {on} {which}").trim_end().to_string(),
        (_, Some(k)) => crate::text::rm_line(&k)
            .trim_start_matches("rm ")
            .to_string(),
        _ => l.to_string(),
    }
}

/// One line that both changed: possible when they changed other values of it.
fn both(was: &str, new: &str, now: &str) -> Option<String> {
    let one = |t: &[crate::text::Tok]| {
        matches!(
            key(t),
            Some(Key::Single(_) | Key::Ent("obj" | "mat" | "mesh" | "strip", _))
        )
    };
    let [a, b, c] = [was, new, now].map(tokens);
    if !one(&c) || now.contains(kiln_lang::code::FOLD) {
        return None;
    }
    let words = |t: &[crate::text::Tok]| {
        t.iter()
            .filter(|x| kv(&x.text).is_none())
            .map(|x| x.text.clone())
            .collect::<Vec<_>>()
    };
    let vals = |t: &[crate::text::Tok]| {
        t.iter()
            .filter_map(|x| kv(&x.text).map(|(k, v)| (k.to_string(), v.to_string())))
            .collect::<Vec<_>>()
    };
    let head = match [words(&a), words(&b), words(&c)] {
        [a, b, c] if a == b || b == c => c,
        [a, b, c] if a == c => b,
        _ => return None,
    };
    let ([a, b], mut c) = ([vals(&a), vals(&b)], vals(&c));
    let of = |v: &[(String, String)], k: &str| v.iter().find(|x| x.0 == k).map(|x| x.1.clone());
    for k in a.iter().chain(&b).map(|x| x.0.as_str()) {
        let (x, y, z) = (of(&a, k), of(&b, k), of(&c, k));
        if x == y || y == z {
            continue;
        }
        if x != z {
            return None;
        }
        match (y, c.iter().position(|e| e.0 == k)) {
            (Some(y), Some(i)) => c[i].1 = y,
            (Some(y), None) => c.push((k.to_string(), y)),
            (None, Some(i)) => drop(c.remove(i)),
            (None, None) => {}
        }
    }
    Some(
        head.into_iter()
            .chain(c.into_iter().map(|(k, v)| format!("{k}={v}")))
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// `now` without the step from `before` to `after` (all three printed scenes). An error names the thing that was changed
/// again since.
///
/// ```
/// use kiln_mcp::takeback::without;
/// let before = "obj A pos=0,0,0\nobj B\n";
/// let after = "obj A pos=0,0,1\n";
/// // meanwhile somebody turned A and added C
/// let now = "obj A pos=0,0,1 rot=0,0,9\nobj C\n";
/// assert_eq!(without(before, after, now).unwrap(), "obj A pos=0,0,0 rot=0,0,9\nobj B\nobj C\n");
/// assert_eq!(without(before, after, "obj A pos=0,0,7\n").unwrap_err(), "obj A");
/// ```
pub fn without(before: &str, after: &str, now: &str) -> Result<String, String> {
    let [new, was, mut out] = [before, after, now].map(Lines::of);
    let mut seen = HashSet::new();
    for (i, (id, _)) in new.0.iter().chain(&was.0).enumerate() {
        let (a, b) = (was.get(id), new.get(id));
        if a == b || !seen.insert(id) {
            continue;
        }
        let at = out.0.iter().position(|x| x.0 == *id);
        let c = out.get(id);
        let to = match (a, b, c) {
            _ if c == b => continue,
            _ if c == a => b.to_vec(),
            ([a], [b], [c]) => vec![both(a, b, c).ok_or(id)?],
            _ => return Err(id.clone()),
        };
        match at {
            Some(k) if to.is_empty() => drop(out.0.remove(k)),
            Some(k) => out.0[k].1 = to,
            // back to its place: behind the thing it stood behind
            None => {
                let k = new.0[..i.min(new.0.len())]
                    .iter()
                    .rev()
                    .find_map(|p| out.0.iter().position(|x| x.0 == p.0));
                out.0.insert(k.map_or(0, |k| k + 1), (id.clone(), to));
            }
        }
    }
    let lines: Vec<String> = out
        .0
        .into_iter()
        .flat_map(|x| x.1)
        .map(|l| l + "\n")
        .collect();
    Ok(kiln_lang::code::unfold(&lines.concat()))
}

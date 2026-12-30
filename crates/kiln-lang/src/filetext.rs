//! The scene file belongs to whoever writes it. An edit changes the lines of the statements it changes and leaves every
//! other byte alone, comments, order and spelling included ([`patch`]); what cannot be kept is refused, not dropped
//! ([`Unkept`]). A write never lands on text it has not read ([`replace`]), and programs that use this one hold each
//! other off ([`hold`]). Every program that changes a scene file writes through here.
use crate::code::{fold, pieces, unfold};
use crate::edit::{self, comment, split_kv, tokens};
use crate::keys::{key, keyword, shape, Key, Shape};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// What a statement is about: its key, or word and name for lines that may repeat (`move Cam ..`).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Id {
    One(Key),
    Of(String, String),
}

/// A piece ([`pieces`]) on one line. Of `code` the header is tidied; every word of a material stays where it stands.
fn flat(piece: &str) -> Cow<'_, str> {
    match piece.contains('\n') {
        true if crate::matgraph::starts(piece) => crate::matgraph::level(piece).into(),
        true => fold(piece).into(),
        false => piece.into(),
    }
}

/// `line` may be a statement of several lines.
fn id(line: &str) -> Option<Id> {
    let line = flat(line);
    let t = tokens(head(&line));
    let kw = keyword(&t.first()?.text);
    Some(match key(&t) {
        // `comp bloom ..` is printed as `bloom ..`
        Some(Key::Comp(n)) if n == "bloom" => Id::One(Key::Single(n)),
        Some(k) => Id::One(k),
        None => {
            let name = t.get(1).map(|n| edit::unquote(&n.text));
            Id::Of(kw, name.unwrap_or_default())
        }
    })
}

/// As much of a line as says what it is about: a big scene has ten thousands of `obj` lines and long `track` lines, and an
/// edit asks for each of them several times.
fn head(line: &str) -> &str {
    let mut words = line.split_whitespace();
    let more = match words.next() {
        Some("obj") => 1,
        Some("track") => 2,
        _ => return line,
    };
    let mut end = 0;
    for _ in 0..more {
        // brackets, quotes and loose commas may go on: then all of it counts
        let Some(w) = words.next().filter(|w| !w.contains(['"', '=', ',', '#', '(', ')', '[', ']', '{', '}'])) else {
            return line;
        };
        end = w.as_ptr() as usize - line.as_ptr() as usize + w.len();
    }
    match words.next() {
        Some(w) if w.starts_with(['=', ',']) => line,
        _ => &line[..end],
    }
}

/// Places of the lines about the same thing, in order.
fn groups(lines: &[&str]) -> HashMap<Id, Vec<usize>> {
    let mut m: HashMap<Id, Vec<usize>> = HashMap::new();
    for (i, l) in lines.iter().enumerate() {
        if let Some(k) = id(l) {
            m.entry(k).or_default().push(i);
        }
    }
    m
}

/// Lines that alone make their object, which is printed as a line of its own: `particles Rain pos=..`, `smoke Fire pos=..`.
const MAKERS: [&str; 4] = ["particles", "smoke", "liquid", "water"];

/// Whether the line `by` can be what makes the object `id`.
fn made_by(id: &Id, by: &Id) -> bool {
    MAKERS.iter().any(|kw| Some(by) == maker(id, kw).as_ref())
}

fn maker(id: &Id, kw: &str) -> Option<Id> {
    match id {
        Id::One(Key::Ent("obj", name)) => Some(Id::One(Key::Rig(
            kw.into(),
            name.clone(),
            String::new(),
        ))),
        _ => None,
    }
}

/// The comment at the end of a statement with the space before it (of a `code` block: behind its brace).
fn remark(piece: &str) -> &str {
    let from = match piece.contains('\n') {
        true if crate::matgraph::starts(piece) => {
            let f = flat(piece);
            // the same characters, some of them other ones
            comment(&f).and_then(|i| Some(piece.char_indices().nth(f[..i].chars().count())?.0))
        }
        true => {
            // the block is the last word of the folded statement
            let f = fold(piece);
            let t = tokens(&f);
            let word = t.last().map_or(0, |t| t.text.chars().count());
            let end = t.last().map_or(0, |t| t.col - 1 + word);
            // counted from the end: folding changes only what stands before the block
            let tail = f.chars().count().saturating_sub(end);
            let at = piece.char_indices().rev().nth(tail.wrapping_sub(1));
            return at
                .filter(|_| tail > 0)
                .map(|x| &piece[x.0..])
                .filter(|r| r.trim_start().starts_with('#'))
                .unwrap_or("");
        }
        false => comment(piece),
    };
    from.map_or("", |i| &piece[piece[..i].trim_end().len()..])
}

/// Which old line each new line of one group comes from: equal lines keep their places, what is between them is
/// paired in order.
fn pairs(old: &[&str], new: &[&str]) -> Vec<Option<usize>> {
    let (n, m) = (old.len(), new.len());
    if n * m > 10_000_000 {
        return (0..m).map(|i| (i < n).then_some(i)).collect();
    }
    if n == 1 && m == 1 {
        return vec![Some(0)];
    }
    // longest common part
    let mut l = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            l[i][j] = match old[i] == new[j] {
                true => l[i + 1][j + 1] + 1,
                false => l[i + 1][j].max(l[i][j + 1]),
            };
        }
    }
    let mut out = vec![None; m];
    let (mut i, mut j, mut a, mut b) = (0, 0, 0, 0);
    loop {
        let end = i == n || j == m;
        if end || old[i] == new[j] {
            let (to_i, to_j) = if end { (n, m) } else { (i, j) };
            for k in 0..(to_i - a).min(to_j - b) {
                out[b + k] = Some(a + k);
            }
            if end {
                return out;
            }
            out[j] = Some(i);
            (i, j) = (i + 1, j + 1);
            (a, b) = (i, j);
        } else if l[i + 1][j] >= l[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
}

/// A line break and the text before it.
fn cut(piece: &str) -> (&str, &str) {
    let body = piece.trim_end_matches(['\n', '\r']);
    (body, &piece[body.len()..])
}

/// What an edit cannot keep.
#[derive(Clone, Debug, PartialEq)]
pub struct Unkept {
    /// Line of the file, 1-based.
    pub no: usize,
    pub line: String,
    /// How to write that line so that it can be kept.
    pub hint: String,
}

impl std::fmt::Display for Unkept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}: this edit cannot be written without losing the line `{}`",
            self.no, self.line
        )
    }
}

/// Where a new statement goes.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    /// Below the last one of its kind.
    Kind,
    /// Below the line it is printed after.
    Printed,
    End,
}

/// `file` with the change from `old` to `new` (both in printed form, [`printed`]) made in its own lines. The order of the
/// lines is the file's: read again, the scene may hold its objects in another order than `new`. An error when no way was
/// found that gives the scene `new` stands for and keeps every comment and every line that did not change, byte for byte.
/// `name`: of a scene without a `scene` line.
///
/// ```
/// use kiln_lang::filetext::{patch, printed};
/// let file = "kiln 1\n# the client's floor\nscene s\nmat Red base=#ff0000\nobj  B pos=0,0,1   # keep\nobj A\n";
/// let old = printed(file, "s").unwrap();
/// let new = printed("kiln 1\nscene s\nmat Red base=#ff0000 rough=0.2\nobj B pos=0,0,1\nobj A pos=2,0,0\nobj C\n", "s").unwrap();
/// let t = patch(file, "s", &old, &new).unwrap();
/// assert_eq!(t, "kiln 1\n# the client's floor\nscene s\nmat Red base=#ff0000 rough=0.2\nobj  B pos=0,0,1   # keep\nobj A pos=2,0,0\nobj C\n");
/// ```
pub fn patch(file: &str, name: &str, old: &str, new: &str) -> Result<String, Unkept> {
    patch_as(file, name, old, new, "")
}

/// [`patch`] for an undo: lines that come back are written as they stand in `was`, an earlier text of the file.
fn patch_as(file: &str, name: &str, old: &str, new: &str, was: &str) -> Result<String, Unkept> {
    if old == new {
        return Ok(file.to_string());
    }
    if file.trim().is_empty() {
        return Ok(new.to_string());
    }
    let spelt = spelt(was, name);
    let f = pieces(file);
    let (o, n) = (fold(old), fold(new));
    let (o, n): (Vec<&str>, Vec<&str>) = (o.lines().collect(), n.lines().collect());
    // a file that holds only a video edit gets the line that names its scene
    let bare = crate::seq::parse_doc(file).is_ok_and(|d| d.scene.is_none());
    let o: Vec<&str> = o
        .into_iter()
        .filter(|l| !(bare && l.starts_with("scene ")))
        .collect();
    let same = Same::new(&n);
    let mut first = None;
    let mut each = |g: &[&str], o2: &[&str]| {
        for place in [Place::Kind, Place::Printed, Place::End] {
            for own in [true, false] {
                let t = written(g, o2, &n, &spelt, place, own);
                // whatever was moved, it is measured against the file as it is
                match fits(&t, name, &same).or_else(|| lost(&f, &t, &o, &n)) {
                    None => {
                        let good = |t: &str| fits(t, name, &same).or_else(|| lost(&f, t, &o, &n)).is_none();
                        return Some(in_turn(&t, name, &n, good).unwrap_or(t));
                    }
                    Some(e) => first = first.take().or(Some(e)),
                }
            }
        }
        None
    };
    if let Some(t) = each(&f, &o) {
        return Ok(t);
    }
    if let Some(g) = moved(&f, &o, &n) {
        let p = fold(&printed(&g.concat(), name).unwrap_or_default());
        if let Some(t) = each(&g, &p.lines().collect::<Vec<_>>()) {
            return Ok(t);
        }
    }
    // a file that is in printed form already loses nothing by it
    if fits(new, name, &same).is_none() && lost(&f, new, &o, &n).is_none() {
        return Ok(new.to_string());
    }
    Err(blame(&f, &o, first.unwrap_or_default()))
}

/// `t` with the objects in the order of `n`, where only objects without a line of their own stand too early: `smoke Fire`
/// makes Fire at its place in the file. Such an object gets its line (`obj Fire`) where it belongs, every other line
/// stays as it is. `None`: nothing to do, or no way that is `good`.
fn in_turn(t: &str, name: &str, n: &[&str], good: impl Fn(&str) -> bool) -> Option<String> {
    let obj = |l: &str| id(l).filter(|k| matches!(k, Id::One(Key::Ent("obj", _))));
    let want: Vec<Id> = n.iter().filter_map(|l| obj(l)).collect();
    let mut t = t.to_string();
    for turn in 0..want.len() {
        let f = pieces(&t);
        let at: HashMap<Id, usize> = f.iter().enumerate().rev().filter_map(|(i, p)| Some((id(cut(p).0)?, i))).collect();
        // the line that makes an object which has none of its own
        let made = |k: &Id| match at.contains_key(k) {
            true => None,
            false => MAKERS.iter().find_map(|kw| at.get(&maker(k, kw)?).copied()),
        };
        if turn == 0 && !want.iter().any(|k| made(k).is_some()) {
            return None;
        }
        let p = printed(&t, name)?;
        let p = fold(&p);
        let got: Vec<(Id, &str)> = p.lines().filter_map(|l| Some((obj(l)?, l))).collect();
        let Some(i) = (0..want.len().min(got.len())).find(|i| got[*i].0 != want[*i]) else {
            return (turn > 0 && good(&t)).then_some(t);
        };
        // a place written on the line that makes it would have to leave that line
        let (k, l) = &got[i];
        made(k).filter(|_| tokens(l).len() == 2)?;
        let before = want.iter().position(|w| w == k)?.checked_sub(1).map(|b| &want[b])?;
        let h = at.get(before).copied().or_else(|| made(before))?;
        let end = Some(cut(f[h]).1).filter(|e| !e.is_empty());
        let eol = end.unwrap_or("\n");
        t = f[..=h].concat() + if end.is_none() { eol } else { "" } + l + eol + &f[h + 1..].concat();
    }
    None
}

/// What went wrong with one way of writing: the thing whose lines are not as they should be.
#[derive(Default)]
struct Fault(Option<Id>, String);

/// The line of the file to name, and its printed form to use instead.
fn blame(f: &[&str], o: &[&str], e: Fault) -> Unkept {
    let mut at = None;
    if let Some(k) = &e.0 {
        let is = |p: &&str| id(p).is_some_and(|i| i == *k || made_by(k, &i));
        at = f.iter().position(is);
    }
    let at = at.or_else(|| f.iter().position(|p| cut(p).0.contains(e.1.trim())));
    let at = at.unwrap_or(0);
    let no = 1 + f[..at]
        .iter()
        .map(|p| p.matches('\n').count())
        .sum::<usize>();
    let piece = f.get(at).copied().unwrap_or("");
    let line = piece.lines().next().unwrap_or("").to_string();
    let k = id(piece);
    let own = o.iter().filter(|l| {
        let i = id(l);
        i.is_some() && (i == k || i.as_ref().zip(k.as_ref()).is_some_and(|(i, k)| made_by(i, k)))
    });
    let own: Vec<String> = own.map(|l| format!("`{}`", unfold(l))).collect();
    let hint = match own.is_empty() {
        true => "give each statement a line of its own".to_string(),
        false => format!("write it in the file as {}", own.join(" and ")),
    };
    Unkept { no, line, hint }
}

/// The lines of a printed scene in groups: within a group their order means something, between groups it does not (of
/// objects, materials and meshes; the first camera films, compositor nodes and rules work one after the other).
struct Same(HashMap<(String, String), Vec<String>>);

impl Same {
    fn new(lines: &[&str]) -> Same {
        let mut m: HashMap<(String, String), Vec<String>> = HashMap::new();
        for l in lines.iter().filter(|l| !l.is_empty()) {
            m.entry(row(l)).or_default().push(l.to_string());
        }
        Same(m)
    }
}

/// The group of a printed line.
fn row(l: &str) -> (String, String) {
    let t = tokens(l);
    let kw = t.first().map(|t| keyword(&t.text)).unwrap_or_default();
    let name = t.get(1).map(|t| edit::unquote(&t.text)).unwrap_or_default();
    let name = match kw.as_str() {
        "shader" => name.split(['(', '{']).next().unwrap_or("").to_string(),
        _ => name,
    };
    let rig = |n: &str| n.split('.').next().unwrap_or(n).to_string();
    let of = match shape(&kw) {
        _ if matches!(kw.as_str(), "cam" | "clip" | "shot" | "code" | "tune") => String::new(),
        Some(Shape::Named("strip") | Shape::Comp) | None => String::new(),
        Some(Shape::Named(_)) => name,
        Some(Shape::One | Shape::Extra) => name,
        Some(Shape::Geo | Shape::Many | Shape::Track) => name,
        Some(Shape::On | Shape::Pose | Shape::Con) => rig(&name),
    };
    (kw, of)
}

/// The pieces of the file with the lines of a group in the order of `n`, each with the comments right above it; `None`:
/// they are in that order.
fn moved<'a>(f: &[&'a str], o: &[&str], n: &[&str]) -> Option<Vec<&'a str>> {
    let (from, home) = homes(f, o, n);
    let mut rows: HashMap<(String, String), Vec<usize>> = HashMap::new();
    for (j, l) in n.iter().enumerate() {
        if let Some(h) = from[j].and_then(|i| home[i]) {
            rows.entry(row(l)).or_default().push(h);
        }
    }
    let unit = |h: usize| {
        let note = |i: &usize| f[*i].trim_start().starts_with('#');
        h - (0..h).rev().take_while(note).count()..h + 1
    };
    // place -> the unit that goes there
    let mut to: HashMap<usize, usize> = HashMap::new();
    for v in rows.values() {
        let mut at = v.clone();
        at.sort();
        to.extend(
            at.into_iter()
                .zip(v.iter().copied())
                .filter(|(a, b)| a != b),
        );
    }
    if to.is_empty() {
        return None;
    }
    let mut out = vec![];
    let mut i = 0;
    while i < f.len() {
        match to.iter().find(|(h, _)| unit(**h).start == i) {
            Some((h, x)) => {
                out.extend(&f[unit(*x)]);
                i = h + 1;
            }
            None => {
                out.push(f[i]);
                i += 1;
            }
        }
    }
    // the last line of a file may have no line end
    let open = out.iter().rev().skip(1).any(|p| !p.ends_with('\n'));
    (!open).then_some(out)
}

/// Old line of each line of `n`, and the piece of the file each line of `o` stands in.
fn homes(f: &[&str], o: &[&str], n: &[&str]) -> (Vec<Option<usize>>, Vec<Option<usize>>) {
    let body: Vec<&str> = f.iter().map(|l| cut(l).0).collect();
    let (gf, go, gn) = (groups(&body), groups(o), groups(n));
    let mut from: Vec<Option<usize>> = vec![None; n.len()];
    let mut home: Vec<Option<usize>> = vec![None; o.len()];
    for (k, new) in &gn {
        let old = go.get(k).map_or(&[][..], |v| v);
        let a: Vec<&str> = old.iter().map(|i| o[*i]).collect();
        let b: Vec<&str> = new.iter().map(|j| n[*j]).collect();
        for (j, p) in pairs(&a, &b).into_iter().enumerate() {
            from[new[j]] = p.map(|p| old[p]);
        }
    }
    for (k, old) in &go {
        for (i, at) in old.iter().zip(gf.get(k).into_iter().flatten()) {
            home[*i] = Some(*at);
        }
    }
    (from, home)
}

/// Does `t` stand for the scene of `want`? The first thing that is not as it should be.
fn fits(t: &str, name: &str, want: &Same) -> Option<Fault> {
    let got = match crate::seq::parse_doc(t) {
        Ok(d) => plain(&doc_text(&d, name)),
        Err(es) => {
            let l = es.first().and_then(|e| t.lines().nth(e.line.max(1) - 1));
            return Some(Fault(l.and_then(id), l.unwrap_or("").to_string()));
        }
    };
    let got = fold(&got);
    let got = Same::new(&got.lines().collect::<Vec<_>>());
    let mut keys: Vec<_> = got.0.keys().chain(want.0.keys()).collect();
    keys.sort();
    let bad = keys.into_iter().find(|k| got.0.get(*k) != want.0.get(*k))?;
    let of = |s: &Same| s.0.get(bad).cloned().unwrap_or_default();
    let (g, w) = (of(&got), of(want));
    let l = w
        .iter()
        .find(|l| !g.contains(l))
        .or(g.first())
        .or(w.first());
    Some(Fault(l.and_then(|l| id(l)), l.cloned().unwrap_or_default()))
}

/// The wall in front of every write: is a comment gone, or a statement that did not change? Counted from the files alone,
/// whatever [`written`] meant to do. The end-of-line comment of a statement that was removed goes with it.
fn lost(f: &[&str], t: &str, o: &[&str], n: &[&str]) -> Option<Fault> {
    let (go, gn) = (groups(o), groups(n));
    let lines = |g: &HashMap<Id, Vec<usize>>, v: &[&str], k: &Id| -> Vec<String> {
        let at = g.get(k).into_iter().flatten();
        at.map(|i| v[*i].to_string()).collect()
    };
    // of each thing: how many of its lines may read otherwise, and how many are gone
    let may = |k: &Id| -> (usize, usize) {
        let (a, mut b) = (lines(&go, o, k), lines(&gn, n, k));
        let kept = a.iter().filter(|x| {
            let i = b.iter().position(|y| y == *x);
            i.map(|i| b.swap_remove(i)).is_some()
        });
        let kept = kept.count();
        (
            a.len() - kept,
            a.len().saturating_sub(gn.get(k).map_or(0, |v| v.len())),
        )
    };
    let mut left: HashMap<&str, usize> = HashMap::new();
    let now = pieces(t);
    for p in &now {
        *left.entry(cut(p).0).or_default() += 1;
    }
    let mut notes: HashMap<&str, usize> = HashMap::new();
    for p in &now {
        let r = remark(cut(p).0).trim_start();
        if !r.is_empty() {
            *notes.entry(r).or_default() += 1;
        }
    }
    let take = |m: &mut HashMap<&str, usize>, k: &str| match m.get_mut(k) {
        Some(n) if *n > 0 => {
            *n -= 1;
            true
        }
        _ => false,
    };
    let mut changed: HashMap<Id, (usize, usize)> = HashMap::new();
    for p in f {
        let body = cut(p).0;
        let whole = take(&mut left, body);
        let Some(k) = id(body) else {
            if !whole {
                return Some(Fault(None, body.to_string()));
            }
            continue;
        };
        let r = remark(body).trim_start();
        let note = r.is_empty() || take(&mut notes, r);
        if whole && note {
            continue;
        }
        let (other, gone) = changed.entry(k.clone()).or_insert_with(|| {
            let (mut a, b) = may(&k);
            // its object was changed: the line gives up `pos=` and the like
            if let Id::One(Key::Rig(w, x, _)) = &k {
                if MAKERS.contains(&w.as_str()) {
                    a = a.max(may(&Id::One(Key::Ent("obj", x.clone()))).0);
                }
            }
            (a, b)
        });
        if !whole {
            if *other == 0 {
                return Some(Fault(Some(k), body.to_string()));
            }
            *other -= 1;
        }
        if !note {
            if *gone == 0 {
                return Some(Fault(Some(k), body.to_string()));
            }
            *gone -= 1;
        }
    }
    None
}

/// The statement of the file with only the values that changed from `old` to `new`; `None`: it is too different.
fn reworded(body: &str, old: &str, new: &str) -> Option<String> {
    let level = flat(body);
    let (b, o, n) = (tokens(&level), tokens(old), tokens(new));
    let kw = keyword(&n.first()?.text);
    if keyword(&o.first()?.text) != kw || keyword(&b.first()?.text) != kw || kw == "code" {
        return None;
    }
    let canon = |k: &str| edit::canon_key(&kw, k).unwrap_or_else(|| k.to_string());
    let words = |t: &[edit::Tok]| -> Vec<String> {
        let w = t.iter().skip(1).filter(|t| split_kv(&t.text).is_none());
        w.map(|t| t.text.clone()).collect()
    };
    let values = |t: &[edit::Tok]| -> Vec<(String, String)> {
        let kv = t.iter().skip(1).filter_map(|t| split_kv(&t.text));
        kv.map(|(k, v)| (canon(k), v.to_string())).collect()
    };
    if words(&o) != words(&n) {
        return None;
    }
    let (vo, vn) = (values(&o), values(&n));
    let mut set: Vec<&(String, String)> = vn.iter().filter(|x| !vo.contains(x)).collect();
    let mut gone: Vec<&String> = vo.iter().map(|x| &x.0).collect();
    gone.retain(|k| !vn.iter().any(|x| x.0 == **k));
    let byte = |c: usize| body.char_indices().nth(c).map_or(body.len(), |x| x.0);
    let stop = comment(&level).map_or(body.len(), |i| byte(level[..i].chars().count()));
    let mut out = String::new();
    let mut at = 0;
    for (i, t) in b.iter().enumerate() {
        let from = byte(t.col - 1);
        let to = b.get(i + 1).map_or(stop, |t| byte(t.col - 1));
        let to = from + body[from..to].trim_end().len();
        let Some((k, _)) = split_kv(&t.text).filter(|_| i > 0) else {
            continue;
        };
        if let Some(j) = gone.iter().position(|g| **g == canon(k)) {
            gone.remove(j);
            out += body[at..from].trim_end();
            at = to;
        } else if let Some(j) = set.iter().position(|s| s.0 == canon(k)) {
            out += &body[at..from];
            // `size = 2` keeps its spaces
            let raw = &body[from..to];
            let v = raw.find('=').map_or(raw.len(), |i| i + 1);
            let v = v + raw[v..].len() - raw[v..].trim_start().len();
            out += &raw[..v];
            out += &set.remove(j).1;
            at = to;
        }
    }
    if !gone.is_empty() {
        return None;
    }
    let end = body[..stop].trim_end().len();
    out += &body[at..end];
    set.iter().for_each(|(k, v)| out += &format!(" {k}={v}"));
    out += &body[end..];
    Some(out)
}

/// The lines of `file` by their printed form.
fn spelt(file: &str, name: &str) -> HashMap<String, String> {
    let Some(p) = printed(file, name).filter(|_| !file.is_empty()) else {
        return HashMap::new();
    };
    let (p, f) = (fold(&p), pieces(file));
    let p: Vec<&str> = p.lines().collect();
    let f: Vec<&str> = f.iter().map(|l| cut(l).0).collect();
    let (gp, gf) = (groups(&p), groups(&f));
    let each = gp
        .iter()
        .flat_map(|(k, a)| a.iter().zip(gf.get(k).into_iter().flatten()));
    each.map(|(a, b)| (p[*a].to_string(), f[*b].to_string()))
        .collect()
}

/// One way to write the change. `own`: a line that changes keeps its other words as they are spelt.
fn written(
    f: &[&str],
    o: &[&str],
    n: &[&str],
    spelt: &HashMap<String, String>,
    place: Place,
    own: bool,
) -> String {
    let eol = if f.iter().any(|l| l.ends_with("\r\n")) {
        "\r\n"
    } else {
        "\n"
    };
    let body: Vec<&str> = f.iter().map(|l| cut(l).0).collect();
    let (gf, go, gn) = (groups(&body), groups(o), groups(n));
    let (from, home) = homes(f, o, n);
    // an object that its `particles` or `smoke` line makes: when one of the two changes, both are written
    let mut both: HashMap<Id, usize> = HashMap::new();
    for (k, old) in &go {
        let Some((sys, at)) = MAKERS.iter().find_map(|kw| {
            let p = maker(k, kw)?;
            Some((gf.get(&p)?[0], p))
        }) else {
            continue;
        };
        let same = |k: &Id| match (go.get(k), gn.get(k)) {
            (Some(a), Some(b)) => a.iter().map(|i| o[*i]).eq(b.iter().map(|j| n[*j])),
            (a, b) => a.is_none() && b.is_none(),
        };
        if home[old[0]].is_none() && !(same(k) && same(&at)) {
            both.insert(k.clone(), sys);
            both.insert(at, sys);
        }
    }
    let mut lines: Vec<Option<String>> = f.iter().map(|l| Some(l.to_string())).collect();
    // new lines above and below each line of the file
    let mut above: Vec<Vec<String>> = vec![vec![]; f.len() + 1];
    let mut after: Vec<Vec<String>> = vec![vec![]; f.len() + 1];
    let used: std::collections::HashSet<usize> = from.iter().flatten().copied().collect();
    for i in (0..o.len()).filter(|i| !used.contains(i)) {
        if let Some(h) = home[i] {
            lines[h] = None;
        }
    }
    let end_of = |l: &str| unfold(l).replace("\r\n", "\n").replace('\n', eol);
    let kinds: Vec<String> = n
        .iter()
        .map(|l| keyword(l.split(' ').next().unwrap_or("")))
        .collect();
    // an object that only its `geo` lines make, and one of them goes
    let orphan = |l: &str| {
        let Some(Id::One(Key::Ent("obj", name))) = id(l) else {
            return false;
        };
        let geo = go.keys().filter(|k| !gn.contains_key(k));
        let mut geo = geo.filter_map(|k| Some(o[*go[k].first()?]));
        geo.any(|x| {
            let t = tokens(x);
            t[0].text == "geo" && t.get(1).is_some_and(|t| edit::unquote(&t.text) == name)
        })
    };
    let at_home = |j: usize| from[j].and_then(|i| home[i]);
    // of each kind: where its last line went
    let mut last = None;
    let mut low: HashMap<&str, usize> = HashMap::new();
    for (j, l) in n.iter().enumerate() {
        let old = from[j];
        let pair = match both.is_empty() {
            true => None,
            false => id(l).and_then(|k| both.get(&k).copied()),
        };
        let kw = kinds[j].as_str();
        match at_home(j) {
            Some(h) => {
                let was = old.map(|i| o[i]).filter(|w| *w != *l);
                if pair.is_some() || was.is_some() {
                    let (b, end) = (body[h], cut(f[h]).1);
                    let mine = was.filter(|_| own && pair.is_none());
                    let t = mine.and_then(|w| reworded(b, w, l));
                    let t = t.unwrap_or_else(|| format!("{}{}", end_of(l), remark(b)));
                    lines[h] = Some(t + end);
                }
                last = Some(h + 1);
                low.insert(kw, h + 1);
            }
            None if pair.is_some() => {
                above[pair.unwrap_or(0)].push(end_of(l) + eol);
            }
            // printed, but not written in the file: only a change is
            None if old.is_some_and(|i| o[i] == *l) && !orphan(l) => {}
            None => {
                let next = || {
                    let mut later = (j + 1..n.len()).filter(|i| kinds[*i] == kw);
                    let h = later.find_map(at_home)?;
                    // above the comments that stand over it
                    let note = |i: &usize| body[*i].trim_start().starts_with('#');
                    Some(h - (0..h).rev().take_while(note).count())
                };
                let l = match spelt.get(*l).filter(|_| own) {
                    Some(l) => l.replace("\r\n", "\n").replace('\n', eol) + eol,
                    None => end_of(l) + eol,
                };
                match place {
                    Place::Kind => match (low.get(kw), next()) {
                        (Some(h), _) => after[*h].push(l),
                        (None, Some(h)) => above[h].push(l),
                        (None, None) => after[last.unwrap_or(f.len())].push(l),
                    },
                    Place::Printed => after[last.unwrap_or(f.len())].push(l),
                    Place::End => after[f.len()].push(l),
                }
            }
        }
    }
    let mut out = String::new();
    let put = |out: &mut String, more: &[String]| {
        if !more.is_empty() && !out.is_empty() && !out.ends_with('\n') {
            out.push_str(eol);
        }
        more.iter().for_each(|l| out.push_str(l));
    };
    for i in 0..=f.len() {
        put(&mut out, &after[i]);
        put(&mut out, &above[i]);
        if let Some(Some(l)) = lines.get(i) {
            out += l;
        }
    }
    out
}

/// Printed text without the revision on its `scene` line: files do not carry it, or every edit would change that line.
///
/// ```
/// assert_eq!(kiln_lang::filetext::plain("kiln 1\nscene a rev=3 up=z\nobj A\n"), "kiln 1\nscene a up=z\nobj A\n");
/// ```
pub fn plain(printed: &str) -> String {
    let Some(l) = printed.lines().take(3).find(|l| l.starts_with("scene ")) else {
        return printed.to_string();
    };
    let w: Vec<&str> = l.split(' ').filter(|w| !w.starts_with("rev=")).collect();
    printed.replacen(l, &w.join(" "), 1)
}

/// The scene, then its video edit.
fn doc_text(d: &crate::seq::Doc, name: &str) -> String {
    let empty;
    let s = match &d.scene {
        Some(s) => s,
        None => {
            empty = kiln_ir::Scene::new(name);
            &empty
        }
    };
    crate::print(s) + &crate::seq::print_seq(&d.seq)
}

/// The printed form of a file ([`plain`]): scene, then video edit.
pub fn printed(file: &str, name: &str) -> Option<String> {
    let d = crate::seq::parse_doc(file).ok()?;
    Some(plain(&doc_text(&d, name)))
}

/// Why a file was not written.
#[derive(Debug)]
pub enum Denied {
    /// Somebody else wrote it since it was read.
    Changed,
    /// Another program holds it ([`hold`]).
    Busy(PathBuf),
    ReadOnly(PathBuf),
    /// Somebody else is writing it all the time.
    Changing,
    /// It is empty or stops in the middle of this line.
    Half(usize),
    Unkept(Unkept),
    /// Written anew it could not be opened again: the first error in it.
    Broken(String),
    Io(PathBuf, std::io::Error),
}

impl Denied {
    /// Code, message and what to do, as every program says it.
    ///
    /// ```
    /// let (code, msg, hint) = kiln_lang::filetext::Denied::ReadOnly("a.kiln".into()).says("a.kiln");
    /// assert_eq!((code, msg.as_str()), ("E_READONLY", "a.kiln is write protected"));
    /// assert!(hint.starts_with("nothing was changed"));
    /// ```
    pub fn says(&self, file: &str) -> (&'static str, String, String) {
        let kept = "nothing was changed";
        match self {
            Denied::Changed => (
                "E_CHANGED",
                format!("{file} was changed outside just now"),
                format!("{kept}; send it again"),
            ),
            Denied::Busy(p) => (
                "E_BUSY",
                format!("another Kiln program is writing {file}"),
                format!("{kept}; try again (lock: {})", p.display()),
            ),
            Denied::ReadOnly(p) => (
                "E_READONLY",
                format!("{} is write protected", p.display()),
                format!("{kept}; the user decides: allow writing, or work on a copy"),
            ),
            Denied::Changing => (
                "E_CHANGED",
                format!("{file} is being written all the time"),
                format!("{kept}; try again when the other program is done"),
            ),
            Denied::Half(n) => (
                "E_CHANGED",
                match n {
                    0 | 1 => format!("{file} is empty now, as if a program stopped while it wrote it"),
                    n => format!("{file} stops in the middle of line {n}, as if a program stopped while it wrote it"),
                },
                format!(
                    "{kept}; save the whole text there again{}, or delete the file: the next edit then writes it as it was",
                    if *n > 1 { " (a line break at the end if this is all)" } else { "" }
                ),
            ),
            Denied::Unkept(u) => ("E_KEEP", format!("{file}:{u}"), format!("{kept}; {}", u.hint)),
            Denied::Broken(e) => (
                "E_KEEP",
                format!("{file} would not open again after this edit: {e}"),
                format!("{kept}; send the edit without the line this is about"),
            ),
            Denied::Io(p, e) => ("E_IO", format!("{}: {e}", p.display()), kept.to_string()),
        }
    }
}

/// The file a link stands for.
fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// `.kiln/<file><end>` next to a scene file: what Kiln keeps about it. Makes the folder.
///
/// ```
/// let d = std::env::temp_dir().join(format!("kiln-side-{}", std::process::id()));
/// std::fs::create_dir_all(&d).unwrap();
/// let p = kiln_lang::filetext::beside(&d.join("a.kiln"), ".lock").unwrap();
/// assert!(p.ends_with(".kiln/a.kiln.lock"));
/// std::fs::remove_dir_all(&d).unwrap();
/// ```
pub fn beside(path: &Path, end: &str) -> std::io::Result<PathBuf> {
    let to = real(path);
    let dir = to.parent().unwrap_or(Path::new(".")).join(".kiln");
    std::fs::create_dir_all(&dir)?;
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    Ok(dir.join(format!("{name}{end}")))
}

/// How long [`hold`] waits for another program that does nothing; one that writes gets on.
const WAIT: Duration = Duration::from_secs(5);

/// The scene file for one program at a time, until the result is dropped: a lock in `.kiln/` next to it. Editors know
/// nothing of it, so [`replace`] compares all the same. `Ok(None)`: there is no place for a lock, so nobody is held off.
pub fn hold(path: &Path) -> Result<Option<std::fs::File>, Denied> {
    let Ok(lock) = beside(path, ".lock") else {
        return Ok(None);
    };
    let write = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock);
    // made by another user: reading is enough to hold it
    let Ok(f) = write.or_else(|_| std::fs::File::open(&lock)) else {
        return Ok(None);
    };
    let state = || std::fs::metadata(path).and_then(|m| m.modified()).ok();
    let (start, mut t, mut was) = (Instant::now(), Instant::now(), state());
    loop {
        if start.elapsed() < 6 * WAIT && state() != was {
            (t, was) = (Instant::now(), state());
        }
        match f.try_lock() {
            Ok(()) => break,
            Err(std::fs::TryLockError::WouldBlock) if t.elapsed() < WAIT => {
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(std::fs::TryLockError::WouldBlock) => return Err(Denied::Busy(lock)),
            Err(_) => return Ok(None),
        }
    }
    // what a program left that was stopped while it wrote
    if let (Some(d), Some(n)) = (lock.parent(), real(path).file_name()) {
        let mine = format!("{}.", n.to_string_lossy());
        for e in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.starts_with(&mine) && n.ends_with(".tmp") {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    Ok(Some(f))
}

/// Keep `text`, what the scene file held, in `.kiln/old/`: the place it went to.
pub fn put_by(path: &Path, text: &str) -> Result<PathBuf, Denied> {
    let io = |e| Denied::Io(path.to_path_buf(), e);
    let to = real(path);
    let dir = to.parent().unwrap_or(Path::new(".")).join(".kiln/old");
    std::fs::create_dir_all(&dir).map_err(io)?;
    let stem = to
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    for i in 1.. {
        let p = dir.join(format!("{stem}.{i}.kiln"));
        match std::fs::File::create_new(&p) {
            Ok(mut f) => {
                use std::io::Write;
                f.write_all(text.as_bytes())
                    .and_then(|_| f.sync_all())
                    .map_err(io)?;
                return Ok(p);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io(e)),
        }
    }
    unreachable!("a free number")
}

/// How [`store`] writes.
#[derive(Clone, Copy, Debug, Default)]
pub struct How<'a> {
    /// When lines would be lost: write the whole file and keep the old text in `.kiln/old/`.
    pub anew: bool,
    /// An earlier text of the file: lines that come back are written as they stand there.
    pub was: &'a str,
}

/// What [`store`] did.
#[derive(Clone, Debug, PartialEq)]
pub struct Stored {
    /// What the file holds now.
    pub text: String,
    /// Where the old text went, when the whole file was written anew.
    pub old: Option<PathBuf>,
}

/// Change the scene file from `seen`, what it held when it was read, to the scene that `new` is the printed text of.
///
/// ```
/// use kiln_lang::filetext::{printed, store, How};
/// let p = std::env::temp_dir().join(format!("kiln-store-{}.kiln", std::process::id()));
/// let seen = "kiln 1\n# mine\nscene s\nobj A\n";
/// std::fs::write(&p, seen).unwrap();
/// let new = printed("scene s\nobj A pos=0,0,1", "s").unwrap();
/// let done = store(&p, seen, "s", &new, How::default()).unwrap();
/// assert_eq!((done.text.as_str(), done.old), ("kiln 1\n# mine\nscene s\nobj A pos=0,0,1\n", None));
/// assert_eq!(std::fs::read_to_string(&p).unwrap(), done.text);
/// std::fs::remove_file(&p).unwrap();
/// ```
pub fn store(path: &Path, seen: &str, name: &str, new: &str, how: How) -> Result<Stored, Denied> {
    let old = printed(seen, name).unwrap_or_default();
    let new = plain(new);
    let (text, old) = match patch_as(seen, name, &old, &new, how.was) {
        Ok(t) => (t, None),
        Err(_) if how.anew => {
            opens(&new)?;
            (new, Some(put_by(path, seen)?))
        }
        Err(u) => return Err(Denied::Unkept(u)),
    };
    replace(path, seen, &text)?;
    Ok(Stored { text, old })
}

/// Is `new`, a whole file written anew, one that can be read again?
fn opens(new: &str) -> Result<(), Denied> {
    let first = |e: Vec<crate::Error>| e.first().map_or(String::new(), |e| e.to_string());
    crate::seq::parse_doc(new).map(|_| ()).map_err(|e| Denied::Broken(first(e)))
}

/// The text [`store`] would write, without writing it.
///
/// ```
/// let new = kiln_lang::filetext::printed("scene s\nobj A\nobj B", "s").unwrap();
/// let t = kiln_lang::filetext::changed("# mine\nscene s\nobj A\n", "s", &new, "").unwrap();
/// assert_eq!(t, "# mine\nscene s\nobj A\nobj B\n");
/// ```
pub fn changed(seen: &str, name: &str, new: &str, was: &str) -> Result<String, Unkept> {
    let old = printed(seen, name).unwrap_or_default();
    patch_as(seen, name, &old, &plain(new), was)
}

/// What a command does with the `scene` it made from `seen`, the text of the file `path`: write it there, or to `out`,
/// under the rules of [`store`]. The line to tell when the file was written anew; on an error code, message and hint.
///
/// ```
/// let p = std::env::temp_dir().join(format!("kiln-update-{}.kiln", std::process::id()));
/// let seen = "# mine\nscene s\nobj A\n";
/// std::fs::write(&p, seen).unwrap();
/// let s = kiln_lang::parse("scene s\nobj A\nobj B").unwrap();
/// assert_eq!(kiln_lang::filetext::update(&p, seen, &s, &p, false).unwrap(), None);
/// assert_eq!(std::fs::read_to_string(&p).unwrap(), "# mine\nscene s\nobj A\nobj B\n");
/// std::fs::remove_file(&p).unwrap();
/// ```
pub fn update(
    path: &Path,
    seen: &str,
    scene: &kiln_ir::Scene,
    out: &Path,
    anew: bool,
) -> Result<Option<String>, (&'static str, String, String)> {
    let new = crate::seq::with_scene(seen, scene);
    let file = |p: &Path| {
        p.file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned()
    };
    let done = hold(out).and_then(|_held| {
        if real(out) == real(path) {
            return store(path, seen, &scene.name, &new, How { anew, was: "" });
        }
        let was = settled(out, "")?.unwrap_or_default();
        let (old, new) = (printed(seen, &scene.name).unwrap_or_default(), plain(&new));
        let text = match patch(seen, &scene.name, &old, &new) {
            Ok(t) => t,
            Err(_) if anew => {
                opens(&new)?;
                new
            }
            Err(u) => return Err(Denied::Unkept(u)),
        };
        replace(out, &was, &text)?;
        Ok(Stored { text, old: None })
    });
    let done = done.map_err(|d| {
        let (code, msg, mut hint) = d.says(&file(path));
        if let Denied::Unkept(_) = d {
            hint += ". Or --rewrite: the whole file is written anew without its comments, the old one stays in .kiln/old/";
        }
        (code, msg, hint)
    })?;
    let to = done.old.map(|o| file(&o));
    Ok(to.map(|o| {
        format!(
            "{} was written anew, without its comments; the old text is .kiln/old/{o}",
            file(path)
        )
    }))
}

/// A file that is being written is not read halfway: text that is empty, cut off or much shorter than `known` (what it
/// held before) is taken only when it has not changed for a while. `Ok(None)`: there is no file.
///
/// ```
/// use kiln_lang::filetext::settled;
/// let p = std::env::temp_dir().join(format!("kiln-settled-{}", std::process::id()));
/// assert_eq!(settled(&p, "").unwrap(), None);
/// std::fs::write(&p, "obj A\nobj B\n").unwrap();
/// assert_eq!(settled(&p, "obj A\n").unwrap().as_deref(), Some("obj A\nobj B\n"));
/// std::fs::remove_file(&p).unwrap();
/// ```
pub fn settled(path: &Path, known: &str) -> Result<Option<String>, Denied> {
    const STILL: Duration = Duration::from_millis(1500);
    let read = || match look(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        // cut within a letter
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => Ok(Some(NO_TEXT.into())),
        Err(e) => Err(Denied::Io(path.to_path_buf(), e)),
    };
    const NO_TEXT: &str = "\0";
    let count = |t: &str| t.lines().filter(|l| !l.trim().is_empty()).count();
    let odd = |t: &Option<String>| {
        t.as_ref().is_some_and(|t| {
            let cut = known.ends_with('\n') && !t.ends_with('\n');
            cut || t == NO_TEXT
                || count(t) == 0
                || known.starts_with(t.as_str())
                || 2 * count(t) <= count(known)
        })
    };
    let mut t = read()?;
    let start = Instant::now();
    let mut since = start;
    while t.as_deref() != Some(known) && t.is_some() {
        std::thread::sleep(Duration::from_millis(30));
        let now = read()?;
        if now != t {
            (t, since) = (now, Instant::now());
        } else {
            let age = std::fs::metadata(path).and_then(|m| m.modified());
            let age = age.ok().and_then(|m| m.elapsed().ok()).unwrap_or_default();
            if !odd(&t) || age.max(since.elapsed()) >= STILL {
                break;
            }
        }
        if start.elapsed() > WAIT {
            return Err(Denied::Changing);
        }
    }
    if t.as_deref() == Some(NO_TEXT) {
        let e = std::fs::read_to_string(path).err();
        let e = e.unwrap_or(std::io::ErrorKind::InvalidData.into());
        return Err(Denied::Io(path.to_path_buf(), e));
    }
    if let Some(x) = &t {
        let end = known.get(x.len()..).unwrap_or("");
        let cut = known.starts_with(x.as_str())
            && !x.ends_with('\n')
            && !end.trim_start_matches('\r').starts_with('\n');
        if !known.is_empty() && x != known && (count(x) == 0 || cut) {
            return Err(Denied::Half(x.lines().count()));
        }
    }
    Ok(t)
}

/// Read a file; one that is missing for a moment, because an editor renames it, is waited for.
fn look(to: &Path) -> std::io::Result<String> {
    let mut t = std::fs::read_to_string(to);
    for _ in 0..10 {
        if !matches!(&t, Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
        t = std::fs::read_to_string(to);
    }
    t
}

/// What came of [`swap`].
#[cfg_attr(not(any(target_vendor = "apple", target_os = "linux", target_os = "android", windows)), allow(dead_code))]
#[derive(PartialEq)]
enum Swap {
    Done,
    /// One of the files is not there.
    Gone,
    /// This system or disk cannot.
    Not,
}

/// Swap two names in one step.
#[cfg(unix)]
fn swap(a: &Path, b: &Path) -> Swap {
    #[cfg(any(target_vendor = "apple", target_os = "linux", target_os = "android"))]
    {
        use rustix::fs::{renameat_with, RenameFlags, CWD};
        match renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE) {
            Ok(()) => Swap::Done,
            Err(rustix::io::Errno::NOENT) => Swap::Gone,
            Err(_) => Swap::Not,
        }
    }
    #[cfg(not(any(target_vendor = "apple", target_os = "linux", target_os = "android")))]
    Swap::Not
}
/// Windows has no such step: the old `b` goes aside, `a` gets its name if nobody took it meanwhile, and the old one is
/// called `a`. For a moment nothing is called `b`; [`look`] waits for it. Who writes into `b` just now is waited for.
#[cfg(windows)]
fn swap(a: &Path, b: &Path) -> Swap {
    use std::os::windows::fs::OpenOptionsExt;
    // FILE_SHARE_READ and FILE_SHARE_DELETE: as long as it is open, nobody else writes into it
    const NO_WRITER: u32 = 1 | 4;
    let out = a.with_extension("out");
    let aside = || {
        let held = std::fs::OpenOptions::new().read(true).share_mode(NO_WRITER).open(b)?;
        std::fs::rename(b, &out).map(|_| held)
    };
    for _ in 0..40 {
        match aside() {
            Ok(_held) => {
                if !matches!(bring(a, b), Ok(true)) {
                    // a newer one stays; without one the old goes back
                    let _ = bring(&out, b);
                    let _ = std::fs::remove_file(&out);
                    return Swap::Gone;
                }
                return if std::fs::rename(&out, a).is_ok() { Swap::Done } else { Swap::Not };
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Swap::Gone,
            Err(_) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    Swap::Not
}
#[cfg(not(any(unix, windows)))]
fn swap(_: &Path, _: &Path) -> Swap {
    Swap::Not
}

/// Give `from` the name `to` as well, or instead, when nothing has it; `Ok(false)`: somebody wrote a file there meanwhile.
fn bring(from: &Path, to: &Path) -> std::io::Result<bool> {
    match std::fs::hard_link(from, to) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(_) if to.exists() => Ok(false),
        // a disk without links
        Err(_) => std::fs::rename(from, to).map(|_| true),
    }
}

/// Write `new` over `path` if it still holds `seen` or is gone. The file a link stands for is replaced, in one step,
/// and keeps its mode.
///
/// ```
/// use kiln_lang::filetext::{replace, Denied};
/// let p = std::env::temp_dir().join(format!("kiln-replace-{}", std::process::id()));
/// std::fs::write(&p, "a").unwrap();
/// replace(&p, "a", "b").unwrap();
/// assert!(matches!(replace(&p, "a", "c"), Err(Denied::Changed)));
/// assert_eq!(std::fs::read_to_string(&p).unwrap(), "b");
/// std::fs::remove_file(&p).unwrap();
/// ```
pub fn replace(path: &Path, seen: &str, new: &str) -> Result<(), Denied> {
    let to = real(path);
    let io = |e: std::io::Error| match e.kind() {
        // Windows refuses to open a folder as if it were protected
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem if !to.is_dir() => {
            Denied::ReadOnly(to.clone())
        }
        _ => Denied::Io(to.clone(), e),
    };
    let mut gone = false;
    match look(&to) {
        Ok(t) if t == seen => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => gone = true,
        Err(e) => return Err(io(e)),
        _ => return Err(Denied::Changed),
    }
    // may it be written at all? The mode does not say it: owner, access lists
    if !gone {
        let f = std::fs::OpenOptions::new().write(true).open(&to);
        f.map_err(io)?;
    }
    let mode = std::fs::metadata(&to).map(|m| m.permissions()).ok();
    let name = to.file_name().unwrap_or_default().to_string_lossy();
    let end = format!(".{}.tmp", std::process::id());
    let tmp = beside(&to, &end).unwrap_or_else(|_| to.with_file_name(format!(".{name}{end}")));
    let put = || {
        std::fs::write(&tmp, new)?;
        if let Some(m) = mode {
            std::fs::set_permissions(&tmp, m)?;
        }
        if gone {
            return bring(&tmp, &to);
        }
        // an editor may have been quicker: look once more, as late as possible
        if std::fs::read_to_string(&to).ok().as_deref() != Some(seen) {
            return Ok(false);
        }
        match swap(&tmp, &to) {
            Swap::Done => {}
            // an editor that moves the old file away and writes a new one is at it: that one is not written over
            Swap::Gone => return bring(&tmp, &to),
            Swap::Not if std::fs::read_to_string(&to).ok().as_deref() != Some(seen) => return Ok(false),
            Swap::Not => return std::fs::rename(&tmp, &to).map(|_| true),
        }
        // what came out is what was replaced: if it is not what was read, it goes back
        let mut out = std::fs::read_to_string(&tmp)?;
        if out == seen {
            return Ok(true);
        }
        for _ in 0..20 {
            match swap(&tmp, &to) {
                Swap::Done => {}
                // moved away just now: what came out is put there, unless a newer one is
                Swap::Gone => {
                    bring(&tmp, &to)?;
                    break;
                }
                Swap::Not => break,
            }
            let was = std::mem::replace(&mut out, std::fs::read_to_string(&tmp)?);
            // ours came out again; or a still later text of the editor, which goes back in its turn
            if out == new || out == was {
                break;
            }
        }
        Ok(false)
    };
    let done = put();
    let _ = std::fs::remove_file(&tmp);
    match done {
        Ok(true) => Ok(()),
        Ok(false) => Err(Denied::Changed),
        Err(e) => Err(io(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(file: &str, new: &str) -> Result<String, Unkept> {
        let p = |t: &str| printed(t, "s").unwrap();
        patch(file, "s", &p(file), &p(new))
    }

    /// An editor that moves the file away, writes a new one and drops the old: at every moment of it our text goes in
    /// whole or not at all, and never over the new one.
    #[test]
    fn the_head_of_a_line_says_what_it_is_about() {
        let all = "obj A|obj A mesh=b pos=1,2,3|obj A = b|obj A , b|obj \"A B\" mesh=c|obj|obj #x|obj A#x y|obj A # x|  obj  A\tpos=1
track c A.pos linear 0:0,0,0|track c \"A b\".pos linear 0:1|track c A.pos|track c|track c, d A.pos|track c A.pos = 1|mesh b cube|mat m base=1,0,0";
        for l in all.split(['|', '\n']) {
            let of = |l: &str| (key(&tokens(l)), tokens(l).get(1).map(|t| t.text.clone()));
            assert_eq!(of(head(l)), of(l), "{l}");
        }
        assert_eq!(head("track c A.pos linear 0:0,0,0 5:1,1,1"), "track c A.pos");
    }

    #[test]
    fn a_file_that_is_moved_away_is_not_written_over() {
        let d = std::env::temp_dir().join(format!("kiln-moved-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let (a, b) = (d.join("a"), d.join("b"));
        std::fs::write(&a, "ours").unwrap();
        assert!(swap(&a, &b) != Swap::Done, "nothing to swap with");
        assert!(bring(&a, &b).unwrap());
        std::fs::write(&b, "theirs").unwrap();
        assert!(!bring(&a, &b).unwrap());
        assert_eq!(std::fs::read_to_string(&b).unwrap(), "theirs");

        let f = d.join("s.kiln");
        for i in 0..300 {
            std::fs::write(&f, "old").unwrap();
            let by_hand = format!("by hand {i}");
            let (g, h) = (f.clone(), by_hand.clone());
            let editor = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_micros(i * 3));
                let old = g.with_extension("old");
                // on Windows the name is free for a moment: an editor says so, and its user saves once more. The one it
                // has just moved away may be taken from there: what is saved stays all the same
                let done = |r: std::io::Result<()>| if cfg!(windows) { r.is_ok() } else { r.map(|_| true).unwrap() };
                while !done(std::fs::rename(&g, &old)) {}
                while !done(std::fs::write(&g, &h)) {}
                done(std::fs::remove_file(&old));
            });
            let _ = replace(&f, "old", "new");
            editor.join().unwrap();
            assert_eq!(std::fs::read_to_string(&f).unwrap(), by_hand);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The two walls by themselves, whatever writes the text.
    #[test]
    fn the_walls_see_what_is_missing() {
        let file =
            "# top\nscene s\nmat   A base=#ff6600\t# brand\n  # note\nobj B # it\nobj C # that\n";
        let new = "scene s\nmat A base=#ff6600\nobj B pos=1,0,0\n";
        let (o, n) = (printed(file, "s").unwrap(), printed(new, "s").unwrap());
        let (f, o, n) = (pieces(file), fold(&o), fold(&n));
        let (o, n): (Vec<&str>, Vec<&str>) = (o.lines().collect(), n.lines().collect());
        let good =
            "# top\nscene s\nmat   A base=#ff6600\t# brand\n  # note\nobj B pos=1,0,0 # it\n";
        assert!(lost(&f, good, &o, &n).is_none());
        assert!(fits(good, "s", &Same::new(&n)).is_none());
        for (a, b) in [
            ("# top\n", ""),
            ("  # note\n", "# note\n"),
            ("\t# brand", ""),
            ("mat   A", "mat A"),
            ("#ff6600", "1,0.13286832,0"),
            (" # it", ""),
            (" # it", " # is"),
        ] {
            assert!(lost(&f, &good.replacen(a, b, 1), &o, &n).is_some(), "{a}");
        }
        for (a, b) in [("pos=1", "pos=2"), ("obj B", "obj D"), ("mat ", "# mat ")] {
            let t = good.replacen(a, b, 1);
            assert!(fits(&t, "s", &Same::new(&n)).is_some(), "{a}");
        }
    }

    /// The first camera films: when the order means something, lines move, each with the comments right above it.
    #[test]
    fn lines_that_move_take_their_comments() {
        let file = "scene s\n# wide\n# shot\ncam W pos=0,-9,1 # w\nobj A\n# close\ncam C pos=0,-2,1\n# end\n";
        let new = "scene s\ncam C pos=0,-2,1\ncam W pos=0,-8,1\nobj A\n";
        assert_eq!(
            change(file, new).unwrap(),
            "scene s\n# close\ncam C pos=0,-2,1\nobj A\n# wide\n# shot\ncam W pos=0,-8,1 # w\n# end\n"
        );
    }

    /// An object that only its smoke line makes comes in where that line stands: asked for later, it gets a line there,
    /// and no line of the file moves or changes.
    #[test]
    fn an_object_without_a_line_gets_one_where_it_belongs() {
        let file = "scene s\n# hot\nsmoke Fire  fire=1 # f\nparticles Sparks pos=0,0,0.3 rate=14\nmat A rough=0.7";
        let old = printed(file, "s").unwrap();
        let new = printed(&old.replacen("obj Fire\n", "", 1), "s").unwrap();
        assert_ne!(old, new);
        let got = patch(file, "s", &old, &new).unwrap();
        assert_eq!(got, file.replacen("rate=14\n", "rate=14\nobj Fire\n", 1));
        assert_eq!(printed(&got, "s").unwrap(), new);
        // in order already: no line more than asked for
        let more = old.replacen("rough=0.7", "rough=0.6", 1);
        assert_eq!(patch(file, "s", &old, &more).unwrap(), file.replacen("0.7", "0.6", 1));
    }

    /// What cannot be kept is refused, with the line and what to write instead.
    #[test]
    fn a_line_that_cannot_be_kept_is_named() {
        // as if this version read the file otherwise than the one that printed it
        let file = "# mine\nscene s\nobj A pos=0,0,1 # high\n";
        let old = printed("scene s\nobj B", "s").unwrap();
        let new = printed("scene s\nobj B pos=1,0,0", "s").unwrap();
        let e = patch(file, "s", &old, &new).unwrap_err();
        assert_eq!((e.no, e.line.as_str()), (3, "obj A pos=0,0,1 # high"));
        let (code, msg, hint) = Denied::Unkept(e).says("a.kiln");
        assert_eq!(code, "E_KEEP");
        assert!(
            msg.starts_with("a.kiln:3: ") && hint.starts_with("nothing was changed; "),
            "{msg}; {hint}"
        );

        let p = std::env::temp_dir()
            .join(format!("kiln-anew-{}", std::process::id()))
            .join("a.kiln");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, file).unwrap();
        // the file as it was goes to .kiln/old first
        for i in 1..3 {
            let to = put_by(&p, file).unwrap();
            assert!(to.ends_with(format!(".kiln/old/a.{i}.kiln")), "{to:?}");
            assert_eq!(std::fs::read_to_string(to).unwrap(), file);
        }
        std::fs::remove_dir_all(p.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_file_that_is_half_written_is_waited_for() {
        let p = std::env::temp_dir().join(format!("kiln-half-{}", std::process::id()));
        let whole = "scene s\nobj A\nobj B pos=0,0,1\nobj C\n";
        let more = format!("{whole}obj D\n");
        // cut off, then empty, then the rest comes
        std::fs::write(&p, "scene s\nobj A\nobj B po").unwrap();
        let (q, m) = (p.clone(), more.clone());
        let slow = std::thread::spawn(move || {
            for t in ["", &m[..30], &m] {
                std::thread::sleep(Duration::from_millis(300));
                std::fs::write(&q, t).unwrap();
            }
        });
        assert_eq!(settled(&p, whole).unwrap(), Some(more));
        slow.join().unwrap();
        // nothing more comes: never taken as the scene
        for (t, n) in [("", 0), ("scene s\nobj A\nobj B po", 3)] {
            std::fs::write(&p, t).unwrap();
            assert!(
                matches!(settled(&p, whole), Err(Denied::Half(x)) if x == n),
                "{t}"
            );
        }
        // lines that somebody took out are out
        std::fs::write(&p, "scene s\nobj A\n").unwrap();
        assert_eq!(
            settled(&p, whole).unwrap().as_deref(),
            Some("scene s\nobj A\n")
        );
        std::fs::remove_file(&p).unwrap();
    }
}

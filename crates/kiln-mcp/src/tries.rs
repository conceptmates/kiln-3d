//! Several versions of the scene side by side: `try` lines in an edit are rendered small and numbered on one sheet, and change
//! nothing; `use 3` then makes the third one the scene.
//!
//! ```text
//! try night: world color=0.01,0.02,0.05; light Sun strength=0.2 temp=9000
//! try dusk: light Sun strength=2 temp=2500 rot=80,0,40
//! try cams of=Rabbit
//! ```
//!
//! `use all out=crate_*.glb game base` writes them as files instead, and the scene stays as it is. `use scene out=crate.glb game`
//! writes the scene itself.
use crate::out::ToolError;
use crate::project::Project;
use crate::text::{key, kv, quote, statements, tokens, unquote, Key};
use kiln_ir::{Id, ObjKind, Scene};
use std::collections::HashSet;
use std::sync::Arc;

/// Versions on one sheet.
pub const MOST: usize = 24;
/// From so many on their pictures are small, and what they all say is said once.
pub const MANY: usize = 10;
/// Ways to film a thing (`try cams`).
const SHOTS: usize = 9;

/// The versions of the last sheet, and what was taken of them.
#[derive(Clone, Debug, Default)]
pub struct Tries {
    pub all: Vec<Version>,
    /// The scene they were made from.
    base: Arc<str>,
    /// Which version each revision since then holds.
    trail: Vec<(u64, Option<Used>)>,
}

/// A version that was taken.
#[derive(Clone, Debug, PartialEq)]
pub struct Used {
    /// Its number, from 1.
    pub n: usize,
    /// The scene from before the first `use`: another version starts from here.
    pub before: Arc<str>,
    /// The edits made on top of it, oldest first.
    pub own: Vec<String>,
}

/// An edit as it is done again on another version: `rewrite` was for the file as it stood then.
pub(crate) fn lasting(src: &str) -> String {
    let l = src.trim().lines().filter(|l| l.trim() != "rewrite");
    l.collect::<Vec<_>>().join("\n")
}

/// The same scene, whatever its revision.
pub fn same(a: &str, b: &str) -> bool {
    crate::project::body(a) == crate::project::body(b)
}

impl Tries {
    pub fn new(all: Vec<Version>, rev: u64, base: Arc<str>) -> Tries {
        Tries { all, base, trail: vec![(rev, None)] }
    }

    /// The version in this revision; the inner `None`: none of them. The outer one: nothing is known of that revision.
    pub fn at(&self, rev: u64) -> Option<&Option<Used>> {
        self.trail.iter().rev().find(|t| t.0 == rev).map(|t| &t.1)
    }

    /// The version taken last, for a revision that did not come from an edit.
    pub fn last(&self) -> Option<&Used> {
        self.trail.last().and_then(|t| t.1.as_ref())
    }

    /// Is this the scene the sheet was made from?
    pub fn is_base(&self, text: &str) -> bool {
        same(&self.base, text)
    }

    /// An edit made revision `now` of `was`.
    ///
    /// ```
    /// use kiln_mcp::tries::*;
    /// let mut t = Tries::new(vec![Version::default(); 2], 4, "".into());
    /// t.set(5, Some(Used { n: 1, before: "".into(), own: vec![] }));
    /// t.edited(5, 6, "obj A mesh=m");
    /// assert_eq!(t.at(6).unwrap().as_ref().unwrap().own, ["obj A mesh=m"]);
    /// t.edited(6, 7, "undo");
    /// assert_eq!(t.at(7), t.at(5));
    /// t.edited(7, 8, "undo 3");
    /// assert_eq!((t.at(8), t.at(9)), (Some(&None), None));
    /// ```
    pub fn edited(&mut self, was: u64, now: u64, src: &str) {
        let first = tokens(src.trim_start());
        let mut u = if first.first().is_some_and(|t| crate::text::keyword(&t.text) == "undo") {
            let n = first.get(1).and_then(|t| t.text.parse().ok()).unwrap_or(1);
            self.at(was.saturating_sub(n)).cloned()
        } else {
            let mut u = self.at(was).cloned();
            if let Some(Some(u)) = &mut u {
                u.own.push(lasting(src));
            }
            u
        };
        if let Some(u) = u.take().filter(|_| was != now) {
            self.set(now, u);
        }
    }

    /// For the next call from a shell, which is another process ([`Tries::read`]).
    pub(crate) fn json(&self) -> serde_json::Value {
        let all: Vec<_> = self.all.iter().map(|v| [&v.name, &v.lines]).collect();
        let used = |u: &Used| serde_json::json!({"n": u.n, "before": &*u.before, "own": u.own});
        let trail: Vec<_> = self.trail.iter().map(|(r, u)| (r, u.as_ref().map(used))).collect();
        serde_json::json!({"all": all, "base": &*self.base, "trail": trail})
    }

    pub(crate) fn read(v: &serde_json::Value) -> Option<Tries> {
        let text = |v: &serde_json::Value| v.as_str().map(String::from);
        let used = |u: &serde_json::Value| {
            Some(Used {
                n: u["n"].as_u64()? as usize,
                before: u["before"].as_str()?.into(),
                own: u["own"].as_array()?.iter().map(text).collect::<Option<_>>()?,
            })
        };
        let version = |v: &serde_json::Value| Some(Version { name: text(&v[0])?, lines: text(&v[1])? });
        Some(Tries {
            all: v["all"].as_array()?.iter().map(version).collect::<Option<_>>()?,
            base: v["base"].as_str()?.into(),
            trail: v["trail"].as_array()?.iter().map(|t| Some((t[0].as_u64()?, used(&t[1])))).collect::<Option<_>>()?,
        })
    }

    pub fn set(&mut self, rev: u64, u: Option<Used>) {
        if self.trail.len() >= crate::project::KEEP {
            self.trail.remove(0);
        }
        self.trail.push((rev, u));
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Version {
    pub name: String,
    /// Its edit lines.
    pub lines: String,
}

/// What an edit asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum Ask {
    /// A sheet, and then files of them.
    Show(Vec<Version>, Option<Files>),
    /// The number from 1, and the lines after it.
    Take(usize, String),
    Write(Files),
}

/// Versions as files: `use all out=crate_*.glb game base`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Files {
    /// Their numbers from 1, 0 = the scene itself; none: all of them.
    pub which: Vec<usize>,
    /// `*` stands for the name of a version, or its number when it has none.
    pub out: String,
    /// The other words of the line.
    pub words: Vec<String>,
}

/// `4`, `#4`, `1,4..6`.
fn numbers(w: &str) -> Option<Vec<usize>> {
    let one = |w: &str| w.trim_start_matches('#').parse::<usize>().ok();
    let mut all = vec![];
    for p in w.split(',').filter(|p| !p.is_empty()) {
        match p.split_once("..") {
            Some((a, b)) => all.extend(one(a)?..=one(b)?.min(MOST)),
            None => all.push(one(p)?),
        }
    }
    (!all.is_empty()).then_some(all)
}

impl Files {
    /// From a `use` line; `None` when it names no file, because then it takes a version.
    fn read(l: &str) -> Option<Files> {
        let (mut f, mut named) = (Files::default(), false);
        for t in tokens(l).iter().skip(1) {
            match kv(&t.text) {
                Some(("out", v)) => {
                    f.out = unquote(v);
                    named = true;
                }
                Some((k, v)) => f.words.push(format!("{k}={}", unquote(v))),
                None if t.text == "all" => {}
                None if t.text == "scene" => f.which.push(0),
                None => match numbers(&t.text) {
                    Some(n) => f.which.extend(n),
                    None => f.words.push(unquote(&t.text)),
                },
            }
        }
        let mut seen = HashSet::new();
        f.which.retain(|n| seen.insert(*n));
        if f.which.len() != 1 && !f.out.is_empty() && !f.out.contains('*') {
            let dot = f.out.rfind('.').filter(|d| !f.out[*d..].contains(['/', '\\'])).unwrap_or(f.out.len());
            f.out.insert_str(dot, "_*");
        }
        named.then_some(f)
    }

    /// Number and file of each of them. No two get the same file, nor names that only capitals tell apart.
    ///
    /// ```
    /// use kiln_mcp::tries::{Files, Version};
    /// let v = |n: &str| Version { name: n.into(), lines: "undo".into() };
    /// let files = |which: &[usize], out: &str, all: &[Version]| {
    ///     let f = Files { which: which.to_vec(), out: out.into(), words: vec![] };
    ///     f.paths(all).map(|p| p.into_iter().map(|p| p.1).collect::<Vec<_>>().join(" "))
    /// };
    /// let all = ["red oak", "", "Ash", "ash", "../x"].map(v);
    /// assert_eq!(files(&[], "a/c_*.glb", &all).unwrap(), "a/c_red_oak.glb a/c_2.glb a/c_Ash_3.glb a/c_ash_4.glb a/c_.._x.glb");
    /// assert_eq!(files(&[3], "c.glb", &all).unwrap(), "c.glb");
    /// assert_eq!(files(&[3, 1], "*.glb", &all).unwrap(), "Ash.glb red_oak.glb");
    /// assert!(files(&[6], "*.glb", &all).unwrap_err().contains("1 to 5"));
    /// assert!(files(&[], "*.glb", &["a", "a", "a_2"].map(v)).unwrap_err().contains("a_2.glb"));
    /// ```
    pub fn paths(&self, all: &[Version]) -> Result<Vec<(usize, String)>, String> {
        let which = if self.which.is_empty() { (1..=all.len()).collect() } else { self.which.clone() };
        if let Some(n) = which.iter().find(|n| **n > all.len()) {
            return Err(format!("no version {n}; the last sheet has 1 to {}", all.len()));
        }
        let word = |n: &usize| -> String {
            let ok = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.');
            called(all, *n).trim().chars().map(|c| if ok(c) { c } else { '_' }).collect()
        };
        let mut names: Vec<String> = which.iter().map(word).collect();
        let low: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
        for (i, n) in which.iter().enumerate() {
            if low.iter().filter(|l| **l == low[i]).count() > 1 {
                names[i] += &format!("_{n}");
            }
        }
        let mut seen = HashSet::new();
        let files: Vec<(usize, String)> = which.into_iter().zip(names).map(|(n, w)| (n, self.out.replace('*', &w))).collect();
        match files.iter().find(|f| !seen.insert(f.1.to_lowercase())) {
            Some(f) => Err(format!("two versions would be {}: give them other names", f.1)),
            None => Ok(files),
        }
    }
}

/// What version `n` is called: its number when it has no name.
pub fn called(all: &[Version], n: usize) -> String {
    match n.checked_sub(1) {
        None => "scene".into(),
        Some(i) if all[i].name.trim().is_empty() => n.to_string(),
        Some(i) => all[i].name.clone(),
    }
}

/// What versions say, each line once: `rows` are the number and the words of each, 0 = the scene itself.
///
/// ```
/// let row = |n: usize, t: &str| (n, t.to_string());
/// let all = [row(1, "a"), row(2, "a"), row(3, "a"), row(4, "b"), row(5, "a"), row(6, "")];
/// assert_eq!(kiln_mcp::tries::once(&all), "\n1..3 5: a\n4: b");
/// assert_eq!(kiln_mcp::tries::once(&[row(0, "a"), row(1, "b")]), "\nscene: a\n1: b");
/// assert_eq!(kiln_mcp::tries::once(&[row(0, "a")]), "\na");
/// ```
pub fn once(rows: &[(usize, String)]) -> String {
    let mut said: Vec<(&str, Vec<[usize; 2]>)> = vec![];
    for (n, t) in rows.iter().filter(|r| !r.1.is_empty()) {
        match said.iter_mut().find(|s| s.0 == t) {
            None => said.push((t, vec![[*n; 2]])),
            Some((_, of)) => match of.last_mut().filter(|l| l[1] + 1 == *n) {
                Some(l) => l[1] = *n,
                None => of.push([*n; 2]),
            },
        }
    }
    if let [(t, of)] = &said[..] {
        if of[..] == [[0, 0]] {
            return format!("\n{t}");
        }
    }
    let span = |s: &[usize; 2]| match s {
        [0, 0] => "scene".to_string(),
        [a, b] if a == b => a.to_string(),
        [a, b] => format!("{a}..{b}"),
    };
    said.iter().map(|(t, of)| format!("\n{}: {t}", of.iter().map(span).collect::<Vec<_>>().join(" "))).collect()
}

fn err(m: impl Into<String>, no: usize) -> ToolError {
    ToolError::new("E_TRY", m, "try night: world color=0.01,0.02,0.05; light Sun strength=0.2; then use 1").at(no, 1)
}

/// The versions in an edit. Each begins with `try`, with or without a name; lines before the first belong to all of them.
///
/// ```
/// use kiln_mcp::tries::{parse, Ask};
/// let s = kiln_lang::parse("kiln 1\nscene s\ncam Hero\n").unwrap();
/// let show = |t: &str| match parse(t, &s) { Ok(Some(Ask::Show(v, None))) => v, r => panic!("{r:?}") };
/// let v = show("mat M rough=1\ntry night: world color=0,0,0.1\nlight Sun strength=1\ntry light Sun strength=9");
/// assert_eq!((v.len(), v[0].name.as_str(), v[1].name.as_str()), (2, "night", ""));
/// assert_eq!(v[0].lines, "mat M rough=1\nworld color=0,0,0.1\nlight Sun strength=1");
/// assert_eq!(show("try warm light\nlight Sun temp=3000")[0].name, "warm light");
/// let v = show("try cams of=Rabbit n=4");
/// assert!(v.len() == 4 && v.iter().all(|v| v.lines.starts_with("cam Hero shot=") && v.lines.contains(" of=Rabbit")));
/// assert_eq!(parse("use 3; obj A pos=0,0,1", &s).unwrap(), Some(Ask::Take(3, "obj A pos=0,0,1".into())));
/// assert_eq!(parse("obj A pos=0,0,1", &s).unwrap(), None);
/// // a word that is a statement too is a name when a line follows it
/// let v = show("try light: light Sun strength=9; world color=1,0,0\ntry mat red: mat M base=1,0,0");
/// assert_eq!((v[0].name.as_str(), v[0].lines.as_str()), ("light", "light Sun strength=9\nworld color=1,0,0"));
/// assert_eq!((v[1].name.as_str(), v[1].lines.as_str()), ("mat red", "mat M base=1,0,0"));
/// assert!(parse("try k=2: light Sun strength=9; world color=1,0,0", &s).is_err());
/// assert!(parse("use night", &s).is_err() && parse("try cams", &s).is_err());
/// // as files: alone, or after the versions
/// let Ok(Some(Ask::Write(f))) = parse("use 1,4..6 out=crate.glb game base keep=\"door:Part Door\"", &s) else { panic!() };
/// assert_eq!((f.which, f.out.as_str(), f.words.join("|").as_str()), (vec![1, 4, 5, 6], "crate_*.glb", "game|base|keep=door:Part Door"));
/// let Ok(Some(Ask::Write(f))) = parse("use scene out=yard.glb game cell=32", &s) else { panic!() };
/// assert_eq!((f.which, f.out.as_str(), f.words.join("|").as_str()), (vec![0], "yard.glb", "game|cell=32"));
/// let t = "try a: light Sun strength=9\ntry b: light Sun strength=1\nuse all out=v/*.glb";
/// let Ok(Some(Ask::Show(v, Some(f)))) = parse(t, &s) else { panic!() };
/// assert_eq!((v.len(), v[1].lines.as_str(), f.which.len(), f.out.as_str()), (2, "light Sun strength=1", 0, "v/*.glb"));
/// assert!(parse(&format!("{t}\nobj A pos=0,0,1"), &s).is_err() && parse("use all", &s).is_err());
/// assert!(parse("use 3; use all out=*.glb", &s).is_err());
/// ```
pub fn parse(src: &str, s: &Scene) -> Result<Option<Ask>, ToolError> {
    let st = statements(src);
    let head = |t: &str| t.split_whitespace().next().unwrap_or("").to_lowercase();
    let join = |l: &[String]| l.iter().map(|l| kiln_lang::code::unfold(l)).collect::<Vec<_>>().join("\n");
    // `use .. out=` writes files; nothing comes after it
    let files = st.iter().enumerate().find_map(|(i, l)| Some((i, l.0, Files::read(&l.1).filter(|_| head(&l.1) == "use")?)));
    if let Some((_, no, _)) = files.as_ref().filter(|f| f.0 + 1 != st.len()) {
        return Err(err("use .. out= is the last line of an edit", *no));
    }
    let (mut st, files) = (st, files.map(|f| f.2));
    if files.is_some() {
        st.pop();
    }
    if let (true, Some(f)) = (st.is_empty(), &files) {
        return Ok(Some(Ask::Write(f.clone())));
    }
    if let Some((no, first)) = st.first().filter(|l| head(&l.1) == "use") {
        if files.is_some() {
            return Err(err("use .. out= stands alone or after try lines: take a version in an edit of its own", *no));
        }
        let n = first.split_whitespace().nth(1).and_then(|n| n.trim_start_matches('#').parse().ok());
        let n = n.ok_or_else(|| err("use takes the number of a version, e.g. use 3; use all out=crate_*.glb writes them as files", *no))?;
        let rest: Vec<String> = st[1..].iter().map(|l| l.1.clone()).collect();
        return Ok(Some(Ask::Take(n, join(&rest))));
    }
    if !st.iter().any(|l| head(&l.1) == "try") {
        return match files {
            Some(_) => Err(err("use .. out= writes versions: put try lines before it, and nothing else", 1)),
            None => Ok(None),
        };
    }
    let (mut all, mut out) = (vec![], vec![]);
    let mut open: Option<(String, Vec<String>)> = None;
    let close = |o: Option<(String, Vec<String>)>, all: &[String]| o.map(|(name, l)| Version { name, lines: join(&[all, &l].concat()) });
    for (no, l) in st {
        if head(&l) != "try" {
            match &mut open {
                Some(v) => v.1.push(l),
                None => all.push(l),
            }
            continue;
        }
        out.extend(close(open.take(), &all));
        let l = l.trim()[3..].trim();
        if matches!(head(l).as_str(), "cams" | "cameras") {
            out.extend(cams(l, s).map_err(|m| err(m, no))?.into_iter().map(|v| Version { lines: join(&[&all[..], &[v.lines]].concat()), ..v }));
            continue;
        }
        let (name, line) = match l.split_once(':') {
            Some((n, r)) if !n.contains(['=', '"']) && (known(&head(r)) || !known(&head(n))) => (n.trim(), r.trim()),
            _ if l.split_whitespace().count() > 1 && known(&head(l)) => ("", l),
            _ => (l, ""),
        };
        if name.contains('=') {
            return Err(err(format!("'{name}' is neither a name nor a line: write try <name>: <lines>"), no));
        }
        let line = Some(line.to_string()).filter(|l| !l.is_empty());
        open = Some((name.to_string(), line.into_iter().collect()));
    }
    out.extend(close(open, &all));
    if out.len() > MOST {
        return Err(err(format!("{} versions; one sheet has room for {MOST}", out.len()), 1));
    }
    if let Some(i) = out.iter().position(|v| v.lines.is_empty()) {
        return Err(err(format!("version {} changes nothing: write its lines after it", i + 1), 1));
    }
    Ok(Some(Ask::Show(out, files)))
}

/// The lines of a version and the edits after them, as one edit.
pub fn joined(lines: &str, own: &[String]) -> String {
    [&[lines.to_string()], own].concat().into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
}

/// The edits made on version `old` that also work on version `new`, and those that do not: they fail there, or they would make
/// anew what they only changed on the old one (`obj Hat pos=0,0,4` without the Hat is an empty).
pub(crate) fn fitting(pr: &mut Project, old: &str, new: &str, own: Vec<String>) -> (Vec<String>, Vec<String>) {
    let mut names = |lines: &str, own: &[String]| -> Option<HashSet<Key>> {
        let src = joined(lines, own);
        let s = if src.is_empty() { pr.scene.clone() } else { pr.trial(&src).ok()?.0 };
        let t = crate::project::body(&crate::project::doc_text(&s, &pr.seq));
        Some(t.iter().filter_map(|l| key(&tokens(l))).collect())
    };
    let mut fits = |was: [&[String]; 2], is: [&[String]; 2]| {
        let added = |a: Option<HashSet<Key>>, b: Option<HashSet<Key>>| Some(b?.difference(&a?).cloned().collect::<HashSet<_>>());
        let (Some(was), Some(is)) = (added(names(old, was[0]), names(old, was[1])), added(names(new, is[0]), names(new, is[1]))) else {
            return false;
        };
        is.is_subset(&was)
    };
    if fits([&[], &own], [&[], &own]) {
        return (own, vec![]);
    }
    let (mut keep, mut left) = (vec![], vec![]);
    for (i, e) in own.iter().enumerate() {
        let with = [&keep[..], std::slice::from_ref(e)].concat();
        if fits([&own[..i], &own[..=i]], [&keep, &with]) {
            keep = with;
        } else {
            left.push(e.clone());
        }
    }
    (keep, left)
}

fn known(w: &str) -> bool {
    matches!(w, "key" | "add" | "rm" | "import" | "fit" | "bind") || kiln_lang::edit::keyword(w).is_some()
}

/// `cams of=Rabbit [cam=Hero] [n=6]`: the usual ways to film something.
fn cams(l: &str, s: &Scene) -> Result<Vec<Version>, String> {
    const WAYS: [(&str, &str); SHOTS] = [
        ("full", "shot=full side=front_left angle=eye"),
        ("medium", "shot=medium side=front angle=eye"),
        ("closeup", "shot=closeup side=front_right angle=eye"),
        ("hero from below", "shot=full side=front_right angle=low"),
        ("wide from above", "shot=wide side=front_left angle=high"),
        ("profile", "shot=medium side=left angle=eye"),
        ("from behind", "shot=medium_wide side=back_right angle=eye"),
        ("macro", "shot=macro side=front_left angle=15"),
        ("from the top", "shot=top"),
    ];
    let t = tokens(l);
    let raw = |k: &str| t.iter().find_map(|t| kv(&t.text).filter(|x| x.0 == k).map(|x| x.1.to_string()));
    let get = |k: &str| raw(k).map(|v| unquote(&v));
    let of = raw("of").ok_or("try cams needs of=, what to film: try cams of=Rabbit")?;
    let active = s.active_camera(s.timeline.start).and_then(|c| s.object(c)).map(|o| o.name.clone());
    let cam = get("cam").or(active).unwrap_or_else(|| "Cam".into());
    let n = get("n").and_then(|n| n.parse().ok()).unwrap_or(6usize).clamp(1, SHOTS);
    Ok(WAYS[..n].iter().map(|(name, w)| Version { name: name.to_string(), lines: format!("cam {} {w} of={of}", quote(&cam)) }).collect())
}

/// The camera a version is about when that is not the one that films anyway.
pub fn through(s: &Scene, changed: &[Id], frame: i32) -> Option<String> {
    let cam = |i: &Id| s.object(*i).filter(|o| matches!(o.kind, ObjKind::Camera(_)));
    let mut cams = changed.iter().filter_map(cam);
    let one = cams.next().filter(|_| cams.next().is_none())?;
    (s.active_camera(frame) != Some(one.id)).then(|| one.name.clone())
}

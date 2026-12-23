//! A list of lines with a mistake in it: nothing of it goes in. Kiln holds the list, says every mistake, and takes the
//! corrected lines alone (`fix 12: obj Mug mesh=mug`). Then the whole list goes in, in its own order, once.
//!
//! The mistakes are looked for on trial runs, so the scene is never touched. A line a reply offers was in the last of
//! them, together with the rest of the list.
use crate::out::ToolError;
use crate::text::{self, Stmt};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Statements get numbers this far apart while they are worked on, so that `at` can also say a line inside a block.
const STRIDE: usize = 1 << 20;
/// Wrong lines a reply spells out; the others are numbers.
const SHOWN: usize = 8;
/// So many when the reply would be longer than [`LONGEST`].
const FEW: usize = 4;
const LONGEST: usize = 1500;
/// Looking for more mistakes stops here.
const LONG: Duration = Duration::from_secs(4);
/// Keys whose value is a word of the catalog or free text, no name in the scene.
const WORDS: &[&str] = &["part", "asset", "preset", "tags", "text", "file"];
/// Keys that decide what a thing is: without them nothing more can be said about the line.
const FIRM: &[&str] = &["mesh", "skin", "text", "shot", "of", "type", "kind", "part", "asset", "preset", "lib"];

/// The number of a statement in the list: `3`, or `3.1` for one that a `fix 3:` brought with it. No two are the same.
///
/// ```
/// use kiln_mcp::held::No;
/// assert_eq!((No(3, 0).to_string(), No(3, 12).to_string()), ("3".into(), "3.12".into()));
/// assert_eq!(("3.12".parse(), "3".parse(), "3.0".parse::<No>()), (Ok(No(3, 12)), Ok(No(3, 0)), Err(())));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct No(pub usize, pub usize);

impl From<usize> for No {
    fn from(n: usize) -> No {
        No(n, 0)
    }
}

impl std::fmt::Display for No {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.1 {
            0 => write!(f, "{}", self.0),
            k => write!(f, "{}.{k}", self.0),
        }
    }
}

impl std::str::FromStr for No {
    type Err = ();
    fn from_str(s: &str) -> Result<No, ()> {
        let n = |x: &str| x.parse::<usize>().map_err(|_| ());
        match s.split_once('.') {
            None => Ok(No(n(s)?, 0)),
            Some((a, b)) => Some(No(n(a)?, n(b)?)).filter(|x| x.1 > 0).ok_or(()),
        }
    }
}

/// The lines as they were sent, each with its number.
///
/// ```
/// use kiln_mcp::held::{List, No};
/// let st = kiln_mcp::text::statements;
/// // the number is that of the line; when lines share one (`;`) the statements are counted
/// assert_eq!(List::new(st("obj A\n\nobj B")).lines, [(No(1, 0), "obj A".into()), (No(3, 0), "obj B".into())]);
/// let l = List::new(st("obj A; obj B\nobj C"));
/// assert!(l.counted && l.lines[2] == (No(3, 0), "obj C".into()));
/// assert_eq!(List::read(&l.json()), Some(l));
/// ```
#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    pub lines: Vec<(No, String)>,
    /// The numbers count statements, not lines.
    pub counted: bool,
    /// Numbers of the wrong ones.
    pub bad: Vec<No>,
    /// Those that hang on a wrong one: a correction of them is taken, too.
    pub hang: Vec<No>,
    /// What was read out of the words of a line: said when the list goes in.
    pub said: Vec<(No, String)>,
}

/// What a `fix` edit asks for.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fixes {
    /// Numbers and what stands there now; nothing: the line is dropped.
    pub put: Vec<(Vec<No>, Vec<String>)>,
    /// `fix` alone: the list goes in without what is wrong.
    pub rest: bool,
}

/// What of a held list is in another edit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Again {
    /// Right lines, word for word.
    pub right: Vec<No>,
    /// Wrong lines, by what they are about.
    pub wrong: Vec<No>,
    /// The new statement for each of them.
    pub with: Vec<String>,
    /// The others.
    pub missing: Vec<No>,
    /// It is the same list, sent once more.
    pub same: bool,
}

/// What to do with the rest of a held list when corrected lines of it came in another edit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rest {
    pub wrong: Vec<No>,
    /// Right lines that came in, too: every way on does them again.
    pub right: Vec<Stmt>,
    /// What `fix` alone puts in; nothing when it leaves out more than the wrong lines.
    pub alone: Vec<Stmt>,
    /// `fix 2: ..` with the corrected lines, when they are all there is to correct; those lines, and the list with them.
    pub line: String,
    pub put: Vec<Stmt>,
    pub whole: Vec<Stmt>,
}

/// Where the list of a scene is held: next to what `undo` needs.
pub fn file(scene: &Path) -> Option<PathBuf> {
    kiln_lang::filetext::beside(scene, ".held").ok()
}

/// One line about a list that is held for this scene, or nothing.
pub fn note(scene: &Path) -> Option<String> {
    let l = List::load(&file(scene)?)?;
    Some(format!("still held, not in the scene: a list of {} lines, wrong: {}. `fix N: <line>`, or `undo` to drop it", l.lines.len(), numbers(&l.bad)))
}

impl List {
    pub fn new(st: Vec<Stmt>) -> List {
        let own: BTreeSet<usize> = st.iter().map(|s| s.0).collect();
        let counted = own.len() < st.len();
        let lines = st.into_iter().enumerate().map(|(i, s)| (No(if counted { i + 1 } else { s.0 }, 0), s.1)).collect();
        List { lines, counted, ..Default::default() }
    }

    pub fn json(&self) -> String {
        let pairs = |v: &[(No, String)]| v.iter().map(|l| (l.0.to_string(), l.1.clone())).collect::<Vec<_>>();
        let nos = |v: &[No]| v.iter().map(No::to_string).collect::<Vec<_>>();
        serde_json::json!({ "lines": pairs(&self.lines), "counted": self.counted, "bad": nos(&self.bad), "hang": nos(&self.hang), "said": pairs(&self.said) }).to_string()
    }

    pub fn read(t: &str) -> Option<List> {
        let v: serde_json::Value = serde_json::from_str(t).ok()?;
        let get = |k: &str| v.get(k).cloned();
        let pairs = |k: &str| {
            let v: Vec<(String, String)> = serde_json::from_value(get(k)?).ok()?;
            v.into_iter().map(|(n, l)| Some((n.parse().ok()?, l))).collect::<Option<Vec<_>>>()
        };
        let nos = |k: &str| {
            let v: Vec<String> = serde_json::from_value(get(k)?).ok()?;
            v.iter().map(|n| n.parse().ok()).collect::<Option<Vec<No>>>()
        };
        Some(List {
            lines: pairs("lines")?,
            counted: get("counted")?.as_bool()?,
            bad: nos("bad")?,
            hang: nos("hang").unwrap_or_default(),
            said: pairs("said")?,
        })
    }

    pub fn load(f: &Path) -> Option<List> {
        List::read(&std::fs::read_to_string(f).ok()?)
    }

    /// What of this list is in `now`.
    ///
    /// ```
    /// use kiln_mcp::held::{List, No};
    /// let st = kiln_mcp::text::statements;
    /// let mut l = List::new(st("obj A pos=0,0,1\nobj B mesh=nix\nobj C mesh=c"));
    /// l.bad = vec![No(2, 0)];
    /// let a = l.again(&st("obj A pos=0,0,1\nobj B mesh=c\nobj C mesh=c"));
    /// assert!(a.same && a.missing.is_empty() && a.wrong == [No(2, 0)]);
    /// // one line of it is not the list
    /// assert!(!l.again(&st("obj B mesh=c")).same);
    /// // no line of it was right
    /// l.bad = vec![No(1, 0), No(2, 0), No(3, 0)];
    /// assert!(l.again(&st("obj A pos=0,0,2\nobj B mesh=c\nobj C mesh=d")).same);
    /// // the mistake was the name
    /// let mut l = List::new(st("add part=mugg at=1,1,0\nadd part=tabel at=3,3,0"));
    /// l.bad = vec![No(1, 0), No(2, 0)];
    /// let a = l.again(&st("add part=mug at=1,1,0\nadd part=table at=3,3,0"));
    /// assert!(a.same && a.missing.is_empty());
    /// // one new line answers for one held line
    /// let mut l = List::new(st("obj B mesh=c\nobj A pos=1,1,x\nobj A scale=big\nobj A rot=0,0,q"));
    /// l.bad = vec![No(2, 0), No(3, 0), No(4, 0)];
    /// let a = l.again(&st("obj A pos=1,1,1"));
    /// assert!(!a.same && a.wrong == [No(2, 0)] && a.missing.len() == 3);
    /// assert!(l.again(&st("obj A hide=true")).wrong.is_empty());
    /// ```
    pub fn again(&self, now: &[Stmt]) -> Again {
        // which new statement each held line is, each of them once: the same words, the same thing, the same place
        let mut got: Vec<Option<usize>> = vec![None; self.lines.len()];
        let mut lost = vec![];
        let shape = now.len() == self.lines.len() && now.iter().zip(&self.lines).all(|(n, l)| kw(&n.1) == kw(&l.1));
        let first = |st: &str| text::tokens(st).get(1).map(|t| text::unquote(text::kv(&t.text).map_or(&t.text, |k| k.1))).unwrap_or_default();
        for step in 0..3 {
            let whole = self.lines.iter().zip(&got).all(|(l, g)| g.is_some() || self.bad.contains(&l.0));
            for (i, (no, l)) in self.lines.iter().enumerate() {
                if got[i].is_some() || step > 0 && !self.bad.contains(no) || step == 2 && !(shape && whole) {
                    continue;
                }
                let is = |k: usize, n: &str| match step {
                    0 => n == l,
                    1 => subject(n) == subject(l) && share(n, l),
                    _ => k == i && crate::words::close(&first(n), &first(l)) && !crate::words::apart(&first(n), &first(l)),
                };
                got[i] = now.iter().enumerate().position(|(k, n)| is(k, &n.1) && !got.contains(&Some(k)));
                // the same thing, but nothing of what the line said of it; a key that is none was the mistake
                let known = || text::tokens(l).iter().filter_map(|t| text::kv(&t.text)).any(|k| kiln_lang::edit::canon_key(&kw(l), k.0).is_some());
                if step == 2 && got[i].is_some() && !share(&now[i].1, l) && known() {
                    lost.push(*no);
                }
            }
        }
        let mut a = Again::default();
        for ((no, _), g) in self.lines.iter().zip(&got) {
            match (g, self.bad.contains(no)) {
                (None, _) => a.missing.push(*no),
                (Some(k), true) => {
                    a.wrong.push(*no);
                    a.with.push(now[*k].1.clone());
                }
                _ => a.right.push(*no),
            }
        }
        let (n, right) = (2 * (a.right.len() + a.wrong.len()), self.lines.len() - self.bad.len());
        // as many as not: only when nothing right is left behind. Without a right line each one has to be there
        a.same = n > self.lines.len() || a.right.len() == right && (shape && (right > 0 || a.missing.is_empty()) || n == self.lines.len() && right > 0);
        a.missing.extend(lost);
        a
    }

    /// How the rest goes in after `a`, an edit with corrected lines of this list.
    ///
    /// ```
    /// use kiln_mcp::held::{List, No};
    /// let st = kiln_mcp::text::statements;
    /// let mut l = List::new(st("mat Gold base=x\nobj N mat=Gold\nobj B mesh=c"));
    /// l.bad = vec![No(1, 0)];
    /// let r = l.rest(&l.again(&st("mat Gold base=1,1,0")));
    /// // `fix` alone would leave out `obj N`, too
    /// assert!(r.alone.is_empty() && r.line == "fix 1: mat Gold base=1,1,0" && r.whole.len() == 3);
    /// let mut l = List::new(st("obj A pos=x\nobj B mesh=c"));
    /// l.bad = vec![No(1, 0)];
    /// assert_eq!(l.rest(&l.again(&st("obj A pos=0,0,1"))).alone.len(), 1);
    /// ```
    pub fn rest(&self, a: &Again) -> Rest {
        let all = self.numbered();
        let of = |v: &[No]| -> BTreeSet<usize> { all.iter().zip(&self.lines).filter(|x| v.contains(&x.1 .0)).map(|x| x.0 .0).collect() };
        let (bad, right) = (of(&self.bad), of(&a.right));
        let left = leave(bad.clone(), &all);
        let mut r = Rest { wrong: a.wrong.clone(), right: all.iter().filter(|s| right.contains(&s.0)).cloned().collect(), ..Rest::default() };
        if left == bad {
            r.alone = all.iter().filter(|s| !bad.contains(&s.0)).cloned().collect();
        }
        // `+=` would count twice
        if a.wrong.len() == self.bad.len() && !a.with.iter().any(|l| l.contains("+=")) {
            let new = |no: &No| a.wrong.iter().position(|w| w == no).map(|i| a.with[i].clone());
            r.whole = all.iter().zip(&self.lines).map(|(s, l)| (s.0, new(&l.0).unwrap_or(s.1.clone()))).collect();
            r.put = r.whole.iter().filter(|s| bad.contains(&s.0)).cloned().collect();
            r.line = a.wrong.iter().zip(&a.with).map(|(n, l)| format!("fix {n}: {}", kiln_lang::code::unfold(l))).collect::<Vec<_>>().join("; ");
        }
        r
    }

    /// `3: obj A ..` for these numbers.
    pub fn show(&self, of: &[No]) -> String {
        /// Lines named; of the others there is the number of them.
        const MANY: usize = 6;
        let mut v: Vec<String> = self.lines.iter().filter(|l| of.contains(&l.0)).map(|l| format!("{}: {}", l.0, crate::out::clip(&l.1, 90))).collect();
        let more = v.len().saturating_sub(MANY);
        v.truncate(MANY);
        if more > 0 {
            v.push(format!("+{more} more"));
        }
        v.join("\n")
    }

    /// The statements under numbers of their own, for the work on them ([`List::to_line`] leads back).
    pub fn numbered(&self) -> Vec<Stmt> {
        self.lines.iter().enumerate().map(|(i, s)| ((i + 1) * STRIDE, s.1.clone())).collect()
    }

    /// The number a statement of [`List::numbered`] has in the list.
    fn no(&self, id: usize) -> No {
        (id / STRIDE).checked_sub(1).and_then(|i| self.lines.get(i)).map_or(No::default(), |l| l.0)
    }

    /// An error about a statement of [`List::numbered`] as one about its line in the edit; for a list that is not held.
    pub fn to_line(&self, mut e: ToolError) -> ToolError {
        e.at = e.at.map(|(id, col)| (if id >= STRIDE { self.no(id).0 + if self.counted { 0 } else { id % STRIDE } } else { id }, col));
        e
    }

    /// An error with the number that `fix N:` takes; a line inside a block is said apart from it.
    fn say(&self, e: &ToolError) -> String {
        let at = e.at.map_or(String::new(), |(id, col)| match id % STRIDE {
            0 => format!(" at {}:{col}", self.no(id)),
            k => format!(" at {} (line {} inside it, column {col})", self.no(id), k + 1),
        });
        let hint = if e.hint.is_empty() { String::new() } else { format!("; hint: {}", e.hint) };
        format!("{}{at}: {}{hint}", e.code, e.msg)
    }

    /// Put the corrected lines in the place of the wrong ones; the numbers of lines that came in besides.
    ///
    /// ```
    /// use kiln_mcp::held::{asked, List, No};
    /// let mut l = List::new(kiln_mcp::text::statements("obj A\nobj B\nobj C"));
    /// l.bad = vec![No(2, 0), No(3, 0)];
    /// let f = |s: &str| asked(s, true).unwrap().unwrap();
    /// // only what is wrong can be put right
    /// assert!(l.fix(&f("fix 9: -")).is_err() && l.fix(&f("fix 1: obj A pos=0,0,1")).is_err());
    /// assert_eq!(l.fix(&f("fix 2: mesh b cube; obj B mesh=b\nfix 3: -")), Ok(vec![No(2, 1)]));
    /// assert_eq!(l.lines, [(No(1, 0), "obj A".into()), (No(2, 0), "mesh b cube".into()), (No(2, 1), "obj B mesh=b".into())]);
    /// // one number is one statement; the same number twice: both go in
    /// l.bad = vec![No(2, 1)];
    /// assert_eq!(l.fix(&f("fix 2.1: obj B\nfix 2.1: obj D")), Ok(vec![No(2, 2)]));
    /// assert_eq!(l.lines[1..], [(No(2, 0), "mesh b cube".into()), (No(2, 1), "obj B".into()), (No(2, 2), "obj D".into())]);
    /// ```
    pub fn fix(&mut self, f: &Fixes) -> Result<Vec<No>, ToolError> {
        let mut put: Vec<(No, Vec<&String>)> = vec![];
        for (no, st) in f.put.iter().flat_map(|(nos, st)| nos.iter().map(move |n| (*n, st))) {
            if !self.bad.contains(&no) && !self.hang.contains(&no) {
                let msg = match self.lines.iter().find(|l| l.0 == no) {
                    Some(l) => format!("line {no} is not one of the wrong ones: `{}`", crate::out::clip(&l.1, 90)),
                    None => format!("no line {no} in the held list"),
                };
                return Err(ToolError::new("E_FIX", msg, format!("nothing was changed; wrong: {}", numbers(&self.bad))));
            }
            match put.iter_mut().find(|p| p.0 == no) {
                Some(p) => p.1.extend(st),
                None => put.push((no, st.iter().collect())),
            }
        }
        let mut new = vec![];
        for (no, st) in put {
            let Some(at) = self.lines.iter().position(|l| l.0 == no) else {
                continue;
            };
            self.lines.remove(at);
            self.bad.retain(|b| *b != no);
            self.hang.retain(|b| *b != no);
            self.said.retain(|s| s.0 != no);
            for (i, s) in st.into_iter().enumerate() {
                let n = match i {
                    0 => no,
                    _ => No(no.0, self.lines.iter().filter(|l| l.0 .0 == no.0).map(|l| l.0 .1).max().unwrap_or(0).max(no.1) + 1),
                };
                self.lines.insert(at + i, (n, s.clone()));
                if i > 0 {
                    new.push(n);
                }
            }
        }
        Ok(new)
    }
}

/// Do two statements have a key in common, or a word behind the name? Those of a name only do.
fn share(a: &str, b: &str) -> bool {
    let of = |st: &str| {
        let name = |(i, t): &(usize, text::Tok)| *i == 1 && text::kv(&t.text).is_none();
        text::tokens(st).into_iter().enumerate().skip(1).filter(|t| !name(t)).map(|(_, t)| text::kv(&t.text).map_or(t.text.clone(), |k| k.0.into())).collect::<Vec<String>>()
    };
    let (a, b) = (of(a), of(b));
    a.is_empty() && b.is_empty() || a.iter().any(|k| b.iter().any(|x| x == k || crate::words::close(x, k)))
}

/// What a line is about: `obj Mug`, `add part=mug`, `key Mug frame=5`.
fn subject(st: &str) -> Vec<String> {
    let t = text::tokens(st);
    let own = |(i, t): (usize, &text::Tok)| match text::kv(&t.text) {
        Some((k, _)) => matches!(k, "part" | "name" | "frame" | "asset" | "preset" | "look" | "lights"),
        None => i == 1 || i == 2 && kw(st) == "track",
    };
    let mut v = vec![kw(st)];
    v.extend(t.iter().enumerate().skip(1).filter(|x| own(*x)).map(|x| x.1.text.clone()));
    v
}

/// A hint without the lines that `ok` refuses; it may give another one in the place of a line.
///
/// ```
/// let only = |w: &'static str| move |l: &str| l.starts_with(w).then(|| l.to_string());
/// let h = "a colour is a material's: `mat M base=red`; or `mat NAME ..`, or `obj A mat=M`";
/// assert_eq!(kiln_mcp::held::proven(h, &mut only("obj")), "a colour is a material's; or `mat NAME ..`, or `obj A mat=M`");
/// let h = "first `mesh A cube`, then mesh=A; also in one: `add part=cube name=B`";
/// assert_eq!(kiln_mcp::held::proven(h, &mut only("add")), "first; also in one: `add part=cube name=B`");
/// assert_eq!(kiln_mcp::held::proven(h, &mut only("mesh")), "first `mesh A cube`, then mesh=A");
/// assert_eq!(kiln_mcp::held::proven("send: obj A pos=1", &mut |_| None), "");
/// assert_eq!(kiln_mcp::held::proven("make it: `mat M base=red`", &mut |l| Some(format!("{l}; obj A mat=M"))), "make it: `mat M base=red; obj A mat=M`");
/// ```
pub fn proven(hint: &str, ok: &mut dyn FnMut(&str) -> Option<String>) -> String {
    if let Some(l) = hint.strip_prefix("send: ") {
        let (l, near) = l.split_at(l.find(crate::near::ALSO).unwrap_or(l.len()));
        return ok(l).map_or(near.trim_start_matches([';', ' ']).to_string(), |l| format!("send: {l}{near}"));
    }
    let mut out = String::new();
    let mut gone = false;
    for (i, part) in hint.split('`').enumerate() {
        let line = match i % 2 == 1 {
            true if is_line(part) => ok(part),
            true => Some(part.to_string()),
            false => None,
        };
        match i % 2 == 1 {
            true if line.is_some() => out += &format!("`{}`", line.unwrap_or_default()),
            true => {
                gone = true;
                let cut = out.trim_end().trim_end_matches(':').trim_end();
                let cut = cut.strip_suffix(" or").or(cut.strip_suffix("; or")).unwrap_or(cut);
                // the words that led to it go too
                let led = out.trim_end().ends_with(':').then(|| cut.rfind("; ").filter(|i| !cut[*i..].contains('`'))).flatten();
                let cut = led.map_or(cut, |i| &cut[..i]);
                out.truncate(cut.trim_end_matches([',', ';']).len());
            }
            // what to do after a line that is gone
            false if std::mem::take(&mut gone) && part.starts_with(", then ") => out += part.find("; ").map_or("", |i| &part[i..]),
            false => out += part,
        }
    }
    out.trim_start_matches([',', ';', ' ']).trim_end().to_string()
}

/// Names that `rm NAME` lines ask to remove and that nothing has, nor anything nearly: those lines are done already. They
/// are taken out of `all`; the names come back for the reply. A name that is like one in the scene stays, it may be a slip,
/// and so does a line with several words: there `rm key Lamp` would take the lamp. `rm A,B` is `rm A B`.
///
/// ```
/// let scene = "mesh box cube size=1\nobj Lamp mesh=box\nobj Desk mesh=box\nlight Sun sun";
/// let gone = |src: &str| {
///     let mut st = kiln_mcp::text::statements(src);
///     let names = kiln_mcp::held::gone(&mut st, scene, &mut || vec!["Made".into()]);
///     (names.join(" "), st.into_iter().map(|s| s.1).collect::<Vec<_>>().join("; "))
/// };
/// assert_eq!(gone("rm Zebra; obj Desk pos=1,0,0"), ("Zebra".into(), "obj Desk pos=1,0,0".into()));
/// assert_eq!(gone("rm Lamp, Desk"), (String::new(), "rm Lamp Desk".into()));
/// // like one that is there, made by code, made by this edit, a kind of thing, more than one word
/// for l in ["rm Lmap", "rm DeskLamp", "rm Sum", "rm Made", "mesh Zebra cube; rm Zebra", "rm lights", "rm mesh Lamp", "rm Zeb*", "rm Zebra Desk", "rm key Lamp", "rm Lamp.pos"] {
///     assert_eq!(gone(l), (String::new(), l.into()));
/// }
/// ```
pub fn gone(all: &mut Vec<Stmt>, scene: &str, made: &mut dyn FnMut() -> Vec<String>) -> Vec<String> {
    let mut none = vec![];
    if !all.iter().any(|s| is_rm(&s.1)) {
        return none;
    }
    let low = |n: &str| n.to_lowercase().replace(['_', '-'], "");
    let words = |t: &str| t.split(|c: char| c.is_whitespace() || "=,\"(){}[];.:+*/".contains(c)).map(str::to_string).collect::<Vec<_>>();
    let mut known: HashSet<String> = words(scene).into_iter().collect();
    // what has a name: its kind and the name
    let mut named: Vec<(String, String)> = vec![];
    let second = |l: &str| Some((kw(l), text::unquote(&text::tokens(l).get(1).filter(|t| text::kv(&t.text).is_none())?.text)));
    named.extend(scene.lines().filter_map(second));
    let mut code = None;
    let kind = |n: &str| {
        let one = n.strip_suffix('s').unwrap_or(n);
        kiln_lang::keys::shape(n).is_some() || kiln_lang::keys::shape(one).is_some() || matches!(n, "all" | "everything" | "scene" | "objects" | "lamps")
    };
    for s in all.iter_mut() {
        if !is_rm(&s.1) {
            known.extend(words(&s.1));
            named.extend(second(&s.1));
            continue;
        }
        let mut t: Vec<String> = text::tokens(&s.1).into_iter().map(|t| t.text).collect();
        // a comma in quotes belongs to the name
        let mut quoted = false;
        let mut comma = |c: char| {
            quoted ^= c == '"';
            c == ',' && !quoted
        };
        let apart: Vec<String> = t.iter().flat_map(|n| if text::kv(n).is_some() { vec![n.as_str()] } else { n.split(&mut comma).collect() }).filter(|n| !n.is_empty()).map(str::to_string).collect();
        if apart != t {
            (t, s.1) = (apart.clone(), apart.join(" "));
        }
        // `rm mat Red`: one name
        let of = t.get(1).filter(|k| t.len() == 3 && kiln_lang::keys::namespace(k).is_some());
        let [n] = &t[if of.is_some() { 2 } else { 1 }.min(t.len())..] else {
            continue;
        };
        if text::kv(n).is_some() || n.contains('*') || kind(n) {
            continue;
        }
        let n = text::unquote(n);
        let like = |k: &str, x: &str| {
            let (a, b) = (low(&n), low(x));
            let short = a.len().min(b.len());
            // a mesh or material is often called after its thing: only the thing itself counts
            let part = short > 2 && (a.contains(&b) || b.contains(&a)) && (!matches!(k, "mesh" | "mat" | "tex") || of.is_some_and(|o| o == k));
            part || short > 2 && crate::project::lev(&a, &b) == 1 || crate::words::close(&n, x)
        };
        // `Lamp.pos` speaks of the lamp
        let there = known.contains(&n) || n.split('.').any(|p| known.contains(p));
        if n.is_empty() || there || named.iter().any(|x| like(&x.0, &x.1)) || code.get_or_insert_with(&mut *made).iter().any(|x| like("obj", x)) {
            continue;
        }
        none.push(n);
        s.1.clear();
    }
    all.retain(|s| !s.1.is_empty());
    none
}

/// The start of a statement of a `fix` edit.
enum Head<'a> {
    /// Another statement.
    Not,
    /// `fix` alone.
    Rest,
    /// Its numbers and what follows.
    Line(Vec<No>, &'a str),
    /// It begins with `fix`, and more is not certain.
    Odd,
}

/// `fix 2: ..`, and what people write for it: `Fix 2.1 obj ..`, `fix line 2: ..`, `fix 2,3: -`; with `held` also `2: ..`.
fn head(l: &str, held: bool) -> Head<'_> {
    let l = l.trim();
    let l = l.strip_prefix('`').and_then(|l| l.strip_suffix('`')).unwrap_or(l);
    let number = |s: &str| -> Option<(Vec<No>, usize)> {
        let end = s.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',' | ' '))).unwrap_or(s.len());
        let nos: Option<Vec<No>> = s[..end].split(',').map(|n| n.trim().parse().ok()).collect();
        Some((nos?, end))
    };
    let first = |s: &str| s.split_whitespace().next().unwrap_or("").to_string();
    let starts = |s: &str| {
        let w = first(s);
        s.trim() == "-" || kiln_lang::keys::shape(&text::keyword(&w)).is_some() || matches!(w.as_str(), "add" | "rm" | "import" | "save" | "key") || crate::words::starts(&w)
    };
    let Some(r) = l.get(..3).filter(|w| w.eq_ignore_ascii_case("fix")).map(|_| &l[3..]) else {
        return match number(l).filter(|_| held) {
            Some((nos, end)) if l[end..].starts_with(':') && starts(&l[end + 1..]) => Head::Line(nos, &l[end + 1..]),
            _ => Head::Not,
        };
    };
    let t = r.trim_start();
    // `fix=2` is for a finding, `fixture ..` another word
    if t.starts_with('=') || r.starts_with(|c: char| c.is_alphabetic() || matches!(c, '_' | '-' | '.')) {
        return Head::Not;
    }
    if t.is_empty() || t.starts_with('#') && !t[1..].starts_with(|c: char| c.is_ascii_digit()) {
        return Head::Rest;
    }
    let w = first(t).to_lowercase();
    let t = if matches!(w.as_str(), "line" | "lines" | "no" | "nr" | "number" | "statement") { t[w.len()..].trim_start() } else { t };
    let t = t.strip_prefix('#').unwrap_or(t);
    match number(t) {
        Some((nos, end)) => match t[end..].strip_prefix(':') {
            Some(rest) => Head::Line(nos, rest),
            None if t[end..].is_empty() || starts(&t[end..]) => Head::Line(nos, &t[end..]),
            None => Head::Odd,
        },
        None => Head::Odd,
    }
}

/// Is this edit the corrections of a held list (`held`: there is one)? What follows a `fix N:` up to the next one belongs
/// to it. A line that belongs to no number is refused, so nothing that was sent is lost.
///
/// ```
/// use kiln_mcp::held::{asked, No};
/// assert!(asked("obj A pos=0,0,1", true).is_none() && asked("fix=1", true).is_none() && asked("2: obj A", false).is_none());
/// let put = |s: &str| asked(s, true).unwrap().unwrap().put;
/// assert_eq!(put("fix 2: obj B pos=1,0,0; fix 3,4.1: -"), [(vec![No(2, 0)], vec!["obj B pos=1,0,0".to_string()]), (vec![No(3, 0), No(4, 1)], vec![])]);
/// for l in ["Fix 2: obj B", "fix 2 obj B", "fix line 2: obj B", "`fix 2: obj B`", "fix #2: obj B", "2: obj B", "# so\nfix 2:\nobj B"] {
///     assert_eq!(put(l), [(vec![No(2, 0)], vec!["obj B".to_string()])], "{l}");
/// }
/// assert!(asked("fix", true).unwrap().unwrap().rest);
/// // says nothing, not clear, lines without a number
/// for l in ["fix 2:", "fix the table", "fix 2 of them", "fix\nobj X mesh=c", "obj X mesh=c\nfix 2: obj B", "fix; obj X mesh=c"] {
///     assert!(asked(l, true).unwrap().is_err(), "{l}");
/// }
/// ```
pub fn asked(src: &str, held: bool) -> Option<Result<Fixes, ToolError>> {
    // what follows a head goes on until the next: a block may have several lines
    let mut parts: Vec<(Head, String)> = vec![(Head::Not, String::new())];
    let mut lines: Vec<&str> = src.lines().rev().collect();
    while let Some(mut l) = lines.pop() {
        let at = parts.len() - 1;
        let open = parts[at].1.matches('{').count() > parts[at].1.matches('}').count();
        // `fix 2: -; fix 3: code N {`
        if let Some(i) = text::ends(l).into_iter().find(|i| !open && matches!(head(&l[i + 1..], held), Head::Line(..) | Head::Rest)) {
            lines.push(&l[i + 1..]);
            l = &l[..i];
        }
        match head(l, held && !open) {
            Head::Not => {
                parts[at].1 += "\n";
                parts[at].1 += l;
            }
            Head::Line(n, rest) => {
                let rest = rest.to_string();
                parts.push((Head::Line(n, ""), rest));
            }
            h => parts.push((h, String::new())),
        }
    }
    let form = "`fix N: <line>` for each wrong line, `fix N: -` drops it, `fix` alone leaves all of them out; nothing was changed";
    let (mut f, mut any, mut loose, mut odd) = (Fixes::default(), false, vec![], None);
    for (h, t) in parts {
        let mut now: Option<(Vec<No>, Vec<String>)> = None;
        match h {
            Head::Line(n, _) => now = Some((n, vec![])),
            Head::Rest => (f.rest, any) = (true, true),
            Head::Odd => odd = Some("a `fix` without a number".to_string()),
            Head::Not => {}
        }
        for (_, s) in text::statements(&t) {
            match (head(&s, held), &mut now) {
                (Head::Line(n, rest), _) => {
                    f.put.extend(now.take());
                    now = Some((n, text::statements(rest).into_iter().map(|s| s.1).collect()));
                }
                (Head::Rest, _) => {
                    f.put.extend(now.take());
                    (f.rest, any) = (true, true);
                }
                (Head::Odd, _) => odd = Some(format!("`{}` is not clear", crate::out::clip(&s, 60))),
                (Head::Not, Some(n)) => n.1.push(s),
                (Head::Not, None) => loose.push(s),
            }
        }
        f.put.extend(now);
    }
    if !any && f.put.is_empty() && odd.is_none() {
        return None;
    }
    let err = |m: String| Some(Err(ToolError::new("E_FIX", m, form)));
    if let Some(m) = odd {
        return err(m);
    }
    if let Some(l) = loose.first() {
        return err(format!("`{}` has no number; other lines go in an edit of their own", crate::out::clip(l, 90)));
    }
    for (nos, st) in &mut f.put {
        let names = numbers(nos);
        match &st[..] {
            [] => return err(format!("fix {names}: says nothing")),
            [one] if one == "-" => st.clear(),
            _ if st.iter().any(|s| s == "-") => return err(format!("fix {names}: a line and `-`")),
            _ if nos.len() > 1 => return err(format!("fix {names}: one line for several numbers")),
            _ => {}
        }
    }
    Some(Ok(f))
}

/// A wrong statement.
#[derive(Clone, Debug, Default)]
struct Bad {
    errs: Vec<ToolError>,
    /// The statement put right, when every mistake of it has one answer.
    line: Option<String>,
    /// Something in it has no answer.
    open: bool,
    /// The statement as it was sent.
    was: String,
    /// The same with the slips put right that have one answer.
    full: String,
    /// The whole of it in Kiln's words when several of them are not Kiln's: one line for each way to read it.
    ways: Vec<(String, String)>,
}

/// All that is wrong with a list.
#[derive(Clone, Debug, Default)]
pub struct Found {
    bad: BTreeMap<usize, Bad>,
    /// Statements that were not looked at, and the wrong one whose name they use.
    hang: Vec<(usize, usize)>,
    /// The rest of the list went through a trial run, with the lines put right.
    pub sure: bool,
    /// That rest.
    live: Vec<Stmt>,
}

/// Look for every mistake in `all` ([`List::numbered`]): what is wrong is put right, or taken off, and the rest is tried
/// again. `first`: the errors of the edit itself; `there`: does the scene have this name; `run`: a trial run. `None`: the errors are about no line.
pub fn find(all: &[Stmt], first: Vec<ToolError>, things: &crate::words::Things, there: &dyn Fn(&str, &str) -> bool, run: &mut dyn FnMut(Vec<Stmt>) -> Vec<ToolError>) -> Option<Found> {
    let start = Instant::now();
    let (mut live, mut out, mut es) = (all.to_vec(), Found::default(), first);
    let mut said = BTreeSet::new();
    while !es.is_empty() {
        let own: Vec<(usize, ToolError)> = es.into_iter().filter_map(|e| Some((whose(&live, &e)?, e))).map(|(no, e)| earlier(&live, no, e)).collect();
        if own.is_empty() {
            return (!out.bad.is_empty()).then_some(out);
        }
        // an error about a name that another wrong line was to make says nothing yet
        let wrong: BTreeSet<usize> = own.iter().map(|x| x.0).collect();
        let late = |no: usize, e: &ToolError| live.iter().any(|s| s.0 != no && wrong.contains(&s.0) && makes(&s.1).iter().any(|n| says(&e.msg, n)));
        let first: Vec<(usize, ToolError)> = own.iter().filter(|(no, e)| !late(*no, e)).cloned().collect();
        for (no, mut e) in if first.is_empty() { own } else { first } {
            let Some(i) = live.iter().position(|s| s.0 == no) else {
                continue;
            };
            in_use(&mut e, &live[i].1);
            e.at.get_or_insert((no, 1));
            let new = said.insert((no, e.msg.clone()));
            let b = out.bad.entry(no).or_default();
            if b.was.is_empty() {
                (b.was, b.full) = (live[i].1.clone(), live[i].1.clone());
            }
            if new {
                // the answer is about the whole statement, not about what is left of it
                let was = e.hint.clone();
                crate::words::told(&mut e, &b.full, things);
                // the parser's own line may be an example: it says all that was sent, or makes what the statement lacks
                if e.hint == was && e.code != "E_WORD" {
                    let (full, lacks) = (&b.full, |l: &str| text::statements(l).iter().all(|s| matches!(kw(&s.1).as_str(), "mesh" | "mat") && makes(&s.1).iter().any(|n| mentions(&b.full, n, space(&s.1)))));
                    e.hint = proven(&was, &mut |l| (holds(l, full, &|_| false) || lacks(l)).then(|| l.to_string()));
                }
                no_wild_guess(&mut e);
                b.errs.push(e.clone());
                if let Some((l, from, to)) = better(&live[i].1, &e) {
                    live[i].1 = l.clone();
                    b.line = Some(l);
                    let t = text::tokens(&b.full);
                    b.full = t.iter().map(|t| if t.text == from { to.as_str() } else { t.text.as_str() }).collect::<Vec<_>>().join(" ");
                    continue;
                }
            }
            b.open = true;
            if let Some(l) = without(&live[i].1, &e).filter(|_| new) {
                live[i].1 = l;
                continue;
            }
            let gone = live.remove(i).1;
            hanging(&mut live, &gone, no, there, &mut out.hang);
        }
        if live.is_empty() {
            break;
        }
        if start.elapsed() > LONG {
            out.live = live;
            return Some(out);
        }
        es = run(live.clone());
    }
    for b in out.bad.values_mut().filter(|b| b.errs.len() > 1) {
        b.ways = crate::words::whole(&b.full, things);
    }
    out.sure = true;
    out.live = live;
    Some(out)
}

/// Take out of `live` what uses a name that only `gone` was to give.
fn hanging(live: &mut Vec<Stmt>, gone: &str, no: usize, there: &dyn Fn(&str, &str) -> bool, hang: &mut Vec<(usize, usize)>) {
    let mut todo = vec![gone.to_string()];
    while let Some(st) = todo.pop().filter(|s| !is_rm(s)) {
        let sp = space(&st);
        for n in makes(&st).into_iter().filter(|n| !there(sp, n)) {
            let (off, stay): (Vec<Stmt>, Vec<Stmt>) = std::mem::take(live).into_iter().partition(|s| !is_rm(&s.1) && mentions(&s.1, &n, sp));
            *live = stay;
            hang.extend(off.iter().map(|s| (s.0, no)));
            todo.extend(off.into_iter().map(|s| s.1));
        }
    }
}

/// The lines of a hint: what stands in backticks and is a whole statement, no form like `mesh NAME cube` or `cam=..`. What
/// is in quotes is somebody's text and no form.
fn is_line(l: &str) -> bool {
    let bare: String = l.split('"').step_by(2).collect();
    let form = ["NAME", "<", "=..", " ..", "…", "|"].iter().any(|f| bare.contains(f));
    let w = kw(l);
    !form && l.contains(' ') && (is_rm(l) || matches!(w.as_str(), "add" | "import" | "save" | "undo" | "key") || kiln_lang::keys::shape(&w).is_some())
}

/// Does `line` hold everything `st` asked for, but for the words that `own` says the answer is about?
fn holds(line: &str, st: &str, own: &dyn Fn(&str) -> bool) -> bool {
    let of: Vec<String> = text::statements(line).iter().flat_map(|s| text::tokens(&s.1)).map(|t| t.text).collect();
    let value = |t: &str| text::unquote(text::kv(t).map_or(t, |k| k.1));
    let has: Vec<String> = of.iter().map(|t| value(t)).collect();
    // `0.5,0,0` is in `0.5,0,0,0.4`, `4,4` in `0,0,0,4,4`, a surface `brick` in `mat Brick ..`
    let there = |v: &str| has.iter().any(|h| h.eq_ignore_ascii_case(v) || h.starts_with(&format!("{v},")) || h.ends_with(&format!(",{v}")) || h.split(',').any(|h| h == v));
    let t = text::tokens(st);
    // `A.pos=1,0,0`: no statement of Kiln, so no line is known to say the same
    if t.len() < 2 {
        return false;
    }
    let named = t.get(1).is_some_and(|t| text::kv(&t.text).is_none());
    // `rm material from Lamp`: the thing is what counts
    if is_rm(st) {
        return t.iter().skip(1).map(|t| value(&t.text)).any(|v| has.iter().any(|h| *h == v || h.starts_with(&format!("{v}."))));
    }
    t.iter().skip(if named { 2 } else { 1 }).map(|t| t.text.as_str()).all(|t| of.iter().any(|o| o == t) || there(&value(t)) || own(t))
}

/// Is the thing that `st` makes in this scene?
fn is_there(scene: &str, st: &str) -> bool {
    let sp = space(st);
    makes(st).iter().all(|n| scene.lines().any(|l| l.contains(n.as_str()) && space(l) == sp && makes(l).contains(n)))
}

/// Is `line` about the thing `st` is about, and about no other one of the scene? A mesh or a material that is new comes
/// only together with what uses it.
fn fair(line: &str, st: &str, things: &crate::words::Things) -> bool {
    let (all, sp) = (text::statements(line), space(st));
    let mut own = if is_rm(st) { removed(st) } else { makes(st) };
    let whole = |st: &str| kiln_lang::keys::shape(&kw(st)) == Some(kiln_lang::keys::Shape::One);
    let named = kw(st) == "key" || kiln_lang::keys::shape(&kw(st)).is_some() && !whole(st);
    own.extend(text::tokens(st).get(1).filter(|t| named && text::kv(&t.text).is_none()).map(|t| text::unquote(&t.text)));
    let its = |s: &Stmt| own.iter().any(|n| mentions(&s.1, n, sp) || is_rm(st) && mentions(&s.1, n, space(&s.1)) || kw(&s.1) == "strip" && makes(&s.1).iter().any(|m| m.starts_with(n.as_str())));
    // `render exposure=1` is about the whole scene, no other thing
    let about = own.is_empty() || all.iter().any(|s| its(s) || whole(&s.1));
    let over = |s: &Stmt| {
        let k = kw(&s.1);
        let its = |n: &String| own.contains(n) && (is_rm(st) || space(&s.1) == sp);
        matches!(k.as_str(), "mesh" | "mat" | "obj" | "light" | "cam") && makes(&s.1).iter().any(|n| !its(n) && things.stands(space(&s.1), n))
    };
    about && !all.iter().any(over)
}

/// Does `new` differ from `old` only in things that `line`, an answer to `st`, names? A new thing is called like the one
/// `st` is about.
fn only(old: &str, new: &str, line: &str, st: &str) -> bool {
    let (a, b): (BTreeSet<&str>, BTreeSet<&str>) = (old.lines().collect(), new.lines().collect());
    let own = text::tokens(st).get(1).filter(|t| text::kv(&t.text).is_none()).map(|t| text::unquote(&t.text));
    let said = |st: &str, n: &str| text::statements(st).iter().any(|s| ["", "mesh", "mat"].iter().any(|sp| mentions(&s.1, n, sp)));
    let adds = text::statements(line).iter().any(|s| kw(&s.1) == "add");
    let lost = if is_rm(st) { removed(st) } else { vec![] };
    a.symmetric_difference(&b).filter(|l| !matches!(kw(l).as_str(), "" | "scene" | "kiln")).all(|l| {
        // `key` writes tracks; `rm key Lamp` is answered with what takes those of the lamp away
        if kw(st) == "key" && matches!(kw(l).as_str(), "clip" | "track") || is_rm(st) && (kw(l) == "clip" || lost.iter().any(|n| mentions(l, n, ""))) {
            return true;
        }
        let t = text::tokens(l);
        let name = t.get(1).filter(|t| text::kv(&t.text).is_none()).map(|t| text::unquote(&t.text));
        let w = kw(l);
        let Some(n) = name else {
            return w == "render" || text::statements(line).iter().any(|s| kw(&s.1) == w || is_rm(&s.1) && removed(&s.1).contains(&w));
        };
        let there = a.iter().any(|x| kw(x) == w && text::tokens(x).get(1).is_some_and(|t| text::unquote(&t.text) == n));
        // `add lights=..` makes lamps with names of their own, `comp Edge vignette` an effect, `world sun=` turns the sun
        let own_work = text::statements(line).iter().any(|s| match kw(&s.1).as_str() {
            "add" => !there,
            "comp" => !there && w == "comp" && text::tokens(&s.1).get(1).is_some_and(|t| text::unquote(&t.text) == n),
            "world" => w == "light" && t.get(2).is_some_and(|t| t.text == "sun") && text::tokens(&s.1).iter().filter_map(|t| text::kv(&t.text)).any(|k| matches!(k.0, "sun" | "time")),
            _ => false,
        });
        if own_work {
            return true;
        }
        // an `add` line brings its own mesh and material: new ones, nothing that is there changes
        (adds && !there) || said(line, &n) && (said(st, &n) || match (w.as_str(), there) {
            ("cam", _) | ("mat" | "mesh", false) => true,
            (_, true) => false,
            (_, false) => own.as_ref().is_none_or(|o| n.starts_with(o.as_str())),
        })
    })
}

impl Found {
    /// Try every line the reply would print, in its place in the list; `run`: the scene as text, when the lines go in. A
    /// line stays when it goes in, does something, holds all that was sent, and is about the same thing and no other one
    /// that is there. One that makes only what the statement lacks (`mesh box cube`) gets the statement behind it. The
    /// words around a line stay.
    pub fn prove(&mut self, all: &[Stmt], things: &crate::words::Things, run: &mut dyn FnMut(Vec<Stmt>) -> Option<String>) {
        let start = Instant::now();
        let live = std::mem::take(&mut self.live);
        let with = |no: usize, l: Vec<String>| -> Vec<Stmt> {
            let at = |s: &Stmt| match s.0 == no {
                true => l.iter().map(|l| (no, l.clone())).collect(),
                false => live.iter().filter(|x| x.0 == s.0).cloned().collect::<Vec<_>>(),
            };
            all.iter().flat_map(at).collect()
        };
        for (no, b) in self.bad.iter_mut().take(SHOWN) {
            let mut base = None;
            let (was, full) = (&b.was, &b.full);
            let mut tried = |l: &str, own: &dyn Fn(&str) -> bool| {
                let both = format!("{l}; {full}");
                for l in [l, &both] {
                    if start.elapsed() > LONG {
                        return None;
                    }
                    if !holds(l, full, own) || !fair(l, full, things) {
                        continue;
                    }
                    let (st, said) = crate::words::read(text::statements(l), things);
                    let st: Vec<String> = st.into_iter().map(|s| s.1).collect();
                    let l = if said.is_empty() { l.to_string() } else { st.join("; ") };
                    // the edit of a film is not in the text of the scene
                    if [full, &l].iter().any(|l| kiln_lang::seq::is_seq_line(l)) {
                        match run(with(*no, st)) {
                            Some(_) => return Some(l),
                            None => continue,
                        }
                    }
                    let old = base.get_or_insert_with(|| run(with(*no, vec![]))).clone()?;
                    if run(with(*no, st)).is_some_and(|new| new != old && is_there(&new, full) && only(&old, &new, &l, was)) {
                        return Some(l);
                    }
                }
                None
            };
            let ways = std::mem::take(&mut b.ways);
            let any = |t: &str| b.errs.iter().any(|e| about(e, t));
            let ways: Vec<String> = ways.iter().filter_map(|(say, l)| Some(format!("{say}`{}`", tried(l, &any)?))).collect();
            if !ways.is_empty() {
                // what is only missing or left over because a word in doubt was taken off is no mistake of its own
                let doubt: Vec<String> = b.errs.iter().filter(|e| e.code == "E_WORD").map(|e| format!(" {}", e.msg)).collect();
                let key = |m: &str| m.split_once(" key '").and_then(|r| r.1.split('\'').next()).map(|k| format!(" {k}="));
                let follows = |e: &ToolError| e.msg.ends_with("sets nothing") || e.msg.contains(" needs ") || key(&e.msg).is_some_and(|k| doubt.iter().any(|d| d.contains(&k)));
                b.errs.retain(|e| doubt.is_empty() || e.code == "E_WORD" || !follows(e));
                if let [e] = &mut b.errs[..] {
                    e.hint = ways.join("; ");
                    continue;
                }
            }
            let n = b.errs.len();
            for (i, e) in b.errs.iter_mut().enumerate() {
                let own = e.clone();
                e.hint = proven(&e.hint, &mut |l| if ways.is_empty() { tried(l, &|t| about(&own, t)) } else { None });
                if e.hint.is_empty() {
                    e.hint = crate::words::in_words(&e.msg, full).unwrap_or("").into();
                }
                if !ways.is_empty() && i + 1 == n {
                    let sep = if e.hint.is_empty() { "" } else { "; " };
                    e.hint += &format!("{sep}all in one: {}", ways.join("; "));
                }
            }
        }
        self.live = live;
    }

    /// Numbers of the wrong lines.
    pub fn numbers(&self, l: &List) -> Vec<No> {
        self.bad.keys().map(|id| l.no(*id)).collect()
    }

    /// Numbers of the lines that hang on a wrong one.
    pub fn hanging(&self, l: &List) -> Vec<No> {
        self.hang.iter().map(|h| l.no(h.0)).collect()
    }

    /// The line to send for a wrong one: only what a trial run took.
    fn line(&self, b: &Bad) -> Option<String> {
        b.line.clone().filter(|_| self.sure && !b.open).map(|l| kiln_lang::code::unfold(&l))
    }

    /// The errors of one statement that is not held.
    pub fn errors(&self, l: &List) -> Vec<ToolError> {
        let one = |b: &Bad| {
            let fix = self.line(b);
            b.errs.iter().map(move |e| {
                let mut e = l.to_line(e.clone());
                if let Some(f) = &fix {
                    let near = e.hint.find(crate::near::ALSO).map_or("", |i| &e.hint[i..]);
                    e.hint = format!("send: {f}{near}");
                }
                e
            }).collect::<Vec<_>>()
        };
        self.bad.values().flat_map(one).collect()
    }

    /// The reply: nothing is in, how much is good, each mistake with its line, and how to go on. `new`: numbers of lines
    /// that came in with a correction.
    pub fn text(&self, l: &List, new: &[No]) -> String {
        let t = self.some(l, new, SHOWN);
        if t.len() > LONGEST { self.some(l, new, FEW) } else { t }
    }

    fn some(&self, l: &List, new: &[No], shown: usize) -> String {
        let mut t = format!("not in yet: {} of {} lines are good, held. Send only the wrong ones: `fix N: <line>` (`fix N: -` drops it, `fix` alone leaves all of them out)", l.lines.len() - self.bad.len(), l.lines.len());
        if l.counted {
            t += "; N counts the statements";
        }
        let mut hints = BTreeSet::new();
        for (id, b) in self.bad.iter().take(shown) {
            let (no, fix) = (l.no(*id), self.line(b));
            for e in &b.errs {
                let mut e = e.clone();
                // a long list of keys once
                if fix.is_some() || !hints.insert(e.hint.clone()) {
                    e.hint.clear();
                }
                // every line that is left was tried in this place
                e.hint = proven(&e.hint, &mut |x| Some(format!("fix {no}: {x}")));
                t += &format!("\n{}", l.say(&e));
            }
            if let Some(f) = fix {
                t += &format!("\nfix {no}: {f}");
            }
        }
        let more: Vec<No> = self.bad.keys().skip(shown).map(|id| l.no(*id)).collect();
        if !more.is_empty() {
            t += &format!("\nalso wrong: {}", numbers(&more));
        }
        let of: BTreeSet<usize> = self.hang.iter().map(|h| h.1).collect();
        for no in of {
            let v: Vec<No> = self.hang.iter().filter(|h| h.1 == no).map(|h| l.no(h.0)).collect();
            t += &format!("\nhang on {}, not looked at: {}", l.no(no), numbers(&v));
        }
        if !new.is_empty() {
            t += &format!("\nnew numbers:\n{}", l.show(new));
        }
        if !self.sure {
            t += "\nthere may be more mistakes: not all of it could be tried";
        }
        t
    }

    /// What `fix` alone leaves out: the wrong lines, whatever speaks of their things, and removals and library entries,
    /// which may have been meant only together with them.
    pub fn leave(&self, all: &[Stmt]) -> BTreeSet<usize> {
        leave(self.bad.keys().copied().collect(), all)
    }
}

fn leave(mut out: BTreeSet<usize>, all: &[Stmt]) -> BTreeSet<usize> {
    // `group Car {`: the lines up to its brace belong to it
    let mut deep = 0i32;
    for s in all {
        let more = s.1.matches('{').count() as i32 - s.1.matches('}').count() as i32;
        if deep > 0 || more > 0 && out.contains(&s.0) {
            out.insert(s.0);
            deep = (deep + more).max(0);
        }
    }
    loop {
        let names: Vec<(String, &str)> = all.iter().filter(|s| out.contains(&s.0) && !is_rm(&s.1)).flat_map(|s| makes(&s.1).into_iter().map(|n| (n, space(&s.1)))).collect();
        let more: Vec<usize> = all.iter().filter(|s| !out.contains(&s.0) && !is_rm(&s.1) && names.iter().any(|(n, sp)| mentions(&s.1, n, sp))).map(|s| s.0).collect();
        if more.is_empty() {
            break;
        }
        out.extend(more);
    }
    if all.iter().any(|s| out.contains(&s.0) && !is_rm(&s.1)) {
        out.extend(all.iter().filter(|s| is_rm(&s.1) || kw(&s.1) == "save").map(|s| s.0));
    }
    out
}

/// `3,4,9`.
fn numbers(v: &[No]) -> String {
    let v: BTreeSet<&No> = v.iter().collect();
    v.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(",")
}

/// Is this word of a statement what the error speaks of?
fn about(e: &ToolError, t: &str) -> bool {
    let named = |k: &str| {
        let k = k.trim_end_matches(['+', '-', '*', '/']);
        says(&e.msg, k) || e.msg.split(|c: char| !(c.is_alphanumeric() || c == '_')).next() == Some(k) || e.msg.contains(&format!("{k}="))
    };
    match text::kv(t) {
        Some((k, v)) => named(k) || says(&e.msg, v),
        // `light Fill softbox`: the word in the place of the type
        None => says(&e.msg, t) || e.msg == "light needs a type",
    }
}

/// The statement an error is about.
fn whose(live: &[Stmt], e: &ToolError) -> Option<usize> {
    if let Some((no, _)) = e.at {
        let no = no / STRIDE * STRIDE;
        return live.iter().any(|s| s.0 == no).then_some(no);
    }
    // `mesh M: no file ..`, `cam C: ..` name their line
    let own = |s: &&Stmt| makes(&s.1).iter().any(|n| e.msg.starts_with(&format!("{} {n}:", kw(&s.1))));
    // a line of the scene lost something it uses: the `rm` that took it
    let took = |s: &&Stmt| is_rm(&s.1) && removed(&s.1).iter().any(|n| says(&e.msg, n));
    live.iter().find(own).or(live.iter().find(took)).map(|s| s.0)
}

/// Several lines about one thing are one line for the parser, and the last of them counts: the wrong one is the first with
/// the word the error speaks of.
fn earlier(live: &[Stmt], no: usize, mut e: ToolError) -> (usize, ToolError) {
    // `got 'x'` of pos=0,0,x
    let has = |s: &&Stmt| text::tokens(&s.1).iter().skip(1).any(|t| text::kv(&t.text).is_some_and(|k| about(&e, &t.text) || k.1.split(',').any(|v| says(&e.msg, v))));
    let Some(own) = live.iter().find(|s| s.0 == no).filter(|s| !has(s) && !is_rm(&s.1)) else {
        return (no, e);
    };
    let same = |s: &&Stmt| kw(&s.1) == kw(&own.1) && makes(&s.1) == makes(&own.1);
    match live.iter().take_while(|s| s.0 != no).filter(same).find(has).map(|s| s.0) {
        Some(first) => {
            e.at = Some((first, 1));
            (first, e)
        }
        None => (no, e),
    }
}

/// `rm Leaf` while something still uses it: the parser misses `Leaf` in that line; what is wrong is the `rm`.
fn in_use(e: &mut ToolError, st: &str) {
    let Some((_, by)) = e.msg.split_once("(in scene line `").filter(|_| is_rm(st) && e.at.is_none()) else {
        return;
    };
    let by: String = by.chars().take_while(|c| *c != '`').collect();
    let head: Vec<&str> = by.split_whitespace().take(3).collect();
    let n = removed(st).into_iter().find(|n| says(&e.msg, n)).unwrap_or_default();
    e.hint = format!("change or remove that line in the same edit, or keep {n}");
    e.msg = format!("rm {n}: `{} ..` still uses it", head.join(" "));
}

/// The statement with the word the error is sure of; which word went, and what stands there now.
fn better(st: &str, e: &ToolError) -> Option<(String, String, String)> {
    let t = text::tokens(st);
    let at = spot(&t, e)?;
    let word = meant(e)?;
    let (k, v) = text::kv(&t[at].text)?;
    // `scale*=2` is no `scale=2`
    let sign = |w: &str| w.ends_with(['*', '-', '/']);
    let (key, plus) = k.strip_suffix('+').map_or((k, ""), |k| (k, "+"));
    let new = match () {
        // the key is there already, with another value
        _ if says(&e.msg, k) && t.iter().any(|t| text::kv(&t.text).is_some_and(|x| x.0 == word)) => return None,
        _ if says(&e.msg, k) && !sign(k) && key != word && crate::words::close(key, word) => format!("{word}{plus}={v}"),
        _ if says(&e.msg, v) && !crate::words::apart(v, word) && crate::words::close(v, word) => format!("{k}={}", text::quote(word)),
        _ => return None,
    };
    let l: Vec<&str> = t.iter().enumerate().map(|(i, t)| if i == at { new.as_str() } else { t.text.as_str() }).collect();
    Some((l.join(" "), t[at].text.clone(), new.clone()))
}

/// The statement without the key the error is about, to look at the rest of it.
fn without(st: &str, e: &ToolError) -> Option<String> {
    let t = text::tokens(st);
    let at = spot(&t, e).filter(|i| text::kv(&t[*i].text).is_some_and(|k| !FIRM.contains(&k.0)))?;
    let rest: Vec<&str> = t.iter().enumerate().filter(|(i, _)| *i != at).map(|(_, t)| t.text.as_str()).collect();
    (!text::is_code(st) && rest.iter().any(|w| text::kv(w).is_some())).then(|| rest.join(" "))
}

fn kw(st: &str) -> String {
    st.split_whitespace().next().map(text::keyword).unwrap_or_default()
}

pub(crate) fn is_rm(st: &str) -> bool {
    matches!(kw(st).as_str(), "rm" | "remove" | "delete" | "del")
}

/// Names a statement gives.
fn makes(st: &str) -> Vec<String> {
    let t = text::tokens(st);
    let mut v: Vec<String> = t.iter().filter_map(|t| text::kv(&t.text)).filter(|k| k.0 == "name").map(|k| text::unquote(k.1)).collect();
    if !is_rm(st) && kw(st) != "add" {
        v.extend(match text::key(&t) {
            Some(text::Key::Ent(_, n)) => Some(n),
            _ => None,
        });
    }
    v
}

/// The names of an edit, the statement and the kind: `obj` for everything that stands in the scene.
pub fn made(st: &[Stmt]) -> Vec<(usize, &'static str, String)> {
    let kind = |s: &Stmt| match kw(&s.1).as_str() {
        "mesh" => "mesh",
        "mat" => "mat",
        _ => "obj",
    };
    let own = |s: &&Stmt| matches!(kw(&s.1).as_str(), "mesh" | "mat" | "obj" | "light" | "cam" | "add");
    st.iter().filter(own).flat_map(|s| makes(&s.1).into_iter().map(move |n| (s.0, kind(s), n))).collect()
}

/// Names an `rm` takes away.
fn removed(st: &str) -> Vec<String> {
    let t = text::tokens(st);
    let v: Vec<String> = t.iter().skip(1).map(|t| text::unquote(&t.text)).collect();
    // `rm mat red`: the kind is no name
    let kind = |w: &String| v.len() > 1 && kiln_lang::keys::shape(&text::keyword(w)).is_some();
    v.iter().filter(|w| !kind(w)).cloned().collect()
}

/// The token an error is about: the one at its column, or the only one with the key it quotes. Statements are changed on
/// their way to the parser, so a column alone proves nothing.
fn spot(t: &[text::Tok], e: &ToolError) -> Option<usize> {
    let col = e.at.map(|a| a.1).filter(|c| *c > 1);
    let about = |t: &text::Tok| {
        let (k, v) = text::kv(&t.text).unwrap_or((&t.text, ""));
        says(&e.msg, k) || says(&e.msg, v) || e.msg.split(|c: char| !(c.is_alphanumeric() || c == '_')).any(|w| w == k)
    };
    // at the key or at its value
    let on = |t: &text::Tok| col.is_some_and(|c| (t.col..t.col + t.text.chars().count()).contains(&c));
    if let Some(i) = t.iter().position(|t| on(t) && about(t)) {
        return Some(i);
    }
    // `rotation=0,0,1.5: radians or degrees?`
    let begins = |k: &str| e.msg.strip_prefix(k).is_some_and(|r| r.starts_with('='));
    let mut of = (1..t.len()).filter(|i| text::kv(&t[*i].text).is_some_and(|k| says(&e.msg, k.0) || begins(k.0)));
    of.next().filter(|_| of.next().is_none())
}

/// Where a statement's name counts: a mesh, a material and a thing may be called the same.
fn space(st: &str) -> &'static str {
    match kw(st).as_str() {
        "mesh" => "mesh",
        "mat" => "mat",
        _ => "",
    }
}

/// Does a statement speak of the `n` of space `sp`: as its subject, as a value, as `n.pos`?
pub(crate) fn mentions(st: &str, n: &str, sp: &str) -> bool {
    let own = |v: &str| {
        let part = |c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.'));
        let v = text::unquote(v);
        v == n || v.split(part).any(|w| w == n || w.strip_prefix(n).is_some_and(|r| r.starts_with('.')))
    };
    // `mesh Wall cube`, `light L area`: the word after the name says what it is
    let kind = matches!(kw(st).as_str(), "mesh" | "light" | "body" | "cloth" | "joint" | "con" | "force");
    text::tokens(st).iter().enumerate().skip(1).any(|(i, t)| match text::kv(&t.text) {
        Some((k, _)) if WORDS.contains(&k) => false,
        Some(("mesh", v)) => sp == "mesh" && own(v),
        Some(("mat", v)) => sp == "mat" && own(v),
        Some((_, v)) => own(v),
        None => (i > 1 && !(kind && i == 2) || i == 1 && space(st) == sp) && own(&t.text),
    })
}

/// Does a message quote `n`?
fn says(msg: &str, n: &str) -> bool {
    let n = text::unquote(n);
    !n.is_empty() && (msg.contains(&format!("'{n}'")) || msg.contains(&format!("\"{n}\"")))
}

/// The word an error thinks was meant.
fn meant(e: &ToolError) -> Option<&str> {
    e.hint.split("did you mean '").nth(1)?.split('\'').next()
}

/// Take a guess back that is far from what was written: nobody who writes `start=` means `sat=`.
fn no_wild_guess(e: &mut ToolError) {
    if !e.msg.starts_with("unknown ") || !e.msg.contains("key '") {
        return;
    }
    let far = |w: &str| e.msg.split('\'').nth(1).is_some_and(|got| !crate::words::close(got, w));
    let Some(w) = meant(e).filter(|w| far(w)) else {
        return;
    };
    let rest = e.hint.replacen(&format!("did you mean '{w}'?"), "", 1);
    let rest = rest.trim_start_matches([';', ' ']);
    if !rest.is_empty() {
        e.hint = rest.to_string();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_mentions() {
        assert_eq!(makes("add part=table name=\"My Desk\" at=0,0,0"), ["My Desk"]);
        assert_eq!(makes("obj Ball mesh=b mat=Red"), ["Ball"]);
        assert_eq!(removed("rm mat red blue"), ["red", "blue"]);
        assert!(mentions("obj Ball mesh=b mat=Red,Blue", "Blue", "mat"));
        assert!(mentions("track Go Ball.pos linear 1:0,0,0", "Ball", ""));
        assert!(!mentions("obj Ball2 mesh=b", "Ball", ""));
        assert!(!mentions("add part=table name=Desk", "table", ""));
        assert!(!mentions("mesh Ball sphere r=1", "Ball", "") && mentions("mesh Ball sphere r=1", "Ball", "mesh"));
        // a key for one axis, a no and a += are no slips
        for (l, k, w) in [("mesh Card plane size_y=4", "size_y", "size"), ("obj A no_shadow=true", "no_shadow", "shadow"), ("key A frame=1 pos+=0,0,1", "pos+", "pos")] {
            let e = ToolError::new("E_PARSE", format!("unknown key '{k}'"), format!("did you mean '{w}'?")).at(1, 1);
            assert_eq!(better(l, &e), None, "{l}");
        }
        let e = ToolError::new("E_PARSE", "unknown key 'psos+'", "did you mean 'pos'?").at(1, 1);
        assert_eq!(better("obj A psos+=0,0,1", &e).map(|b| b.0).as_deref(), Some("obj A pos+=0,0,1"));
        assert!(!mentions("mesh wall cube size=3", "cube", "mesh") && !mentions("light L area power=5", "area", ""));
    }
}

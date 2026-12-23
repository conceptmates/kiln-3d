//! `code` lines: `code City seed=4 { ... }`, `code Wave verts on=Sea amp=0.2 { ... }`, `code Tree file=tree.kc`.
//! The text between the braces is Kiln code ([`kiln_ir::code`]); it is kept byte for byte.
use crate::lex::{split, unquote, Tok};
use crate::parse::suggest;
use crate::Error;
use kiln_ir::code::{body_end, parse, parse_expr, CodeError, CodeKind, Place};
use kiln_ir::{Code, Scene};

const USAGE: &str = "code City seed=4 { for i in 0..9 { box(pos=[i, 0, 0]) } }";

/// A block cut out of the text.
pub(crate) struct Body {
    text: String,
    place: Place,
    end: Result<(), usize>,
    /// Line breaks before the brace.
    brace: usize,
}

/// Mark that stands for block `n` in the text [`extract`] gives.
const MARK: char = '\u{1}';

/// Position of the `{` that opens the block of a `code` line: at the start of a word, outside quotes and brackets.
fn open(l: &str) -> Option<usize> {
    let (mut q, mut esc, mut prev, mut depth) = (false, false, ' ', 0);
    for (i, c) in l.char_indices() {
        if q {
            q = esc || c != '"';
            esc = c == '\\' && !esc;
        } else {
            match c {
                '"' => q = true,
                '{' if depth == 0 && !matches!(prev, '=' | ',' | ':') => return Some(i),
                '{' | '[' | '(' => depth += 1,
                '}' | ']' | ')' => depth -= 1,
                '#' if prev.is_whitespace() => return None,
                _ => {}
            }
        }
        if !c.is_whitespace() || prev != '=' {
            prev = c;
        }
    }
    None
}

fn is_code(l: &str) -> bool {
    l.split([' ', '\t'])
        .find(|w| !w.is_empty())
        .is_some_and(|w| w.eq_ignore_ascii_case("code"))
}

/// Where the block of the `code` line at the start of `rest` opens; `n`: length of that line.
fn brace(rest: &str, n: usize) -> Option<usize> {
    let line = &rest[..n];
    open(line).or_else(|| {
        // it may stand on the next line
        let next = &rest[n..];
        let ws = next.len() - next.trim_start().len();
        let may = line.ends_with('\n') && !line.contains("file=");
        (may && next.trim_start().starts_with('{')).then_some(n + ws)
    })
}

/// The statements and other lines of a file, each with its line end; a `code` block and its header are one piece, and so is
/// a `mat` or `shader` over several lines. Put together again they are the file, byte for byte (what [`fold`] does not promise: it tidies the header).
///
/// ```
/// let s = "obj A\r\ncode C  \n{\r\n  x = 1\n}  # end\nobj B";
/// let v = kiln_lang::code::pieces(s);
/// assert_eq!(v, ["obj A\r\n", "code C  \n{\r\n  x = 1\n}  # end\n", "obj B"]);
/// let s = "mat A {\n  rough = 0.5 # 5\" {\n} metal=1 # note\nobj B";
/// assert_eq!(kiln_lang::code::pieces(s).len(), 2);
/// ```
pub fn pieces(src: &str) -> Vec<&str> {
    let (mut out, mut rest) = (vec![], src);
    // lines that go on a material block
    let more = match src.lines().any(crate::matgraph::starts) {
        true => crate::matgraph::inside(src, &inside(src)),
        false => vec![],
    };
    let mut no = 0;
    while !rest.is_empty() {
        let mut n = rest.find('\n').map_or(rest.len(), |i| i + 1);
        while more.get(no + 1) == Some(&true) && n < rest.len() {
            n += rest[n..].find('\n').map_or(rest.len() - n, |i| i + 1);
            no += 1;
        }
        let block = is_code(&rest[..n]).then_some(n);
        let end = block.and_then(|n| brace(rest, n)).map(|b| {
            let body = &rest[b + 1..];
            let last = body_end(body).ok().and_then(|k| body.char_indices().nth(k));
            let last = last.map_or(rest.len(), |x| b + 1 + x.0);
            rest[last..].find('\n').map_or(rest.len(), |i| last + i + 1)
        });
        let (a, b) = rest.split_at(end.unwrap_or(n));
        no += if end.is_some() { a.matches('\n').count() } else { 1 };
        out.push(a);
        rest = b;
    }
    out
}

/// Cut the blocks of `code` lines out of `src`, each replaced by a mark and its line breaks, so all other lines keep
/// their numbers. `None`: there are none.
pub(crate) fn extract(src: &str) -> Option<(String, Vec<Body>)> {
    if !src.lines().any(is_code) {
        return None;
    }
    let (mut out, mut bodies) = (String::with_capacity(src.len()), vec![]);
    let (mut rest, mut no) = (src, 1);
    while !rest.is_empty() {
        let n = rest.find('\n').map_or(rest.len(), |i| i + 1);
        let line = &rest[..n];
        let mut head = n;
        if is_code(line) {
            if let Some(b) = brace(rest, n) {
                let start = b + 1;
                let nl = rest[..start].matches('\n').count();
                let col = rest[..start]
                    .rsplit('\n')
                    .next()
                    .unwrap_or("")
                    .chars()
                    .count()
                    + 1;
                let end = body_end(&rest[start..]);
                let len = match end {
                    Ok(k) => rest[start..]
                        .char_indices()
                        .nth(k)
                        .map_or(rest.len() - start, |x| x.0),
                    Err(_) => rest.len() - start,
                };
                let text = &rest[start..start + len];
                out.push_str(rest[..b].trim_end());
                out.push_str(&format!(" {MARK}{}", bodies.len()));
                bodies.push(Body {
                    text: text.into(),
                    place: Place(no + nl, col),
                    end: end.map(|_| ()),
                    brace: nl,
                });
                // what follows the brace stays on the block's last line
                let after = (start + len + end.is_ok() as usize).min(rest.len());
                let tail = rest[after..]
                    .find('\n')
                    .map_or(rest.len(), |i| after + i + 1);
                let lines = rest[..after].matches('\n').count();
                out.push(' ');
                out.push_str(rest[after..tail].trim_end_matches(['\n', '\r']));
                (0..lines + usize::from(rest[after..tail].ends_with('\n')))
                    .for_each(|_| out.push('\n'));
                head = tail;
                no += rest[..tail].matches('\n').count();
                rest = &rest[head..];
                continue;
            }
        }
        out.push_str(&rest[..head]);
        no += 1;
        rest = &rest[head..];
    }
    Some((out, bodies))
}

/// The value of a parameter: `1,2,3` without brackets is a vector, as on other lines.
fn value(t: &str) -> String {
    let tok = Tok {
        text: t.into(),
        col: 1,
    };
    if !t.starts_with(['[', '(', '{', '"']) && split(&tok, ',').len() > 1 {
        format!("[{t}]")
    } else {
        t.into()
    }
}

/// A `code` line; `kv` in file order.
pub(crate) fn line(
    no: usize,
    kw_col: usize,
    pos: &[Tok],
    kv: &[(Tok, Tok)],
    bodies: &[Body],
    s: &mut Scene,
    errs: &mut Vec<Error>,
) {
    let mut c = Code::default();
    let mut body = None;
    let mut kind = None;
    for (i, t) in pos.iter().enumerate() {
        if let Some(n) = t.text.strip_prefix(MARK) {
            body = n.parse::<usize>().ok().and_then(|n| bodies.get(n));
            if let Some(x) = pos.get(i + 1) {
                errs.push(Error::new(
                    no,
                    x.col,
                    format!("unexpected '{}' after the block", x.text),
                    "the next statement goes on its own line",
                ));
            }
            break;
        }
        let w = t.text.to_lowercase();
        if i == 0 {
            c.name = unquote(t, no).unwrap_or_default();
        } else if let Some(k) = CodeKind::NAMES.iter().position(|n| *n == w) {
            if kind.is_some() {
                errs.push(Error::new(
                    no,
                    t.col,
                    format!("second kind '{w}'"),
                    "one of build, frame, verts, sim",
                ));
            }
            kind = Some(
                [
                    CodeKind::Build,
                    CodeKind::Frame,
                    CodeKind::Verts,
                    CodeKind::Sim,
                ][k],
            );
        } else {
            errs.push(Error::new(
                no,
                t.col,
                format!("unknown word '{}'", t.text),
                suggest(&w, CodeKind::NAMES.iter().copied()),
            ));
        }
    }
    c.kind = kind.unwrap_or_default();
    if c.name.is_empty() {
        errs.push(Error::new(no, kw_col, "code needs a name", USAGE));
        return;
    }
    if s.code.iter().any(|x| x.name == c.name) {
        errs.push(Error::new(
            no,
            pos[0].col,
            format!("second code '{}'", c.name),
            "names are unique",
        ));
    }
    for (k, v) in kv {
        let name = k.text.as_str();
        match name {
            "on" => {
                c.on = split(v, ',')
                    .iter()
                    .filter_map(|t| unquote(t, no).ok())
                    .filter(|n| !n.is_empty())
                    .collect()
            }
            "file" => c.file = unquote(v, no).ok(),
            _ => {
                let ok = name.chars().enumerate().all(|(i, c)| {
                    c.is_ascii_alphabetic() || c == '_' || (i > 0 && c.is_ascii_digit())
                });
                if !ok {
                    errs.push(Error::new(
                        no,
                        k.col,
                        format!("bad parameter name '{name}'"),
                        "letters, digits and _",
                    ));
                } else if c.params.iter().any(|p| p.0 == name) {
                    errs.push(Error::new(
                        no,
                        k.col,
                        format!("second {name}="),
                        "give each parameter once",
                    ));
                } else if let Err(e) = parse_expr(&value(&v.text)) {
                    errs.push(Error::new(no, v.col + e.at, e.msg, e.hint));
                }
                c.params.push((name.into(), v.text.clone()));
            }
        }
    }
    if matches!(c.kind, CodeKind::Verts) && c.on.is_empty() {
        errs.push(Error::new(
            no,
            kw_col,
            "verts code needs the objects it moves",
            "code Wave verts on=Sea { pos.z += 0.2*sin(pos.x*3 + time*2) }",
        ));
    }
    if c.kind == CodeKind::Build && !c.on.is_empty() {
        errs.push(Error::new(
            no,
            kw_col,
            "on= is for code that runs every frame",
            "code X frame on=Ball { ... }, or verts to move its vertices",
        ));
    }
    match (body, &c.file) {
        (Some(_), Some(_)) => errs.push(Error::new(
            no,
            kw_col,
            "code has both a block and file=",
            "keep one of them",
        )),
        (None, None) => errs.push(Error::new(no, kw_col, "code needs a block or file=", USAGE)),
        (Some(b), None) => {
            c.text = b.text.clone();
            c.place = b.place;
            let r = match b.end {
                Ok(()) => parse(&b.text).map(|_| ()),
                Err(0) => Err(CodeError::new(
                    0,
                    "the block never closes",
                    "every { needs a }",
                )),
                Err(at) => Err(CodeError::new(
                    at,
                    "this string or comment never closes",
                    "close it on the same line",
                )),
            };
            if let Err(e) = r {
                let (l, col) = e.line_col(&b.text, b.place);
                errs.push(Error::new(l, col, e.msg, e.hint));
            }
        }
        (None, Some(_)) => {}
    }
    s.code.push(c);
}

/// Parameters as expressions, checked when the line was parsed.
///
/// ```
/// let s = kiln_lang::parse("code C n=3 at=0,0,1 { log(n) }").unwrap();
/// assert_eq!(kiln_lang::code::params(&s.code[0]).len(), 2);
/// ```
pub fn params(c: &Code) -> Vec<(String, kiln_ir::code::Ex)> {
    c.params
        .iter()
        .filter_map(|(k, v)| parse_expr(&value(v)).ok().map(|e| (k.clone(), e)))
        .collect()
}

/// What a key of a statement takes when code gives it (see [`takes`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Takes {
    Num,
    Vec,
    /// Two numbers.
    Vec2,
    /// A name, word or list of names.
    Word,
    /// Text in quotes.
    Text,
    Bool,
    Any,
}

/// The `.kiln` statement `kw` names (`material` is `mat`), when code can write it as a call.
///
/// ```
/// assert_eq!(kiln_lang::code::statement("camera"), Some("cam"));
/// assert_eq!(kiln_lang::code::statement("code"), None);
/// ```
pub fn statement(kw: &str) -> Option<&'static str> {
    let kw = crate::schema::KW_ALIASES
        .iter()
        .find(|a| a.0 == kw)
        .map_or(kw, |a| a.1);
    crate::schema::schema(kw)
        .map(|s| s.kw)
        .filter(|k| !matches!(*k, "code" | "scene" | "extra" | "track"))
}

/// Key `key` of statement `kw`: its canonical name and what it takes. Statements with free keys take any.
///
/// ```
/// use kiln_lang::code::{takes, Takes};
/// assert_eq!(takes("obj", "location"), Some(("pos".into(), Takes::Vec)));
/// assert_eq!(takes("obj", "colr"), None);
/// ```
pub fn takes(kw: &str, key: &str) -> Option<(String, Takes)> {
    use crate::schema::T;
    let s = crate::schema::schema(kw)?;
    if s.keys.is_empty() {
        return Some((key.into(), Takes::Any));
    }
    let k = s.canon(key);
    let t = match s.ty(k)? {
        T::Num | T::Int | T::Ang => Takes::Num,
        T::V3 | T::Ang3 | T::Col => Takes::Vec,
        T::V2 | T::NRange => Takes::Vec2,
        T::Bool => Takes::Bool,
        T::Str => Takes::Text,
        T::Name | T::Names | T::Text | T::Enum(_) => Takes::Word,
        _ => Takes::Any,
    };
    Some((k.into(), t))
}

/// All keys of a statement.
pub fn keys(kw: &str) -> Vec<&'static str> {
    crate::schema::schema(kw).map_or(vec![], |s| s.keys.iter().map(|k| k.0.as_str()).collect())
}

/// Parameter keys of a primitive (`sphere`: r seg rings).
pub fn prim_keys(prim: &str) -> Vec<&'static str> {
    crate::schema::PRIM_KEYS
        .iter()
        .find(|p| p.0 == prim)
        .map_or(vec![], |p| p.1.iter().map(|k| k.0).collect())
}

pub(crate) fn print(s: &Scene) -> String {
    let mut t = String::new();
    for c in &s.code {
        t += &format!("code {}", crate::print::name(&c.name));
        if c.kind != CodeKind::Build {
            t += &format!(" {}", c.kind.name());
        }
        if !c.on.is_empty() {
            let q = |n: &String| {
                if n.contains([' ', ',', '"', '#', '=', '{']) {
                    crate::print::quote(n)
                } else {
                    n.clone()
                }
            };
            t += &format!(" on={}", c.on.iter().map(q).collect::<Vec<_>>().join(","));
        }
        for (k, v) in &c.params {
            t += &format!(" {k}={v}");
        }
        match &c.file {
            Some(f) => t += &format!(" file={}\n", crate::print::quote(f)),
            None => t += &format!(" {{{}}}\n", c.text),
        }
    }
    t
}

// ---------------------------------------------------------------- one line per block, for tools that work by line

/// Stands for a line break inside a block, in folded text.
pub const FOLD: char = '\u{2}';

/// `src` with every `code` block on one line; [`FOLD`] stands for its line breaks. [`unfold`] undoes it. So with a `mat` or
/// `shader` over several lines, but for the comments in it.
///
/// ```
/// let s = "obj A\ncode C {\n  x = 1\n}\nobj B\n";
/// let f = kiln_lang::code::fold(s);
/// assert_eq!(f.lines().count(), 3);
/// assert_eq!(kiln_lang::code::unfold(&f), s);
/// let f = kiln_lang::code::fold("mat A {\n  rough = 1 # high {\n}\nobj B\n");
/// assert_eq!(kiln_lang::code::unfold(&f), "mat A {\n  rough = 1 \n}\nobj B\n");
/// // a comment in a block says nothing about the blocks after it
/// let s = "code C {\n  // four { boxes\n  x = 1 # }\n}\nmat A {\n  base = #00ff00\n  rough = 0.2\n}\nobj B\n";
/// let f = kiln_lang::code::fold(s);
/// assert_eq!((f.lines().count(), kiln_lang::code::unfold(&f)), (3, s.to_string()));
/// ```
pub fn fold(src: &str) -> String {
    if !src.lines().any(crate::matgraph::starts) {
        return fold_code(src);
    }
    // each piece by itself: a `//` in a code block on one line would hide the brace that ends it
    let one = |p: &str| {
        let body = p.trim_end_matches(['\n', '\r']);
        match body.contains('\n') {
            true if is_code(body) => fold_code(p),
            true if crate::matgraph::starts(body) => crate::matgraph::lines(body)[0].text.replace('\n', &FOLD.to_string()) + &p[body.len()..],
            _ => p.to_string(),
        }
    };
    pieces(src).into_iter().map(one).collect()
}

fn fold_code(src: &str) -> String {
    let Some((text, bodies)) = extract(src) else {
        return src.to_string();
    };
    let mut out = String::with_capacity(src.len());
    let mut skip = 0;
    for l in text.split_inclusive('\n') {
        if skip > 0 && l == "\n" {
            skip -= 1;
            continue;
        }
        let at = l.find(MARK).and_then(|a| {
            l[a + 1..]
                .split(' ')
                .next()?
                .parse::<usize>()
                .ok()
                .map(|n| (a, n))
        });
        let Some((a, n)) = at else {
            out.push_str(l);
            continue;
        };
        let b = &bodies[n];
        out.push_str(&l[..a]);
        out.push('{');
        out.push_str(&b.text.replace('\n', &FOLD.to_string()));
        if b.end.is_ok() {
            out.push('}');
        }
        let rest = &l[a + 1 + n.to_string().len()..];
        out.push_str(rest.strip_prefix(' ').unwrap_or(rest));
        skip = b.text.matches('\n').count() + b.brace;
    }
    if skip > 0 && out.ends_with('\n') {
        out.pop(); // the source has no line break after its last block
    }
    out
}

/// See [`fold`].
pub fn unfold(s: &str) -> String {
    s.replace(FOLD, "\n")
}

/// Lines of `src` that start inside a `code` block.
pub(crate) fn inside(src: &str) -> Vec<bool> {
    let mut v = vec![false; src.lines().count() + 1];
    for b in extract(src).map(|e| e.1).unwrap_or_default() {
        for k in 0..b.text.matches('\n').count() {
            if let Some(x) = v.get_mut(b.place.0 + k) {
                *x = true;
            }
        }
    }
    v
}

/// Merge an edit of a `code` line into the line: a block replaces the block, given keys and words replace the old
/// ones, `key=` alone removes a parameter. Both may be folded.
///
/// ```
/// use kiln_lang::code::merge;
/// assert_eq!(merge("code A n=3 { box() }", "code A n=4 k=1"), "code A n=4 k=1 { box() }");
/// assert_eq!(merge("code A n=3 { box() }", "code A { box(size=n) }"), "code A n=3 { box(size=n) }");
/// ```
pub fn merge(old: &str, new: &str) -> String {
    let cut = |l: &str| {
        open(l).map_or((l.trim_end().to_string(), None), |i| {
            (l[..i].trim_end().to_string(), Some(l[i..].to_string()))
        })
    };
    let ((oh, ob), (nh, nb)) = (cut(old), cut(new));
    let toks = |s: &str| -> Vec<String> {
        crate::edit::tokens(s)
            .into_iter()
            .skip(2)
            .map(|t| t.text)
            .collect()
    };
    let mut keys = toks(&oh);
    let name = |t: &str| crate::edit::split_kv(t).map(|k| k.0.to_string());
    for t in toks(&nh) {
        let k = name(&t);
        let empty = crate::edit::split_kv(&t).is_some_and(|k| k.1.is_empty());
        match keys.iter().position(|o| name(o) == k) {
            Some(i) if empty => drop(keys.remove(i)),
            Some(i) => keys[i] = t,
            None if empty => {}
            None if k.is_none() => keys.insert(0, t),
            None => keys.push(t),
        }
    }
    let file = |k: &[String]| k.iter().any(|t| t.starts_with("file="));
    if nb.is_some() && file(&keys) {
        keys.retain(|t| !t.starts_with("file="));
    }
    let head: Vec<String> = crate::edit::tokens(&nh)
        .into_iter()
        .take(2)
        .map(|t| t.text)
        .chain(keys)
        .collect();
    let body = nb.or(ob.filter(|_| !file(&toks(&nh))));
    body.map_or(head.join(" "), |b| format!("{} {b}", head.join(" ")))
}

#[cfg(test)]
mod tests {
    use crate::{parse, print};

    #[test]
    fn blocks_keep_their_bytes() {
        let src = "kiln 1\nscene s\ncode City seed=4 at=0,0,1 {\n\tfor i in 0..3 { # a } in a comment\n    log(\"}{i}\")  \n\n  }\n}\nobj After pos=1,0,0\ncode One { x = {a=1} } # note\ncode Two frame on=After,\"A b\"\n{ After.pos.z = time }\ncode F file=a.kc n=3\n";
        let s = parse(src).unwrap_or_else(|e| panic!("{e:?}"));
        assert_eq!(s.code.len(), 4);
        assert_eq!(
            s.code[0].text,
            "\n\tfor i in 0..3 { # a } in a comment\n    log(\"}{i}\")  \n\n  }\n"
        );
        assert_eq!((s.code[1].place.0, s.code[2].place.0), (10, 12));
        assert_eq!(s.objects.len(), 1);
        let t = print(&s);
        let s2 = parse(&t).unwrap_or_else(|e| panic!("{e:?}\n{t}"));
        assert_eq!(s.code, s2.code);
        assert_eq!(print(&s2), t);
    }

    #[test]
    fn mistakes_are_placed_in_the_file() {
        let e = |s: &str| parse(s).unwrap_err()[0].to_string();
        assert!(
            e("scene s\ncode A {\n  x = 1\n  y = (2\n}\n").starts_with("5:"),
            "{}",
            e("scene s\ncode A {\n  x = 1\n  y = (2\n}\n")
        );
        assert!(
            e("code A { x = 1 +* 2 }").starts_with("1:17: unexpected '*'"),
            "{}",
            e("code A { x = 1 +* 2 }")
        );
        assert!(e("scene s\ncode A { x = 1\nobj B\n").contains("2:9: the block never closes"));
        assert!(e("code A\n").contains("needs a block or file="));
        assert!(e("code A verts { }").contains("needs the objects"));
        assert!(e("code A vrts { }").contains("did you mean 'verts'"));
        assert!(e("code A n=1 n=2 { }").contains("second n="));
        assert!(
            e("code A n=(1 { }").contains("unclosed") || e("code A n=1+ { }").contains("too early")
        );
        assert!(e("code A { }\ncode A { }").contains("second code 'A'"));
        // the lines after a broken block are still numbered right
        assert!(e("code A {\n\n}\nobj B mesh=no\n").starts_with("4:"));
    }

    #[test]
    fn folding_gives_the_same_text() {
        for s in [
            "",
            "obj A\n",
            "code A { }\n",
            "code A n=1\n{\n a = \"}\"\n\n}\n\nobj B\ncode C {\n}",
            "code A {\n x\n} # c\nobj B\n",
            "code A {\n never",
        ] {
            let f = super::fold(s);
            let want = s.replace("\n{", " {");
            assert_eq!(super::unfold(&f), want, "{f:?}");
        }
        assert_eq!(
            super::inside("obj A\ncode B {\n cut 3\n}\nobj C\n")[..5],
            [false, false, true, true, false]
        );
        let d =
            crate::seq::parse_doc("code B {\n strip = 3\n sound = 1\n log(strip)\n}\n").unwrap();
        assert!(d.scene.unwrap().code[0].text.contains("sound = 1"));
    }

    #[test]
    fn more_lines_onto_a_scene() {
        let s = parse("scene s\nmat Red base=1,0,0\nworld color=1,1,1 hdri=\"a.hdr\"\nobj A\n")
            .unwrap();
        let t = crate::parse_onto(
            s.clone(),
            "mesh B cube size=1 mat=Red\nobj C mesh=B parent=A",
        )
        .unwrap();
        assert_eq!(
            (t.objects.len(), t.materials.len(), t.world.hdri.is_some()),
            (2, 1, true)
        );
        assert!(t.objects[1].parent == Some(t.objects[0].id));
        assert!(crate::parse_onto(s.clone(), "obj A").unwrap_err()[0]
            .msg
            .contains("duplicate"));
    }
}

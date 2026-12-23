//! Material graphs on `mat` lines and `shader` lines (parsed and checked by `kiln-mat`).
//!
//! - `mat Bark { n = noise(obj, scale=4); base = ramp(n, #2b1a10, #8a6a4a) } metal=0`: statements split by `;` or
//!   lines, the block may span lines
//! - `shader wood(scale=1, dark=#2b1a10) { ... }` defines a reusable one, `mat Floor wood(scale=2) rough=0.4` uses it
use crate::lex::Tok;
use crate::print::name;
use crate::Error;
use kiln_ir::{MatDef, MatGraph, Scene};

/// A statement and where each of its characters is in the source (line, column).
pub(crate) struct Logical {
    pub no: usize,
    pub text: String,
    /// (character offset, line, column) at the start of every joined line.
    pub map: Vec<(usize, usize, usize)>,
}

/// Source lines, with the lines of an open `mat` / `shader` block joined by newlines, comments of those statements left out:
/// they may hold any bracket or quote. Outside brackets `#` starts a comment before any word, as in [`crate::lex`]; inside a
/// block, as in `kiln-mat`, `//` does and a `#` that no colour follows.
pub(crate) fn lines(src: &str) -> Vec<Logical> {
    let mut out: Vec<Logical> = vec![];
    let (mut block, mut round) = (0i32, 0i32);
    for (i, l) in src.lines().enumerate() {
        if block > 0 {
            let cur = out.last_mut().expect("an open block");
            cur.text.push('\n');
            cur.map.push((cur.text.chars().count(), i + 1, 1));
        } else {
            let w = l.split_whitespace().next().unwrap_or("").to_lowercase();
            out.push(Logical { no: i + 1, text: String::new(), map: vec![(0, i + 1, 1)] });
            if !["mat", "material", "shader"].contains(&w.as_str()) {
                out.last_mut().expect("pushed").text.push_str(l);
                continue;
            }
            round = 0;
        }
        let text = &mut out.last_mut().expect("a statement").text;
        let c: Vec<char> = l.chars().collect();
        let (mut quoted, mut k) = (false, 0);
        while k < c.len() {
            let (ch, next) = (c[k], c.get(k + 1).copied().unwrap_or(' '));
            if quoted {
                quoted = ch != '"';
                text.push(ch);
                if ch == '\\' && k + 1 < c.len() {
                    text.push(next);
                    k += 1;
                }
                k += 1;
                continue;
            }
            let word = c[k + 1..].iter().take_while(|x| x.is_ascii_alphanumeric()).count();
            if block <= 0 && round <= 0 {
                if ch == '#' && (k == 0 || c[k - 1].is_whitespace()) {
                    break;
                }
            } else if (ch == '#' && word == 0) || (block > 0 && ch == '/' && next == '/') {
                break;
            } else if block > 0 && ch == '#' && !([3, 6].contains(&word) && c[k + 1..=k + word].iter().all(char::is_ascii_hexdigit)) {
                // no colour: kiln-mat says so, the rest of the line cannot matter
                text.extend(&c[k..=k + word]);
                break;
            }
            match ch {
                '"' => quoted = true,
                '{' => block += 1,
                '}' => block -= 1,
                '(' | '[' => round += 1,
                ')' | ']' => round -= 1,
                _ => {}
            }
            text.push(ch);
            k += 1;
        }
        block = block.max(0);
    }
    out
}

/// Whether each line goes on the block of a `mat` / `shader` line above it; `code` = lines inside a `code` block.
pub(crate) fn inside(src: &str, code: &[bool]) -> Vec<bool> {
    let rest: Vec<&str> = src.lines().enumerate().map(|(i, l)| if code[i] { "" } else { l }).collect();
    let mut v = vec![false; rest.len()];
    for (_, line, _) in lines(&rest.join("\n")).iter().flat_map(|l| &l.map[1..]) {
        v[line - 1] = true;
    }
    v
}

/// `mat X {` or `shader X(`: a statement that may go on over lines.
pub(crate) fn starts(line: &str) -> bool {
    let w = line.split_whitespace().next().unwrap_or("");
    ["mat", "material", "shader"].iter().any(|k| w.eq_ignore_ascii_case(k))
}

/// A statement over lines on one line: a space for every line break and for the comments in its block, so each word stands
/// at the same place (counted in characters).
pub(crate) fn level(piece: &str) -> String {
    let all = lines(piece);
    let Some(l) = all.first() else {
        return piece.to_string();
    };
    let kept: Vec<&str> = l.text.split('\n').collect();
    let mut out = String::with_capacity(piece.len());
    for (i, raw) in piece.split_inclusive('\n').enumerate() {
        let n = kept.get(i).map_or(0, |t| t.chars().count());
        let last = i + 1 >= kept.len();
        out.extend(raw.chars().enumerate().map(|(k, c)| match c {
            '\n' | '\r' => ' ',
            // behind the block a comment is one as on every line
            c if k < n || last => c,
            _ => ' ',
        }));
    }
    out
}

impl Logical {
    /// Line and column of a 1-based column of the joined text.
    pub fn place(&self, col: usize) -> (usize, usize) {
        let off = col.saturating_sub(1);
        let (o, l, c) = *self.map.iter().rev().find(|m| m.0 <= off).unwrap_or(&self.map[0]);
        (l, off - o + c)
    }
}

/// Whether a positional token of a `mat` line is its graph.
pub(crate) fn is_graph(t: &str) -> bool {
    t.starts_with('{') || (t.ends_with(')') && t.contains('('))
}

fn inner(t: &Tok) -> (&str, usize) {
    match t.text.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
        Some(b) => (b, t.col + 1),
        None => (t.text.as_str(), t.col),
    }
}

/// Problems of a graph as errors at `col`, without those a refused `shader` causes in its users.
fn report(es: Vec<kiln_mat::MatError>, no: usize, col: usize, broken: &[String], errs: &mut Vec<Error>) {
    let fault = |e: &kiln_mat::MatError| broken.iter().any(|b| e.msg.contains(&format!("'{b}'")));
    errs.extend(es.into_iter().filter(|e| !fault(e)).map(|e| Error::new(no, col + e.at, e.msg, e.hint)));
}

/// The graph token of a `mat` line. `broken` = names of `shader` lines that were refused.
pub(crate) fn graph(t: &Tok, no: usize, defs: &[MatDef], broken: &[String], errs: &mut Vec<Error>) -> Option<Box<MatGraph>> {
    let (body, col) = inner(t);
    match kiln_mat::graph(body, defs) {
        Ok(g) => Some(Box::new(g)),
        Err(es) => {
            report(es, no, col, broken, errs);
            None
        }
    }
}

/// Whether graph text calls the shader or function `name`.
fn calls(src: &str, name: &str) -> bool {
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    src.match_indices(name).any(|(i, _)| !src[..i].ends_with(word) && src[i + name.len()..].trim_start().starts_with('('))
}

/// A `shader name(params) { body }` line; a refused one goes on the list `broken`.
pub(crate) fn def(no: usize, kw_col: usize, pos: &[Tok], s: &Scene, broken: &mut Vec<String>, errs: &mut Vec<Error>) -> Option<MatDef> {
    let defs = &s.mat_defs;
    let usage = "shader wood(scale=1, dark=#2b1a10) { base = mix(dark, #8a6a4a, noise(obj, scale)) }";
    let (head, body) = match pos {
        [h, b] if b.text.starts_with('{') => (h.clone(), b.clone()),
        // `name(params){` without a space
        [h] if h.text.contains('{') && h.text.ends_with('}') => {
            let i = h.text.find('{').expect("checked");
            let body = Tok { text: h.text[i..].into(), col: h.col + h.text[..i].chars().count() };
            (Tok { text: h.text[..i].into(), col: h.col }, body)
        }
        _ => {
            errs.push(Error::new(no, pos.first().map_or(kw_col, |t| t.col), "a shader is a name, parameters and a block", usage));
            return None;
        }
    };
    let (n, params) = match head.text.split_once('(') {
        Some((n, p)) => (n.to_string(), p.strip_suffix(')').unwrap_or(p).to_string()),
        None => (head.text.clone(), String::new()),
    };
    if n.is_empty() || !n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || n.starts_with(|c: char| c.is_ascii_digit()) {
        errs.push(Error::new(no, head.col, format!("bad shader name '{n}'"), "letters, digits and _"));
        return None;
    }
    if defs.iter().any(|d| d.name == n) {
        errs.push(Error::new(no, head.col, format!("second shader '{n}'"), "names are unique"));
        return None;
    }
    // the starter shader of this name is in use: this one would replace it there after the next print
    if kiln_mat::library().iter().any(|d| d.name == n) {
        let mat = s.materials.iter().find(|m| m.graph.as_ref().is_some_and(|g| calls(&g.src, &n))).map(|m| format!("mat {}", m.name));
        if let Some(user) = mat.or_else(|| defs.iter().find(|d| calls(&d.src, &n)).map(|d| format!("shader {}", d.name))) {
            errs.push(Error::new(no, head.col, format!("{user} above uses Kiln's own {n}"), format!("put this shader above {user}, or give it another name")));
            return None;
        }
    }
    let (b, body_col) = inner(&body);
    match kiln_mat::def(&n, &params, b, defs) {
        Ok(d) => Some(d),
        Err(es) => {
            for (part, e) in es {
                let col = match part {
                    kiln_mat::Part::Name => head.col,
                    kiln_mat::Part::Params => head.col + n.chars().count() + 1,
                    kiln_mat::Part::Body => body_col,
                };
                report(vec![e], no, col, broken, errs);
            }
            broken.push(n);
            None
        }
    }
}

/// The `shader` lines of a scene.
pub(crate) fn print_defs(s: &Scene) -> String {
    s.mat_defs.iter().map(|d| format!("shader {}({}) {{ {} }}\n", d.name, d.params, d.src)).collect()
}

/// The head of a `mat` line: its name and graph.
pub(crate) fn head(m: &kiln_ir::Material) -> String {
    match &m.graph {
        Some(g) => format!("mat {} {{ {} }}", name(&m.name), g.src),
        None => format!("mat {}", name(&m.name)),
    }
}

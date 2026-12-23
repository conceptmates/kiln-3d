//! Line tokenizer. A token runs to the next whitespace outside quotes and brackets; `#` starting
//! a token begins a comment. Lenient joins: `key = value`, `1, 2, 3`.
use crate::Error;

/// One token of a line and its 1-based character column.
#[derive(Clone, Debug, PartialEq)]
pub struct Tok {
    pub text: String,
    /// 1-based character column.
    pub col: usize,
}

#[derive(Clone, Debug)]
pub(crate) enum Atom {
    Pos(Tok),
    Kv(Tok, Tok),
}

pub(crate) fn tokenize(line: &str, no: usize) -> Result<Vec<Tok>, Error> {
    scan(line, no, false)
}

/// Tokenize; `lenient` lets an unterminated quote or bracket run to the end of the line.
pub(crate) fn scan(line: &str, no: usize, lenient: bool) -> Result<Vec<Tok>, Error> {
    split_line(line, no, lenient).map(|x| x.0)
}

/// The character a comment begins at.
pub(crate) fn comment(line: &str) -> Option<usize> {
    if !line.contains('#') {
        return None;
    }
    split_line(line, 1, true).ok()?.1
}

fn split_line(line: &str, no: usize, lenient: bool) -> Result<(Vec<Tok>, Option<usize>), Error> {
    let mut note = None;
    let cs: Vec<char> = line.chars().collect();
    let mut out: Vec<Tok> = vec![];
    let mut i = 0;
    while i < cs.len() {
        if cs[i].is_whitespace() {
            i += 1;
            continue;
        }
        if cs[i] == '#' {
            note = Some(i);
            break;
        }
        let start = i;
        let mut depth = 0i32;
        while i < cs.len() && (depth > 0 || !cs[i].is_whitespace()) {
            match cs[i] {
                '"' => {
                    let q = i;
                    i += 1;
                    while i < cs.len() && cs[i] != '"' {
                        if cs[i] == '\\' {
                            i += 1;
                        }
                        i += 1;
                    }
                    if i >= cs.len() && !lenient {
                        return Err(Error::new(
                            no,
                            q + 1,
                            "unterminated string",
                            "close it with \"",
                        ));
                    }
                }
                '{' | '[' | '(' => depth += 1,
                '}' | ']' | ')' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        let i = i.min(cs.len());
        if depth > 0 && !lenient {
            // a graph block over lines: the bracket itself, not the block
            let block = cs[start..].contains(&'\n');
            return Err(Error::new(
                no,
                start + 1 + if block { unclosed(&cs[start..]) } else { 0 },
                "unclosed bracket",
                if block { "close every { [ (" } else { "close every { [ ( on the same line" },
            ));
        }
        out.push(Tok {
            text: cs[start..i].iter().collect(),
            col: start + 1,
        });
    }
    // lenient joins: `k = v`, `k= v`, `k =v`, `1, 2`, `1 ,2`
    let mut j = 0;
    while j + 1 < out.len() {
        let (a, b) = (&out[j].text, &out[j + 1].text);
        let join = a.ends_with('=') || b.starts_with('=') || a.ends_with(',') || b.starts_with(',');
        if join {
            let b = out.remove(j + 1).text;
            out[j].text.push_str(&b);
        } else {
            j += 1;
        }
    }
    Ok((out, note))
}

/// The bracket that is not closed: the innermost one open where a wrong one closes, or at the end.
fn unclosed(cs: &[char]) -> usize {
    let (mut open, mut quoted, mut i) = (vec![], false, 0);
    while i < cs.len() {
        match cs[i] {
            '\\' if quoted => i += 1,
            '"' => quoted = !quoted,
            _ if quoted => {}
            c @ ('{' | '[' | '(') => open.push((i, c)),
            c @ ('}' | ']' | ')') => match open.last() {
                Some((_, o)) if ["{}", "[]", "()"].contains(&format!("{o}{c}").as_str()) => {
                    open.pop();
                }
                _ => break,
            },
            _ => {}
        }
        i += 1;
    }
    open.last().map_or(0, |o| o.0)
}

/// Index of the first `=` outside quotes and brackets.
pub(crate) fn eq_pos(s: &str) -> Option<usize> {
    let (mut q, mut d) = (false, 0i32);
    let mut esc = false;
    for (i, c) in s.char_indices() {
        if q {
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                q = false;
            }
            continue;
        }
        match c {
            '"' => q = true,
            '{' | '[' | '(' => d += 1,
            '}' | ']' | ')' => d -= 1,
            '=' if d == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

pub(crate) fn atoms(toks: Vec<Tok>) -> Vec<Atom> {
    toks.into_iter()
        .map(|t| match eq_pos(&t.text) {
            Some(i) if i > 0 => {
                let k = Tok {
                    text: t.text[..i].to_string(),
                    col: t.col,
                };
                let vcol = t.col + t.text[..=i].chars().count();
                Atom::Kv(
                    k,
                    Tok {
                        text: t.text[i + 1..].to_string(),
                        col: vcol,
                    },
                )
            }
            _ => Atom::Pos(t),
        })
        .collect()
}

/// Split at top-level `sep` (outside quotes/brackets), with the column of each part.
pub(crate) fn split(t: &Tok, sep: char) -> Vec<Tok> {
    let mut text = t.text.as_str();
    let mut col = t.col;
    // strip one pair of wrapping brackets: [1, 2, 3] or (1,2,3)
    if (text.starts_with('[') && text.ends_with(']'))
        || (text.starts_with('(') && text.ends_with(')'))
    {
        text = &text[1..text.len() - 1];
        col += 1;
    }
    let (mut out, mut cur, mut ccol) = (vec![], String::new(), col);
    let (mut q, mut d, mut esc) = (false, 0i32, false);
    for (n, c) in text.chars().enumerate() {
        if q {
            cur.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                q = false;
            }
            continue;
        }
        match c {
            '"' => {
                q = true;
                cur.push(c)
            }
            '{' | '[' | '(' => {
                d += 1;
                cur.push(c)
            }
            '}' | ']' | ')' => {
                d -= 1;
                cur.push(c)
            }
            c if c == sep && d == 0 => {
                out.push(Tok {
                    text: std::mem::take(&mut cur).trim().to_string(),
                    col: ccol,
                });
                ccol = col + n + 1;
            }
            c => cur.push(c),
        }
    }
    out.push(Tok {
        text: cur.trim().to_string(),
        col: ccol,
    });
    out
}

/// Unquote a `"..."` string (or return a bare word unchanged).
pub(crate) fn unquote(t: &Tok, no: usize) -> Result<String, Error> {
    let s = &t.text;
    if !s.starts_with('"') {
        return Ok(s.clone());
    }
    if s.len() < 2 || !s.ends_with('"') {
        return Err(Error::new(
            no,
            t.col,
            format!("bad string {s}"),
            "quote the whole value: \"...\"",
        ));
    }
    let mut out = String::new();
    let mut it = s[1..s.len() - 1].chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(c) => out.push(c),
                None => {}
            }
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_and_joins() {
        let t = tokenize(r#"obj "Wheel FL" pos = [1, 2, 3] x={"a b": 1} # note"#, 1).unwrap();
        let v: Vec<&str> = t.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(
            v,
            vec!["obj", "\"Wheel FL\"", "pos=[1, 2, 3]", r#"x={"a b": 1}"#]
        );
        assert_eq!(t[2].col, 16);
        let a = atoms(t);
        match &a[2] {
            Atom::Kv(k, v) => {
                assert_eq!((k.text.as_str(), v.text.as_str()), ("pos", "[1, 2, 3]"));
                let parts: Vec<String> = split(v, ',').into_iter().map(|t| t.text).collect();
                assert_eq!(parts, vec!["1", "2", "3"]);
            }
            _ => panic!(),
        }
        assert!(tokenize("mat a base=\"x", 3)
            .unwrap_err()
            .to_string()
            .starts_with("3:"));
    }
}

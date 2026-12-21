//! A small GBNF (llama.cpp grammar) parser and matcher, used to prove that canonical `.kiln`
//! files match `kiln.gbnf`. Supports literals, char classes (ranges, negation, `\xHH` escapes),
//! groups, alternation and `* + ?`. Matching is set-based with memoised rule results.
use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone, Debug)]
enum Expr {
    Lit(Vec<char>),
    Class(bool, Vec<(char, char)>),
    Ref(usize),
    Seq(Vec<Expr>),
    Alt(Vec<Expr>),
    Rep(Box<Expr>, usize, Option<usize>),
}

/// A parsed GBNF grammar.
#[derive(Clone, Debug)]
pub struct Grammar {
    rules: Vec<Expr>,
    names: HashMap<String, usize>,
}

struct Rd<'a> {
    c: Vec<char>,
    i: usize,
    names: &'a HashMap<String, usize>,
}

impl Rd<'_> {
    fn ws(&mut self) {
        while self.i < self.c.len() {
            if self.c[self.i] == '#' {
                while self.i < self.c.len() && self.c[self.i] != '\n' {
                    self.i += 1;
                }
            } else if self.c[self.i].is_whitespace() {
                self.i += 1;
            } else {
                break;
            }
        }
    }
    fn esc(&mut self) -> Result<char, String> {
        let c = *self.c.get(self.i).ok_or("dangling escape")?;
        self.i += 1;
        let hex = |rd: &mut Self, n: usize| -> Result<char, String> {
            let s: String =
                rd.c.get(rd.i..rd.i + n)
                    .ok_or("short escape")?
                    .iter()
                    .collect();
            rd.i += n;
            char::from_u32(u32::from_str_radix(&s, 16).map_err(|e| e.to_string())?)
                .ok_or_else(|| "bad char".into())
        };
        Ok(match c {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'x' => hex(self, 2)?,
            'u' => hex(self, 4)?,
            c => c,
        })
    }
    fn alt(&mut self) -> Result<Expr, String> {
        let mut alts = vec![self.seq()?];
        loop {
            self.ws();
            if self.c.get(self.i) == Some(&'|') {
                self.i += 1;
                alts.push(self.seq()?);
            } else {
                break;
            }
        }
        Ok(if alts.len() == 1 {
            alts.pop().unwrap()
        } else {
            Expr::Alt(alts)
        })
    }
    fn seq(&mut self) -> Result<Expr, String> {
        let mut items = vec![];
        loop {
            self.ws();
            match self.c.get(self.i) {
                None | Some('|') | Some(')') => break,
                _ => {}
            }
            let mut e = self.atom()?;
            loop {
                match self.c.get(self.i) {
                    Some('*') => e = Expr::Rep(Box::new(e), 0, None),
                    Some('+') => e = Expr::Rep(Box::new(e), 1, None),
                    Some('?') => e = Expr::Rep(Box::new(e), 0, Some(1)),
                    _ => break,
                }
                self.i += 1;
            }
            items.push(e);
        }
        Ok(if items.len() == 1 {
            items.pop().unwrap()
        } else {
            Expr::Seq(items)
        })
    }
    fn atom(&mut self) -> Result<Expr, String> {
        match self.c[self.i] {
            '"' => {
                self.i += 1;
                let mut s = vec![];
                while self.c.get(self.i) != Some(&'"') {
                    let ch = *self.c.get(self.i).ok_or("unterminated literal")?;
                    self.i += 1;
                    s.push(if ch == '\\' { self.esc()? } else { ch });
                }
                self.i += 1;
                Ok(Expr::Lit(s))
            }
            '[' => {
                self.i += 1;
                let neg = self.c.get(self.i) == Some(&'^');
                if neg {
                    self.i += 1;
                }
                let mut set = vec![];
                while self.c.get(self.i) != Some(&']') {
                    let mut a = *self.c.get(self.i).ok_or("unterminated class")?;
                    self.i += 1;
                    if a == '\\' {
                        a = self.esc()?;
                    }
                    let mut b = a;
                    if self.c.get(self.i) == Some(&'-')
                        && self.c.get(self.i + 1).is_some_and(|c| *c != ']')
                    {
                        self.i += 1;
                        b = self.c[self.i];
                        self.i += 1;
                        if b == '\\' {
                            b = self.esc()?;
                        }
                    }
                    set.push((a, b));
                }
                self.i += 1;
                Ok(Expr::Class(neg, set))
            }
            '(' => {
                self.i += 1;
                let e = self.alt()?;
                self.ws();
                if self.c.get(self.i) != Some(&')') {
                    return Err(format!("expected ) at {}", self.i));
                }
                self.i += 1;
                Ok(e)
            }
            _ => {
                let st = self.i;
                while self.i < self.c.len()
                    && (self.c[self.i].is_ascii_alphanumeric()
                        || self.c[self.i] == '-'
                        || self.c[self.i] == '_')
                {
                    self.i += 1;
                }
                let n: String = self.c[st..self.i].iter().collect();
                if n.is_empty() {
                    return Err(format!("unexpected '{}'", self.c[self.i]));
                }
                self.names
                    .get(&n)
                    .map(|&r| Expr::Ref(r))
                    .ok_or(format!("undefined rule '{n}'"))
            }
        }
    }
}

type Memo = HashMap<(usize, usize), Rc<Vec<usize>>>;

impl Grammar {
    /// Parse GBNF text (one `name ::= body` per rule; bodies may continue on following lines).
    ///
    /// ```
    /// let g = kiln_lang::Grammar::parse("root ::= \"a\" [0-9]+ (\"x\" | \"y\")?").unwrap();
    /// assert!(g.matches("root", "a12x") && !g.matches("root", "a"));
    /// ```
    pub fn parse(src: &str) -> Result<Grammar, String> {
        let mut chunks: Vec<(String, String)> = vec![];
        for line in src.lines() {
            let t = line.trim_start();
            if t.starts_with('#') || t.is_empty() {
                continue;
            }
            match line.split_once("::=") {
                Some((n, body))
                    if !n.trim().is_empty()
                        && n.trim()
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') =>
                {
                    chunks.push((n.trim().to_string(), body.to_string()))
                }
                _ => match chunks.last_mut() {
                    Some(c) => {
                        c.1.push('\n');
                        c.1.push_str(line)
                    }
                    None => return Err(format!("text before first rule: {line}")),
                },
            }
        }
        let names: HashMap<String, usize> = chunks
            .iter()
            .enumerate()
            .map(|(i, (n, _))| (n.clone(), i))
            .collect();
        let mut rules = vec![];
        for (n, body) in &chunks {
            let mut rd = Rd {
                c: body.chars().collect(),
                i: 0,
                names: &names,
            };
            let e = rd.alt().map_err(|e| format!("rule {n}: {e}"))?;
            rd.ws();
            if rd.i != rd.c.len() {
                return Err(format!("rule {n}: trailing input at {}", rd.i));
            }
            rules.push(e);
        }
        Ok(Grammar { rules, names })
    }

    /// Does `rule` match the whole of `input`?
    ///
    /// ```
    /// let g = kiln_lang::Grammar::parse(kiln_lang::GRAMMAR).unwrap();
    /// assert!(g.matches("root", "kiln 1\nscene a\n"));
    /// ```
    pub fn matches(&self, rule: &str, input: &str) -> bool {
        let Some(&r) = self.names.get(rule) else {
            return false;
        };
        let inp: Vec<char> = input.chars().collect();
        let mut memo = Memo::new();
        self.m(&Expr::Ref(r), 0, &inp, &mut memo)
            .contains(&inp.len())
    }

    /// First line (1-based, with its text) that does not match `rule`, if any.
    ///
    /// ```
    /// let g = kiln_lang::Grammar::parse(kiln_lang::GRAMMAR).unwrap();
    /// assert_eq!(g.first_bad_line("stmt", "scene a\nobj"), Some((2, "obj".to_string())));
    /// ```
    pub fn first_bad_line(&self, rule: &str, input: &str) -> Option<(usize, String)> {
        input
            .lines()
            .enumerate()
            .find(|(_, l)| !self.matches(rule, l))
            .map(|(i, l)| (i + 1, l.to_string()))
    }

    fn m(&self, e: &Expr, pos: usize, inp: &[char], memo: &mut Memo) -> Vec<usize> {
        match e {
            Expr::Lit(s) => {
                if inp.len() >= pos + s.len() && inp[pos..pos + s.len()] == s[..] {
                    vec![pos + s.len()]
                } else {
                    vec![]
                }
            }
            Expr::Class(neg, set) => match inp.get(pos) {
                Some(&c) if set.iter().any(|&(a, b)| c >= a && c <= b) != *neg => vec![pos + 1],
                _ => vec![],
            },
            Expr::Ref(r) => {
                if let Some(v) = memo.get(&(*r, pos)) {
                    return v.as_ref().clone();
                }
                memo.insert((*r, pos), Rc::new(vec![]));
                let v = self.m(&self.rules[*r], pos, inp, memo);
                memo.insert((*r, pos), Rc::new(v.clone()));
                v
            }
            Expr::Seq(items) => {
                let mut front = vec![pos];
                for it in items {
                    let mut next = vec![];
                    for p in front {
                        next.extend(self.m(it, p, inp, memo));
                    }
                    next.sort_unstable();
                    next.dedup();
                    if next.is_empty() {
                        return next;
                    }
                    front = next;
                }
                front
            }
            Expr::Alt(alts) => {
                let mut out = vec![];
                for a in alts {
                    out.extend(self.m(a, pos, inp, memo));
                }
                out.sort_unstable();
                out.dedup();
                out
            }
            Expr::Rep(inner, min, max) => {
                let mut all = if *min == 0 { vec![pos] } else { vec![] };
                let mut seen = vec![pos];
                let mut front = vec![pos];
                let mut k = 0;
                loop {
                    k += 1;
                    let mut next = vec![];
                    for p in &front {
                        next.extend(self.m(inner, *p, inp, memo));
                    }
                    next.sort_unstable();
                    next.dedup();
                    next.retain(|p| !seen.contains(p));
                    if next.is_empty() {
                        break;
                    }
                    if k >= *min {
                        all.extend(&next);
                    }
                    seen.extend(&next);
                    front = next;
                    if max.is_some_and(|m| k >= m) {
                        break;
                    }
                }
                all.sort_unstable();
                all.dedup();
                all
            }
        }
    }
}

//! Kiln code: the `code` blocks of a `.kiln` file. The same expressions as [`crate::expr`] (GLSL names, vectors,
//! swizzles, `#hex`, `?:`, `;`) with variables, `if`, `for`, `while`, functions, lists, records and strings, and
//! calls named like `.kiln` statements that make scene things. This module is the syntax: [`body_end`] finds where a
//! block ends and [`parse`] gives the tree. `kiln-code` types, compiles and runs it.
//!
//! ```
//! use kiln_ir::code::{parse, S};
//! let p = parse("for i in 0..3 { box(pos=[i, 0, 0], mat=Red) }").unwrap();
//! assert!(matches!(p[0].s, S::For { .. }));
//! let e = parse("x = 1 +").unwrap_err();
//! assert_eq!((e.at, e.msg.as_str()), (7, "the expression ends too early"));
//! ```
use serde::{Deserialize, Serialize};

/// When a block runs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CodeKind {
    /// Once; what it makes is added to the scene.
    #[default]
    Build,
    /// Every frame; sets values of scene things.
    Frame,
    /// Every frame, for every vertex of the `on=` objects.
    Verts,
    /// Every frame in order from the first one; `state` variables are kept.
    Sim,
}

impl CodeKind {
    /// `.kiln` spelling, in enum order.
    pub const NAMES: [&'static str; 4] = ["build", "frame", "verts", "sim"];
    /// ```
    /// assert_eq!(kiln_ir::code::CodeKind::Verts.name(), "verts");
    /// ```
    pub fn name(self) -> &'static str {
        Self::NAMES[self as usize]
    }
}

/// A `code` line with its block.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Code {
    pub name: String,
    pub kind: CodeKind,
    /// `on=`: object names or `Leaf*` patterns.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub on: Vec<String>,
    /// Parameters in file order: name and text value (`amp=0.2`). They are variables in the code.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<(String, String)>,
    /// `file=wave.kc`: the code is in this file (relative to the scene) and `text` is empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    /// The text between the braces, byte for byte.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Line and column of the first character of `text` in the `.kiln` file (1-based), for errors.
    #[serde(skip)]
    pub place: Place,
}

impl Code {
    /// May this block make an entity called `n`? Its text has the word, or `n` is numbered after the block (`City.3`).
    ///
    /// ```
    /// let c = kiln_ir::Code { name: "Set".into(), text: "sphere(Ball, r=1)".into(), ..Default::default() };
    /// assert!(c.makes("Ball") && c.makes("Set.2") && !c.makes("Bal"));
    /// ```
    pub fn makes(&self, n: &str) -> bool {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        let numbered = n.strip_prefix(self.name.as_str());
        numbered.is_some_and(|r| r.starts_with('.'))
            || self.text.split(|x| !word(x)).any(|w| w == n)
    }
}

/// A position in a file. Always equal: moving a block does not change it.
#[derive(Clone, Copy, Debug, Default)]
pub struct Place(pub usize, pub usize);

impl PartialEq for Place {
    fn eq(&self, _: &Place) -> bool {
        true
    }
}

/// A mistake in the code: `at` counts characters from the start of the block.
#[derive(Clone, Debug, PartialEq)]
pub struct CodeError {
    pub at: usize,
    pub msg: String,
    pub hint: String,
}

impl CodeError {
    pub fn new(at: usize, msg: impl Into<String>, hint: impl Into<String>) -> CodeError {
        CodeError {
            at,
            msg: msg.into(),
            hint: hint.into(),
        }
    }
    /// Line and column in the file `text` starts at `place`.
    ///
    /// ```
    /// use kiln_ir::code::{CodeError, Place};
    /// assert_eq!(CodeError::new(4, "", "").line_col("ab\ncd", Place(7, 10)), (8, 2));
    /// assert_eq!(CodeError::new(1, "", "").line_col("ab\ncd", Place(7, 10)), (7, 11));
    /// ```
    pub fn line_col(&self, text: &str, place: Place) -> (usize, usize) {
        let (mut l, mut c) = (place.0.max(1), place.1.max(1));
        for ch in text.chars().take(self.at) {
            if ch == '\n' {
                l += 1;
                c = 1;
            } else {
                c += 1;
            }
        }
        (l, c)
    }
}

type R<T> = Result<T, CodeError>;

fn err<T>(at: usize, msg: impl Into<String>, hint: impl Into<String>) -> R<T> {
    Err(CodeError::new(at, msg, hint))
}

/// Expression with its position.
#[derive(Clone, Debug, PartialEq)]
pub struct Ex {
    pub e: E,
    pub at: usize,
}

/// Expressions.
#[derive(Clone, Debug, PartialEq)]
pub enum E {
    Num(f64),
    /// `#ff8800`, linear RGB.
    Color([f64; 3]),
    /// Text parts and `{expr}` parts.
    Str(Vec<Part>),
    Name(String),
    List(Vec<Ex>),
    Rec(Vec<(String, Ex)>),
    /// `f(a, k=b)`.
    Call(String, Vec<Arg>),
    /// `a.f(b)`.
    Method(Box<Ex>, String, Vec<Arg>),
    Field(Box<Ex>, String),
    Index(Box<Ex>, Box<Ex>),
    Bin(Bin, Box<Ex>, Box<Ex>),
    Neg(Box<Ex>),
    Not(Box<Ex>),
    /// `c ? a : b`.
    Cond(Box<Ex>, Box<Ex>, Box<Ex>),
    /// `a..b` (b excluded) or `a..=b`, with `step`.
    Range(Box<Ex>, Box<Ex>, bool, Option<Box<Ex>>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    Text(String),
    Ex(Ex),
}

/// Call argument, named or not.
#[derive(Clone, Debug, PartialEq)]
pub struct Arg {
    pub name: Option<String>,
    pub at: usize,
    pub v: Ex,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bin {
    Or,
    And,
    Le,
    Ge,
    Eq,
    Ne,
    Lt,
    Gt,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Pow,
}

/// Statement with its position.
#[derive(Clone, Debug, PartialEq)]
pub struct St {
    pub s: S,
    pub at: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum S {
    /// `target = value`, or with an operator (`+=`).
    Set(Ex, Option<Bin>, Ex),
    /// `state x = value`: made on the first frame, kept after.
    State(String, Ex),
    If(Ex, Vec<St>, Vec<St>),
    /// `for x in it`, `for i, x in it`.
    For(Option<String>, String, Ex, Vec<St>),
    While(Ex, Vec<St>),
    Break,
    Continue,
    Return(Option<Ex>),
    Do(Ex),
    Fn(String, Vec<(String, Option<Ex>)>, Vec<St>),
}

/// Hex digits of a colour at the start of `s` (after the `#`), else `None` (a comment).
fn hex(s: &[char]) -> Option<usize> {
    let n = s.iter().take_while(|c| c.is_ascii_alphanumeric()).count();
    let h = s.iter().take_while(|c| c.is_ascii_hexdigit()).count();
    (n == h && matches!(h, 3 | 6)).then_some(h)
}

/// Skip one string, comment or character at `i`; strings may hold `{...}` with strings in it.
fn skip(s: &[char], i: usize) -> Result<usize, usize> {
    let c = s[i];
    if c == '"' || c == '\'' {
        let mut j = i + 1;
        while j < s.len() {
            match s[j] {
                '\\' => j += 2,
                '\n' => return Err(i),
                '{' => {
                    let mut d = 1;
                    j += 1;
                    while j < s.len() && d > 0 {
                        match s[j] {
                            '{' => d += 1,
                            '}' => d -= 1,
                            '"' | '\'' if s[j] != c => {
                                j = skip(s, j)?;
                                continue;
                            }
                            q if q == c => return Ok(j + 1),
                            '\n' => return Err(i),
                            _ => {}
                        }
                        j += 1;
                    }
                }
                q if q == c => return Ok(j + 1),
                _ => j += 1,
            }
        }
        return Err(i);
    }
    let next = s.get(i + 1);
    if (c == '#' && hex(&s[i + 1..]).is_none()) || (c == '/' && next == Some(&'/')) {
        return Ok(i + s[i..].iter().take_while(|c| **c != '\n').count());
    }
    if c == '/' && next == Some(&'*') {
        let mut j = i + 2;
        while j + 1 < s.len() {
            if s[j] == '*' && s[j + 1] == '/' {
                return Ok(j + 2);
            }
            j += 1;
        }
        return Err(i);
    }
    Ok(i + 1)
}

/// Characters of `s` up to the `}` that closes a block whose `{` was just before `s`. Braces in strings and comments
/// do not count. `Err` = where the string, comment or block that never closes starts.
///
/// ```
/// use kiln_ir::code::body_end;
/// assert_eq!(body_end(" a = \"}\" // }\n b = {c=1} } rest"), Ok(25));
/// assert_eq!(body_end("a = 1"), Err(0));
/// ```
pub fn body_end(s: &str) -> Result<usize, usize> {
    let cs: Vec<char> = s.chars().collect();
    let (mut i, mut d) = (0, 0usize);
    while i < cs.len() {
        match cs[i] {
            '{' => d += 1,
            '}' if d == 0 => return Ok(i),
            '}' => d -= 1,
            _ => {}
        }
        i = skip(&cs, i)?;
    }
    Err(0)
}

/// Deepest nesting of expressions and blocks.
const MAX_DEPTH: usize = 64;
const WORDS: &[&str] = &[
    "if", "else", "for", "in", "while", "break", "continue", "return", "fn", "state", "let", "var",
];

struct P<'a> {
    s: &'a [char],
    i: usize,
    depth: usize,
    /// Inside `()` or `[]` newlines are spaces.
    paren: usize,
}

/// Parse the text of a block.
pub fn parse(src: &str) -> R<Vec<St>> {
    let cs: Vec<char> = src.chars().collect();
    let mut p = P {
        s: &cs,
        i: 0,
        depth: 0,
        paren: 0,
    };
    let v = p.stmts(false)?;
    Ok(v)
}

/// Parse one expression (a parameter value on the `code` line).
///
/// ```
/// use kiln_ir::code::{parse_expr, E};
/// assert_eq!(parse_expr("0.2").unwrap().e, E::Num(0.2));
/// ```
pub fn parse_expr(src: &str) -> R<Ex> {
    let cs: Vec<char> = src.chars().collect();
    let mut p = P {
        s: &cs,
        i: 0,
        depth: 0,
        paren: 0,
    };
    let e = p.expr()?;
    p.ws(true)?;
    if p.i < cs.len() {
        return err(p.i, format!("unexpected {}", p.found()), "one value");
    }
    Ok(e)
}

impl P<'_> {
    /// Skip spaces and comments, and newlines when `nl` (or inside brackets).
    fn ws(&mut self, nl: bool) -> R<()> {
        let nl = nl || self.paren > 0;
        while let Some(&c) = self.s.get(self.i) {
            let n = self.s.get(self.i + 1);
            if c == '\n' {
                if !nl {
                    break;
                }
                self.i += 1;
            } else if c.is_whitespace() {
                self.i += 1;
            } else if (c == '#' && hex(&self.s[self.i + 1..]).is_none())
                || (c == '/' && matches!(n, Some('/' | '*')))
            {
                self.i =
                    skip(self.s, self.i).or_else(|i| err(i, "the comment never closes", "*/"))?;
            } else {
                break;
            }
        }
        Ok(())
    }
    fn peek(&self, t: &str) -> bool {
        t.chars()
            .enumerate()
            .all(|(k, c)| self.s.get(self.i + k) == Some(&c))
    }
    fn eat(&mut self, t: &str) -> R<bool> {
        self.ws(false)?;
        let ok = self.peek(t);
        if ok {
            self.i += t.chars().count();
        }
        Ok(ok)
    }
    fn need(&mut self, t: &str, hint: impl Into<String>) -> R<()> {
        if self.eat(t)? {
            return Ok(());
        }
        err(
            self.i,
            format!("expected '{t}', found {}", self.found()),
            hint,
        )
    }
    fn word(&self) -> String {
        let mut j = self.i;
        while self
            .s
            .get(j)
            .is_some_and(|c| c.is_alphabetic() || *c == '_' || (j > self.i && c.is_ascii_digit()))
        {
            j += 1;
        }
        self.s[self.i..j].iter().collect()
    }
    fn found(&self) -> String {
        match self.s.get(self.i) {
            None => "the end of the code".into(),
            Some('\n') => "the end of the line".into(),
            Some(c) if c.is_alphabetic() => format!("'{}'", self.word()),
            Some(c) => format!("'{c}'"),
        }
    }
    fn kw(&mut self, w: &str) -> bool {
        let ok = self.word() == w;
        if ok {
            self.i += w.len();
        }
        ok
    }
    fn name(&mut self, what: &str) -> R<(String, usize)> {
        self.ws(false)?;
        let (w, at) = (self.word(), self.i);
        if w.is_empty() {
            return err(
                at,
                format!("expected {what}, found {}", self.found()),
                "letters, digits and _",
            );
        }
        if WORDS.contains(&w.as_str()) {
            return err(
                at,
                format!("'{w}' is a word of the language"),
                "use another name",
            );
        }
        self.i += w.chars().count();
        Ok((w, at))
    }
    fn deeper(&mut self) -> R<()> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return err(
                self.i,
                "nested too deeply",
                "move a part into a function: fn part(x) { ... }",
            );
        }
        Ok(())
    }

    fn stmts(&mut self, block: bool) -> R<Vec<St>> {
        self.deeper()?;
        let paren = std::mem::take(&mut self.paren);
        let mut out = vec![];
        loop {
            loop {
                self.ws(true)?;
                if !self.peek(";") {
                    break;
                }
                self.i += 1;
            }
            if self.i >= self.s.len() {
                if block {
                    return err(self.i, "a block never closes", "every { needs a }");
                }
                break;
            }
            if self.peek("}") {
                if !block {
                    return err(self.i, "unexpected '}'", "no block is open here");
                }
                break;
            }
            let s = self.stmt()?;
            let closed = matches!(s.s, S::If(..) | S::For(..) | S::While(..) | S::Fn(..));
            out.push(s);
            self.ws(false)?;
            let end = self.i >= self.s.len() || matches!(self.s[self.i], '\n' | ';' | '}');
            if !end && !closed {
                let w = self.word();
                let hint = if self.peek("{") {
                    "blocks follow if, else, for, while and fn".into()
                } else if self.peek(":") {
                    "name = value".into()
                } else if w.is_empty() {
                    "a new line or ';' separates statements".to_string()
                } else {
                    format!("a new line or ';' goes before '{w}'")
                };
                return err(self.i, format!("unexpected {}", self.found()), hint);
            }
        }
        self.paren = paren;
        self.depth -= 1;
        Ok(out)
    }
    fn block(&mut self, what: &str) -> R<Vec<St>> {
        self.ws(true)?;
        self.need("{", format!("{what} {{ ... }}"))?;
        let v = self.stmts(true)?;
        self.i += 1; // the '}' stmts stopped at
        Ok(v)
    }
    fn stmt(&mut self) -> R<St> {
        let at = self.i;
        let st = |s| Ok(St { s, at });
        let w = self.word();
        match w.as_str() {
            "if" => {
                self.i += 2;
                return self.if_rest(at);
            }
            "for" => {
                self.i += 3;
                self.ws(false)?;
                let open = self.eat("(")?;
                if matches!(self.word().as_str(), "let" | "var" | "int" | "const") {
                    return err(
                        self.i,
                        "for goes over a range or a list",
                        "for i in 0..10 { ... }",
                    );
                }
                let (a, _) = self.name("a variable")?;
                let (i, x) = if self.eat(",")? {
                    (Some(a), self.name("a variable")?.0)
                } else {
                    (None, a)
                };
                self.ws(false)?;
                if !self.kw("in") {
                    return err(
                        self.i,
                        format!("expected 'in', found {}", self.found()),
                        "for i in 0..10 { ... }",
                    );
                }
                let it = self.range()?;
                if open {
                    self.need(")", "for i in 0..10 { ... }")?;
                }
                let b = self.block("for i in 0..10")?;
                return st(S::For(i, x, it, b));
            }
            "while" => {
                self.i += 5;
                let c = self.expr()?;
                let b = self.block("while x < 1")?;
                return st(S::While(c, b));
            }
            "break" => {
                self.i += 5;
                return st(S::Break);
            }
            "continue" => {
                self.i += 8;
                return st(S::Continue);
            }
            "return" => {
                self.i += 6;
                self.ws(false)?;
                let end = self.i >= self.s.len() || matches!(self.s[self.i], '\n' | ';' | '}');
                let v = if end { None } else { Some(self.expr()?) };
                return st(S::Return(v));
            }
            "fn" | "function" | "def" => {
                self.i += w.len();
                let (n, _) = self.name("a function name")?;
                self.need("(", format!("fn {n}(a, b=1) {{ ... }}"))?;
                let mut ps: Vec<(String, Option<Ex>)> = vec![];
                self.paren += 1;
                while !self.eat(")")? {
                    let (p, pat) = self.name("a parameter")?;
                    if ps.iter().any(|x| x.0 == p) {
                        return err(pat, format!("second parameter '{p}'"), "names differ");
                    }
                    let d = if self.eat("=")? {
                        Some(self.expr()?)
                    } else {
                        None
                    };
                    ps.push((p, d));
                    if !self.eat(",")? {
                        self.need(")", format!("fn {n}(a, b=1) {{ ... }}"))?;
                        break;
                    }
                }
                self.paren -= 1;
                let b = self.block(&format!("fn {n}(...)"))?;
                return st(S::Fn(n, ps, b));
            }
            "state" => {
                self.i += 5;
                let (n, _) = self.name("a name")?;
                self.need("=", "state x = 0")?;
                self.ws(true)?;
                let v = self.expr()?;
                return st(S::State(n, v));
            }
            "let" | "var" | "const" => {
                self.i += w.len();
                self.ws(false)?;
            }
            "else" => return err(at, "else without if", "if a { ... } else { ... }"),
            _ => {}
        }
        let t = self.expr()?;
        self.ws(false)?;
        const OPS: [(&str, Option<Bin>); 6] = [
            ("+=", Some(Bin::Add)),
            ("-=", Some(Bin::Sub)),
            ("*=", Some(Bin::Mul)),
            ("/=", Some(Bin::Div)),
            ("%=", Some(Bin::Mod)),
            ("=", None),
        ];
        for (o, b) in OPS {
            if self.peek(o) && !self.peek("==") {
                if !matches!(t.e, E::Name(_) | E::Field(..) | E::Index(..)) {
                    return err(
                        t.at,
                        "this cannot be set",
                        "a name, a.part or a[i] goes before '='",
                    );
                }
                self.i += o.len();
                self.ws(true)?;
                let v = self.expr()?;
                return st(S::Set(t, b, v));
            }
        }
        for (o, b) in [("++", Bin::Add), ("--", Bin::Sub)] {
            if self.peek(o) {
                self.i += 2;
                return st(S::Set(t, Some(b), Ex { e: E::Num(1.0), at }));
            }
        }
        if let E::Name(n) = &t.e {
            return err(
                self.i,
                format!("expected '=' or '(' after '{n}', found {}", self.found()),
                "name = value, or name(...)",
            );
        }
        st(S::Do(t))
    }
    fn if_rest(&mut self, at: usize) -> R<St> {
        self.deeper()?;
        let c = self.expr()?;
        let a = self.block("if x > 0")?;
        let back = self.i;
        self.ws(true)?;
        let b = if self.kw("else") {
            self.ws(true)?;
            let at = self.i;
            if self.kw("if") {
                vec![self.if_rest(at)?]
            } else {
                self.block("else")?
            }
        } else {
            self.i = back;
            vec![]
        };
        self.depth -= 1;
        Ok(St {
            s: S::If(c, a, b),
            at,
        })
    }

    /// An expression or a range.
    fn range(&mut self) -> R<Ex> {
        let a = self.expr()?;
        self.ws(false)?;
        let at = self.i;
        if !self.peek("..") {
            return Ok(a);
        }
        self.i += 2;
        let incl = self.peek("=");
        self.i += incl as usize;
        let b = self.expr()?;
        self.ws(false)?;
        let step = if self.kw("step") {
            Some(Box::new(self.expr()?))
        } else {
            None
        };
        Ok(Ex {
            e: E::Range(Box::new(a), Box::new(b), incl, step),
            at,
        })
    }
    fn expr(&mut self) -> R<Ex> {
        self.deeper()?;
        let c = self.level(0)?;
        self.ws(false)?;
        let at = self.i;
        let r = if self.peek("?") {
            self.i += 1;
            self.ws(true)?;
            let a = self.expr()?;
            self.ws(true)?;
            self.need(":", "cond ? a : b")?;
            self.ws(true)?;
            let b = self.expr()?;
            Ex {
                e: E::Cond(Box::new(c), Box::new(a), Box::new(b)),
                at,
            }
        } else {
            c
        };
        self.depth -= 1;
        Ok(r)
    }
    fn level(&mut self, l: usize) -> R<Ex> {
        const OPS: [&[(&str, Bin)]; 5] = [
            &[("||", Bin::Or), ("or", Bin::Or)],
            &[("&&", Bin::And), ("and", Bin::And)],
            &[
                ("<=", Bin::Le),
                (">=", Bin::Ge),
                ("==", Bin::Eq),
                ("!=", Bin::Ne),
                ("<", Bin::Lt),
                (">", Bin::Gt),
            ],
            &[("+", Bin::Add), ("-", Bin::Sub)],
            &[("*", Bin::Mul), ("/", Bin::Div), ("%", Bin::Mod)],
        ];
        if l == OPS.len() {
            return self.unary();
        }
        let mut a = self.level(l + 1)?;
        loop {
            self.ws(false)?;
            let at = self.i;
            let hit = OPS[l].iter().find(|(t, _)| {
                if t.starts_with(char::is_alphabetic) {
                    return self.word() == *t;
                }
                let after = self.s.get(self.i + t.len());
                self.peek(t)
                    // `+=` belongs to the statement; `**` is pow; `++` ends a statement
                    && !(l >= 3 && after == Some(&'='))
                    && !(matches!(*t, "*" | "+" | "-") && self.s.get(self.i + 1) == t.chars().next().as_ref() && *t != "-")
            });
            let Some((t, b)) = hit else { return Ok(a) };
            if *t == "-" && self.peek("--") {
                // `x--` at the end of a statement
                let mut j = self.i + 2;
                while self.s.get(j) == Some(&' ') {
                    j += 1;
                }
                if self.s.get(j).is_none_or(|c| matches!(c, '\n' | ';' | '}')) {
                    return Ok(a);
                }
            }
            self.i += t.len();
            self.ws(true)?;
            let r = self.level(l + 1)?;
            a = Ex {
                e: E::Bin(*b, Box::new(a), Box::new(r)),
                at,
            };
        }
    }
    fn unary(&mut self) -> R<Ex> {
        self.ws(false)?;
        let at = self.i;
        if self.peek("-") || self.peek("!") || self.peek("+") || self.word() == "not" {
            self.deeper()?;
            let c = self.s[self.i];
            self.i += if c == 'n' { 3 } else { 1 };
            let a = self.unary()?;
            self.depth -= 1;
            return Ok(match (c, a.e) {
                ('-', E::Num(v)) => Ex { e: E::Num(-v), at },
                ('-', e) => Ex {
                    e: E::Neg(Box::new(Ex { e, at: a.at })),
                    at,
                },
                ('+', e) => Ex { e, at: a.at },
                (_, e) => Ex {
                    e: E::Not(Box::new(Ex { e, at: a.at })),
                    at,
                },
            });
        }
        let a = self.postfix()?;
        self.ws(false)?;
        let at = self.i;
        if self.peek("**") {
            self.i += 2;
            let b = self.unary()?;
            return Ok(Ex {
                e: E::Bin(Bin::Pow, Box::new(a), Box::new(b)),
                at,
            });
        }
        if self.peek("^") {
            return err(at, "unexpected '^'", "pow(a, b) or a ** b");
        }
        Ok(a)
    }
    fn postfix(&mut self) -> R<Ex> {
        let mut a = self.primary()?;
        loop {
            // no space before `(`, `[` and `.` so a new statement cannot continue this one
            let at = self.i;
            if self.peek("[") {
                self.i += 1;
                self.paren += 1;
                let i = self.expr()?;
                self.need("]", "xs[0]")?;
                self.paren -= 1;
                a = Ex {
                    e: E::Index(Box::new(a), Box::new(i)),
                    at,
                };
                continue;
            }
            let dot = self.peek(".")
                && self
                    .s
                    .get(self.i + 1)
                    .is_some_and(|c| c.is_alphabetic() || *c == '_');
            if !dot {
                return Ok(a);
            }
            self.i += 1;
            let k = self.word();
            self.i += k.chars().count();
            a = if self.peek("(") {
                let args = self.args(&k)?;
                Ex {
                    e: E::Method(Box::new(a), k, args),
                    at,
                }
            } else {
                Ex {
                    e: E::Field(Box::new(a), k),
                    at,
                }
            };
        }
    }
    fn args(&mut self, f: &str) -> R<Vec<Arg>> {
        self.i += 1;
        self.paren += 1;
        let mut v = vec![];
        while !self.eat(")")? {
            let at = self.i;
            let w = self.word();
            let mut name = None;
            if !w.is_empty() {
                let back = self.i;
                self.i += w.chars().count();
                self.ws(false)?;
                let eq = self.peek("=") && !self.peek("==");
                if eq || (self.peek(":") && !self.peek("::")) {
                    self.i += 1;
                    name = Some(w);
                } else {
                    self.i = back;
                }
            }
            let x = self.range()?;
            v.push(Arg { name, at, v: x });
            if !self.eat(",")? && !self.peek(")") {
                return err(
                    self.i,
                    format!("expected ',' or ')', found {}", self.found()),
                    format!("in {f}(...)"),
                );
            }
        }
        self.paren -= 1;
        Ok(v)
    }
    fn primary(&mut self) -> R<Ex> {
        self.ws(false)?;
        let at = self.i;
        let ex = |e| Ok(Ex { e, at });
        let Some(&c) = self.s.get(self.i) else {
            return err(
                at,
                "the expression ends too early",
                "a number, a name, f(x), [..] or (...)",
            );
        };
        if c == '(' {
            self.i += 1;
            self.paren += 1;
            let a = self.expr()?;
            self.need(")", "every ( needs a )")?;
            self.paren -= 1;
            return Ok(a);
        }
        if c == '[' {
            self.i += 1;
            self.paren += 1;
            let mut v = vec![];
            while !self.eat("]")? {
                v.push(self.expr()?);
                if !self.eat(",")? {
                    self.need("]", "[a, b, c]")?;
                    break;
                }
            }
            self.paren -= 1;
            return ex(E::List(v));
        }
        if c == '{' {
            self.i += 1;
            self.paren += 1;
            let mut v: Vec<(String, Ex)> = vec![];
            while !self.eat("}")? {
                let (n, nat) = self.name("a field name")?;
                if v.iter().any(|x| x.0 == n) {
                    return err(nat, format!("second field '{n}'"), "names differ");
                }
                let x = if self.eat("=")? || self.eat(":")? {
                    self.expr()?
                } else {
                    Ex {
                        e: E::Name(n.clone()),
                        at: nat,
                    }
                };
                v.push((n, x));
                if !self.eat(",")? {
                    self.need("}", "{pos=p, size=1}")?;
                    break;
                }
            }
            self.paren -= 1;
            return ex(E::Rec(v));
        }
        if c == '"' || c == '\'' {
            return self.string(c);
        }
        if c == '#' {
            let n = hex(&self.s[self.i + 1..]).unwrap_or(0);
            let h: String = self.s[self.i + 1..self.i + 1 + n].iter().collect();
            self.i += 1 + n;
            let d = |i: usize| {
                let v = if n == 3 {
                    u8::from_str_radix(&h[i..i + 1], 16).unwrap_or(0) * 17
                } else {
                    u8::from_str_radix(&h[i * 2..i * 2 + 2], 16).unwrap_or(0)
                };
                let v = v as f64 / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            return ex(E::Color([d(0), d(1), d(2)]));
        }
        if c.is_ascii_digit()
            || (c == '.' && self.s.get(self.i + 1).is_some_and(char::is_ascii_digit))
        {
            let a = self.i;
            while let Some(&c) = self.s.get(self.i) {
                let e = self.i > a && matches!(self.s[self.i - 1], 'e' | 'E');
                let range = c == '.' && self.s.get(self.i + 1) == Some(&'.');
                if (c.is_ascii_digit()
                    || c == '.'
                    || matches!(c, 'e' | 'E')
                    || (e && matches!(c, '+' | '-')))
                    && !range
                {
                    self.i += 1;
                } else {
                    break;
                }
            }
            let t: String = self.s[a..self.i].iter().collect();
            return match t.parse::<f64>() {
                Ok(v) if v.is_finite() => ex(E::Num(v)),
                _ => err(at, format!("bad number '{t}'"), "e.g. 0.5 or 2e-3"),
            };
        }
        let w = self.word();
        if w.is_empty() {
            return err(
                at,
                format!("unexpected {}", self.found()),
                "a number, a name, f(x), [..] or (...)",
            );
        }
        if WORDS.contains(&w.as_str()) {
            return err(
                at,
                format!("unexpected '{w}'"),
                format!("'{w}' starts a statement or is misplaced"),
            );
        }
        self.i += w.chars().count();
        if self.peek("(") {
            let args = self.args(&w)?;
            return ex(E::Call(w, args));
        }
        ex(E::Name(w))
    }
    fn string(&mut self, q: char) -> R<Ex> {
        let at = self.i;
        let open = || {
            CodeError::new(
                at,
                "the string never closes",
                format!("close it with {q} on the same line"),
            )
        };
        self.i += 1;
        let (mut parts, mut t) = (vec![], String::new());
        loop {
            let c = *self.s.get(self.i).ok_or_else(open)?;
            self.i += 1;
            match c {
                '\n' => return Err(open()),
                '\\' => {
                    let e = *self.s.get(self.i).ok_or_else(open)?;
                    self.i += 1;
                    t.push(match e {
                        'n' => '\n',
                        't' => '\t',
                        e => e,
                    });
                }
                '{' => {
                    if !t.is_empty() {
                        parts.push(Part::Text(std::mem::take(&mut t)));
                    }
                    parts.push(Part::Ex(self.expr()?));
                    self.need("}", "\"Leaf{i}\"; write \\{ for a plain brace")?;
                }
                c if c == q => break,
                c => t.push(c),
            }
        }
        if !t.is_empty() || parts.is_empty() {
            parts.push(Part::Text(t));
        }
        Ok(Ex {
            e: E::Str(parts),
            at,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(s: &str) -> String {
        let e = parse(s).unwrap_err();
        format!("{}: {} ({})", e.at, e.msg, e.hint)
    }

    #[test]
    fn statements_and_newlines() {
        let p = parse(
            "fn f(a, b=2) { return a*b }\nx = f(1,\n  3) + 1\nif x > 2 {\n y = 1\n} else if x == 1 { y = 2 }\nelse { y = 3 }\nfor i, p in [1, 2] { x += p }\nwhile x > 0 { x-- }\nxs[0].pos.z -= 1; a = -x\n",
        )
        .unwrap();
        assert_eq!(p.len(), 7, "{p:#?}");
        assert!(
            matches!(&p[2].s, S::If(_, _, b) if matches!(&b[0].s, S::If(_, _, c) if c.len() == 1))
        );
        // the operator at the end of a line continues it, a new line ends it
        assert_eq!(parse("a = 1 +\n 2\nb = 3").unwrap().len(), 2);
        assert_eq!(parse("a = 1\n-b.push(2)").unwrap().len(), 2);
        assert_eq!(parse("a = b - 1; c = b -- 1").unwrap().len(), 2);
    }

    #[test]
    fn literals() {
        let one = |s: &str| parse_expr(s).unwrap().e;
        assert_eq!(one("0..3 ".trim_end_matches("..3 ")), E::Num(0.0));
        assert!(matches!(one("#f80"), E::Color([r, _, b]) if r == 1.0 && b == 0.0));
        assert!(matches!(one("\"Leaf{i+1}.\""), E::Str(p) if p.len() == 3));
        assert!(matches!(one("{a=1, b: 2, c}"), E::Rec(r) if r.len() == 3));
        assert!(
            matches!(one("2 ** 3 ** 2"), E::Bin(Bin::Pow, _, b) if matches!(b.e, E::Bin(Bin::Pow, ..)))
        );
        assert!(matches!(one("a or b and not c"), E::Bin(Bin::Or, ..)));
        let p = parse("for i in 0..n*2 step 0.5 {}").unwrap();
        assert!(
            matches!(&p[0].s, S::For(None, _, it, _) if matches!(&it.e, E::Range(_, _, false, Some(_))))
        );
        assert!(matches!(
            &parse("cam(frames=0..59)").unwrap()[0].s,
            S::Do(_)
        ));
    }

    #[test]
    fn errors_say_where() {
        assert!(e("x = (1").starts_with("6: expected ')', found the end"));
        assert!(e("for (let i = 0; i < 3; i++) {}").contains("for i in 0..10"));
        assert!(e("x = 2^3").contains("pow(a, b)"));
        assert!(e("x = 1 y = 2").starts_with("6: unexpected 'y'"));
        assert!(e("if a { b = 1").contains("never closes"));
        assert!(e("box(pos=1 2)").contains("expected ',' or ')'"));
        assert!(e("foo").contains("expected '=' or '('"));
        assert!(e("f(1) = 2").contains("cannot be set"));
        assert!(e(&"(".repeat(500)).contains("nested too deeply"));
        assert!(e(&"-".repeat(500)).contains("nested too deeply"));
        assert!(e(&"if a {".repeat(500)).contains("nested too deeply"));
        assert!(
            e(&format!("if a {{}}{}", " else if a {}".repeat(500))).contains("nested too deeply")
        );
        assert!(e("s = \"abc").contains("never closes"));
    }

    #[test]
    fn blocks_end_where_they_should() {
        for (s, n) in [
            ("a = {b=1} }x", 10),
            ("s = \"{i}}\" }x", 11),
            ("c = #fff # } no\n}x", 16),
            ("/* } */ }x", 8),
            ("s = '\"' }x", 8),
            ("s = \"\\\"}\" }x", 10),
        ] {
            assert_eq!(body_end(s), Ok(n), "{s}");
        }
        assert_eq!(body_end("a = \"x\n }"), Err(4));
    }
}

//! Text to [`MatGraph`]: statements `name = expr` split by `;` or newlines; a name is a channel, else a value.
//! `for i in 0..8 { }`, `if c { } else { }`, `break` and `fn f(a, b=1) { return a*b }` are worked out here: loops are
//! unrolled, both sides of an `if` are computed and one is picked, so the graph is always a plain list of nodes.
use crate::spec::{fun, Fun, Ty, CHANNELS, D, FUNS, INPUTS, READ};
use kiln_ir::{MatArg, MatDef, MatGraph, MatNode};
use std::collections::HashMap;

/// Most nodes a graph may have.
pub const MAX_NODES: usize = 4096;
/// Most turns of one `for`, and most statements a graph may run in all its loops and functions.
pub const MAX_TURNS: usize = 1024;
const MAX_STEPS: usize = 20_000;
/// Brackets, signs and blocks inside each other: every level is a few calls deep on the stack.
const MAX_NEST: usize = 64;

/// A problem in a graph: character offset in the parsed text, what is wrong, how to fix it.
#[derive(Clone, Debug, PartialEq)]
pub struct MatError {
    pub at: usize,
    pub msg: String,
    pub hint: String,
}

type Res<T> = Result<T, MatError>;

fn err<T>(at: usize, msg: impl Into<String>, hint: impl Into<String>) -> Res<T> {
    Err(MatError { at, msg: msg.into(), hint: hint.into() })
}

#[derive(Clone, Debug, PartialEq)]
enum T {
    Num(f32),
    Id(String),
    Col([f32; 3]),
    Str(String),
    Sym(char),
    End,
}

/// sRGB to linear, as Blender reads a hex colour.
fn lin(c: f32) -> f32 {
    if c < 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Two-character symbols and the one that stands for each in the token list (`**` is a power too).
const TWO: &[(&str, char)] = &[
    ("**", '^'), ("..", '~'), ("<=", '\u{2264}'), (">=", '\u{2265}'), ("==", '\u{2261}'), ("!=", '\u{2260}'), ("&&", '&'), ("||", '|'),
    ("+=", '\u{2295}'), ("-=", '\u{2296}'), ("*=", '\u{2297}'), ("/=", '\u{2298}'),
];

fn show(c: char) -> String {
    TWO.iter().find(|t| t.1 == c && c != '^').map_or_else(|| c.to_string(), |t| t.0.into())
}

fn lex(src: &str) -> Res<Vec<(T, usize)>> {
    let c: Vec<char> = src.chars().collect();
    let (mut i, mut depth, mut out) = (0, 0i32, vec![]);
    while i < c.len() {
        let (ch, at) = (c[i], i);
        let next = c.get(i + 1).copied().unwrap_or(' ');
        if ch == '\n' && depth == 0 {
            out.push((T::Sym(';'), at));
            i += 1;
        } else if ch.is_whitespace() {
            i += 1;
        } else if ch == '#' || (ch == '/' && next == '/') {
            let n = c[i + 1..].iter().take_while(|x| x.is_ascii_alphanumeric()).count();
            let hex = ch == '#' && (n == 3 || n == 6) && c[i + 1..=i + n].iter().all(|x| x.is_ascii_hexdigit());
            if hex {
                let d: Vec<u32> = c[i + 1..=i + n].iter().map(|x| x.to_digit(16).unwrap()).collect();
                let v = |k: usize| if n == 3 { d[k] * 17 } else { d[2 * k] * 16 + d[2 * k + 1] } as f32 / 255.0;
                out.push((T::Col([lin(v(0)), lin(v(1)), lin(v(2))]), at));
                i += n + 1;
            } else if ch == '#' && n > 0 {
                let w: String = c[i..=i + n].iter().collect();
                return err(at, format!("bad colour '{w}'"), "#rgb or #rrggbb; a comment needs a space after #");
            } else {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
            }
        } else if ch.is_ascii_digit() || (ch == '.' && next.is_ascii_digit()) {
            while i < c.len() && (c[i].is_ascii_digit() || (c[i] == '.' && c.get(i + 1) != Some(&'.'))) {
                i += 1;
            }
            if i < c.len() && (c[i] == 'e' || c[i] == 'E') {
                let k = i + 1 + usize::from(matches!(c.get(i + 1), Some('-' | '+')));
                if c.get(k).is_some_and(|x| x.is_ascii_digit()) {
                    i = k;
                    while i < c.len() && c[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            let w: String = c[at..i].iter().collect();
            match w.parse::<f32>() {
                Ok(v) if v.is_finite() => out.push((T::Num(v), at)),
                _ => return err(at, format!("bad number '{w}'"), "e.g. 0.5 or 1e-3"),
            }
        } else if ch.is_ascii_alphabetic() || ch == '_' {
            while i < c.len() && (c[i].is_ascii_alphanumeric() || c[i] == '_') {
                i += 1;
            }
            out.push((T::Id(c[at..i].iter().collect()), at));
        } else if ch == '"' {
            i += 1;
            let mut s = String::new();
            while i < c.len() && c[i] != '"' {
                if c[i] == '\\' && i + 1 < c.len() {
                    i += 1;
                }
                s.push(c[i]);
                i += 1;
            }
            if i >= c.len() {
                return err(at, "unterminated string", "close it with \"");
            }
            i += 1;
            out.push((T::Str(s), at));
        } else if let Some(t) = TWO.iter().find(|t| t.0.starts_with(ch) && t.0.ends_with(next)) {
            out.push((T::Sym(t.1), at));
            i += 2;
        } else if "+-*/%^<>=(),;:.{}?!".contains(ch) {
            depth += (ch == '(') as i32 - (ch == ')') as i32;
            out.push((T::Sym(ch), at));
            i += 1;
        } else {
            return err(at, format!("unexpected '{ch}'"), "statements are `name = expression`, split by ; or new lines");
        }
    }
    out.push((T::End, c.len()));
    Ok(out)
}

/// The closest of `opts` to a misspelt word.
pub(crate) fn close<'a>(got: &str, opts: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let lev = |b: &str| {
        let b: Vec<char> = b.chars().collect();
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, x) in got.chars().enumerate() {
            let (mut diag, mut left) = (row[0], i + 1);
            row[0] = left;
            for (j, y) in b.iter().enumerate() {
                let v = (row[j + 1] + 1).min(left + 1).min(diag + usize::from(x != *y));
                diag = row[j + 1];
                (row[j + 1], left) = (v, v);
            }
        }
        row[b.len()]
    };
    opts.map(|o| (lev(o), o)).filter(|(d, o)| *d <= 2 && *d < o.len().max(2)).min().map(|(_, o)| o)
}

type Scope = HashMap<String, MatArg>;
/// Call arguments before they are matched to a signature: name, value, stop position, offset.
type Args = Vec<(Option<String>, MatArg, Option<f32>, usize)>;

struct P<'p, 'a> {
    t: Vec<(T, usize)>,
    i: usize,
    /// Inside a `shader` body errors point at the call instead.
    call_at: Option<(usize, String)>,
    b: &'p mut Build<'a>,
}

struct Build<'a> {
    defs: &'a [MatDef],
    nodes: Vec<MatNode>,
    vecs: Vec<bool>,
    bools: Vec<bool>,
    outs: Vec<(String, MatArg)>,
    depth: usize,
    /// Own functions, statements run so far, and how many own functions are open.
    fns: Vec<Func>,
    steps: usize,
    in_fn: usize,
    /// Where the functions of the open `shader` start; a body sees no others.
    own: usize,
    /// Brackets, signs and blocks open now ([`MAX_NEST`]).
    nest: usize,
    /// Nodes by content, for [`Build::push`].
    known: HashMap<String, u32>,
}

#[derive(Clone)]
struct Func {
    name: String,
    /// Name, default.
    params: Vec<(String, Option<MatArg>)>,
    body: Vec<(T, usize)>,
}

/// `box(blend)`: how much a pattern laid on the x, y and z faces counts here (adds up to 1), by the object's normal.
const BOX: &str = "n = abs(obj_nrm); m = max(n.x, max(n.y, n.z)); w = max(n - m*(1-clamp(blend)), 0.00001); return w/(w.x+w.y+w.z)";

/// The hidden value that says a loop has ended.
const BRK: &str = "break";

fn channel(n: &str) -> Option<&'static (&'static str, bool, u8, &'static [&'static str])> {
    CHANNELS.iter().find(|c| c.0 == n || c.3.contains(&n))
}

impl<'a> Build<'a> {
    fn new(defs: &'a [MatDef]) -> Self {
        Build {
            defs,
            nodes: vec![],
            vecs: vec![],
            bools: vec![],
            outs: vec![],
            depth: 0,
            fns: vec![],
            steps: 0,
            in_fn: 0,
            own: 0,
            nest: 0,
            known: HashMap::new(),
        }
    }

    fn is_vec(&self, a: &MatArg) -> bool {
        match a {
            MatArg::V(_) => true,
            MatArg::N { comp: 1.., .. } => false,
            MatArg::N { node, out: 0, .. } => self.vecs[*node as usize],
            MatArg::N { node, out, .. } => {
                fun(&self.nodes[*node as usize].kind).is_some_and(|f| f.outs[*out as usize].1)
            }
            _ => false,
        }
    }

    /// Whether a value is always 0 or 1.
    fn is_bool(&self, a: &MatArg) -> bool {
        match a {
            MatArg::F(x) => *x == 0.0 || *x == 1.0,
            MatArg::N { node, out: 0, .. } => self.bools[*node as usize],
            _ => false,
        }
    }

    fn push(&mut self, kind: &str, args: Vec<(String, MatArg)>, vec: bool) -> MatArg {
        let n = MatNode { kind: kind.into(), args };
        // the same node twice is one node
        let id = format!("{n:?}");
        let node = match self.known.get(&id) {
            Some(i) => *i as usize,
            None => {
                self.known.insert(id, self.nodes.len() as u32);
                self.bools.push(crate::compile::makes_bool(&n, &self.bools));
                self.nodes.push(n);
                self.vecs.push(vec);
                self.nodes.len() - 1
            }
        };
        MatArg::N { node: node as u32, out: 0, comp: 0 }
    }

    /// A call of `f` with every argument given, folded when it is constant arithmetic.
    fn make(&mut self, f: &Fun, args: Vec<(String, MatArg)>) -> MatArg {
        let wide = f.args.iter().zip(&args).any(|((_, t, _), (_, a))| *t == Ty::A && self.is_vec(a));
        if let Some(v) = crate::fold::fold(f.name, &args, wide) {
            return v;
        }
        self.push(f.name, args, wide || f.outs[0].1)
    }

    /// The material's own value of a channel, if a graph can read it.
    fn own_value(&mut self, channel: &str) -> Option<MatArg> {
        let c = CHANNELS.iter().find(|c| c.0 == channel && READ.iter().any(|r| r.0 == c.0))?;
        Some(self.push(&format!("mat_{channel}"), vec![], c.1))
    }

    fn op(&mut self, name: &str, a: MatArg, b: MatArg) -> MatArg {
        self.make(fun(name).expect("operator"), vec![("a".into(), a), ("b".into(), b)])
    }
}

impl P<'_, '_> {
    fn peek(&self) -> &T {
        &self.t[self.i].0
    }
    fn at(&self) -> usize {
        self.t[self.i].1
    }
    /// The token after this one.
    fn after(&self) -> &T {
        self.t.get(self.i + 1).map_or(&T::End, |t| &t.0)
    }
    /// One bracket, sign, call or block further in: `f` calls itself through this, and the stack has an end.
    fn deeper<R>(&mut self, f: impl FnOnce(&mut Self) -> Res<R>) -> Res<R> {
        if self.b.nest >= MAX_NEST {
            return err(self.at(), "nested too deeply", format!("at most {MAX_NEST} brackets and blocks inside each other: name a part, x = ..."));
        }
        self.b.nest += 1;
        let r = f(self);
        self.b.nest -= 1;
        r
    }
    fn eat(&mut self, c: char) -> bool {
        let hit = *self.peek() == T::Sym(c);
        self.i += usize::from(hit);
        hit
    }
    fn need(&mut self, c: char, hint: &str) -> Res<()> {
        if self.eat(c) {
            return Ok(());
        }
        let got = match self.peek() {
            T::End => "the end".to_string(),
            T::Sym(s) => format!("'{}'", show(*s)),
            T::Id(s) => format!("'{s}'"),
            t => format!("{t:?}"),
        };
        err(self.at(), format!("expected '{c}', got {got}"), hint)
    }

    fn expr(&mut self, sc: &Scope) -> Res<MatArg> {
        self.deeper(|p| p.choice(sc))
    }

    fn choice(&mut self, sc: &Scope) -> Res<MatArg> {
        let at = self.at();
        let c = self.logic(sc, true)?;
        if !self.eat('?') {
            return Ok(c);
        }
        let a = self.expr(sc)?;
        self.need(':', "cond ? a : b")?;
        let b = self.expr(sc)?;
        self.select(c, a, b, at)
    }

    fn logic(&mut self, sc: &Scope, or: bool) -> Res<MatArg> {
        let next = |p: &mut Self| if or { p.logic(sc, false) } else { p.compare(sc) };
        let mut a = next(self)?;
        loop {
            let at = self.at();
            if !self.eat(if or { '|' } else { '&' }) {
                return Ok(a);
            }
            let b = next(self)?;
            let (x, y) = (self.truth(a, at)?, self.truth(b, at)?);
            a = self.b.op(if or { "max" } else { "mul" }, x, y);
        }
    }

    fn compare(&mut self, sc: &Scope) -> Res<MatArg> {
        let mut a = self.sum(sc)?;
        loop {
            let at = self.at();
            let T::Sym(c) = *self.peek() else { return Ok(a) };
            if !['<', '>', '\u{2264}', '\u{2265}', '\u{2261}', '\u{2260}'].contains(&c) {
                return Ok(a);
            }
            self.i += 1;
            let b = self.sum(sc)?;
            if self.b.is_vec(&a) || self.b.is_vec(&b) {
                return err(at, format!("'{}' compares two numbers", show(c)), "take a part (.x) or bw(colour)");
            }
            a = match c {
                '<' => self.b.op("lt", a, b),
                '>' => self.b.op("gt", a, b),
                '\u{2264}' => { let g = self.b.op("gt", a, b); self.b.op("sub", MatArg::F(1.0), g) }
                '\u{2265}' => { let l = self.b.op("lt", a, b); self.b.op("sub", MatArg::F(1.0), l) }
                _ => {
                    let e = self.b.make(fun("compare").expect("function"), vec![("a".into(), a), ("b".into(), b), ("eps".into(), MatArg::F(0.0))]);
                    if c == '\u{2261}' { e } else { self.b.op("sub", MatArg::F(1.0), e) }
                }
            };
        }
    }

    /// 1 or 0 for a condition.
    fn truth(&mut self, a: MatArg, at: usize) -> Res<MatArg> {
        if self.b.is_vec(&a) {
            return err(at, "a condition is a number", "e.g. pos.z < 0, or length(v) > 1");
        }
        if let MatArg::F(x) = a {
            return Ok(MatArg::F(f32::from(x != 0.0)));
        }
        if self.b.is_bool(&a) {
            return Ok(a);
        }
        let e = self.b.make(fun("compare").expect("function"), vec![("a".into(), a), ("b".into(), MatArg::F(0.0)), ("eps".into(), MatArg::F(0.0))]);
        Ok(self.b.op("sub", MatArg::F(1.0), e))
    }

    /// `c ? a : b`, both sides computed.
    fn select(&mut self, c: MatArg, a: MatArg, b: MatArg, at: usize) -> Res<MatArg> {
        let c = self.truth(c, at)?;
        if a == b || c == MatArg::F(1.0) {
            return Ok(a);
        }
        if c == MatArg::F(0.0) {
            return Ok(b);
        }
        let bool = |v: f32, w: &MatArg| *w == MatArg::F(v);
        if bool(1.0, &a) && self.b.is_bool(&b) {
            return Ok(if bool(0.0, &b) { c } else { self.b.op("max", b, c) });
        }
        if bool(0.0, &a) && self.b.is_bool(&b) {
            let n = self.b.op("sub", MatArg::F(1.0), c);
            return Ok(if bool(1.0, &b) { n } else { self.b.op("mul", b, n) });
        }
        self.call_fun(fun("mix").expect("function"), vec![(None, b, None, at), (None, a, None, at), (None, c, None, at)], at)
    }

    fn sum(&mut self, sc: &Scope) -> Res<MatArg> {
        let mut a = self.product(sc)?;
        loop {
            let op = if self.eat('+') { "add" } else if self.eat('-') { "sub" } else { return Ok(a) };
            let b = self.product(sc)?;
            a = self.b.op(op, a, b);
        }
    }

    fn product(&mut self, sc: &Scope) -> Res<MatArg> {
        let mut a = self.unary(sc)?;
        loop {
            let op = if self.eat('*') { "mul" } else if self.eat('/') { "div" } else if self.eat('%') { "mod" } else { return Ok(a) };
            let b = self.unary(sc)?;
            a = if op == "mod" && (self.b.is_vec(&a) || self.b.is_vec(&b)) {
                self.b.make(fun("wrap").expect("function"), vec![("x".into(), a), ("max".into(), b), ("min".into(), MatArg::F(0.0))])
            } else {
                self.b.op(op, a, b)
            };
        }
    }

    fn unary(&mut self, sc: &Scope) -> Res<MatArg> {
        if self.eat('-') {
            let a = self.deeper(|p| p.unary(sc))?;
            return Ok(self.b.op("mul", a, MatArg::F(-1.0)));
        }
        let at = self.at();
        if self.eat('!') {
            let a = self.deeper(|p| p.unary(sc))?;
            let a = self.truth(a, at)?;
            return Ok(self.b.op("sub", MatArg::F(1.0), a));
        }
        if self.eat('+') {
            return self.deeper(|p| p.unary(sc));
        }
        let a = self.postfix(sc)?;
        let at = self.at();
        if self.eat('^') {
            let b = self.deeper(|p| p.unary(sc))?;
            if self.b.is_vec(&a) || self.b.is_vec(&b) {
                return err(at, "'^' takes two numbers", "gamma(colour, 2.2) raises every channel of a colour");
            }
            return Ok(self.b.op("pow", a, b));
        }
        Ok(a)
    }

    fn postfix(&mut self, sc: &Scope) -> Res<MatArg> {
        let mut a = self.atom(sc)?;
        while self.eat('.') {
            let at = self.at();
            let T::Id(w) = self.peek().clone() else {
                return err(at, "expected a part after '.'", ".x .y .z or an output, e.g. noise(obj).color");
            };
            self.i += 1;
            let comp = match w.as_str() {
                "x" | "r" => 1,
                "y" | "g" => 2,
                "z" | "b" => 3,
                _ => 0,
            };
            let outs = match &a {
                MatArg::N { node, comp: 0, out: 0 } => {
                    let k = &self.b.nodes[*node as usize].kind;
                    fun(k).map(|f| (k.clone(), f.outs)).filter(|o| o.1.len() > 1)
                }
                _ => None,
            };
            if comp == 0 {
                let Some((_, os)) = &outs else {
                    return err(at, format!("no part '.{w}'"), "a vector or colour has .x .y .z (or .r .g .b)");
                };
                let Some(k) = os.iter().position(|o| o.0 == w) else {
                    let l: Vec<&str> = os.iter().map(|o| o.0).collect();
                    return err(at, format!("no output '.{w}'"), format!("outputs: .{}", l.join(" .")));
                };
                let MatArg::N { node, .. } = a else { unreachable!() };
                a = MatArg::N { node, out: k as u8, comp: 0 };
                continue;
            }
            a = match a {
                MatArg::V(v) => MatArg::F(v[comp as usize - 1]),
                MatArg::N { node, out, comp: 0 } if self.b.is_vec(&a) => MatArg::N { node, out, comp },
                _ => return err(at, format!("'.{w}' of a number"), "only vectors and colours have parts; noise(..).color is one"),
            };
        }
        Ok(a)
    }

    fn atom(&mut self, sc: &Scope) -> Res<MatArg> {
        let at = self.at();
        let t = self.peek().clone();
        self.i += usize::from(t != T::End);
        match t {
            T::Num(v) => Ok(MatArg::F(v)),
            T::Col(c) => Ok(MatArg::V(c)),
            T::Str(s) => Ok(MatArg::Text(s)),
            T::Sym('(') => {
                let mut v = vec![self.expr(sc)?];
                while self.eat(',') {
                    v.push(self.expr(sc)?);
                }
                self.need(')', "close the bracket")?;
                match v.len() {
                    1 => Ok(v.remove(0)),
                    3 => self.call_fun(fun("vec").unwrap(), v.into_iter().map(|a| (None, a, None, at)).collect(), at),
                    n => err(at, format!("({n} values)"), "a vector has three: (x, y, z)"),
                }
            }
            T::Id(n) if *self.peek() == T::Sym('(') => {
                self.i += 1;
                let mut args: Args = vec![];
                while !self.eat(')') {
                    let at = self.at();
                    let name = match (self.peek().clone(), self.after()) {
                        (T::Id(k), T::Sym('=')) => {
                            self.i += 2;
                            Some(k)
                        }
                        _ => None,
                    };
                    // words stay words where the function wants one of a list
                    let word = |p: &Self| match (p.peek(), p.after()) {
                        (T::Id(w), T::Sym(',' | ')')) => Some(w.clone()),
                        _ => None,
                    };
                    let is_word = name.as_ref().is_some_and(|k| {
                        fun(&n).is_some_and(|f| f.args.iter().any(|(a, t, _)| a == k && matches!(t, Ty::E(_))))
                    });
                    // `image(base_tex, p)`: a picture of the material's own line
                    let own = n == "image" && args.is_empty() && name.as_deref().is_none_or(|k| k == "file");
                    let v = match word(self) {
                        Some(w) if is_word || own && crate::own_slot(&w).is_some() => {
                            self.i += 1;
                            MatArg::Text(w)
                        }
                        _ => self.expr(sc)?,
                    };
                    let (mut v, mut pos) = (v, None);
                    if self.eat(':') {
                        let MatArg::F(x) = v else {
                            return err(at, "a stop's position is a plain number", "ramp(n, 0:#000, 0.4:#a52, 1:#fff)");
                        };
                        pos = Some(x);
                        v = self.expr(sc)?;
                    }
                    args.push((name, v, pos, at));
                    if !self.eat(',') {
                        self.need(')', "arguments are split by commas")?;
                        break;
                    }
                }
                self.call(&n, args, at)
            }
            T::Id(n) => self.name(&n, sc, at),
            T::End => err(at, "the expression ends early", "e.g. base = mix(#222, #a52, 0.5)"),
            T::Sym(c) => err(at, format!("unexpected '{}'", show(c)), "a number, colour, name or function goes here"),
        }
    }

    fn name(&mut self, n: &str, sc: &Scope, at: usize) -> Res<MatArg> {
        if let Some(v) = sc.get(n) {
            return Ok(v.clone());
        }
        if let Some(v) = INPUTS.iter().find(|i| i.0 == n) {
            return Ok(self.b.push(v.0, vec![], v.1));
        }
        if n == "pi" {
            return Ok(MatArg::F(std::f32::consts::PI));
        }
        if let Some(c) = channel(n) {
            if let Some((_, v)) = self.b.outs.iter().find(|(k, _)| k == c.0) {
                return Ok(v.clone());
            }
            if let Some(v) = self.b.own_value(c.0) {
                return Ok(v);
            }
            let own: Vec<&str> = READ.iter().map(|r| r.0).collect();
            return err(at, format!("'{n}' is read before it is set"), format!("set it first: {n} = ...; of the material's own keys a graph can read {}", own.join(" ")));
        }
        if fun(n).is_some() {
            return err(at, format!("{n} is a function"), format!("call it: {n}(...)"));
        }
        let all = sc.keys().map(|k| k.as_str()).chain(INPUTS.iter().map(|i| i.0));
        let hint = match close(n, all) {
            Some(s) => format!("did you mean '{s}'?"),
            None => {
                let i: Vec<&str> = INPUTS.iter().map(|i| i.0).collect();
                format!("set it on an earlier line (a value cannot use itself or a later one); inputs: {}", i.join(" "))
            }
        };
        err(at, format!("unknown value '{n}'"), hint)
    }

    fn call(&mut self, n: &str, mut args: Args, at: usize) -> Res<MatArg> {
        if let Some(f) = self.b.fns[self.b.own..].iter().find(|f| f.name == n).cloned() {
            return self.call_own(&f, args, at);
        }
        if n == "box" {
            if args.iter().any(|a| self.b.is_vec(&a.1)) {
                return err(at, "box's blend is a number, this is a vector or colour", "box() or box(0.2): how much a pattern counts on the x, y and z faces");
            }
            let f = Func { name: n.into(), params: vec![("blend".into(), Some(MatArg::F(0.2)))], body: lex(BOX)? };
            return self.call_own(&f, args, at).map_err(|e| MatError { at, msg: format!("box: {}", e.msg), ..e });
        }
        // the names particle rules and scene code use for the same things
        let n = match n {
            "lerp" => "mix",
            "ln" => "log",
            "len" => "length",
            "dist" => "distance",
            "mod" if args.iter().any(|a| self.b.is_vec(&a.1)) => "wrap",
            "vec" | "vec3" | "rgb" => {
                if let [(None, _, None, _)] = &args[..] {
                    let a = &args[0];
                    args = vec![a.clone(), a.clone(), a.clone()];
                    if self.b.is_vec(&args[0].1) {
                        return Ok(args.remove(0).1);
                    }
                }
                if args.len() == 2 && args.iter().all(|a| a.0.is_none()) {
                    args.push((None, MatArg::F(0.0), None, at)); // vec(u, v)
                }
                "vec"
            }
            n => n,
        };
        let plain = args.iter().all(|a| a.0.is_none() && a.2.is_none());
        if plain && args.len() == 3 && n == "hsv" && !args.iter().any(|a| self.b.is_vec(&a.1)) {
            let v = self.call_fun(fun("vec").expect("function"), args, at)?;
            return self.call_fun(fun("from_hsv").expect("function"), vec![(None, v, None, at)], at);
        }
        let want = [("step", 2, "step(edge, x)"), ("smoothstep", 3, "smoothstep(lo, hi, x)"), ("select", 3, "select(cond, a, b)")];
        if let Some((_, k, usage)) = want.iter().find(|w| w.0 == n) {
            if !plain || args.len() != *k {
                return err(at, format!("{n} takes {k} values"), *usage);
            }
            let v: Vec<MatArg> = args.into_iter().map(|a| a.1).collect();
            let [a, b] = [v[0].clone(), v[1].clone()];
            return match n {
                "step" => {
                    if self.b.is_vec(&a) || self.b.is_vec(&b) {
                        return err(at, "step compares two numbers", *usage);
                    }
                    let l = self.b.op("lt", b, a);
                    Ok(self.b.op("sub", MatArg::F(1.0), l))
                }
                "select" => self.select(a, b, v[2].clone(), at),
                _ => {
                    let named = |k: &str, v: MatArg| (Some(k.to_string()), v, None, at);
                    let x = v[2].clone();
                    self.call_fun(fun("map").expect("function"), vec![(None, x, None, at), (None, a, None, at), (None, b, None, at), named("type", MatArg::Text("smooth".into()))], at)
                }
            };
        }
        if self.b.defs.iter().any(|d| d.name == n) || crate::library().iter().any(|d| d.name == n) {
            let before = self.b.outs.clone();
            let v = self.expand(n, args, at)?;
            self.b.outs = before;
            return v.ok_or(MatError {
                at,
                msg: format!("shader '{n}' has no value"),
                hint: format!("use it as a statement, `{n}(...)`, or set `out = ...` in it"),
            });
        }
        let Some(f) = fun(n) else {
            let all = FUNS.iter().map(|f| f.name).chain(self.b.defs.iter().map(|d| d.name.as_str())).chain(self.b.fns[self.b.own..].iter().map(|f| f.name.as_str()));
            let hint = match close(n, all.chain(crate::library().iter().map(|d| d.name.as_str()))) {
                Some(s) => format!("did you mean '{s}'?"),
                None => format!("functions: {}", FUNS.iter().map(|f| f.name).collect::<Vec<_>>().join(" ")),
            };
            return err(at, format!("unknown function '{n}'"), hint);
        };
        self.call_fun(f, args, at)
    }

    fn call_fun(&mut self, f: &Fun, args: Args, at: usize) -> Res<MatArg> {
        let usage = || format!("{}({})", f.name, f.args.iter().map(|a| a.0).collect::<Vec<_>>().join(", "));
        let stops = f.name == "ramp" || f.name == "curve";
        let mut got: Vec<Option<(MatArg, usize)>> = vec![None; f.args.len()];
        let mut st: Vec<(Option<f32>, [f32; 3], usize)> = vec![];
        let mut pos_i = 0;
        for (name, v, pos, a) in args {
            if stops && name.is_none() && (pos.is_some() || pos_i > 0) {
                let c = match v {
                    MatArg::F(x) => [x; 3],
                    MatArg::V(c) => c,
                    _ => return err(a, "a stop is a constant", "mix(a, b, t) blends values that change"),
                };
                st.push((pos, c, a));
                continue;
            }
            if pos.is_some() {
                return err(a, format!("{} has no stops", f.name), "only ramp and curve take pos:value");
            }
            let i = match &name {
                None => {
                    pos_i += 1;
                    pos_i - 1
                }
                Some(k) => match f.args.iter().position(|x| x.0 == k) {
                    Some(i) => i,
                    None => {
                        let hint = match close(k, f.args.iter().map(|x| x.0)) {
                            Some(s) => format!("did you mean {s}=? {}", usage()),
                            None => usage(),
                        };
                        return err(a, format!("{} has no input '{k}'", f.name), hint);
                    }
                },
            };
            if i >= f.args.len() {
                return err(a, format!("too many values for {}", f.name), usage());
            }
            if got[i].is_some() {
                return err(a, format!("{} given twice", f.args[i].0), usage());
            }
            got[i] = Some((v, a));
        }
        // a 4D texture is one with `w`
        let set = |k: &str| f.args.iter().position(|x| x.0 == k).is_some_and(|i| got[i].is_some());
        let dim4 = set("w") && !set("dim");
        let mut full = vec![];
        for ((k, ty, d), g) in f.args.iter().zip(got) {
            let Some((v, a)) = g else {
                let v = match d {
                    D::Req => return err(at, format!("{} needs {k}", f.name), usage()),
                    D::N(_) if *k == "dim" && dim4 => MatArg::F(4.0),
                    D::N(v) => MatArg::F(*v),
                    D::V3(v) => MatArg::V(*v),
                    D::W(w) => MatArg::Text(w.to_string()),
                    D::In(i) => {
                        let own = matches!(full.first(), Some((_, MatArg::Text(w))) if crate::own_slot(w).is_some());
                        self.name(if own { "tex_uv" } else { i }, &Scope::new(), at)?
                    }
                };
                full.push((k.to_string(), v));
                continue;
            };
            let vec = self.b.is_vec(&v);
            let word = matches!(v, MatArg::Text(_));
            let v = match (ty, v) {
                (Ty::E(o), MatArg::Text(w)) if o.contains(&w.as_str()) => MatArg::Text(w),
                (Ty::E(o), v) => {
                    let w = if let MatArg::Text(w) = v { w } else { "that".into() };
                    return err(a, format!("{k}={w}: unknown"), format!("one of {}", o.join(" ")));
                }
                (Ty::S, MatArg::Text(w)) if w.contains("#img:") => {
                    return err(a, format!("image() takes a picture file, not a part of one: \"{w}\""), "a picture inside a GLB works as base_tex=\"x.glb#img:Name\" on the mat line, and the graph reads it as base")
                }
                (Ty::S, v @ MatArg::Text(_)) => v,
                (Ty::S, _) => return err(a, format!("{k} is a file name in quotes"), "image(\"bark.png\", uv*2), or a picture of the mat line: image(base_tex, tex_uv)"),
                (_, MatArg::Text(w)) if word => return err(a, format!("{k} is a value, not \"{w}\""), usage()),
                (Ty::I(lo, hi), MatArg::F(x)) if x.fract() == 0.0 && x >= *lo as f32 && x <= *hi as f32 => MatArg::F(x),
                (Ty::I(lo, hi), _) => return err(a, format!("{k} is a whole number"), format!("{k}={lo}..{hi}, a constant")),
                (Ty::C, v @ MatArg::F(_)) => v,
                (Ty::C, _) => return err(a, format!("{k} is a constant number"), format!("write the number: {k}=0.5")),
                (Ty::F, _) if vec => {
                    return err(a, format!("{} {k} is a number, this is a vector or colour", f.name), "take a part (.x .y .z) or bw(colour)")
                }
                // Blender turns a number into a grey / a vector of it
                (Ty::V, MatArg::F(x)) => MatArg::V([x; 3]),
                (_, v) => v,
            };
            full.push((k.to_string(), v));
        }
        if stops {
            if st.len() < 2 {
                return err(at, format!("{} needs two stops or more", f.name), "ramp(n, #2b1a10, #8a6a4a) or ramp(n, 0:#000, 0.4:#a52, 1:#fff)");
            }
            if st.len() > 32 {
                return err(at, format!("{} stops", st.len()), "at most 32");
            }
            let n = st.len() - 1;
            let mut v: Vec<(f32, [f32; 3])> = st.iter().enumerate().map(|(i, (p, c, _))| (p.unwrap_or(i as f32 / n as f32), *c)).collect();
            if v.windows(2).any(|w| w[1].0 < w[0].0) {
                if st.iter().any(|s| s.0.is_none()) {
                    return err(at, "stops are out of order", "give every stop a position: 0:#000, 0.4:#a52, 1:#fff");
                }
                v.sort_by(|a, b| a.0.total_cmp(&b.0));
            }
            full.push(("stops".into(), MatArg::Stops(v)));
        }
        Ok(self.b.make(f, full))
    }

    /// Run a `shader` body: its channel statements apply here; returns its `out`.
    fn expand(&mut self, n: &str, args: Args, at: usize) -> Res<Option<MatArg>> {
        let d = self.b.defs.iter().chain(crate::library()).find(|d| d.name == n).cloned().expect("checked");
        if self.b.depth >= 8 {
            return err(at, format!("shader '{n}' calls itself"), "a shader can use other shaders, never itself (8 deep at most)");
        }
        let mut sc = Scope::new();
        let mut names = vec![];
        for (k, v, _) in params(&d.params).map_err(|e| MatError { at, msg: format!("shader '{n}': {}", e.msg), hint: e.hint })? {
            names.push(k.clone());
            sc.insert(k, v);
        }
        let mut pos_i = 0;
        for (name, v, _, a) in args {
            let k = match name {
                Some(k) => k,
                None => {
                    pos_i += 1;
                    names.get(pos_i - 1).cloned().unwrap_or_default()
                }
            };
            let Some(old) = sc.get(&k) else {
                let hint = match close(&k, names.iter().map(|x| x.as_str())) {
                    Some(s) => format!("did you mean {s}=? it takes {}", names.join(" ")),
                    None => format!("it takes {}", if names.is_empty() { "nothing".into() } else { names.join(" ") }),
                };
                return err(a, format!("shader '{n}' has no '{k}'"), hint);
            };
            let v = match (self.b.is_vec(old), v) {
                (true, MatArg::F(x)) => MatArg::V([x; 3]),
                (false, v) if self.b.is_vec(&v) => return err(a, format!("{k} is a number"), "its default is one"),
                (_, v) => v,
            };
            sc.insert(k, v);
        }
        let (where_, name) = self.call_at.clone().unwrap_or((at, n.to_string()));
        self.b.depth += 1;
        let t = lex(&d.src).map_err(|e| MatError { at, msg: format!("shader '{n}': {}", e.msg), hint: e.hint })?;
        let old = (std::mem::replace(&mut self.t, t), std::mem::replace(&mut self.i, 0), self.call_at.replace((where_, name)));
        // its functions are its own
        let own = std::mem::replace(&mut self.b.own, self.b.fns.len());
        let mut errs = vec![];
        self.body(&mut sc, &mut errs);
        self.b.fns.truncate(self.b.own);
        self.b.own = own;
        (self.t, self.i, self.call_at) = old;
        self.b.depth -= 1;
        match errs.into_iter().next() {
            Some(e) => err(at, format!("shader '{n}': {}", e.msg), e.hint),
            None => Ok(sc.remove("out")),
        }
    }

    /// Call an own function: it sees its parameters and the inputs, and gives what it returns.
    fn call_own(&mut self, f: &Func, args: Args, at: usize) -> Res<MatArg> {
        let usage = || format!("{}({})", f.name, f.params.iter().map(|p| p.0.as_str()).collect::<Vec<_>>().join(", "));
        if self.b.depth >= 16 {
            return err(at, format!("{} calls itself", f.name), "functions cannot recurse; use `for i in 0..8 { }`");
        }
        let mut sc = Scope::new();
        let mut pos_i = 0;
        for (name, v, _, a) in args {
            let k = name.unwrap_or_else(|| {
                pos_i += 1;
                f.params.get(pos_i - 1).map(|p| p.0.clone()).unwrap_or_default()
            });
            if !f.params.iter().any(|p| p.0 == k) || sc.contains_key(&k) {
                return err(a, format!("{} does not take that", f.name), usage());
            }
            sc.insert(k, v);
        }
        for (k, d) in &f.params {
            if !sc.contains_key(k) {
                let Some(d) = d else { return err(at, format!("{} needs {k}", f.name), usage()) };
                sc.insert(k.clone(), d.clone());
            }
        }
        self.b.depth += 1;
        self.b.in_fn += 1;
        let old = (std::mem::replace(&mut self.t, f.body.clone()), std::mem::replace(&mut self.i, 0));
        let done = self.block(&mut sc);
        (self.t, self.i) = old;
        self.b.depth -= 1;
        self.b.in_fn -= 1;
        done?;
        sc.remove("out").ok_or(MatError { at, msg: format!("{} returns nothing", f.name), hint: "end it with `return value`".into() })
    }

    /// Statements up to the end; an error skips to the next one outside any block.
    fn body(&mut self, sc: &mut Scope, errs: &mut Vec<MatError>) {
        while *self.peek() != T::End {
            if self.eat(';') {
                continue;
            }
            let from = self.i;
            if let Err(e) = self.statement(sc) {
                errs.push(e);
                self.i = from;
                let mut open = 0;
                loop {
                    match self.peek() {
                        T::End => break,
                        T::Sym(';') if open == 0 => break,
                        T::Sym('{') => open += 1,
                        T::Sym('}') => {
                            open -= 1;
                            if open <= 0 {
                                self.i += 1;
                                break;
                            }
                        }
                        _ => {}
                    }
                    self.i += 1;
                }
            }
        }
    }

    /// Index just after the `}` that closes the block opening here.
    fn after_block(&self) -> Res<usize> {
        if *self.peek() != T::Sym('{') {
            return err(self.at(), "expected '{'", "if a > b { ... } else if a > c { ... } else { ... }");
        }
        let (mut open, at) = (0, self.at());
        for (k, (t, _)) in self.t.iter().enumerate().skip(self.i) {
            open += i32::from(*t == T::Sym('{')) - i32::from(*t == T::Sym('}'));
            if open == 0 {
                return Ok(k + 1);
            }
        }
        err(at, "a block is not closed", "add }")
    }

    /// Statements up to the closing `}` or the end. After a `break` that may have happened, the rest runs only if it did not.
    fn block(&mut self, sc: &mut Scope) -> Res<()> {
        self.deeper(|p| p.block_in(sc))
    }

    fn block_in(&mut self, sc: &mut Scope) -> Res<()> {
        let entry = sc.get(BRK).cloned();
        loop {
            while self.eat(';') {}
            if matches!(self.peek(), T::End | T::Sym('}')) {
                return Ok(());
            }
            let at = self.at();
            self.statement(sc)?;
            let now = sc.get(BRK).cloned();
            if now != entry {
                let over = now.expect("set in a loop");
                if over == MatArg::F(1.0) {
                    return Ok(());
                }
                let go = self.b.op("sub", MatArg::F(1.0), over);
                let i = self.i;
                return self.either(sc, go, at, i, None);
            }
        }
    }

    /// Run the statements at `a` where `c` is 1, those at `b` where it is 0, and keep the matching values.
    fn either(&mut self, sc: &mut Scope, c: MatArg, at: usize, a: usize, b: Option<usize>) -> Res<()> {
        let (s0, o0) = (sc.clone(), self.b.outs.clone());
        self.i = a;
        self.block(sc)?;
        let (sa, oa) = (std::mem::replace(sc, s0.clone()), std::mem::replace(&mut self.b.outs, o0));
        if let Some(b) = b {
            self.i = b;
            self.block(sc)?;
        }
        let mut keys: Vec<&String> = sa.keys().filter(|k| sc.get(*k) != sa.get(*k)).collect();
        keys.sort();
        for k in keys {
            // a name first set inside one side only is local to it
            let Some(y) = sc.get(k).cloned() else { continue };
            let v = self.select(c.clone(), sa[k].clone(), y, at).map_err(|e| MatError { msg: format!("{k}: {}", e.msg), ..e })?;
            sc.insert(k.clone(), v);
        }
        sc.retain(|k, _| s0.contains_key(k) || sa.contains_key(k));
        let all: Vec<String> = oa.iter().chain(&self.b.outs).map(|o| o.0.clone()).collect();
        for k in all {
            // the side that says nothing keeps the material's own value
            let side = |p: &mut Self, l: &[(String, MatArg)]| match l.iter().find(|o| o.0 == k) {
                Some(o) => Ok(o.1.clone()),
                None => p.b.own_value(&k).ok_or_else(|| MatError { at, msg: format!("{k} is set on one side of the if only"), hint: format!("set {k} before it") }),
            };
            let now = self.b.outs.clone();
            let (x, y) = (side(self, &oa)?, side(self, &now)?);
            let v = self.select(c.clone(), x, y, at)?;
            self.b.outs.retain(|o| o.0 != k);
            self.b.outs.push((k, v));
        }
        Ok(())
    }

    fn number(&mut self, sc: &Scope, hint: &str) -> Res<i64> {
        let at = self.at();
        match self.expr(sc)? {
            MatArg::F(x) if x.fract() == 0.0 && x.abs() < 1e6 => Ok(x as i64),
            _ => err(at, "a loop's range is two whole numbers known up front", hint),
        }
    }

    /// `for`, `if`, `fn`, `return`, `break`; false when the word is none of them.
    fn control(&mut self, n: &str, sc: &mut Scope, at: usize) -> Res<bool> {
        const FOR: &str = "for i in 0..8 { ... }";
        match n {
            "for" => {
                let T::Id(v) = self.peek().clone() else { return err(self.at(), "for needs a name", FOR) };
                self.i += 1;
                if *self.peek() != T::Id("in".into()) {
                    return err(self.at(), "expected 'in'", FOR);
                }
                self.i += 1;
                let a = self.number(sc, FOR)?;
                self.need('~', FOR)?;
                let b = self.number(sc, FOR)?;
                if b - a > MAX_TURNS as i64 {
                    return err(at, format!("{} turns", b - a), format!("at most {MAX_TURNS} per loop"));
                }
                if *self.peek() != T::Sym('{') {
                    return err(self.at(), "expected '{'", FOR);
                }
                let end = self.after_block()?;
                let start = self.i + 1;
                let old = (sc.insert(BRK.into(), MatArg::F(0.0)), sc.get(&v).cloned());
                for k in a..b {
                    let over = sc[BRK].clone();
                    if over == MatArg::F(1.0) {
                        break;
                    }
                    sc.insert(v.clone(), MatArg::F(k as f32));
                    if over == MatArg::F(0.0) {
                        self.i = start;
                        self.block(sc)?;
                    } else {
                        let go = self.b.op("sub", MatArg::F(1.0), over);
                        self.either(sc, go, at, start, None)?;
                    }
                }
                for (k, o) in [(BRK.to_string(), old.0), (v, old.1)] {
                    match o {
                        Some(o) => sc.insert(k, o),
                        None => sc.remove(&k),
                    };
                }
                self.i = end;
            }
            "if" => {
                let c = self.expr(sc)?;
                let c = self.truth(c, at)?;
                if *self.peek() != T::Sym('{') {
                    return err(self.at(), "expected '{'", "if noise(obj) > 0.5 { ... } else { ... }");
                }
                let a = self.i + 1;
                let mut end = self.after_block()?;
                self.i = end;
                while self.eat(';') {}
                let mut b = None;
                if *self.peek() == T::Id("else".into()) {
                    self.i += 1;
                    if *self.peek() == T::Id("if".into()) {
                        // `else if`: the chain ends where its last block does
                        b = Some(self.i);
                        loop {
                            while !matches!(self.peek(), T::Sym('{' | ';') | T::End) {
                                self.i += 1;
                            }
                            end = self.after_block()?;
                            self.i = end;
                            while self.eat(';') {}
                            if *self.peek() != T::Id("else".into()) {
                                break;
                            }
                        }
                    } else {
                        if *self.peek() != T::Sym('{') {
                            return err(self.at(), "expected '{'", "if noise(obj) > 0.5 { ... } else { ... }");
                        }
                        b = Some(self.i + 1);
                        end = self.after_block()?;
                    }
                }
                // an `else if` runs as one statement: hide what follows it
                let cut = self.t.get(end).cloned();
                if let Some(t) = self.t.get_mut(end) {
                    t.0 = T::End;
                }
                let done = match c {
                    MatArg::F(x) if x != 0.0 => { self.i = a; self.block(sc) }
                    MatArg::F(_) => match b { Some(b) => { self.i = b; self.block(sc) } None => Ok(()) },
                    c => self.either(sc, c, at, a, b),
                };
                if let Some(t) = cut {
                    self.t[end] = t;
                }
                done?;
                self.i = end;
            }
            "break" => {
                if !sc.contains_key(BRK) {
                    return err(at, "break outside a loop", FOR);
                }
                sc.insert(BRK.into(), MatArg::F(1.0));
            }
            "return" => {
                let v = self.expr(sc)?;
                while self.eat(';') {}
                if self.b.depth == 0 || !matches!(self.peek(), T::End) || sc.contains_key(BRK) {
                    return err(at, "return is the last line of a function", "pick a value first: r = c ? a : b; return r");
                }
                sc.insert("out".into(), v);
            }
            "fn" => {
                const FN: &str = "fn ring(p, r=0.3) { return abs(length(p)-r) }";
                let T::Id(name) = self.peek().clone() else { return err(self.at(), "fn needs a name", FN) };
                let named = self.at();
                if fun(&name).is_some() || channel(&name).is_some() {
                    return err(named, format!("{name} is taken"), "pick another name");
                }
                self.i += 1;
                self.need('(', FN)?;
                let mut params = vec![];
                while !self.eat(')') {
                    let T::Id(k) = self.peek().clone() else { return err(self.at(), "a parameter is a name", FN) };
                    if INPUTS.iter().any(|i| i.0 == k) || channel(&k).is_some() {
                        return err(self.at(), format!("{k} is an input or a channel"), "pick another name");
                    }
                    self.i += 1;
                    let d = if self.eat('=') { Some(self.expr(&Scope::new())?) } else { None };
                    params.push((k, d));
                    if !self.eat(',') {
                        self.need(')', FN)?;
                        break;
                    }
                }
                if *self.peek() != T::Sym('{') {
                    return err(self.at(), "expected '{'", FN);
                }
                let end = self.after_block()?;
                let mut body = self.t[self.i + 1..end - 1].to_vec();
                body.push((T::End, self.t[end - 1].1));
                self.i = end;
                // a loop meets its own `fn` on every turn
                match self.b.fns[self.b.own..].iter().find(|f| f.name == name) {
                    Some(f) if f.params == params && f.body == body => {}
                    Some(_) => return err(named, format!("{name} is taken"), "pick another name"),
                    None => self.b.fns.push(Func { name, params, body }),
                }
            }
            "while" | "loop" => return err(at, format!("no `{n}`: a loop has a fixed length"), "for i in 0..32 { ...; if done { break } }"),
            "else" => return err(at, "else without an if", "if a > b { ... } else { ... }"),
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn statement(&mut self, sc: &mut Scope) -> Res<()> {
        let at = self.at();
        let T::Id(n) = self.peek().clone() else {
            return err(at, "a statement starts with a name", "name = expression, e.g. rough = 0.6");
        };
        self.i += 1;
        self.b.steps += 1;
        if self.b.steps > MAX_STEPS || self.b.nodes.len() > 4 * MAX_NODES {
            return err(at, "the loops are too long", format!("at most {MAX_STEPS} statements and {MAX_NODES} nodes in all: fewer turns or a smaller body"));
        }
        if self.control(&n, sc, at)? {
            return Ok(());
        }
        if *self.peek() == T::Sym('(') {
            let before = self.b.outs.clone();
            self.i -= 1;
            // only a shader makes sense here
            let known = self.b.defs.iter().any(|d| d.name == n) || crate::library().iter().any(|d| d.name == n);
            if !known {
                let l: Vec<&str> = self.b.defs.iter().chain(crate::library()).map(|d| d.name.as_str()).collect();
                return match fun(&n) {
                    Some(_) => err(at, format!("the result of {n}(...) goes nowhere"), format!("assign it: base = {n}(...)")),
                    None => err(at, format!("no shader '{n}'"), format!("shaders: {}", l.join(" "))),
                };
            }
            // read the arguments through a call, then keep the channels it set
            self.b.outs = before;
            self.shader_stmt(&n, sc, at)?;
        } else {
            const CHANGE: [(char, &str); 4] = [('\u{2295}', "add"), ('\u{2296}', "sub"), ('\u{2297}', "mul"), ('\u{2298}', "div")];
            let v = match CHANGE.iter().find(|c| *self.peek() == T::Sym(c.0)) {
                Some((_, f)) => {
                    self.i += 1;
                    let old = self.name(&n, sc, at)?;
                    let v = self.expr(sc)?;
                    self.b.op(f, old, v)
                }
                None => {
                    self.need('=', "name = expression")?;
                    self.expr(sc)?
                }
            };
            if let MatArg::Text(w) = &v {
                return err(at, format!("\"{w}\" is not a value"), "image(\"file.png\") reads a picture");
            }
            match channel(&n) {
                Some(_) if self.b.in_fn > 0 => return err(at, format!("{n} is a channel"), "a function returns a value; set channels outside it"),
                Some(c) => {
                    let v = match (c.1, self.b.is_vec(&v), v) {
                        (true, _, MatArg::F(x)) => MatArg::V([x; 3]),
                        (false, true, _) => return err(at, format!("{n} is a number, this is a vector or colour"), "take a part (.x .y .z) or bw(colour)"),
                        (_, _, v) => v,
                    };
                    self.b.outs.retain(|(k, _)| k != c.0);
                    self.b.outs.push((c.0.into(), v));
                }
                None if n == "translucent" => return err(at, "translucent is not in the renderers yet", "use transmission or emit"),
                None if INPUTS.iter().any(|i| i.0 == n) || n == "pi" => {
                    return err(at, format!("{n} is an input"), format!("pick another name, e.g. my_{n}"));
                }
                None => {
                    // read anywhere, before this too: a loop comes round again
                    let reads = |w: &[(T, usize)]| w[0].0 == T::Id(n.clone()) && !matches!(w[1].0, T::Sym('=' | '\u{2295}' | '\u{2296}' | '\u{2297}' | '\u{2298}'));
                    if let (false, Some(c), true) = (self.t.windows(2).any(reads), close(&n, CHANNELS.iter().flat_map(|c| c.3.iter().copied().chain([c.0]))).and_then(channel), n != "out") {
                        return err(at, format!("'{n}' is never used"), format!("did you mean the channel '{}'?", c.0));
                    }
                    sc.insert(n, v);
                }
            }
        }
        match self.peek() {
            T::End | T::Sym(';' | '}') => Ok(()),
            _ => err(self.at(), "one statement per line", "split statements with ; or a new line"),
        }
    }

    fn shader_stmt(&mut self, n: &str, sc: &Scope, at: usize) -> Res<()> {
        self.i += 2;
        let mut args: Args = vec![];
        while !self.eat(')') {
            let at = self.at();
            let name = match (self.peek().clone(), self.after()) {
                (T::Id(k), T::Sym('=')) => {
                    self.i += 2;
                    Some(k)
                }
                _ => None,
            };
            let v = self.expr(sc)?;
            args.push((name, v, None, at));
            if !self.eat(',') {
                self.need(')', "arguments are split by commas")?;
                break;
            }
        }
        self.expand(n, args, at).map(|_| ())
    }
}

/// A `shader` parameter list: `scale=4, dark=#2b1a10` (name, default, offset). Defaults are constants.
pub(crate) fn params(src: &str) -> Result<Vec<(String, MatArg, usize)>, MatError> {
    let t = lex(src)?;
    let mut b = Build::new(&[]);
    let mut p = P { t, i: 0, call_at: None, b: &mut b };
    let mut out: Vec<(String, MatArg, usize)> = vec![];
    while *p.peek() != T::End {
        let at = p.at();
        let T::Id(n) = p.peek().clone() else {
            return err(at, "a parameter is `name=default`", "shader wood(scale=4, dark=#2b1a10) { ... }");
        };
        p.i += 1;
        p.need('=', "every parameter has a default: scale=4")?;
        let v = p.expr(&Scope::new())?;
        if !matches!(v, MatArg::F(_) | MatArg::V(_)) {
            return err(at, format!("the default of {n} is not a constant"), "a number, #rrggbb or (x,y,z)");
        }
        if out.iter().any(|o| o.0 == n) {
            return err(at, format!("parameter {n} given twice"), "names are unique");
        }
        out.push((n, v, at));
        if !p.eat(',') && *p.peek() != T::End {
            return err(p.at(), "parameters are split by commas", "shader wood(scale=4, dark=#2b1a10) { ... }");
        }
    }
    Ok(out)
}

/// One line of source: comments out, blanks squeezed, statements joined by `; `. A line break inside `(...)` is a blank, as
/// [`lex`] reads it.
pub fn squeeze(src: &str) -> String {
    let mut out = String::new();
    let mut depth = 0i32;
    for line in src.lines() {
        let before = depth;
        let (mut q, mut cur, c) = (false, String::new(), line.chars().collect::<Vec<_>>());
        for (i, &ch) in c.iter().enumerate() {
            let next = c.get(i + 1).copied().unwrap_or(' ');
            if !q && ((ch == '#' && !next.is_ascii_alphanumeric()) || (ch == '/' && next == '/')) {
                break;
            }
            q ^= ch == '"' && (i == 0 || c[i - 1] != '\\');
            depth += (!q && ch == '(') as i32 - (!q && ch == ')') as i32;
            if ch.is_whitespace() && !q {
                if !cur.ends_with(' ') {
                    cur.push(' ');
                }
            } else {
                cur.push(ch);
            }
        }
        let cur = cur.trim().trim_matches(';').trim();
        if cur.is_empty() {
            continue;
        }
        let is_else = cur.strip_prefix("else").is_some_and(|r| !r.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '_'));
        if !out.is_empty() {
            out += if before > 0 || out.ends_with('{') || cur.starts_with('}') || is_else { " " } else { "; " };
        }
        out += cur;
    }
    out
}

/// The statements of a `shader` body, with its parameters' defaults: errors carry offsets into `src`.
pub(crate) fn check_body(params: &[(String, MatArg, usize)], src: &str, defs: &[MatDef]) -> Vec<MatError> {
    let t = match lex(src) {
        Ok(t) => t,
        Err(e) => return vec![e],
    };
    let mut b = Build { depth: 1, ..Build::new(defs) };
    let mut errs = vec![];
    let mut sc: Scope = params.iter().map(|p| (p.0.clone(), p.1.clone())).collect();
    P { t, i: 0, call_at: None, b: &mut b }.body(&mut sc, &mut errs);
    errs
}

/// Parse the text between a material's braces. Errors carry character offsets into `src`.
///
/// ```
/// let g = kiln_mat::graph("n = noise(obj, scale=4); base = ramp(n, #2b1a10, #8a6a4a); rough = 0.6+0.3*n", &[]).unwrap();
/// assert_eq!(g.outs.len(), 2);
/// let e = kiln_mat::graph("rough = nois(obj)", &[]).unwrap_err();
/// assert_eq!((e[0].at, e[0].hint.as_str()), (8, "did you mean 'noise'?"));
/// ```
pub fn graph(src: &str, defs: &[MatDef]) -> Result<MatGraph, Vec<MatError>> {
    let t = lex(src).map_err(|e| vec![e])?;
    let mut b = Build::new(defs);
    let mut errs = vec![];
    P { t, i: 0, call_at: None, b: &mut b }.body(&mut Scope::new(), &mut errs);
    if errs.is_empty() && b.outs.is_empty() {
        let c: Vec<&str> = CHANNELS.iter().map(|c| c.0).collect();
        errs.push(MatError { at: 0, msg: "the graph sets no channel".into(), hint: format!("channels: {}", c.join(" ")) });
    }
    if !errs.is_empty() {
        return Err(errs);
    }
    // keep what the channels use, in order
    let (nodes, mut outs) = (b.nodes, b.outs);
    let mut used = vec![false; nodes.len()];
    let mark = |a: &MatArg, used: &mut Vec<bool>| {
        if let MatArg::N { node, .. } = a {
            used[*node as usize] = true;
        }
    };
    outs.iter().for_each(|(_, a)| mark(a, &mut used));
    for i in (0..nodes.len()).rev() {
        if used[i] {
            nodes[i].args.iter().for_each(|(_, a)| mark(a, &mut used));
        }
    }
    let mut new = vec![0u32; nodes.len()];
    let mut kept: Vec<MatNode> = vec![];
    let remap = |a: &mut MatArg, new: &[u32]| {
        if let MatArg::N { node, .. } = a {
            *node = new[*node as usize];
        }
    };
    for (i, mut n) in nodes.into_iter().enumerate().filter(|(i, _)| used[*i]) {
        n.args.iter_mut().for_each(|(_, a)| remap(a, &new));
        new[i] = kept.len() as u32;
        kept.push(n);
    }
    outs.iter_mut().for_each(|(_, a)| remap(a, &new));
    outs.sort_by_key(|(k, _)| CHANNELS.iter().position(|c| c.0 == k));
    if kept.len() > MAX_NODES {
        return Err(vec![MatError {
            at: 0,
            msg: format!("{} nodes, the limit is {MAX_NODES}", kept.len()),
            hint: "split the look over two materials or bake part of it to an image".into(),
        }]);
    }
    let g = MatGraph { src: squeeze(src), nodes: kept, outs };
    crate::compile::check(&g).map_err(|e| vec![e])?;
    Ok(g)
}

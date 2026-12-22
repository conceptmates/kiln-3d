//! Small expression language: `size = 0.02*(1-age); vel += curl(pos*2)*0.3`. GLSL names and rules, values are a
//! number or a 3-vector (a number spreads over a vector), no loops. [`parse`] gives a syntax tree, [`compile`]
//! a straight list of at most [`MAX_OPS`] operations with constants folded, [`Program::run`] evaluates it.
//!
//! ```
//! use kiln_ir::expr::{compile, parse, Ty};
//! let st = parse("k = 1 - age; size = 0.02*k; color = mix(#ff8000, vec3(0), age)").unwrap();
//! let p = compile(&st, &[("age", Ty::Num)], &[("size", Ty::Num), ("color", Ty::Vec)]).unwrap();
//! let mut regs = p.regs::<1>();
//! p.run(&[[[0.5]; 3]], &mut regs);
//! assert_eq!(p.outs.iter().map(|o| o.target).collect::<Vec<_>>(), [0, 1]);
//! assert_eq!(p.out(&regs, 0)[0], [0.01]);
//! let e = compile(&parse("size = pos*2").unwrap(), &[("pos", Ty::Vec)], &[("size", Ty::Num)]).unwrap_err();
//! assert_eq!(e.to_string(), "8: 'size' is a number, this is a vector (use .x, length(v) or dot(a, b))");
//! ```
use crate::noise::{self, Lanes};

/// Most operations one program may have after folding.
pub const MAX_OPS: usize = 256;
/// Deepest nesting.
const MAX_DEPTH: usize = 32;

/// Type of a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ty {
    Num,
    Vec,
}

/// A mistake in the text, at a 1-based character column.
#[derive(Clone, Debug, PartialEq)]
pub struct ExprError {
    pub col: usize,
    pub msg: String,
    pub hint: String,
}

impl std::fmt::Display for ExprError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {} ({})", self.col, self.msg, self.hint)
    }
}

impl std::error::Error for ExprError {}

fn err<T>(col: usize, msg: impl Into<String>, hint: impl Into<String>) -> Result<T, ExprError> {
    Err(ExprError {
        col,
        msg: msg.into(),
        hint: hint.into(),
    })
}

/// How a statement changes its target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Assign {
    Set,
    Add,
    Mul,
}

/// Syntax tree; `usize` = column.
#[derive(Clone, Debug, PartialEq)]
pub enum Ast {
    Num(f64),
    Color([f64; 3]),
    Name(String, usize),
    Call(String, Vec<Ast>, usize),
    /// `x`, `y`, `z` as 0, 1, 2.
    Part(Box<Ast>, u8, usize),
}

/// `name = expr`.
#[derive(Clone, Debug, PartialEq)]
pub struct Stmt {
    pub name: String,
    pub col: usize,
    pub assign: Assign,
    pub value: Ast,
    pub value_col: usize,
}

struct P<'a> {
    s: &'a [char],
    i: usize,
    depth: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.s.get(self.i).is_some_and(|c| c.is_whitespace()) {
            self.i += 1;
        }
    }
    fn col(&self) -> usize {
        self.i + 1
    }
    fn eat(&mut self, t: &str) -> bool {
        self.ws();
        let n = t.chars().count();
        let ok =
            self.i + n <= self.s.len() && t.chars().zip(&self.s[self.i..]).all(|(a, b)| a == *b);
        if ok {
            self.i += n;
        }
        ok
    }
    fn ident(&mut self) -> Option<String> {
        self.ws();
        let a = self.i;
        while self.s.get(self.i).is_some_and(|c| {
            c.is_ascii_alphabetic() || *c == '_' || (self.i > a && c.is_ascii_digit())
        }) {
            self.i += 1;
        }
        (self.i > a).then(|| self.s[a..self.i].iter().collect())
    }
    fn found(&mut self) -> String {
        self.ws();
        self.s
            .get(self.i)
            .map_or("the end".into(), |c| format!("'{c}'"))
    }
    fn call(name: &str, args: Vec<Ast>, col: usize) -> Ast {
        Ast::Call(name.into(), args, col)
    }
    fn expr(&mut self) -> Result<Ast, ExprError> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return err(
                self.col(),
                "nested too deeply",
                "name a part first: k = ...; size = k*2",
            );
        }
        let c = self.level(0)?;
        self.ws();
        let col = self.col();
        let r = if self.eat("?") {
            let a = self.expr()?;
            if !self.eat(":") {
                let f = self.found();
                return err(
                    self.col(),
                    format!("expected ':', found {f}"),
                    "cond ? a : b",
                );
            }
            let b = self.expr()?;
            Self::call("select", vec![c, a, b], col)
        } else {
            c
        };
        self.depth -= 1;
        Ok(r)
    }
    fn level(&mut self, l: usize) -> Result<Ast, ExprError> {
        const OPS: [&[(&str, &str)]; 5] = [
            &[("||", "or")],
            &[("&&", "and")],
            &[
                ("<=", "le"),
                (">=", "ge"),
                ("==", "eq"),
                ("!=", "ne"),
                ("<", "lt"),
                (">", "gt"),
            ],
            &[("+", "add"), ("-", "sub")],
            &[("*", "mul"), ("/", "div"), ("%", "mod")],
        ];
        if l == OPS.len() {
            return self.unary();
        }
        let mut a = self.level(l + 1)?;
        loop {
            self.ws();
            let col = self.col();
            // `+=` and `*=` belong to a statement, not to an expression
            let Some((_, f)) = OPS[l].iter().find(|(t, _)| self.eat(t)) else {
                return Ok(a);
            };
            let b = self.level(l + 1)?;
            a = Self::call(f, vec![a, b], col);
        }
    }
    fn unary(&mut self) -> Result<Ast, ExprError> {
        self.ws();
        let col = self.col();
        let mut minus = false;
        let mut not = false;
        loop {
            if self.eat("-") {
                minus = !minus;
            } else if self.eat("!") {
                not = true;
            } else if !self.eat("+") {
                break;
            }
        }
        let mut a = self.primary()?;
        loop {
            self.ws();
            let c = self.col();
            if self.s.get(self.i) != Some(&'.') {
                break;
            }
            self.i += 1;
            let Some(k) = self.ident() else {
                return err(c, "'.' needs x, y or z", "pos.z");
            };
            let Some(i) = ["x", "y", "z", "r", "g", "b"].iter().position(|x| *x == k) else {
                return err(c, format!("no part '.{k}'"), ".x .y .z (or .r .g .b)");
            };
            a = Ast::Part(Box::new(a), i as u8 % 3, c);
        }
        if not {
            a = Self::call("not", vec![a], col);
        }
        Ok(match a {
            Ast::Num(v) if minus => Ast::Num(-v),
            a if minus => Self::call("neg", vec![a], col),
            a => a,
        })
    }
    fn primary(&mut self) -> Result<Ast, ExprError> {
        self.ws();
        let col = self.col();
        let Some(&c) = self.s.get(self.i) else {
            return err(
                col,
                "the expression ends too early",
                "e.g. size = 0.02*(1-age)",
            );
        };
        if self.eat("(") {
            let a = self.expr()?;
            if !self.eat(")") {
                let f = self.found();
                return err(
                    self.col(),
                    format!("expected ')', found {f}"),
                    format!("closes the '(' at {col}"),
                );
            }
            return Ok(a);
        }
        if c == '#' {
            let h: String = self.s[self.i + 1..]
                .iter()
                .take_while(|c| c.is_ascii_hexdigit())
                .collect();
            self.i += 1 + h.len();
            let d = |i: usize, n: usize| {
                let v = u8::from_str_radix(&h[i * n..(i + 1) * n], 16).unwrap_or(0);
                let v = if n == 1 { v * 17 } else { v } as f64 / 255.0;
                if v <= 0.04045 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            return match h.len() {
                3 => Ok(Ast::Color([0, 1, 2].map(|i| d(i, 1)))),
                6 => Ok(Ast::Color([0, 1, 2].map(|i| d(i, 2)))),
                _ => err(col, format!("bad colour '#{h}'"), "#ff8800 or #f80"),
            };
        }
        if c.is_ascii_digit() || c == '.' {
            let a = self.i;
            while let Some(&c) = self.s.get(self.i) {
                let e = self.i > a && matches!(self.s[self.i - 1], 'e' | 'E');
                if c.is_ascii_digit()
                    || c == '.'
                    || matches!(c, 'e' | 'E')
                    || (e && matches!(c, '+' | '-'))
                {
                    self.i += 1;
                } else {
                    break;
                }
            }
            let t: String = self.s[a..self.i].iter().collect();
            return match t.parse::<f64>() {
                Ok(v) if v.is_finite() => Ok(Ast::Num(v)),
                _ => err(col, format!("bad number '{t}'"), "e.g. 0.5 or 2e-3"),
            };
        }
        let Some(n) = self.ident() else {
            let hint = if c == '^' {
                "pow(a, b)"
            } else {
                "a number, a name, f(x) or (...)"
            };
            return err(col, format!("unexpected '{c}'"), hint);
        };
        if !self.eat("(") {
            return Ok(Ast::Name(n, col));
        }
        let mut args = vec![];
        if !self.eat(")") {
            loop {
                args.push(self.expr()?);
                if self.eat(")") {
                    break;
                }
                if !self.eat(",") {
                    let f = self.found();
                    return err(
                        self.col(),
                        format!("expected ',' or ')', found {f}"),
                        format!("in {n}(...)"),
                    );
                }
            }
        }
        Ok(Ast::Call(n, args, col))
    }
}

/// Cut a trailing `# comment` (a `#` followed by 3 or 6 hex digits is a colour).
pub fn strip_comment(s: &str) -> &str {
    for (i, _) in s.match_indices('#') {
        let n = s[i + 1..]
            .bytes()
            .take_while(u8::is_ascii_alphanumeric)
            .count();
        let hex = s[i + 1..].bytes().take_while(u8::is_ascii_hexdigit).count();
        if n != hex || !matches!(hex, 3 | 6) {
            return &s[..i];
        }
    }
    s
}

/// Statements separated by `;`.
pub fn parse(src: &str) -> Result<Vec<Stmt>, ExprError> {
    let cs: Vec<char> = src.chars().collect();
    let mut p = P {
        s: &cs,
        i: 0,
        depth: 0,
    };
    let mut out = vec![];
    loop {
        while p.eat(";") {}
        p.ws();
        if p.i >= cs.len() {
            break;
        }
        let col = p.col();
        let Some(name) = p.ident() else {
            let f = p.found();
            return err(
                col,
                format!("expected a name, found {f}"),
                "size = 0.02*(1-age)",
            );
        };
        let (assign, neg) = if p.eat("+=") {
            (Assign::Add, false)
        } else if p.eat("-=") {
            (Assign::Add, true)
        } else if p.eat("*=") {
            (Assign::Mul, false)
        } else if p.eat("=") {
            (Assign::Set, false)
        } else {
            let f = p.found();
            return err(
                p.col(),
                format!("expected '=' after '{name}', found {f}"),
                "name = expression, or += -= *=",
            );
        };
        p.ws();
        let value_col = p.col();
        let mut value = p.expr()?;
        if neg {
            value = P::call("neg", vec![value], value_col);
        }
        out.push(Stmt {
            name,
            col,
            assign,
            value,
            value_col,
        });
        p.ws();
        if p.i < cs.len() && !p.eat(";") {
            let f = p.found();
            return err(
                p.col(),
                format!("unexpected {f}"),
                "';' separates statements",
            );
        }
    }
    if out.is_empty() {
        return err(1, "nothing to do", "size = 0.02*(1-age)");
    }
    Ok(out)
}

macro_rules! funcs {
    ($($op:ident $name:literal $args:literal $sig:ident;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Op { Const, Var, X, Y, Z, $($op),* }
        /// Name, shortest argument count, longest, type rule.
        const FUNCS: &[(&str, Op, &str, Sig)] = &[$(($name, Op::$op, $args, Sig::$sig)),*];
    };
}

/// Type rules. `Any`: a vector when an argument is one.
#[derive(Clone, Copy, PartialEq)]
enum Sig {
    Any,
    ToNum,
    ToVec,
    Make,
}

funcs! {
    Add "add" "a, b" Any; Sub "sub" "a, b" Any; Mul "mul" "a, b" Any; Div "div" "a, b" Any; Mod "mod" "a, b" Any;
    Neg "neg" "a" Any; Not "not" "a" Any; And "and" "a, b" Any; Or "or" "a, b" Any;
    Lt "lt" "a, b" Any; Gt "gt" "a, b" Any; Le "le" "a, b" Any; Ge "ge" "a, b" Any; Eq "eq" "a, b" Any; Ne "ne" "a, b" Any;
    Select "select" "cond, a, b" Any;
    Sin "sin" "a" Any; Cos "cos" "a" Any; Tan "tan" "a" Any; Asin "asin" "a" Any; Acos "acos" "a" Any;
    Atan "atan" "a" Any; Atan2 "atan2" "y, x" Any;
    Abs "abs" "a" Any; Sign "sign" "a" Any; Floor "floor" "a" Any; Ceil "ceil" "a" Any; Round "round" "a" Any; Fract "fract" "a" Any;
    Sqrt "sqrt" "a" Any; Exp "exp" "a" Any; Log "log" "a" Any; Pow "pow" "a, b" Any;
    Min "min" "a, b" Any; Max "max" "a, b" Any; Clamp "clamp" "a, lo, hi" Any; Mix "mix" "a, b, t" Any;
    Step "step" "edge, a" Any; Smoothstep "smoothstep" "lo, hi, a" Any;
    Length "length" "v" ToNum; Dot "dot" "a, b" ToNum; Distance "distance" "a, b" ToNum;
    Normalize "normalize" "v" ToVec; Cross "cross" "a, b" ToVec;
    Vec3 "vec3" "x, y, z" Make; Hsv "hsv" "h, s, v" Make;
    Noise "noise" "p" ToNum; Fbm "fbm" "p, octaves" ToNum; Curl "curl" "p" ToVec; White "white" "p" ToNum;
}

/// Names of the functions an agent can call, with their arguments.
///
/// ```
/// assert!(kiln_ir::expr::functions().contains("smoothstep(lo, hi, a)"));
/// ```
pub fn functions() -> String {
    let v: Vec<String> = FUNCS
        .iter()
        .skip(FUNCS.iter().position(|f| f.0 == "sin").unwrap_or(0))
        .map(|(n, _, a, _)| format!("{n}({a})"))
        .collect();
    v.join(" ")
}

/// One operation: `reg[i] = op(reg[a], reg[b], reg[c])`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ins {
    pub op: Op,
    pub arg: [u16; 3],
    /// Which arguments are numbers (bits 0..2), and whether the result is one (bit 3). A number is lane 0 only.
    num: u8,
}

/// A statement's result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Out {
    /// Index into the targets given to [`compile`].
    pub target: usize,
    pub assign: Assign,
    reg: u16,
}

/// Compiled statements. A register holds x, y and z of `N` particles; a number uses only x.
#[derive(Clone, Debug, PartialEq)]
pub struct Program {
    ops: Vec<Ins>,
    consts: Vec<[f32; 3]>,
    pub outs: Vec<Out>,
}

struct Cx<'a> {
    p: Program,
    ty: Vec<Ty>,
    vars: &'a [(&'a str, Ty)],
    locals: Vec<(String, u16)>,
}

impl Cx<'_> {
    fn push(
        &mut self,
        op: Op,
        arg: [u16; 3],
        n: usize,
        ty: Ty,
        col: usize,
    ) -> Result<u16, ExprError> {
        // constants fold; the same operation on the same inputs is made once
        if !matches!(op, Op::Const | Op::Var)
            && arg[..n]
                .iter()
                .all(|a| self.p.ops[*a as usize].op == Op::Const)
        {
            let v = arg.map(|a| {
                let i = self.p.ops[a as usize];
                let c = if i.op == Op::Const {
                    self.p.consts[i.arg[0] as usize]
                } else {
                    [0.0; 3]
                };
                c.map(|x| [x])
            });
            let mut o = [[0.0]; 3];
            // constants hold all three parts, so nothing needs spreading
            eval::<1>(op, [&v[0], &v[1], &v[2]], (ty == Ty::Num) as u8 * 8, &mut o);
            if ty == Ty::Num {
                o = [o[0]; 3];
            }
            return self.constant(o.map(|x| x[0]), ty, col);
        }
        // unused slots repeat the first one, so they keep nothing else alive
        let mut arg = arg;
        (n.max(1)..3)
            .filter(|_| n > 0)
            .for_each(|k| arg[k] = arg[0]);
        let mut num = (ty == Ty::Num) as u8 * 8;
        (0..3)
            .filter(|_| n > 0)
            .for_each(|k| num |= ((self.ty[arg[k] as usize] == Ty::Num) as u8) << k);
        let ins = Ins { op, arg, num };
        if let Some(i) = self.p.ops.iter().position(|o| *o == ins) {
            return Ok(i as u16);
        }
        if self.p.ops.len() >= MAX_OPS {
            return err(
                col,
                format!("too long: more than {MAX_OPS} operations"),
                "simplify it, or use force lines for big fields",
            );
        }
        self.p.ops.push(ins);
        self.ty.push(ty);
        Ok(self.p.ops.len() as u16 - 1)
    }
    fn constant(&mut self, v: [f32; 3], ty: Ty, col: usize) -> Result<u16, ExprError> {
        let k = (0..self.p.ops.len()).find(|&i| {
            self.p.ops[i].op == Op::Const
                && self.ty[i] == ty
                && self.p.consts[self.p.ops[i].arg[0] as usize] == v
        });
        if let Some(i) = k {
            return Ok(i as u16);
        }
        self.p.consts.push(v);
        let c = self.p.consts.len() as u16 - 1;
        if self.p.ops.len() >= MAX_OPS {
            return err(
                col,
                format!("too long: more than {MAX_OPS} operations"),
                "simplify it",
            );
        }
        self.p.ops.push(Ins {
            op: Op::Const,
            arg: [c, 0, 0],
            num: (ty == Ty::Num) as u8 * 8,
        });
        self.ty.push(ty);
        Ok(self.p.ops.len() as u16 - 1)
    }
    fn node(&mut self, a: &Ast) -> Result<u16, ExprError> {
        match a {
            Ast::Num(v) => self.constant([*v as f32; 3], Ty::Num, 1),
            Ast::Color(c) => self.constant(c.map(|x| x as f32), Ty::Vec, 1),
            Ast::Name(n, col) => {
                if let Some((_, r)) = self.locals.iter().rev().find(|(l, _)| l == n) {
                    return Ok(*r);
                }
                if n == "pi" {
                    return self.constant([std::f32::consts::PI; 3], Ty::Num, *col);
                }
                match self.vars.iter().position(|(v, _)| v == n) {
                    Some(i) => {
                        let ty = self.vars[i].1;
                        self.push(Op::Var, [i as u16, 0, 0], 0, ty, *col)
                    }
                    None if FUNCS.iter().any(|f| f.0 == n) => {
                        err(*col, format!("'{n}' is a function"), format!("{n}(...)"))
                    }
                    None => {
                        let v: Vec<&str> = self.vars.iter().map(|v| v.0).chain(["pi"]).collect();
                        err(
                            *col,
                            format!("unknown name '{n}'"),
                            format!("names: {}", v.join(" ")),
                        )
                    }
                }
            }
            Ast::Part(a, k, col) => {
                let r = self.node(a)?;
                if self.ty[r as usize] == Ty::Num {
                    return err(*col, "a number has no parts", "only vectors have .x .y .z");
                }
                self.push(
                    [Op::X, Op::Y, Op::Z][*k as usize],
                    [r, 0, 0],
                    1,
                    Ty::Num,
                    *col,
                )
            }
            Ast::Call(n, args, col) => {
                let n = match n.as_str() {
                    "lerp" => "mix",
                    "ln" => "log",
                    "len" => "length",
                    "dist" => "distance",
                    "vec" | "rgb" => "vec3",
                    n => n,
                };
                let Some(&(_, op, names, sig)) = FUNCS.iter().find(|f| f.0 == n) else {
                    return err(
                        *col,
                        format!("unknown function '{n}'"),
                        format!("functions: {}", functions()),
                    );
                };
                let want = names.split(',').count();
                // vec3(v) spreads, fbm(p) has 3 octaves
                let ok =
                    args.len() == want || (args.len() == 1 && matches!(op, Op::Vec3 | Op::Fbm));
                if !ok {
                    return err(
                        *col,
                        format!(
                            "{n} takes {want} value{}, got {}",
                            if want == 1 { "" } else { "s" },
                            args.len()
                        ),
                        format!("{n}({names})"),
                    );
                }
                let mut r = [0u16; 3];
                for (i, a) in args.iter().enumerate() {
                    r[i] = self.node(a)?;
                }
                let mut k = args.len();
                if k == 1 && op == Op::Vec3 {
                    r = [r[0]; 3];
                    k = 3;
                }
                if k == 1 && op == Op::Fbm {
                    r[1] = self.constant([3.0; 3], Ty::Num, *col)?;
                    k = 2;
                }
                let vec = |c: &Self, i: usize| c.ty[r[i] as usize] == Ty::Vec;
                let any = (0..k).any(|i| vec(self, i));
                let ty = match sig {
                    Sig::Any if any => Ty::Vec,
                    Sig::Any | Sig::ToNum => Ty::Num,
                    Sig::ToVec => Ty::Vec,
                    Sig::Make => {
                        if any {
                            return err(
                                *col,
                                format!("{n} takes three numbers"),
                                format!("{n}({names})"),
                            );
                        }
                        Ty::Vec
                    }
                };
                if op == Op::Select && vec(self, 0) {
                    return err(
                        *col,
                        "a condition must be a number",
                        "e.g. pos.z < 0 ? a : b",
                    );
                }
                self.push(op, r, k, ty, *col)
            }
        }
    }
}

/// Compile statements that read `vars` and write `targets`. A name that is neither becomes a local value for the
/// statements after it.
pub fn compile(
    st: &[Stmt],
    vars: &[(&str, Ty)],
    targets: &[(&str, Ty)],
) -> Result<Program, ExprError> {
    let mut c = Cx {
        p: Program {
            ops: vec![],
            consts: vec![],
            outs: vec![],
        },
        ty: vec![],
        vars,
        locals: vec![],
    };
    for s in st {
        let r = c.node(&s.value)?;
        if let Some(t) = targets.iter().position(|t| t.0 == s.name) {
            if targets[t].1 == Ty::Num && c.ty[r as usize] == Ty::Vec {
                return err(
                    s.value_col,
                    format!("'{}' is a number, this is a vector", s.name),
                    "use .x, length(v) or dot(a, b)",
                );
            }
            c.p.outs.push(Out {
                target: t,
                assign: s.assign,
                reg: r,
            });
            continue;
        }
        if vars.iter().any(|v| v.0 == s.name) || s.name == "pi" {
            let t: Vec<&str> = targets.iter().map(|t| t.0).collect();
            return err(
                s.col,
                format!("'{}' cannot be set", s.name),
                format!("settable: {}", t.join(" ")),
            );
        }
        if s.assign != Assign::Set {
            let t: Vec<&str> = targets.iter().map(|t| t.0).collect();
            return err(
                s.col,
                format!("'{}' has no value to change yet", s.name),
                format!("settable: {}; any other name needs = first", t.join(" ")),
            );
        }
        c.locals.push((s.name.clone(), r));
    }
    // drop what no result needs
    let p = &mut c.p;
    let mut used = vec![false; p.ops.len()];
    p.outs.iter().for_each(|o| used[o.reg as usize] = true);
    for i in (0..used.len()).rev() {
        if used[i] && !matches!(p.ops[i].op, Op::Const | Op::Var) {
            p.ops[i].arg.iter().for_each(|a| used[*a as usize] = true);
        }
    }
    let mut to = vec![0u16; used.len()];
    let mut ops: Vec<Ins> = vec![];
    for (i, o) in p.ops.iter().enumerate().filter(|(i, _)| used[*i]) {
        to[i] = ops.len() as u16;
        let arg = if matches!(o.op, Op::Const | Op::Var) {
            o.arg
        } else {
            o.arg.map(|a| to[a as usize])
        };
        ops.push(Ins {
            op: o.op,
            arg,
            num: o.num,
        });
    }
    p.ops = ops;
    p.outs.iter_mut().for_each(|o| o.reg = to[o.reg as usize]);
    Ok(c.p)
}

impl Program {
    /// Working memory for [`Program::run`].
    pub fn regs<const N: usize>(&self) -> Vec<Lanes<N>> {
        vec![[[0.0; N]; 3]; self.ops.len()]
    }
    pub fn len(&self) -> usize {
        self.ops.len()
    }
    pub fn is_empty(&self) -> bool {
        self.ops.is_empty()
    }
    /// Reads variable `i`.
    pub fn reads(&self, i: usize) -> bool {
        self.ops
            .iter()
            .any(|o| o.op == Op::Var && o.arg[0] as usize == i)
    }
    /// Evaluate for `N` particles, with `vars` in the order given to [`compile`] (a number in lane 0).
    pub fn run<const N: usize>(&self, vars: &[Lanes<N>], regs: &mut [Lanes<N>]) {
        for (i, o) in self.ops.iter().enumerate() {
            let (done, rest) = regs.split_at_mut(i);
            let out = &mut rest[0];
            match o.op {
                Op::Const => {
                    let c = self.consts[o.arg[0] as usize];
                    (0..3).for_each(|k| out[k] = [c[k]; N]);
                }
                Op::Var => *out = vars[o.arg[0] as usize],
                op => {
                    let r = |k: usize| &done[o.arg[k] as usize];
                    eval(op, [r(0), r(1), r(2)], o.num, out)
                }
            };
        }
    }
    /// Value of `outs[k]` after a run (may be NaN or infinite: the caller decides).
    pub fn out<const N: usize>(&self, regs: &[Lanes<N>], k: usize) -> Lanes<N> {
        let r = self.outs[k].reg as usize;
        let v = regs[r];
        if self.ops[r].num & 8 != 0 {
            [v[0]; 3]
        } else {
            v
        }
    }
}

fn eval<const N: usize>(op: Op, a: [&Lanes<N>; 3], num: u8, out: &mut Lanes<N>) {
    // component `k` of argument `i`: numbers spread
    let c = |i: usize, k: usize| &a[i][if num & (1 << i) != 0 { 0 } else { k }];
    let all = |i: usize| [*c(i, 0), *c(i, 1), *c(i, 2)];
    let width = if num & 8 != 0 { 1 } else { 3 };
    macro_rules! map {
        (|$($x:ident),*| $e:expr) => {
            for k in 0..width {
                map!(@args c k 0 $($x)*);
                for l in 0..N {
                    $(let $x = $x[l];)*
                    out[k][l] = $e;
                }
            }
        };
        (@args $c:ident $k:ident $i:tt $x:ident) => { let $x = $c(0, $k); };
        (@args $c:ident $k:ident $i:tt $x:ident $y:ident) => { let ($x, $y) = ($c(0, $k), $c(1, $k)); };
        (@args $c:ident $k:ident $i:tt $x:ident $y:ident $z:ident) => { let ($x, $y, $z) = ($c(0, $k), $c(1, $k), $c(2, $k)); };
    }
    let is = |b: bool| b as u8 as f32;
    let sum = |x: &Lanes<N>, y: &Lanes<N>, o: &mut [f32; N]| {
        for l in 0..N {
            o[l] = x[0][l] * y[0][l] + x[1][l] * y[1][l] + x[2][l] * y[2][l];
        }
    };
    match op {
        Op::Const | Op::Var => {}
        Op::X => out[0] = a[0][0],
        Op::Y => out[0] = a[0][1],
        Op::Z => out[0] = a[0][2],
        Op::Add => map!(|x, y| x + y),
        Op::Sub => map!(|x, y| x - y),
        Op::Mul => map!(|x, y| x * y),
        // as Blender's math node: x/0 = 0
        Op::Div => map!(|x, y| if y == 0.0 { 0.0 } else { x / y }),
        Op::Mod => map!(|x, y| if y == 0.0 {
            0.0
        } else {
            x - y * (x / y).floor()
        }),
        Op::Neg => map!(|x| -x),
        Op::Not => map!(|x| is(x == 0.0)),
        Op::And => map!(|x, y| is(x != 0.0 && y != 0.0)),
        Op::Or => map!(|x, y| is(x != 0.0 || y != 0.0)),
        Op::Lt => map!(|x, y| is(x < y)),
        Op::Gt => map!(|x, y| is(x > y)),
        Op::Le => map!(|x, y| is(x <= y)),
        Op::Ge => map!(|x, y| is(x >= y)),
        Op::Eq => map!(|x, y| is(x == y)),
        Op::Ne => map!(|x, y| is(x != y)),
        Op::Select => map!(|x, y, z| if x != 0.0 { y } else { z }),
        Op::Sin => map!(|x| x.sin()),
        Op::Cos => map!(|x| x.cos()),
        Op::Tan => map!(|x| x.tan()),
        Op::Asin => map!(|x| x.clamp(-1.0, 1.0).asin()),
        Op::Acos => map!(|x| x.clamp(-1.0, 1.0).acos()),
        Op::Atan => map!(|x| x.atan()),
        Op::Atan2 => map!(|x, y| x.atan2(y)),
        Op::Abs => map!(|x| x.abs()),
        Op::Sign => map!(|x| is(x > 0.0) - is(x < 0.0)),
        Op::Floor => map!(|x| x.floor()),
        Op::Ceil => map!(|x| x.ceil()),
        Op::Round => map!(|x| x.round()),
        Op::Fract => map!(|x| x - x.floor()),
        Op::Sqrt => map!(|x| x.max(0.0).sqrt()),
        Op::Exp => map!(|x| x.exp()),
        Op::Log => map!(|x| if x > 0.0 { x.ln() } else { 0.0 }),
        Op::Pow => map!(|x, y| if x < 0.0 && y.fract() != 0.0 {
            0.0
        } else {
            x.powf(y)
        }),
        Op::Min => map!(|x, y| if y < x { y } else { x }),
        Op::Max => map!(|x, y| if y > x { y } else { x }),
        Op::Clamp => map!(|x, y, z| {
            let x = if x < y { y } else { x };
            if x > z {
                z
            } else {
                x
            }
        }),
        Op::Mix => map!(|x, y, z| x + (y - x) * z),
        Op::Step => map!(|x, y| is(y >= x)),
        Op::Smoothstep => map!(|x, y, z| {
            let t = if y == x {
                is(z >= y)
            } else {
                ((z - x) / (y - x)).clamp(0.0, 1.0)
            };
            t * t * (3.0 - 2.0 * t)
        }),
        Op::Length => {
            let v = all(0);
            sum(&v, &v, &mut out[0]);
            out[0].iter_mut().for_each(|x| *x = x.sqrt());
        }
        Op::Dot => sum(&all(0), &all(1), &mut out[0]),
        Op::Distance => {
            let (x, y) = (all(0), all(1));
            let d = std::array::from_fn(|k| std::array::from_fn(|l| x[k][l] - y[k][l]));
            sum(&d, &d, &mut out[0]);
            out[0].iter_mut().for_each(|x| *x = x.sqrt());
        }
        Op::Normalize => {
            let v = all(0);
            let mut n = [0.0; N];
            sum(&v, &v, &mut n);
            for l in 0..N {
                let s = if n[l] > 0.0 { 1.0 / n[l].sqrt() } else { 0.0 };
                (0..3).for_each(|k| out[k][l] = v[k][l] * s);
            }
        }
        Op::Cross => {
            let (x, y) = (all(0), all(1));
            for (k, o) in out.iter_mut().enumerate() {
                let (i, j) = ((k + 1) % 3, (k + 2) % 3);
                for l in 0..N {
                    o[l] = x[i][l] * y[j][l] - x[j][l] * y[i][l];
                }
            }
        }
        Op::Vec3 => (0..3).for_each(|k| out[k] = a[k][0]),
        Op::Hsv => {
            for (k, o) in [0.0, 4.0, 2.0].into_iter().enumerate() {
                for l in 0..N {
                    let (h, s, v) = (a[0][0][l], a[1][0][l].clamp(0.0, 1.0), a[2][0][l]);
                    let q = ((h - h.floor()) * 6.0 + o) % 6.0;
                    out[k][l] = v * (1.0 - s + s * ((q - 3.0).abs() - 1.0).clamp(0.0, 1.0));
                }
            }
        }
        Op::Noise => {
            out[0] = [0.5; N];
            noise::add_perlin_n(&all(0), 1.0, 0.5, &mut out[0]);
        }
        Op::Fbm => {
            // one octave count for all: the first particle's
            noise::fbm_n(&all(0), a[1][0][0].clamp(1.0, 8.0) as u32, &mut out[0]);
            out[0].iter_mut().for_each(|x| *x = *x * 0.5 + 0.5);
        }
        Op::Curl => noise::curl_n(&all(0), out),
        Op::White => {
            let p = all(0);
            for l in 0..N {
                out[0][l] = noise::white([p[0][l], p[1][l], p[2][l]]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn val(e: &str) -> [f32; 3] {
        let p = compile(
            &parse(&format!("v = {e}")).unwrap(),
            &[("x", Ty::Num), ("p", Ty::Vec)],
            &[("v", Ty::Vec)],
        )
        .unwrap();
        let mut r = p.regs::<8>();
        p.run(&[[[0.25; 8]; 3], [[1.0; 8], [2.0; 8], [3.0; 8]]], &mut r);
        p.out(&r, 0).map(|x| x[7])
    }

    #[test]
    fn precedence_and_functions() {
        assert_eq!(val("1 + 2*3 - 4/2")[0], 5.0);
        assert_eq!(val("-(1-3)*2")[0], 4.0);
        assert_eq!(val("-x + 1")[0], 0.75);
        assert_eq!(val("x < 0.5 ? 1 : 2")[0], 1.0);
        assert_eq!(val("x < 0.5 && p.z > 5 ? 1 : 2")[0], 2.0);
        assert_eq!(val("5 % 3")[0], 2.0);
        assert_eq!(val("cross(vec3(1,0,0), vec3(0,1,0))"), [0.0, 0.0, 1.0]);
        assert_eq!(val("p*2 + 1"), [3.0, 5.0, 7.0]);
        assert_eq!(val("dot(p, p)")[0], 14.0);
        assert_eq!(val("#f00"), [1.0, 0.0, 0.0]);
        assert_eq!(val("hsv(0, 1, 1)"), [1.0, 0.0, 0.0]);
        assert_eq!(val("1/0")[0], 0.0);
        assert_eq!(val("2e-1")[0], 0.2);
    }

    #[test]
    fn folds_and_shares() {
        let p = compile(
            &parse("v = (2*3+1)*x + (2*3+1)*x").unwrap(),
            &[("x", Ty::Num)],
            &[("v", Ty::Num)],
        )
        .unwrap();
        assert!(p.len() <= 4, "{}", p.len());
    }

    #[test]
    fn errors_say_where_and_what() {
        let e = |s: &str| {
            parse(s)
                .and_then(|st| {
                    compile(
                        &st,
                        &[("age", Ty::Num), ("pos", Ty::Vec)],
                        &[("size", Ty::Num), ("vel", Ty::Vec)],
                    )
                })
                .unwrap_err()
                .to_string()
        };
        assert!(
            e("size = 0.02*(1-age").starts_with("19: expected ')', found the end"),
            "{}",
            e("size = 0.02*(1-age")
        );
        assert!(e("size = ag").starts_with("8: unknown name 'ag' (names: age pos pi)"));
        assert!(e("size = nois(pos)").starts_with("8: unknown function 'nois'"));
        assert!(e("size = mix(1, 2)").starts_with("8: mix takes 3 values, got 2 (mix(a, b, t))"));
        assert!(e("age = 3").starts_with("1: 'age' cannot be set"));
        assert!(e("k += 3").starts_with("1: 'k' has no value to change yet"));
        assert!(e("size 3").contains("expected '=' after 'size'"));
        assert!(e("size = 2^3").contains("unexpected '^'"));
        assert!(e("size = pos.w").contains("no part '.w'"));
        assert!(e(&format!("size = {}1{}", "(".repeat(50), ")".repeat(50)))
            .contains("nested too deeply"));
        let long = (0..300)
            .map(|i| format!("sin(age*{i}.5)"))
            .collect::<Vec<_>>()
            .join("+");
        assert!(e(&format!("size = {long}")).contains("too long"));
    }

    #[test]
    fn comments_and_colours() {
        assert_eq!(strip_comment("color = #ff8800 # hot"), "color = #ff8800 ");
        assert_eq!(
            strip_comment("color = mix(#f00, #fff, age)"),
            "color = mix(#f00, #fff, age)"
        );
    }
}

//! Types: every name gets one type from its first use, functions are typed once per set of argument types. The result
//! is a typed tree for [`crate::gen`].
use kiln_ir::code::{Arg, Bin, CodeError, Ex, Part, St, E, S};
use std::collections::HashMap;

pub type R<T> = Result<T, CodeError>;
/// Index of a type.
pub type T = usize;
pub type V = usize;

pub fn err<X>(at: usize, msg: impl Into<String>, hint: impl Into<String>) -> R<X> {
    Err(CodeError::new(at, msg, hint))
}

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    /// Not known yet (the elements of `[]`).
    Open,
    Link(T),
    Num,
    Vec,
    Str,
    /// Something the code made.
    Thing,
    Void,
    /// A function used as a value: known when compiling, takes no space.
    Fn(usize),
    List(T),
    Rec(Vec<(String, T)>),
    /// The elements of a `[]` that stays empty: nothing is one of them, and a loop over them never runs.
    Never,
}

pub const NUM: T = 0;
pub const VEC: T = 1;
pub const STR: T = 2;
pub const THING: T = 3;
pub const VOID: T = 4;
const NEVER: T = 5;

/// A type without links, for the host and for comparing.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    Num,
    Vec,
    Str,
    Thing,
    Void,
    Fn(usize),
    List(Box<Shape>),
    Rec(Vec<(String, Shape)>),
}

macro_rules! ops { ($t:ident: $($o:ident)*) => {
    #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
    pub enum $t { $($o),* }
} }
ops!(M1: Neg Not Abs Sign Floor Ceil Round Fract Sqrt Sin Cos Tan Asin Acos Atan Exp Log Rad Deg);
ops!(M2: Add Sub Mul Div Mod Pow Min Max Step Atan2 Lt Gt Le Ge Eq Ne);
ops!(M3: Clamp Mix Smoothstep);
ops!(Vf: Length Dot Distance Normalize Cross);
ops!(Host: Noise White Fbm Curl);

#[derive(Clone, Debug)]
pub struct N {
    pub k: K,
    pub t: T,
    pub at: usize,
}

#[derive(Clone, Debug)]
pub enum K {
    Nothing,
    Num(f64),
    Str(String),
    /// Three numbers.
    Vec(Vec<N>),
    Splat(Box<N>),
    Var(V),
    /// Per component; numbers spread over vectors.
    M1(M1, Box<N>),
    M2(M2, Box<N>, Box<N>),
    M3(M3, Box<[N; 3]>),
    Vf(Vf, Vec<N>),
    Host(Host, Vec<N>),
    And(Box<N>, Box<N>),
    Or(Box<N>, Box<N>),
    Cond(Box<N>, Box<N>, Box<N>),
    /// Components of a vector (one: a number).
    Swiz(Box<N>, Vec<u8>),
    /// Component picked at run time.
    Comp(Box<N>, Box<N>),
    List(Vec<N>),
    Rec(Vec<N>),
    Field(Box<N>, usize),
    Index(Box<N>, Box<N>),
    Count(Box<N>),
    Push(Box<N>, Box<N>),
    Pop(Box<N>),
    /// Keep the first n items.
    Cut(Box<N>, Box<N>),
    Rand,
    ToStr(Box<N>),
    Concat(Box<N>, Box<N>),
    StrEq(Box<N>, Box<N>),
    Call(usize, Vec<N>),
    /// A statement call: index into [`Prog::sites`].
    Emit(usize, Vec<N>),
    /// Set the random state.
    Seed(Box<N>),
}

/// Assignable place.
#[derive(Clone, Debug)]
pub enum L {
    Var(V),
    /// Record, field.
    Field(N, usize),
    /// List, index.
    Index(N, N),
}

#[derive(Clone, Debug)]
pub enum C {
    /// Place, components of it (empty = all), operator, value. The place is evaluated once.
    Set(L, Vec<u8>, Option<M2>, N),
    /// First frame only.
    State(V, N),
    If(N, Vec<C>, Vec<C>),
    /// Variable, from, to, step, inclusive.
    Range(V, N, N, N, bool, Vec<C>),
    /// Index variable, item variable, list.
    Each(V, V, N, Vec<C>),
    While(N, Vec<C>),
    Break,
    Continue,
    Return(Option<N>),
    Do(N),
}

#[derive(Clone, Debug)]
pub struct Var {
    pub name: String,
    pub t: T,
    /// Lives in a wasm global: read by a function, kept between frames or shared with the host.
    pub global: bool,
}

/// A typed function.
#[derive(Clone, Debug)]
pub struct Func {
    pub name: String,
    pub params: Vec<V>,
    pub vars: Vec<Var>,
    pub ret: T,
    pub body: Vec<C>,
    /// From the library: a trap in it is reported at the call.
    pub lib: bool,
}

/// A value the host sets before a run and may read after it.
#[derive(Clone, Debug, PartialEq)]
pub struct Slot {
    /// `None`: a plain input or a vertex attribute (`time`, `pos`), else a thing of the scene.
    pub thing: Option<String>,
    pub key: String,
    pub vec: bool,
    pub var: V,
    pub read: bool,
    pub write: bool,
}

/// A statement call in the text.
#[derive(Clone, Debug)]
pub struct Site {
    pub kw: String,
    pub at: usize,
    pub args: Vec<SiteArg>,
}

#[derive(Clone, Debug)]
pub struct SiteArg {
    pub key: Option<String>,
    pub at: usize,
    pub shape: Shape,
    /// Written as a list of two, `[a, b]`: a vector whose z nobody gave.
    pub pair: bool,
}

pub struct Prog {
    /// `[0]` is the top level.
    pub funcs: Vec<Func>,
    pub sites: Vec<Site>,
    pub slots: Vec<Slot>,
    pub tys: Vec<Ty>,
}

/// What a key of a statement takes, for checks while compiling.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Want {
    Num,
    Vec,
    /// A name, word or text: a bare name that is no variable is taken as text.
    Text,
    /// Anything the statement can print.
    Any,
}

/// What the code can see.
pub trait Env {
    /// Statement `kw`'s key: its canonical name and what it takes, or a message and hint.
    fn key(&self, kw: &str, key: &str) -> Result<(String, Want), (String, String)>;
    /// Can `kw(...)` make something?
    fn statement(&self, kw: &str) -> bool;
    /// Property `key` of scene thing `name`: is it a vector, can it be set? `None` = no such thing.
    fn prop(&self, name: &str, key: &str) -> Option<Result<(bool, bool), (String, String)>>;
    fn thing(&self, name: &str) -> bool;
    /// Plain inputs: name, vector, settable.
    fn inputs(&self) -> Vec<(&'static str, bool, bool)>;
    fn frames(&self) -> bool;
    /// Names for "did you mean".
    fn names(&self) -> Vec<String>;
}

struct FnDef {
    name: String,
    params: Vec<(String, Option<Ex>)>,
    body: Vec<St>,
    /// From the library: positions in it are not positions in the block.
    lib: bool,
}

struct Scope {
    names: HashMap<String, V>,
    func: usize,
    loops: usize,
    /// Position reported for anything inside a library function.
    fixed: Option<usize>,
}

pub struct Ck<'a> {
    env: &'a dyn Env,
    pub tys: Vec<Ty>,
    defs: Vec<FnDef>,
    funcs: Vec<Option<Func>>,
    insts: Vec<(usize, Vec<Shape>, usize)>,
    /// Functions being typed now (their return type may still be open).
    open: Vec<usize>,
    sites: Vec<Site>,
    slots: Vec<Slot>,
    sc: Vec<Scope>,
    vars: Vec<Vec<Var>>,
    rets: Vec<T>,
    /// Functions with a `return value`.
    gives: std::collections::HashSet<usize>,
    depth: usize,
    /// Every `[]` (its element type and place), and the element types to take for some of them.
    empty: Vec<(T, usize)>,
    guess: &'a [(usize, T)],
    /// Place of the `[]` whose elements were used before anything says what they are.
    stuck: &'a std::cell::Cell<Option<usize>>,
    /// Some list has numbers beside a vector, and so all of it are vectors.
    mixed: bool,
}

fn say(s: &Shape) -> String {
    match s {
        Shape::Num => "a number".into(),
        Shape::Vec => "a vector".into(),
        Shape::Str => "text".into(),
        Shape::Thing => "a scene thing".into(),
        Shape::Void => "nothing".into(),
        Shape::Fn(_) => "a function".into(),
        Shape::List(e) => match &**e {
            Shape::Void => "an empty list".into(),
            e => format!(
                "a list of {}",
                say(e)
                    .trim_start_matches("a ")
                    .trim_end_matches('s')
                    .to_string()
                    + "s"
            ),
        },
        Shape::Rec(f) => format!(
            "a record {{{}}}",
            f.iter()
                .map(|x| x.0.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Closest name within two edits.
pub fn near<'n>(w: &str, names: impl IntoIterator<Item = &'n str>) -> Option<&'n str> {
    let lw = w.to_lowercase();
    let d = |b: &str| {
        let (a, b): (Vec<char>, Vec<char>) =
            (lw.chars().collect(), b.to_lowercase().chars().collect());
        let mut row: Vec<usize> = (0..=b.len()).collect();
        for (i, x) in a.iter().enumerate() {
            let mut prev = row[0];
            row[0] = i + 1;
            for j in 0..b.len() {
                let cur = row[j + 1];
                row[j + 1] = (prev + (x != &b[j]) as usize).min(row[j] + 1).min(cur + 1);
                prev = cur;
            }
        }
        row[b.len()]
    };
    names
        .into_iter()
        .map(|n| (d(n), n))
        .filter(|(k, n)| *k <= 2 && *k < n.chars().count().max(2))
        .min_by_key(|x| (x.0, x.1.len(), x.1))
        .map(|x| x.1)
}

const COMMON: &[(&str, &str)] = &[
    (
        "self",
        "the object's own values are plain names: pos.x = 1, rot.z += 2, visible = i < 3",
    ),
    ("print", "log(...)"),
    ("console", "log(...)"),
    ("len", "count(list), or length(v) of a vector"),
    ("random", "rand() is 0..1, rand(a, b) between a and b"),
    ("randint", "floor(rand(a, b+1))"),
    ("Math", "sin(x), floor(x), pi: no Math."),
    ("math", "sin(x), floor(x), pi: no math."),
    ("PI", "pi"),
    ("vec2", "[x, y] or vec3(x, y, 0)"),
    ("Vector3", "[x, y, z]"),
    ("range", "for i in 0..10"),
    ("None", "leave the argument out"),
    ("null", "leave the argument out"),
    ("nil", "leave the argument out"),
];

/// Built-in functions: name and arguments, for hints and the docs.
pub const BUILTINS: &str = "sin cos tan asin acos atan atan2(y, x) radians degrees abs sign floor ceil round fract sqrt exp log pow(a, b) min max clamp(a, lo, hi) mix(a, b, t) step(edge, a) smoothstep(lo, hi, a) length(v) dot distance normalize cross vec3(x, y, z) hsv(h, s, v) noise(p) fbm(p, octaves) curl(p) white(p) rand() rand(a, b) pick(list) seed(n) count(list) push(list, x) pop(list) cut(list, n) str(x) log(...)";

impl<'a> Ck<'a> {
    fn new(
        env: &'a dyn Env,
        guess: &'a [(usize, T)],
        stuck: &'a std::cell::Cell<Option<usize>>,
    ) -> Ck<'a> {
        Ck {
            env,
            tys: vec![Ty::Num, Ty::Vec, Ty::Str, Ty::Thing, Ty::Void, Ty::Never],
            defs: vec![],
            funcs: vec![],
            insts: vec![],
            open: vec![],
            sites: vec![],
            slots: vec![],
            sc: vec![],
            vars: vec![],
            rets: vec![],
            gives: Default::default(),
            depth: 0,
            empty: vec![],
            guess,
            stuck,
            mixed: false,
        }
    }
    /// Remember which `[]` the unknown type `t` belongs to.
    fn note_open(&mut self, t: T) {
        let t = self.find(t);
        if self.tys[t] == Ty::Open {
            let e = self.empty.iter().find(|e| self.find(e.0) == t);
            self.stuck.set(e.map(|e| e.1));
        }
    }
    fn ty(&mut self, t: Ty) -> T {
        self.tys.push(t);
        self.tys.len() - 1
    }
    pub fn find(&self, mut t: T) -> T {
        while let Ty::Link(u) = self.tys[t] {
            t = u;
        }
        t
    }
    pub fn shape(&self, t: T) -> Shape {
        shape(&self.tys, t)
    }
    fn say(&self, t: T) -> String {
        say(&self.shape(t))
    }
    fn at(&self, at: usize) -> usize {
        self.sc.last().and_then(|s| s.fixed).unwrap_or(at)
    }
    fn is_open(&self, t: T) -> bool {
        match &self.tys[self.find(t)] {
            Ty::Open => true,
            Ty::List(e) => self.is_open(*e),
            Ty::Rec(f) => f.iter().any(|x| self.is_open(x.1)),
            _ => false,
        }
    }
    /// Is the open type `x` inside `t`? (a list cannot hold itself)
    fn holds(&self, t: T, x: T) -> bool {
        let t = self.find(t);
        t == x
            || match &self.tys[t] {
                Ty::List(e) => self.holds(*e, x),
                Ty::Rec(f) => f.iter().any(|f| self.holds(f.1, x)),
                _ => false,
            }
    }
    fn unify(&mut self, a: T, b: T) -> bool {
        let (a, b) = (self.find(a), self.find(b));
        if a == b {
            return true;
        }
        match (self.tys[a].clone(), self.tys[b].clone()) {
            (Ty::Open, _) => {
                let ok = !self.holds(b, a);
                if ok {
                    self.tys[a] = Ty::Link(b);
                }
                ok
            }
            (_, Ty::Open) => self.unify(b, a),
            (Ty::List(x), Ty::List(y)) => self.unify(x, y),
            (Ty::Rec(x), Ty::Rec(y)) => {
                x.len() == y.len() && x.iter().zip(&y).all(|(p, q)| p.0 == q.0) && {
                    let v: Vec<(T, T)> = x.iter().zip(&y).map(|(p, q)| (p.1, q.1)).collect();
                    v.into_iter().all(|(p, q)| self.unify(p, q))
                }
            }
            (x, y) => x == y,
        }
    }
    /// `n` as type `t`: numbers spread to vectors, things become names.
    fn fit(&mut self, n: N, t: T, what: &str) -> R<N> {
        let (from, to) = (self.find(n.t), self.find(t));
        if self.tys[from] == Ty::Num && self.tys[to] == Ty::Vec {
            return Ok(N {
                at: n.at,
                t: VEC,
                k: K::Splat(Box::new(n)),
            });
        }
        if self.unify(from, to) {
            return Ok(n);
        }
        let (a, b) = (self.say(from), self.say(to));
        let hint = match (&self.tys[from], &self.tys[to]) {
            // [x, y, r, [1, 0, 0]], and later b[2] < 1
            (Ty::Vec, Ty::Num) if self.mixed => "use .x or length(v). A list with a vector in it has only vectors; numbers beside a vector go in a record: {r=2, tone=[1, 0, 0]}".into(),
            (Ty::Vec, Ty::Num) => "use .x, length(v) or dot(a, b)".to_string(),
            (Ty::Void, _) => "the call gives nothing back; add return to the function".into(),
            (Ty::Vec, Ty::List(_)) => "[a, b, c] of numbers is a vector; use list(a, b, c)".into(),
            (Ty::List(_), Ty::Vec) => "a vector has 2 or 3 numbers: [x, y, z]".into(),
            (Ty::Rec(_), Ty::Rec(_)) => {
                "records in one variable or list have the same fields".into()
            }
            (Ty::Num | Ty::Vec, Ty::Str) | (Ty::Str, Ty::Num | Ty::Vec)
                if what.starts_with("the list") =>
            {
                "mixed values go in a record: {name=\"a\", v=1}".into()
            }
            (_, Ty::Str) => "str(x) or \"{x}\" makes text".into(),
            _ => format!("give it {b}, or use another name"),
        };
        err(self.at(n.at), format!("{what} is {b}, this is {a}"), hint)
    }
    fn num(&mut self, n: N, what: &str) -> R<N> {
        self.fit(n, NUM, what)
    }

    fn var(&mut self, name: &str, t: T) -> V {
        let f = self.sc.last().expect("scope").func;
        self.vars[f].push(Var {
            name: name.into(),
            t,
            global: false,
        });
        // variables of function f are f * 2^16 + index
        (f << 16) + self.vars[f].len() - 1
    }
    fn look(&mut self, n: &str) -> Option<V> {
        let cur = self.sc.last().expect("scope").func;
        for k in (0..self.sc.len()).rev() {
            // a function sees its own names and those of the top level
            if self.sc[k].func != cur && self.sc[k].func != 0 {
                continue;
            }
            if self.sc.last().unwrap().fixed.is_some() && self.sc[k].func == 0 && cur != 0 {
                continue;
            }
            if let Some(&v) = self.sc[k].names.get(n) {
                if v >> 16 != cur {
                    self.vars[v >> 16][v & 0xffff].global = true;
                }
                return Some(v);
            }
        }
        None
    }
    fn vt(&self, v: V) -> T {
        self.vars[v >> 16][v & 0xffff].t
    }
    fn slot(&mut self, thing: Option<&str>, key: &str, vec: bool) -> usize {
        if let Some(i) = self
            .slots
            .iter()
            .position(|s| s.thing.as_deref() == thing && s.key == key)
        {
            let v = self.slots[i].var;
            if self.sc.last().unwrap().func != 0 {
                self.vars[0][v & 0xffff].global = true;
            }
            return i;
        }
        let global = self.sc.last().unwrap().func != 0;
        self.vars[0].push(Var {
            name: key.into(),
            t: if vec { VEC } else { NUM },
            global,
        });
        let var = self.vars[0].len() - 1;
        self.slots.push(Slot {
            thing: thing.map(str::to_string),
            key: key.into(),
            vec,
            var,
            read: false,
            write: false,
        });
        self.slots.len() - 1
    }
    /// A name that is no variable: an input, a part of the `on=` object or a constant.
    fn outside(&mut self, n: &str, at: usize, write: bool) -> R<Option<N>> {
        let c = |v: f64| {
            Ok(Some(N {
                k: K::Num(v),
                t: NUM,
                at,
            }))
        };
        if !write {
            match n {
                "pi" => return c(std::f64::consts::PI),
                "tau" => return c(std::f64::consts::TAU),
                "true" | "on" => return c(1.0),
                "false" | "off" => return c(0.0),
                _ => {}
            }
        }
        if self.sc.last().unwrap().fixed.is_some() {
            return Ok(None);
        }
        if let Some((_, vec, set)) = self.env.inputs().into_iter().find(|x| x.0 == n) {
            if write && !set {
                let s: Vec<&str> = self
                    .env
                    .inputs()
                    .iter()
                    .filter(|x| x.2)
                    .map(|x| x.0)
                    .collect();
                let hint = if s.is_empty() {
                    "use another name".into()
                } else {
                    format!("settable: {}", s.join(" "))
                };
                return err(at, format!("'{n}' cannot be set"), hint);
            }
            let i = self.slot(None, n, vec);
            let s = &mut self.slots[i];
            s.read |= !write;
            s.write |= write;
            return Ok(Some(N {
                k: K::Var(s.var),
                t: if vec { VEC } else { NUM },
                at,
            }));
        }
        Ok(None)
    }
    fn unknown<X>(&mut self, n: &str, at: usize) -> R<X> {
        let at = self.at(at);
        if let Some((_, h)) = COMMON.iter().find(|c| c.0 == n) {
            return err(at, format!("unknown name '{n}'"), *h);
        }
        let mut names: Vec<String> = self
            .sc
            .iter()
            .flat_map(|s| s.names.keys().cloned())
            .collect();
        names.extend(self.env.inputs().iter().map(|x| x.0.to_string()));
        names.sort();
        let shown = names.join(" ");
        names.extend(self.env.names());
        let hint = match near(n, names.iter().map(String::as_str)) {
            Some(s) => format!("did you mean '{s}'?"),
            None if self.defs.iter().any(|d| d.name == n) => format!("{n} is a function: {n}(...)"),
            None if shown.is_empty() => format!("set it first: {n} = 1"),
            None => format!("set it first: {n} = 1; names here: {shown}"),
        };
        err(at, format!("unknown name '{n}'"), hint)
    }

    // ---------------------------------------------------------------- expressions

    fn ex(&mut self, e: &Ex) -> R<N> {
        self.depth += 1;
        if self.depth > 400 {
            return err(self.at(e.at), "nested too deeply", "split the expression");
        }
        let r = self.ex_(e);
        self.depth -= 1;
        r
    }
    fn ex_(&mut self, e: &Ex) -> R<N> {
        let at = e.at;
        let n = |k, t| Ok(N { k, t, at });
        match &e.e {
            E::Num(v) => n(K::Num(*v), NUM),
            E::Color(c) => {
                let v = c
                    .iter()
                    .map(|x| N {
                        k: K::Num(*x),
                        t: NUM,
                        at,
                    })
                    .collect();
                n(K::Vec(v), VEC)
            }
            E::Str(parts) => {
                let mut out: Option<N> = None;
                for p in parts {
                    let x = match p {
                        Part::Text(t) => N {
                            k: K::Str(t.clone()),
                            t: STR,
                            at,
                        },
                        Part::Ex(x) => {
                            let x = self.ex(x)?;
                            self.text(x)?
                        }
                    };
                    out = Some(match out {
                        None => x,
                        Some(a) => N {
                            k: K::Concat(Box::new(a), Box::new(x)),
                            t: STR,
                            at,
                        },
                    });
                }
                Ok(out.unwrap_or(N {
                    k: K::Str(String::new()),
                    t: STR,
                    at,
                }))
            }
            E::Name(v) => {
                if let Some(i) = self.look(v) {
                    return n(K::Var(i), self.vt(i));
                }
                if let Some(x) = self.outside(v, at, false)? {
                    return Ok(x);
                }
                if let Some(d) = self.def(v) {
                    let t = self.ty(Ty::Fn(d));
                    return n(K::Nothing, t);
                }
                self.unknown(v, at)
            }
            E::List(v) => self.list(v, at, false),
            E::Rec(v) => {
                let mut f = vec![];
                let mut xs = vec![];
                for (k, x) in v {
                    let x = self.ex(x)?;
                    if matches!(self.tys[self.find(x.t)], Ty::Void) {
                        return err(
                            self.at(x.at),
                            "this gives nothing back",
                            "a field needs a value",
                        );
                    }
                    f.push((k.clone(), x.t));
                    xs.push(x);
                }
                let t = self.ty(Ty::Rec(f));
                n(K::Rec(xs), t)
            }
            E::Neg(a) => {
                let a = self.ex(a)?;
                self.m1(M1::Neg, a, at)
            }
            E::Not(a) => {
                let a = self.ex(a)?;
                let a = self.num(a, "the value after '!'")?;
                n(K::M1(M1::Not, Box::new(a)), NUM)
            }
            E::Bin(op, a, b) => {
                let (a, b) = (self.ex(a)?, self.ex(b)?);
                self.bin(*op, a, b, at)
            }
            E::Cond(c, a, b) => {
                let c = self.ex(c)?;
                let c = self.num(c, "a condition")?;
                let (mut a, mut b) = (self.ex(a)?, self.ex(b)?);
                if self.shape(a.t) == Shape::Num && self.shape(b.t) == Shape::Vec {
                    a = self.fit(a, VEC, "")?;
                } else {
                    let t = a.t;
                    b = self.fit(b, t, "the value before ':'")?;
                }
                let t = a.t;
                n(K::Cond(Box::new(c), Box::new(a), Box::new(b)), t)
            }
            E::Range(a, b, incl, step) => {
                // as an argument: the text a..b of a .kiln line
                if *incl || step.is_some() {
                    return err(
                        self.at(at),
                        "a range with '=' or step is only for loops",
                        "frames=0..59",
                    );
                }
                let (a, b) = (self.ex(a)?, self.ex(b)?);
                let (a, b) = (self.text(a)?, self.text(b)?);
                let dots = N {
                    k: K::Str("..".into()),
                    t: STR,
                    at,
                };
                let l = N {
                    k: K::Concat(Box::new(a), Box::new(dots)),
                    t: STR,
                    at,
                };
                n(K::Concat(Box::new(l), Box::new(b)), STR)
            }
            E::Field(a, f) => self.field(a, f, at, false),
            E::Index(a, i) => {
                let a = self.ex(a)?;
                let i = self.ex(i)?;
                let i = self.num(i, "an index")?;
                match self.tys[self.find(a.t)].clone() {
                    Ty::List(t) => n(K::Index(Box::new(a), Box::new(i)), t),
                    Ty::Vec => n(K::Comp(Box::new(a), Box::new(i)), NUM),
                    _ => {
                        self.note_open(a.t);
                        let s = self.say(a.t);
                        err(
                            self.at(at),
                            format!("[i] needs a list, this is {s}"),
                            "xs = []; xs.push(1); xs[0]",
                        )
                    }
                }
            }
            E::Call(f, args) => self.call(f, args, at),
            E::Method(o, f, args) => {
                // `xs.push(p)` is `push(xs, p)`
                let mut all = vec![Arg {
                    name: None,
                    at: o.at,
                    v: (**o).clone(),
                }];
                all.extend(args.iter().cloned());
                let f = if f == "length" && args.is_empty() {
                    "count"
                } else {
                    f
                };
                self.call(f, &all, at)
            }
        }
    }
    fn list(&mut self, v: &[Ex], at: usize, force: bool) -> R<N> {
        let mut xs = vec![];
        for x in v {
            xs.push(self.ex(x)?);
        }
        let nums = xs.iter().all(|x| self.tys[self.find(x.t)] == Ty::Num);
        if nums && !force && matches!(xs.len(), 2 | 3) {
            if xs.len() == 2 {
                xs.push(N {
                    k: K::Num(0.0),
                    t: NUM,
                    at,
                });
            }
            return Ok(N {
                k: K::Vec(xs),
                t: VEC,
                at,
            });
        }
        let is = |c: &Self, x: &N, t: Ty| c.tys[c.find(x.t)] == t;
        let of_nums = |c: &Self, x: &N| matches!(c.tys[c.find(x.t)], Ty::List(e) if c.tys[c.find(e)] == Ty::Num);
        if xs.iter().any(|x| of_nums(self, x)) {
            // [[0, 1, 2, 3], [3, 4, 0]]: next to longer ones, short lists of numbers are lists too
            for (x, e) in xs.iter_mut().zip(v) {
                if let (E::List(items), K::Vec(p)) = (&e.e, &mut x.k) {
                    p.truncate(items.len());
                    x.k = K::List(std::mem::take(p));
                    x.t = self.ty(Ty::List(NUM));
                }
            }
        }
        let vecs = xs.iter().any(|x| is(self, x, Ty::Vec));
        self.mixed |= vecs && xs.iter().any(|x| is(self, x, Ty::Num));
        let known = self.guess.iter().find(|g| xs.is_empty() && g.0 == at);
        let el = match known {
            Some(g) => g.1,
            None if vecs => VEC,
            None => self.ty(Ty::Open),
        };
        if xs.is_empty() {
            self.empty.push((el, at));
        }
        let mut out = vec![];
        for x in xs {
            out.push(self.fit(x, el, "the list's first item")?);
        }
        let t = self.ty(Ty::List(el));
        Ok(N {
            k: K::List(out),
            t,
            at,
        })
    }
    fn field(&mut self, a: &Ex, f: &str, at: usize, write: bool) -> R<N> {
        if let E::Name(n) = &a.e {
            if self.look(n).is_none() && self.sc.last().unwrap().fixed.is_none() {
                match self.env.prop(n, f) {
                    Some(Ok((vec, set))) => {
                        if write && !set {
                            return err(self.at(at), format!("{n}.{f} cannot be set here"), "frame code sets pos rot scale and the like; build code makes things: obj(...)");
                        }
                        let i = self.slot(Some(n), f, vec);
                        let s = &mut self.slots[i];
                        s.read |= !write;
                        s.write |= write;
                        return Ok(N {
                            k: K::Var(s.var),
                            t: if vec { VEC } else { NUM },
                            at,
                        });
                    }
                    Some(Err((m, h))) => return err(self.at(at), m, h),
                    None => {}
                }
            }
        }
        let a = self.ex(a)?;
        self.part(a, f, at)
    }
    fn part(&mut self, a: N, f: &str, at: usize) -> R<N> {
        match self.tys[self.find(a.t)].clone() {
            Ty::Vec => {
                let ix = swizzle(f);
                let Some(ix) = ix else {
                    return err(
                        self.at(at),
                        format!("no part '.{f}'"),
                        ".x .y .z (or .r .g .b, .xy)",
                    );
                };
                let t = if ix.len() == 1 { NUM } else { VEC };
                Ok(N {
                    k: K::Swiz(Box::new(a), ix),
                    t,
                    at,
                })
            }
            Ty::Rec(fs) => match fs.iter().position(|x| x.0 == f) {
                Some(i) => Ok(N {
                    k: K::Field(Box::new(a), i),
                    t: fs[i].1,
                    at,
                }),
                None => {
                    let v: Vec<&str> = fs.iter().map(|x| x.0.as_str()).collect();
                    err(
                        self.at(at),
                        format!("no field '.{f}'"),
                        format!("fields: {}", v.join(" ")),
                    )
                }
            },
            Ty::List(_) if matches!(f, "count" | "length" | "len" | "size") => Ok(N {
                k: K::Count(Box::new(a)),
                t: NUM,
                at,
            }),
            _ => {
                self.note_open(a.t);
                let s = self.say(a.t);
                err(
                    self.at(at),
                    format!("{s} has no part '.{f}'"),
                    "vectors have .x .y .z, records their fields, lists .count",
                )
            }
        }
    }
    fn text(&mut self, n: N) -> R<N> {
        let at = n.at;
        match self.tys[self.find(n.t)] {
            Ty::Str => Ok(n),
            Ty::Num | Ty::Vec | Ty::Thing => Ok(N {
                k: K::ToStr(Box::new(n)),
                t: STR,
                at,
            }),
            _ => {
                let s = self.say(n.t);
                err(
                    self.at(at),
                    format!("{s} has no text form"),
                    "use its parts",
                )
            }
        }
    }
    fn numeric(&mut self, n: &N, op: &str) -> R<bool> {
        match self.tys[self.find(n.t)] {
            Ty::Num => Ok(false),
            Ty::Vec => Ok(true),
            _ => {
                self.note_open(n.t);
                let s = self.say(n.t);
                let h = if matches!(self.tys[self.find(n.t)], Ty::Str) && op != "+" {
                    "text has only + and =="
                } else {
                    "numbers and vectors"
                };
                err(self.at(n.at), format!("{op} does not take {s}"), h)
            }
        }
    }
    fn m1(&mut self, op: M1, a: N, at: usize) -> R<N> {
        let v = self.numeric(&a, &format!("{op:?}").to_lowercase())?;
        Ok(N {
            k: K::M1(op, Box::new(a)),
            t: if v { VEC } else { NUM },
            at,
        })
    }
    fn m2(&mut self, op: M2, a: N, b: N, at: usize) -> R<N> {
        let name = match op {
            M2::Add => "+".into(),
            M2::Sub => "-".into(),
            M2::Mul => "*".into(),
            M2::Div => "/".into(),
            op => format!("{op:?}").to_lowercase(),
        };
        let v = self.numeric(&a, &name)? | self.numeric(&b, &name)?;
        Ok(N {
            k: K::M2(op, Box::new(a), Box::new(b)),
            t: if v { VEC } else { NUM },
            at,
        })
    }
    fn bin(&mut self, op: Bin, a: N, b: N, at: usize) -> R<N> {
        let str_ = |c: &Self, n: &N| c.tys[c.find(n.t)] == Ty::Str;
        if str_(self, &a) || str_(self, &b) {
            if op == Bin::Add {
                let (a, b) = (self.text(a)?, self.text(b)?);
                return Ok(N {
                    k: K::Concat(Box::new(a), Box::new(b)),
                    t: STR,
                    at,
                });
            }
            if matches!(op, Bin::Eq | Bin::Ne) && str_(self, &a) && str_(self, &b) {
                let e = N {
                    k: K::StrEq(Box::new(a), Box::new(b)),
                    t: NUM,
                    at,
                };
                return Ok(if op == Bin::Eq {
                    e
                } else {
                    N {
                        k: K::M1(M1::Not, Box::new(e)),
                        t: NUM,
                        at,
                    }
                });
            }
        }
        let m = match op {
            Bin::And | Bin::Or => {
                let a = self.num(a, "a condition")?;
                let b = self.num(b, "a condition")?;
                let k = if op == Bin::And {
                    K::And(Box::new(a), Box::new(b))
                } else {
                    K::Or(Box::new(a), Box::new(b))
                };
                return Ok(N { k, t: NUM, at });
            }
            Bin::Le => M2::Le,
            Bin::Ge => M2::Ge,
            Bin::Eq => M2::Eq,
            Bin::Ne => M2::Ne,
            Bin::Lt => M2::Lt,
            Bin::Gt => M2::Gt,
            Bin::Add => M2::Add,
            Bin::Sub => M2::Sub,
            Bin::Mul => M2::Mul,
            Bin::Div => M2::Div,
            Bin::Mod => M2::Mod,
            Bin::Pow => M2::Pow,
        };
        let at = self.at(at);
        self.m2(m, a, b, at)
    }

    // ---------------------------------------------------------------- calls

    fn def(&self, n: &str) -> Option<usize> {
        // the block's own functions win over the library, whose functions keep using each other
        let lib = self.sc.last().is_some_and(|s| s.fixed.is_some());
        self.defs
            .iter()
            .position(|d| d.name == n && d.lib == lib)
            .or_else(|| self.defs.iter().position(|d| d.name == n))
    }
    fn plain(
        &mut self,
        f: &str,
        args: &[Arg],
        n: std::ops::RangeInclusive<usize>,
        usage: &str,
    ) -> R<Vec<N>> {
        if let Some(a) = args.iter().find(|a| a.name.is_some()) {
            return err(self.at(a.at), format!("{f} takes no named values"), usage);
        }
        let at = args.last().map_or(0, |a| a.at);
        if !n.contains(&args.len()) {
            let w = if n.start() == n.end() {
                n.start().to_string()
            } else {
                format!("{} to {}", n.start(), n.end())
            };
            return err(
                self.at(at),
                format!(
                    "{f} takes {w} value{}, got {}",
                    if w == "1" { "" } else { "s" },
                    args.len()
                ),
                usage,
            );
        }
        args.iter().map(|a| self.ex(&a.v)).collect()
    }
    fn elem(&mut self, n: &N, f: &str) -> R<T> {
        match self.tys[self.find(n.t)] {
            Ty::List(t) => Ok(t),
            _ => {
                let s = self.say(n.t);
                let h = if s == "a vector" {
                    "[a, b, c] of numbers is a vector; use list(a, b, c)"
                } else {
                    "xs = []; xs.push(1)"
                };
                err(self.at(n.at), format!("{f} needs a list, this is {s}"), h)
            }
        }
    }
    fn call(&mut self, f: &str, args: &[Arg], at: usize) -> R<N> {
        // a parameter that holds a function
        if let Some(v) = self.look(f) {
            let t = self.find(self.vt(v));
            return match self.tys[t] {
                Ty::Fn(d) => self.user(d, args, at),
                _ => err(
                    self.at(at),
                    format!("'{f}' is a value, not a function"),
                    "use another name",
                ),
            };
        }
        if let Some(d) = self.def(f).filter(|d| !self.defs[*d].lib) {
            return self.user(d, args, at);
        }
        let nn = |k, t| Ok(N { k, t, at });
        let m1 = |f: &str| {
            Some(match f {
                "sin" => M1::Sin,
                "cos" => M1::Cos,
                "tan" => M1::Tan,
                "asin" => M1::Asin,
                "acos" => M1::Acos,
                "atan" => M1::Atan,
                "abs" => M1::Abs,
                "sign" => M1::Sign,
                "floor" | "int" => M1::Floor,
                "ceil" => M1::Ceil,
                "round" => M1::Round,
                "fract" => M1::Fract,
                "sqrt" => M1::Sqrt,
                "exp" => M1::Exp,
                "ln" => M1::Log,
                "log" => M1::Log,
                "radians" => M1::Rad,
                "degrees" => M1::Deg,
                _ => return None,
            })
        };
        let m2 = |f: &str| {
            Some(match f {
                "atan2" => (M2::Atan2, "atan2(y, x)"),
                "pow" => (M2::Pow, "pow(a, b)"),
                "mod" => (M2::Mod, "mod(a, b)"),
                "min" => (M2::Min, "min(a, b)"),
                "max" => (M2::Max, "max(a, b)"),
                "step" => (M2::Step, "step(edge, a)"),
                _ => return None,
            })
        };
        // log(x) of one number is the logarithm, as in expressions; log("...") and log(a, b) write to the reply
        let texty = f == "log" && (args.len() != 1 || matches!(args[0].v.e, E::Str(_)));
        if texty || f == "print" {
            let mut out: Option<N> = None;
            for a in args {
                let x = self.ex(&a.v)?;
                let x = self.text(x)?;
                out = Some(match out {
                    None => x,
                    Some(o) => {
                        let sp = N {
                            k: K::Str(" ".into()),
                            t: STR,
                            at,
                        };
                        let o = N {
                            k: K::Concat(Box::new(o), Box::new(sp)),
                            t: STR,
                            at,
                        };
                        N {
                            k: K::Concat(Box::new(o), Box::new(x)),
                            t: STR,
                            at,
                        }
                    }
                });
            }
            let x = out.unwrap_or(N {
                k: K::Str(String::new()),
                t: STR,
                at,
            });
            self.sites.push(Site {
                kw: "log".into(),
                at: self.at(at),
                args: vec![SiteArg {
                    key: None,
                    at,
                    shape: Shape::Str,
                    pair: false,
                }],
            });
            return nn(K::Emit(self.sites.len() - 1, vec![x]), VOID);
        }
        if let Some(op) = m1(f) {
            let mut v = self.plain(f, args, 1..=1, &format!("{f}(a)"))?;
            let at = self.at(at);
            return self.m1(op, v.remove(0), at);
        }
        if let Some((op, u)) = m2(f) {
            let v = self.plain(
                f,
                args,
                2..=if matches!(op, M2::Min | M2::Max) {
                    16
                } else {
                    2
                },
                u,
            )?;
            let at = self.at(at);
            let mut it = v.into_iter();
            let mut a = it.next().expect("checked");
            for b in it {
                a = self.m2(op, a, b, at)?;
            }
            return Ok(a);
        }
        match f {
            "clamp" | "mix" | "lerp" | "smoothstep" => {
                let (op, u) = match f {
                    "clamp" => (M3::Clamp, "clamp(a, lo, hi)"),
                    "smoothstep" => (M3::Smoothstep, "smoothstep(lo, hi, a)"),
                    _ => (M3::Mix, "mix(a, b, t)"),
                };
                let v = self.plain(f, args, 3..=3, u)?;
                let mut vec = false;
                for x in &v {
                    vec |= self.numeric(x, f)?;
                }
                let v: [N; 3] = v.try_into().expect("checked");
                nn(K::M3(op, Box::new(v)), if vec { VEC } else { NUM })
            }
            "length" | "len" | "normalize" | "dot" | "distance" | "dist" | "cross" => {
                let (op, k, u) = match f {
                    "length" | "len" => (Vf::Length, 1, "length(v)"),
                    "normalize" => (Vf::Normalize, 1, "normalize(v)"),
                    "dot" => (Vf::Dot, 2, "dot(a, b)"),
                    "cross" => (Vf::Cross, 2, "cross(a, b)"),
                    _ => (Vf::Distance, 2, "distance(a, b)"),
                };
                let v = self.plain(f, args, k..=k, u)?;
                if k == 1 && matches!(self.tys[self.find(v[0].t)], Ty::List(_)) {
                    return nn(K::Count(Box::new(v.into_iter().next().unwrap())), NUM);
                }
                let mut o = vec![];
                for x in v {
                    o.push(self.fit(x, VEC, &format!("{f}'s argument"))?);
                }
                nn(
                    K::Vf(op, o),
                    if matches!(op, Vf::Normalize | Vf::Cross) {
                        VEC
                    } else {
                        NUM
                    },
                )
            }
            "vec3" | "vec" | "rgb" => {
                let v = self.plain(f, args, 1..=3, "vec3(x, y, z)")?;
                if v.len() == 1 {
                    return self.fit(v.into_iter().next().unwrap(), VEC, "vec3");
                }
                let mut o = vec![];
                for x in v {
                    o.push(self.num(x, "a part of vec3")?);
                }
                if o.len() == 2 {
                    o.push(N {
                        k: K::Num(0.0),
                        t: NUM,
                        at,
                    });
                }
                nn(K::Vec(o), VEC)
            }
            "noise" | "white" | "curl" | "fbm" => {
                let k = if f == "fbm" { 2 } else { 1 };
                let v = self.plain(
                    f,
                    args,
                    1..=k,
                    if k == 2 {
                        "fbm(p, octaves)"
                    } else {
                        "noise(p)"
                    },
                )?;
                let mut it = v.into_iter();
                let p = it.next().expect("checked");
                let mut o = vec![self.fit(p, VEC, "the point")?];
                if k == 2 {
                    let n = it.next().unwrap_or(N {
                        k: K::Num(3.0),
                        t: NUM,
                        at,
                    });
                    o.push(self.num(n, "octaves")?);
                }
                let (h, t) = match f {
                    "noise" => (Host::Noise, NUM),
                    "white" => (Host::White, NUM),
                    "fbm" => (Host::Fbm, NUM),
                    _ => (Host::Curl, VEC),
                };
                nn(K::Host(h, o), t)
            }
            "rand" => {
                let v = self.plain(f, args, 0..=2, "rand() is 0..1, rand(a, b) between a and b")?;
                let r = N {
                    k: K::Rand,
                    t: NUM,
                    at,
                };
                let mut it = v.into_iter();
                let (lo, hi) = match (it.next(), it.next()) {
                    (None, _) => return Ok(r),
                    (Some(a), None) => (
                        N {
                            k: K::Num(0.0),
                            t: NUM,
                            at,
                        },
                        a,
                    ),
                    (Some(a), Some(b)) => (a, b),
                };
                let vec = self.numeric(&lo, "rand")? | self.numeric(&hi, "rand")?;
                // one random number per part of a vector
                let r = if vec {
                    N {
                        k: K::Vec(vec![r.clone(), r.clone(), r]),
                        t: VEC,
                        at,
                    }
                } else {
                    r
                };
                nn(
                    K::M3(M3::Mix, Box::new([lo, hi, r])),
                    if vec { VEC } else { NUM },
                )
            }
            "seed" => {
                let v = self.plain(f, args, 1..=1, "seed(7)")?;
                let x = self.num(v.into_iter().next().unwrap(), "a seed")?;
                nn(K::Seed(Box::new(x)), VOID)
            }
            "count" => {
                let v = self.plain(f, args, 1..=1, "count(list)")?;
                self.elem(&v[0], f)?;
                nn(K::Count(Box::new(v.into_iter().next().unwrap())), NUM)
            }
            // push(Clay, at=.., r=.., by=..): not a list
            "push" if self.is_thing(args) => self.emit(f, args, at),
            "push" | "add" | "append" => {
                let v = self.plain(f, args, 2..=64, "xs.push(x)")?;
                let el = self.elem(&v[0], "push")?;
                if v.len() > 2 {
                    return err(
                        self.at(at),
                        "push takes one item",
                        "xs.push(a); xs.push(b), or xs.push([x, y, z])",
                    );
                }
                let mut it = v.into_iter();
                let (l, x) = (it.next().unwrap(), it.next().unwrap());
                let x = self.fit(x, el, "an item of this list")?;
                nn(K::Push(Box::new(l), Box::new(x)), VOID)
            }
            "pop" => {
                let v = self.plain(f, args, 1..=1, "xs.pop()")?;
                let el = self.elem(&v[0], f)?;
                nn(K::Pop(Box::new(v.into_iter().next().unwrap())), el)
            }
            // cut(Wall, Door): not a list
            "cut" if self.is_thing(args) => self.emit(f, args, at),
            "cut" => {
                let v = self.plain(f, args, 2..=2, "xs.cut(n) keeps the first n")?;
                self.elem(&v[0], f)?;
                let mut it = v.into_iter();
                let (l, x) = (it.next().unwrap(), it.next().unwrap());
                let x = self.num(x, "the count")?;
                nn(K::Cut(Box::new(l), Box::new(x)), VOID)
            }
            "list" => {
                let v: Vec<Ex> = args.iter().map(|a| a.v.clone()).collect();
                self.list(&v, at, true)
            }
            "str" => {
                let v = self.plain(f, args, 1..=1, "str(x)")?;
                self.text(v.into_iter().next().unwrap())
            }
            _ => {
                if let Some(d) = self.def(f) {
                    return self.user(d, args, at);
                }
                if self.env.statement(f) {
                    return self.emit(f, args, at);
                }
                let mut names: Vec<String> = self.defs.iter().map(|d| d.name.clone()).collect();
                names.extend(
                    BUILTINS
                        .split([' ', '('])
                        .filter(|w| w.len() > 2 && !w.ends_with([',', ')']))
                        .map(str::to_string),
                );
                names.extend(self.env.names());
                let hint = match (
                    COMMON.iter().find(|c| c.0 == f),
                    near(f, names.iter().map(String::as_str)),
                ) {
                    (Some(c), _) => c.1.to_string(),
                    (None, Some(s)) => format!("did you mean {s}(...)?"),
                    _ => format!("functions: {BUILTINS}; or define fn {f}(...) {{ ... }}"),
                };
                err(self.at(at), format!("unknown function '{f}'"), hint)
            }
        }
    }
    /// The first argument is an object: a name of the scene, or what a call gave back.
    fn is_thing(&mut self, args: &[Arg]) -> bool {
        match args.first().map(|a| &a.v.e) {
            Some(E::Name(n)) => match self.look(n) {
                Some(v) => {
                    let t = self.find(self.vt(v));
                    matches!(self.tys[t], Ty::Thing | Ty::Str)
                }
                None => self.def(n).is_none(),
            },
            Some(E::Str(..)) => true,
            // a block's own function goes before the call of that name
            Some(E::Call(f, ..)) => self.def(f).is_none() && self.env.statement(f),
            _ => false,
        }
    }
    /// `obj(...)`, `box(...)`, `light(...)`: a statement.
    fn emit(&mut self, kw: &str, args: &[Arg], at: usize) -> R<N> {
        let mut sa: Vec<SiteArg> = vec![];
        let mut xs = vec![];
        for a in args {
            let (key, want) = match &a.name {
                None => (None, Want::Text),
                Some(k) => match self.env.key(kw, k) {
                    Ok((k, w)) => (Some(k), w),
                    Err((m, h)) => return err(self.at(a.at), m, h),
                },
            };
            if let Some(k) = key
                .as_ref()
                .filter(|k| sa.iter().any(|s| s.key.as_ref() == Some(k)))
            {
                return err(self.at(a.at), format!("second {k}="), "give each key once");
            }
            let x = self.arg(&a.v, want, key.as_deref())?;
            let shape = self.shape(x.t);
            if matches!(shape, Shape::Void | Shape::Fn(_)) {
                return err(
                    self.at(a.at),
                    format!("{} is no value", say(&shape)),
                    "a number, vector, text, list or thing",
                );
            }
            sa.push(SiteArg {
                key,
                at: self.at(a.v.at),
                shape,
                pair: matches!(&a.v.e, E::List(v) if v.len() == 2),
            });
            xs.push(x);
        }
        self.sites.push(Site {
            kw: kw.into(),
            at: self.at(at),
            args: sa,
        });
        Ok(N {
            k: K::Emit(self.sites.len() - 1, xs),
            t: THING,
            at,
        })
    }
    fn arg(&mut self, e: &Ex, want: Want, key: Option<&str>) -> R<N> {
        // a bare word that is no variable is a name of the scene or a word of the statement
        if let E::Name(n) = &e.e {
            let var = self.look(n).is_some();
            if !var && matches!(want, Want::Text | Want::Any) && self.def(n).is_none() {
                return Ok(N {
                    k: K::Str(n.clone()),
                    t: STR,
                    at: e.at,
                });
            }
        }
        // names to choose from: mat=(i % 2 == 0 ? Red : Blue)
        if let (E::Cond(q, a, b), Want::Text) = (&e.e, want) {
            let word = |s: &mut Self, x: &Ex| match &x.e {
                E::Name(n) => s.look(n).is_none() && s.def(n).is_none(),
                E::Cond(..) => true,
                _ => false,
            };
            if word(self, a) || word(self, b) {
                let q = self.ex(q)?;
                let q = self.num(q, "a condition")?;
                let (a, b) = (self.arg(a, want, key)?, self.arg(b, want, key)?);
                let (a, b) = (self.text(a)?, self.text(b)?);
                return Ok(N {
                    k: K::Cond(Box::new(q), Box::new(a), Box::new(b)),
                    t: STR,
                    at: e.at,
                });
            }
        }
        // names in a list: mat=[Red, Blue]
        if let (E::List(v), Want::Text) = (&e.e, want) {
            let mut xs = vec![];
            for x in v {
                let x = self.arg(x, want, key)?;
                xs.push(if self.tys[self.find(x.t)] == Ty::Thing {
                    self.text(x)?
                } else {
                    x
                });
            }
            if xs.iter().all(|x| x.t == STR) {
                let t = self.ty(Ty::List(STR));
                return Ok(N {
                    k: K::List(xs),
                    t,
                    at: e.at,
                });
            }
        }
        let x = self.ex(e)?;
        let k = key.unwrap_or("this");
        match want {
            Want::Num => match self.tys[self.find(x.t)] {
                Ty::Str => Ok(x),
                _ => self.num(x, &format!("{k}=")),
            },
            Want::Vec => match self.tys[self.find(x.t)] {
                Ty::Str | Ty::List(_) => Ok(x),
                _ => self.fit(x, VEC, &format!("{k}=")),
            },
            _ => Ok(x),
        }
    }
    fn user(&mut self, d: usize, args: &[Arg], at: usize) -> R<N> {
        let (name, params, lib) = {
            let d = &self.defs[d];
            (d.name.clone(), d.params.clone(), d.lib)
        };
        let usage = || {
            let p: Vec<String> = params
                .iter()
                .map(|p| {
                    if p.1.is_some() {
                        format!("{}=..", p.0)
                    } else {
                        p.0.clone()
                    }
                })
                .collect();
            format!("{name}({})", p.join(", "))
        };
        let mut got: Vec<Option<N>> = params.iter().map(|_| None).collect();
        let mut pos = 0;
        for a in args {
            let i = match &a.name {
                Some(n) => match params.iter().position(|p| p.0 == *n) {
                    Some(i) => i,
                    None => {
                        return err(self.at(a.at), format!("{name} has no value '{n}'"), usage())
                    }
                },
                None => {
                    pos += 1;
                    pos - 1
                }
            };
            if i >= params.len() {
                return err(
                    self.at(a.at),
                    format!(
                        "{name} takes {} value{}, got more",
                        params.len(),
                        if params.len() == 1 { "" } else { "s" }
                    ),
                    usage(),
                );
            }
            if got[i].is_some() {
                return err(
                    self.at(a.at),
                    format!("'{}' is given twice", params[i].0),
                    usage(),
                );
            }
            got[i] = Some(self.ex(&a.v)?);
        }
        let mut xs = vec![];
        for (i, g) in got.into_iter().enumerate() {
            let x = match (g, &params[i].1) {
                (Some(x), _) => x,
                (None, Some(d)) => {
                    // a default is written in the function: report the call for the library
                    if lib {
                        let f = self.sc.last().unwrap().fixed;
                        self.sc.last_mut().unwrap().fixed = Some(f.unwrap_or(at));
                        let r = self.ex(d);
                        self.sc.last_mut().unwrap().fixed = f;
                        r?
                    } else {
                        self.ex(d)?
                    }
                }
                (None, None) => {
                    return err(
                        self.at(at),
                        format!("{name} needs '{}'", params[i].0),
                        usage(),
                    )
                }
            };
            if matches!(self.tys[self.find(x.t)], Ty::Void) {
                return err(
                    self.at(x.at),
                    "this gives nothing back",
                    "add return to the function",
                );
            }
            // library functions name the vector arguments they mean; a number there spreads
            xs.push(x);
        }
        let key: Vec<Shape> = xs.iter().map(|x| self.shape(x.t)).collect();
        let open = xs.iter().any(|x| self.is_open(x.t));
        if let Some((_, _, f)) = self
            .insts
            .iter()
            .find(|(k, s, _)| *k == d && *s == key && !open)
        {
            let f = *f;
            let t = self.rets[f];
            return Ok(N {
                k: K::Call(f, xs),
                t,
                at,
            });
        }
        // recursion through a list whose items are not known yet
        if open {
            if let Some((_, _, f)) = self
                .insts
                .iter()
                .find(|(k, _, f)| *k == d && self.open.contains(f))
            {
                let f = *f;
                let ps: Vec<T> = (0..xs.len()).map(|i| self.vars[f][i].t).collect();
                if ps.iter().zip(&xs).all(|(p, x)| {
                    self.find(*p) == self.find(x.t) || self.shape(*p) == self.shape(x.t)
                }) {
                    for (p, x) in ps.iter().zip(&xs) {
                        self.unify(*p, x.t);
                    }
                    let t = self.rets[f];
                    return Ok(N {
                        k: K::Call(f, xs),
                        t,
                        at,
                    });
                }
            }
        }
        if self.funcs.len() > 2000 || self.open.len() > 60 {
            return err(
                self.at(at),
                format!("{name} is used with too many different types"),
                "call it with the same kinds of values",
            );
        }
        let f = self.funcs.len();
        self.funcs.push(None);
        self.vars.push(vec![]);
        let ret = self.ty(Ty::Open);
        self.rets.push(ret);
        self.insts.push((d, key, f));
        self.open.push(f);
        let fixed = if lib { Some(self.at(at)) } else { None };
        self.sc.push(Scope {
            names: HashMap::new(),
            func: f,
            loops: 0,
            fixed,
        });
        let mut ps = vec![];
        for (p, x) in params.iter().zip(&xs) {
            let v = self.var(&p.0, x.t);
            self.sc.last_mut().unwrap().names.insert(p.0.clone(), v);
            ps.push(v);
        }
        let body = std::mem::take(&mut self.defs[d].body);
        let r = self.block(&body);
        self.defs[d].body = body;
        let b = r?;
        self.sc.pop();
        self.open.pop();
        if self.tys[self.find(ret)] == Ty::Open {
            let r = self.find(ret);
            // a function that only ever calls itself gives a number, so it can be run and stopped
            self.tys[r] = if self.gives.contains(&f) {
                Ty::Num
            } else {
                Ty::Void
            };
        }
        // the key was made while an item type was open: file it under what it became
        if open {
            let key = ps.iter().map(|v| self.shape(self.vt(*v))).collect();
            if let Some(i) = self.insts.iter_mut().find(|i| i.2 == f) {
                i.1 = key;
            }
        }
        self.funcs[f] = Some(Func {
            name,
            params: ps,
            vars: vec![],
            ret,
            body: b,
            lib,
        });
        Ok(N {
            k: K::Call(f, xs),
            t: ret,
            at,
        })
    }

    // ---------------------------------------------------------------- statements

    fn block(&mut self, b: &[St]) -> R<Vec<C>> {
        let mut out = vec![];
        for s in b {
            self.st(s, &mut out)?;
        }
        Ok(out)
    }
    fn body(&mut self, b: &[St]) -> R<Vec<C>> {
        self.sc.last_mut().unwrap().loops += 1;
        let r = self.block(b);
        self.sc.last_mut().unwrap().loops -= 1;
        r
    }
    /// Loop variables live in their loop: a scope of its own inside the function.
    fn with(&mut self, names: Vec<(String, V)>, b: &[St]) -> R<Vec<C>> {
        let mut old = vec![];
        for (n, v) in names {
            let m = &mut self.sc.last_mut().unwrap().names;
            old.push((n.clone(), m.insert(n, v)));
        }
        let r = self.body(b);
        for (n, o) in old {
            let m = &mut self.sc.last_mut().unwrap().names;
            match o {
                Some(v) => m.insert(n, v),
                None => m.remove(&n),
            };
        }
        r
    }
    fn st(&mut self, s: &St, out: &mut Vec<C>) -> R<()> {
        let at = s.at;
        out.push(match &s.s {
            S::Do(e) => C::Do(self.ex(e)?),
            S::Set(t, op, v) => {
                let c = self.set(t, *op, v)?;
                out.push(c);
                return Ok(());
            }
            S::State(n, v) => {
                if !self.env.frames() || self.sc.last().unwrap().func != 0 {
                    return err(
                        self.at(at),
                        "state is for the top level of sim code",
                        "code X sim { state speed = 0; speed += dt }",
                    );
                }
                let v = self.ex(v)?;
                let t = v.t;
                let i = self.var(n, t);
                self.vars[0][i & 0xffff].global = true;
                self.sc[0].names.insert(n.clone(), i);
                C::State(i, v)
            }
            S::If(c, a, b) => {
                let c = self.ex(c)?;
                let c = self.num(c, "a condition")?;
                C::If(c, self.block(a)?, self.block(b)?)
            }
            S::While(c, b) => {
                let c = self.ex(c)?;
                let c = self.num(c, "a condition")?;
                C::While(c, self.body(b)?)
            }
            S::For(i, x, it, b) => {
                if let E::Range(a, z, incl, step) = &it.e {
                    if i.is_some() {
                        return err(
                            self.at(at),
                            "a range gives one variable",
                            "for i in 0..10 { ... }",
                        );
                    }
                    let g = |c: &mut Self, e: &Ex| {
                        let n = c.ex(e)?;
                        c.num(n, "a range end")
                    };
                    let (a, z) = (g(self, a)?, g(self, z)?);
                    let st = match step {
                        Some(s) => g(self, s)?,
                        None => N {
                            k: K::Num(1.0),
                            t: NUM,
                            at,
                        },
                    };
                    let v = self.var(x, NUM);
                    let b = self.with(vec![(x.clone(), v)], b)?;
                    C::Range(v, a, z, st, *incl, b)
                } else {
                    let l = match &it.e {
                        E::List(v) => self.list(v, it.at, true)?,
                        _ => self.ex(it)?,
                    };
                    // `for i in 5` counts
                    if self.tys[self.find(l.t)] == Ty::Num {
                        let v = self.var(x, NUM);
                        let z = |v| N {
                            k: K::Num(v),
                            t: NUM,
                            at,
                        };
                        let b = self.with(vec![(x.clone(), v)], b)?;
                        out.push(C::Range(v, z(0.0), l, z(1.0), false, b));
                        return Ok(());
                    }
                    let el = self.elem(&l, "for")?;
                    let iv = self.var(i.as_deref().unwrap_or("_"), NUM);
                    let v = self.var(x, el);
                    let mut names = vec![(x.clone(), v)];
                    if let Some(i) = i {
                        names.push((i.clone(), iv));
                    }
                    let never = self.tys[self.find(el)] == Ty::Never;
                    C::Each(iv, v, l, if never { vec![] } else { self.with(names, b)? })
                }
            }
            S::Break | S::Continue => {
                if self.sc.last().unwrap().loops == 0 {
                    return err(
                        self.at(at),
                        "break and continue belong in a loop",
                        "return leaves a function",
                    );
                }
                if s.s == S::Break {
                    C::Break
                } else {
                    C::Continue
                }
            }
            S::Return(v) => {
                let f = self.sc.last().unwrap().func;
                let v = match v {
                    None => None,
                    Some(_) if f == 0 => {
                        return err(
                            self.at(at),
                            "the top level gives nothing back",
                            "return without a value stops here",
                        )
                    }
                    Some(v) => {
                        self.gives.insert(f);
                        let v = self.ex(v)?;
                        Some(self.fit(v, self.rets[f], "the function's result")?)
                    }
                };
                C::Return(v)
            }
            S::Fn(n, ..) => {
                return err(
                    self.at(at),
                    format!("fn {n} is inside another block"),
                    "define functions at the top level",
                )
            }
        });
        Ok(())
    }
    fn set(&mut self, t: &Ex, op: Option<Bin>, v: &Ex) -> R<C> {
        let m = op.map(|o| match o {
            Bin::Add => M2::Add,
            Bin::Sub => M2::Sub,
            Bin::Mul => M2::Mul,
            Bin::Div => M2::Div,
            _ => M2::Mod,
        });
        let nv = self.ex(v)?;
        if self.tys[self.find(nv.t)] == Ty::Void {
            return err(
                self.at(nv.at),
                "this gives nothing back",
                "add return to the function",
            );
        }
        if let E::Name(n) = &t.e {
            let own = self.look(n);
            let cur = self.sc.last().unwrap().func;
            // `x = 1` in a function makes its own x; `x += 1` or `x = x + 1` changes the one of the top level
            let own = own.filter(|v_| v_ >> 16 == cur || op.is_some() || mentions(v, n));
            let i = match own {
                Some(i) => i,
                None => match self.outside(n, t.at, true)? {
                    Some(N { k: K::Var(i), .. }) => {
                        if op.is_some() {
                            self.outside(n, t.at, false)?;
                        }
                        i
                    }
                    _ if op.is_some() => return self.unknown(n, t.at),
                    _ => {
                        let i = self.var(n, nv.t);
                        self.sc.last_mut().unwrap().names.insert(n.clone(), i);
                        i
                    }
                },
            };
            return self.finish(L::Var(i), self.vt(i), vec![], m, nv, n);
        }
        let (l, lt, sw) = self.place(t, op.is_some())?;
        self.finish(l, lt, sw, m, nv, "it")
    }
    fn finish(&mut self, l: L, lt: T, sw: Vec<u8>, m: Option<M2>, v: N, n: &str) -> R<C> {
        let vec = self.tys[self.find(lt)] == Ty::Vec;
        // text += adds text
        if m == Some(M2::Add) && self.tys[self.find(lt)] == Ty::Str {
            let at = v.at;
            let v = self.text(v)?;
            let old = match &l {
                L::Var(i) => N {
                    k: K::Var(*i),
                    t: STR,
                    at,
                },
                L::Field(r, i) => N {
                    k: K::Field(Box::new(r.clone()), *i),
                    t: STR,
                    at,
                },
                L::Index(a, i) => N {
                    k: K::Index(Box::new(a.clone()), Box::new(i.clone())),
                    t: STR,
                    at,
                },
            };
            return Ok(C::Set(
                l,
                vec![],
                None,
                N {
                    k: K::Concat(Box::new(old), Box::new(v)),
                    t: STR,
                    at,
                },
            ));
        }
        if m.is_some() && !matches!(self.tys[self.find(lt)], Ty::Num | Ty::Vec) {
            let s = self.say(lt);
            return err(
                self.at(v.at),
                format!("this operator does not take {s}"),
                "xs.push(x) adds to a list",
            );
        }
        let t = if sw.len() == 1 { NUM } else { lt };
        let what = if sw.len() == 1 {
            "a part of a vector".to_string()
        } else {
            format!("'{n}'")
        };
        let number_first = !vec
            && sw.is_empty()
            && self.tys[self.find(lt)] == Ty::Num
            && self.tys[self.find(v.t)] == Ty::Vec;
        let v = self.fit(v, t, &what).map_err(|mut e| {
            if number_first {
                e.hint = format!("start it as a vector: {n} = vec3(0), or use .x");
            }
            e
        })?;
        Ok(C::Set(l, sw, m, v))
    }
    /// `a.b`, `a[i]`, `v.x` as a place: the place, its type, and the components set.
    fn place(&mut self, t: &Ex, read: bool) -> R<(L, T, Vec<u8>)> {
        match &t.e {
            E::Name(n) => {
                if let Some(i) = self.look(n) {
                    return Ok((L::Var(i), self.vt(i), vec![]));
                }
                self.outside(n, t.at, false)?;
                match self.outside(n, t.at, true)? {
                    Some(N {
                        k: K::Var(i), t, ..
                    }) => Ok((L::Var(i), t, vec![])),
                    _ => self.unknown(n, t.at),
                }
            }
            E::Field(a, f) => {
                if let E::Name(n) = &a.e {
                    if self.look(n).is_none() && self.env.prop(n, f).is_some() {
                        if read {
                            self.field(a, f, t.at, false)?;
                        }
                        let N {
                            k: K::Var(i), t, ..
                        } = self.field(a, f, t.at, true)?
                        else {
                            unreachable!()
                        };
                        return Ok((L::Var(i), t, vec![]));
                    }
                }
                // v.x: a component of a place that holds a vector
                let is_vec = swizzle(f).is_some();
                if is_vec {
                    if let Ok((l, lt, sw)) = self.place(a, true) {
                        if self.tys[self.find(lt)] == Ty::Vec && sw.is_empty() {
                            let ix = swizzle(f).unwrap();
                            if ix.len() > 1 {
                                return err(
                                    self.at(t.at),
                                    "set one part at a time",
                                    "p.x = 1; p.y = 2",
                                );
                            }
                            return Ok((l, lt, ix));
                        }
                    }
                }
                let a = self.ex(a)?;
                let N {
                    k: K::Field(r, i),
                    t: ft,
                    ..
                } = self.part(a, f, t.at)?
                else {
                    return err(
                        self.at(t.at),
                        format!("'.{f}' cannot be set"),
                        "set a variable, a field or an item",
                    );
                };
                Ok((L::Field(*r, i), ft, vec![]))
            }
            E::Index(a, i) => {
                let a = self.ex(a)?;
                let i = self.ex(i)?;
                let i = self.num(i, "an index")?;
                let el = self.elem(&a, "[i] =")?;
                Ok((L::Index(a, i), el, vec![]))
            }
            _ => err(
                self.at(t.at),
                "this cannot be set",
                "a name, a.part or a[i]",
            ),
        }
    }
}

fn mentions(e: &Ex, n: &str) -> bool {
    match &e.e {
        E::Name(x) => x == n,
        E::Num(_) | E::Color(_) => false,
        E::Str(p) => p.iter().any(|p| matches!(p, Part::Ex(e) if mentions(e, n))),
        E::List(v) => v.iter().any(|e| mentions(e, n)),
        E::Rec(v) => v.iter().any(|e| mentions(&e.1, n)),
        E::Call(_, a) => a.iter().any(|a| mentions(&a.v, n)),
        E::Method(o, _, a) => mentions(o, n) || a.iter().any(|a| mentions(&a.v, n)),
        E::Field(a, _) | E::Neg(a) | E::Not(a) => mentions(a, n),
        E::Index(a, b) | E::Bin(_, a, b) => mentions(a, n) || mentions(b, n),
        E::Cond(a, b, c) => mentions(a, n) || mentions(b, n) || mentions(c, n),
        E::Range(a, b, _, c) => {
            mentions(a, n) || mentions(b, n) || c.as_ref().is_some_and(|c| mentions(c, n))
        }
    }
}

fn swizzle(f: &str) -> Option<Vec<u8>> {
    let v: Option<Vec<u8>> = f
        .chars()
        .map(|c| {
            ['x', 'y', 'z', 'r', 'g', 'b']
                .iter()
                .position(|x| *x == c)
                .map(|i| (i % 3) as u8)
        })
        .collect();
    v.filter(|v| (1..=3).contains(&v.len()))
}

pub fn shape(tys: &[Ty], mut t: T) -> Shape {
    while let Ty::Link(u) = tys[t] {
        t = u;
    }
    match &tys[t] {
        Ty::Open | Ty::Void | Ty::Never | Ty::Link(_) => Shape::Void,
        Ty::Num => Shape::Num,
        Ty::Vec => Shape::Vec,
        Ty::Str => Shape::Str,
        Ty::Thing => Shape::Thing,
        Ty::Fn(f) => Shape::Fn(*f),
        Ty::List(e) => Shape::List(Box::new(shape(tys, *e))),
        Ty::Rec(f) => Shape::Rec(f.iter().map(|x| (x.0.clone(), shape(tys, x.1))).collect()),
    }
}

/// Type `code` after the library `lib`, with `params` set as top-level variables.
///
/// `xs = []` gets its type from the first `push`. Code that uses its elements above that line (`for x in xs { x - 1 }`
/// in the loop that fills it) is typed again with numbers, then with vectors in that list, and at last as a list that stays empty.
pub fn check(env: &dyn Env, lib: &[St], code: &[St], params: &[(String, Ex)]) -> R<Prog> {
    let mut left = 32;
    let r = retry(env, (lib, code, params), &mut vec![], &mut left);
    r.map_err(|e| match e.msg.contains("nothing") {
        true => CodeError::new(e.at, e.msg, "the list is still empty here: xs.push(..) above this line, or start with one: xs = [[0, 0, 0]]"),
        false => e,
    })
}

type Src<'a> = (&'a [St], &'a [St], &'a [(String, Ex)]);

fn retry(env: &dyn Env, src: Src, guess: &mut Vec<(usize, T)>, left: &mut usize) -> R<Prog> {
    let stuck = std::cell::Cell::new(None);
    let mut e = match typed(env, src, guess, &stuck) {
        Ok(p) => return Ok(p),
        Err(e) => e,
    };
    let Some(at) = stuck.get() else {
        return Err(e);
    };
    for t in [NUM, VEC] {
        if *left == 0 {
            break;
        }
        *left -= 1;
        guess.push((at, t));
        let r = retry(env, src, guess, left);
        guess.pop();
        match r {
            Ok(p) => return Ok(p),
            // the attempt that came furthest tells most
            Err(x) if x.at > e.at => e = x,
            Err(_) => {}
        }
    }
    // `rows([])`, and `row.width` or `row[1]` in there: whatever a row is, there is none
    if *left > 0 {
        *left -= 1;
        guess.push((at, NEVER));
        let r = retry(env, src, guess, left);
        guess.pop();
        if r.is_ok() {
            return r;
        }
    }
    Err(e)
}

fn typed(
    env: &dyn Env,
    (lib, code, params): Src,
    guess: &[(usize, T)],
    stuck: &std::cell::Cell<Option<usize>>,
) -> R<Prog> {
    let mut c = Ck::new(env, guess, stuck);
    let mut top = vec![];
    for (src, is_lib) in [(lib, true), (code, false)] {
        for s in src {
            if let S::Fn(n, p, b) = &s.s {
                if !is_lib && c.defs.iter().any(|d| d.name == *n && !d.lib) {
                    return err(s.at, format!("second function '{n}'"), "names differ");
                }
                if !is_lib && env.statement(n) && !crate::make::may_be_own(n) {
                    return err(
                        s.at,
                        format!("'{n}' is already a Kiln function"),
                        format!("call it my_{n}"),
                    );
                }
                c.defs.push(FnDef {
                    name: n.clone(),
                    params: p.clone(),
                    body: b.clone(),
                    lib: is_lib,
                });
            } else if !is_lib {
                top.push(s.clone());
            }
        }
    }
    c.funcs.push(None);
    c.vars.push(vec![]);
    c.rets.push(VOID);
    c.sc.push(Scope {
        names: HashMap::new(),
        func: 0,
        loops: 0,
        fixed: None,
    });
    let mut body = vec![];
    // a mistake in a parameter is reported where the block starts; the caller checks them first
    for (n, x) in params {
        let v = match &x.e {
            E::Name(w) => N {
                k: K::Str(w.clone()),
                t: STR,
                at: 0,
            },
            _ => c.ex(x)?,
        };
        let i = c.var(n, v.t);
        c.sc[0].names.insert(n.clone(), i);
        if n == "seed" {
            if let K::Num(_) = v.k {
                body.push(C::Do(N {
                    k: K::Seed(Box::new(v.clone())),
                    t: VOID,
                    at: 0,
                }));
            }
        }
        body.push(C::Set(L::Var(i), vec![], None, v));
    }
    body.extend(c.block(&top)?);
    c.funcs[0] = Some(Func {
        name: "the code".into(),
        params: vec![],
        vars: vec![],
        ret: VOID,
        body,
        lib: false,
    });
    let vars = std::mem::take(&mut c.vars);
    let funcs = c
        .funcs
        .into_iter()
        .zip(vars)
        .map(|(f, vars)| Func {
            vars,
            ..f.expect("typed")
        })
        .collect();
    Ok(Prog {
        funcs,
        sites: c.sites,
        slots: c.slots,
        tys: c.tys,
    })
}

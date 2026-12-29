//! Typed tree to WebAssembly. A number is an `f64`, a vector three of them, everything else a pointer (`i32`) into a
//! memory that only grows: a run ends before garbage matters.
use crate::check::*;
use std::collections::{HashMap, HashSet};
use wasm_encoder::*;
use Instruction as I;
use ValType::{F64, I32};

/// Why a run stopped, in the exported global `err`.
pub const E_INDEX: i32 = 1;
pub const E_MEMORY: i32 = 2;
pub const E_NORET: i32 = 3;
pub const E_UNSET: i32 = 4;
pub const E_EMPTY: i32 = 5;
pub const E_STEP: i32 = 6;

/// Vertex columns of `verts` code: name, numbers per vertex in memory.
pub const ATTRS: [(&str, u32); 4] = [("pos", 3), ("normal", 3), ("uv", 2), ("color", 3)];

pub struct Wasm {
    pub bytes: Vec<u8>,
    /// Per function: (offset in the function, position in the text), and whether it is the library's.
    pub map: Vec<(Vec<(u32, u32)>, bool)>,
    /// Imported functions come first in the index space.
    pub imports: u32,
    pub uses_rand: bool,
}

const IMPORTS: &[(&str, &[ValType], &[ValType])] = &[
    ("emit", &[I32, I32], &[I32]),
    ("str_num", &[F64], &[I32]),
    ("str_vec", &[F64, F64, F64], &[I32]),
    ("str_thing", &[I32], &[I32]),
    ("concat", &[I32, I32], &[I32]),
    ("str_eq", &[I32, I32], &[I32]),
    ("tan", &[F64], &[F64]),
    ("asin", &[F64], &[F64]),
    ("acos", &[F64], &[F64]),
    ("atan", &[F64], &[F64]),
    ("exp", &[F64], &[F64]),
    ("log", &[F64], &[F64]),
    ("atan2", &[F64, F64], &[F64]),
    ("pow", &[F64, F64], &[F64]),
    ("noise", &[F64, F64, F64], &[F64]),
    ("white", &[F64, F64, F64], &[F64]),
    ("fbm", &[F64, F64, F64, F64], &[F64]),
    ("curl", &[F64, F64, F64], &[F64, F64, F64]),
];
/// Helper functions after the imports.
const ALLOC: u32 = 0;
const GROW: u32 = 1;
const SIN: u32 = 2;
const COS: u32 = 3;
const RAND: u32 = 4;
const HELPERS: u32 = 5;
/// Globals: heap top, error, its two numbers, random state, started, then slots and shared variables.
const G_HEAP: u32 = 0;
const G_ERR: u32 = 1;
const G_A: u32 = 2;
const G_B: u32 = 3;
const G_RAND: u32 = 4;
const G_STARTED: u32 = 5;
const G_FIRST: u32 = 6;
/// Arguments of a statement call are handed over here.
const SCRATCH: u32 = 16;

fn imp(n: &str) -> u32 {
    IMPORTS.iter().position(|i| i.0 == n).expect("import") as u32
}
fn helper(k: u32) -> u32 {
    IMPORTS.len() as u32 + k
}

fn vals(s: &Shape) -> Vec<ValType> {
    match s {
        Shape::Num => vec![F64],
        Shape::Vec => vec![F64; 3],
        Shape::Void | Shape::Fn(_) => vec![],
        _ => vec![I32],
    }
}
/// Bytes of a value in memory.
pub fn size(s: &Shape) -> u32 {
    match s {
        Shape::Vec => 24,
        Shape::Void | Shape::Fn(_) => 0,
        _ => 8,
    }
}

#[derive(Clone, Copy)]
enum Loc {
    Local(u32),
    Global(u32),
}

struct G<'a> {
    p: &'a Prog,
    strs: &'a mut Strs,
    loc: &'a HashMap<V, Loc>,
    ins: Vec<(I<'static>, u32)>,
    locals: Vec<ValType>,
    params: u32,
    at: u32,
    /// Open blocks, and per loop the depths `break` and `continue` leave to.
    depth: u32,
    loops: Vec<(u32, u32)>,
    ret: Shape,
    /// The top level of verts code: `return` goes to the next vertex.
    top_exit: Option<u32>,
}

/// Text constants.
#[derive(Default)]
struct Strs {
    base: u32,
    data: Vec<u8>,
    at: HashMap<String, u32>,
}
impl Strs {
    fn get(&mut self, s: &str) -> u32 {
        if let Some(a) = self.at.get(s) {
            return *a;
        }
        while !self.data.len().is_multiple_of(8) {
            self.data.push(0);
        }
        let a = self.base + self.data.len() as u32;
        self.data.extend((s.len() as u32).to_le_bytes());
        self.data.extend(s.as_bytes());
        self.at.insert(s.into(), a);
        a
    }
    /// The numbers of a list.
    fn table(&mut self, b: &[u8]) -> u32 {
        while !self.data.len().is_multiple_of(8) {
            self.data.push(0);
        }
        let a = self.base + self.data.len() as u32;
        self.data.extend(b);
        a
    }
}

/// The bytes of a list that is written out in plain numbers, or in vectors of them. Few of them are as good as code.
fn table(v: &[N], s: &Shape) -> Option<Vec<u8>> {
    if v.len() < 16 {
        return None;
    }
    let num = |n: &N| match &n.k {
        K::Num(x) => Some(*x),
        K::M1(M1::Neg, a) => match a.k {
            K::Num(x) => Some(-x),
            _ => None,
        },
        _ => None,
    };
    let mut out = Vec::with_capacity(v.len() * size(s) as usize);
    for n in v {
        match (s, &n.k) {
            (Shape::Num, _) => out.extend(num(n)?.to_le_bytes()),
            (Shape::Vec, K::Vec(c)) if c.len() == 3 => {
                for c in c {
                    out.extend(num(c)?.to_le_bytes());
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

fn mem(o: u32, align: u32) -> MemArg {
    MemArg {
        offset: o as u64,
        align,
        target: MemArgTarget::Memory(0),
        ordering: None,
    }
}

impl G<'_> {
    fn i(&mut self, i: I<'static>) {
        self.ins.push((i, self.at));
    }
    fn f(&mut self, v: f64) {
        self.i(I::F64Const(v.into()));
    }
    fn n(&mut self, v: i32) {
        self.i(I::I32Const(v));
    }
    fn local(&mut self, t: ValType) -> u32 {
        self.locals.push(t);
        self.params + self.locals.len() as u32 - 1
    }
    fn get(&mut self, l: u32) {
        self.i(I::LocalGet(l));
    }
    fn set(&mut self, l: u32) {
        self.i(I::LocalSet(l));
    }
    fn call(&mut self, f: u32) {
        self.i(I::Call(f));
    }
    fn open(&mut self, i: I<'static>) {
        self.i(i);
        self.depth += 1;
    }
    fn end(&mut self) {
        self.i(I::End);
        self.depth -= 1;
    }
    fn shape(&self, t: T) -> Shape {
        shape(&self.p.tys, t)
    }
    /// Stop with an error.
    fn fail(&mut self, code: i32) {
        self.n(code);
        self.i(I::GlobalSet(G_ERR));
        self.i(I::Unreachable);
    }
    /// Pop the values of `s` into new locals.
    fn save(&mut self, s: &Shape) -> Vec<u32> {
        let v: Vec<u32> = vals(s).into_iter().map(|t| self.local(t)).collect();
        for l in v.iter().rev() {
            self.set(*l);
        }
        v
    }
    /// Evaluate into locals; plain variables are used where they are.
    fn tmp(&mut self, n: &N) -> Vec<u32> {
        let s = self.shape(n.t);
        self.ex(n);
        self.save(&s)
    }
    fn var_get(&mut self, v: V) {
        let s = self.vshape(v);
        for k in 0..vals(&s).len() as u32 {
            match self.loc[&v] {
                Loc::Local(l) => self.i(I::LocalGet(l + k)),
                Loc::Global(g) => self.i(I::GlobalGet(g + k)),
            }
        }
    }
    fn var_set(&mut self, v: V, k: u32) {
        match self.loc[&v] {
            Loc::Local(l) => self.i(I::LocalSet(l + k)),
            Loc::Global(g) => self.i(I::GlobalSet(g + k)),
        }
    }
    fn vshape(&self, v: V) -> Shape {
        self.shape(self.p.funcs[v >> 16].vars[v & 0xffff].t)
    }
    fn load(&mut self, addr: u32, s: &Shape, off: u32) {
        match s {
            Shape::Num | Shape::Vec => {
                for k in 0..vals(s).len() as u32 {
                    self.get(addr);
                    self.i(I::F64Load(mem(off + 8 * k, 3)));
                }
            }
            Shape::Void | Shape::Fn(_) => {}
            _ => {
                self.get(addr);
                self.i(I::I32Load(mem(off, 2)));
            }
        }
    }
    fn store(&mut self, addr: u32, off: u32, vs: &[u32], s: &Shape) {
        for (k, v) in vs.iter().enumerate() {
            self.get(addr);
            self.get(*v);
            self.i(if matches!(s, Shape::Num | Shape::Vec) {
                I::F64Store(mem(off + 8 * k as u32, 3))
            } else {
                I::I32Store(mem(off, 2))
            });
        }
    }
    /// A list or record in a local, checked when it may never have been set.
    fn ptr(&mut self, n: &N) -> u32 {
        self.ex(n);
        let l = self.local(I32);
        self.set(l);
        if matches!(n.k, K::Var(_) | K::Field(..) | K::Index(..)) {
            self.get(l);
            self.i(I::I32Eqz);
            self.open(I::If(BlockType::Empty));
            self.fail(E_UNSET);
            self.end();
        }
        l
    }
    /// Address of item `i` of list `l`, checked.
    fn item(&mut self, l: u32, i: &N, s: &Shape) -> u32 {
        self.ex(i);
        self.i(I::I32TruncSatF64S);
        let (k, len, a) = (self.local(I32), self.local(I32), self.local(I32));
        self.set(k);
        self.get(l);
        self.i(I::I32Load(mem(4, 2)));
        self.set(len);
        // xs[-1] is the last one
        self.get(k);
        self.get(len);
        self.get(k);
        self.n(31);
        self.i(I::I32ShrS);
        self.i(I::I32And);
        self.i(I::I32Add);
        self.set(a);
        self.get(a);
        self.get(len);
        self.i(I::I32GeU);
        self.open(I::If(BlockType::Empty));
        self.get(k);
        self.i(I::F64ConvertI32S);
        self.i(I::GlobalSet(G_A));
        self.get(len);
        self.i(I::F64ConvertI32S);
        self.i(I::GlobalSet(G_B));
        self.fail(E_INDEX);
        self.end();
        self.addr(l, a, s);
        self.set(a);
        a
    }
    /// Push `data + k * size`.
    fn addr(&mut self, l: u32, k: u32, s: &Shape) {
        self.get(l);
        self.i(I::I32Load(mem(0, 2)));
        self.get(k);
        self.n(size(s) as i32);
        self.i(I::I32Mul);
        self.i(I::I32Add);
    }

    /// A condition as `i32`.
    fn cond(&mut self, n: &N) {
        match &n.k {
            K::M2(op @ (M2::Lt | M2::Gt | M2::Le | M2::Ge | M2::Eq | M2::Ne), a, b)
                if n.t == NUM =>
            {
                self.ex(a);
                self.ex(b);
                self.cmp(*op);
            }
            K::M1(M1::Not, a) if n.t == NUM => {
                self.cond(a);
                self.i(I::I32Eqz);
            }
            K::And(a, b) => {
                self.cond(a);
                self.open(I::If(BlockType::Result(I32)));
                self.cond(b);
                self.i(I::Else);
                self.n(0);
                self.end();
            }
            K::Or(a, b) => {
                self.cond(a);
                self.open(I::If(BlockType::Result(I32)));
                self.n(1);
                self.i(I::Else);
                self.cond(b);
                self.end();
            }
            K::StrEq(a, b) => {
                self.ex(a);
                self.ex(b);
                self.call(imp("str_eq"));
            }
            _ => {
                self.ex(n);
                self.f(0.0);
                self.i(I::F64Ne);
            }
        }
    }
    fn cmp(&mut self, op: M2) {
        self.i(match op {
            M2::Lt => I::F64Lt,
            M2::Gt => I::F64Gt,
            M2::Le => I::F64Le,
            M2::Ge => I::F64Ge,
            M2::Eq => I::F64Eq,
            _ => I::F64Ne,
        });
    }
    fn m1(&mut self, op: M1) {
        let one = |g: &mut Self, h: &str| g.call(imp(h));
        match op {
            M1::Neg => self.i(I::F64Neg),
            M1::Abs => self.i(I::F64Abs),
            M1::Floor => self.i(I::F64Floor),
            M1::Ceil => self.i(I::F64Ceil),
            M1::Not => {
                self.f(0.0);
                self.i(I::F64Eq);
                self.i(I::F64ConvertI32U);
            }
            M1::Sqrt => {
                self.f(0.0);
                self.i(I::F64Max);
                self.i(I::F64Sqrt);
            }
            M1::Rad => {
                self.f(std::f64::consts::PI / 180.0);
                self.i(I::F64Mul);
            }
            M1::Deg => {
                self.f(180.0 / std::f64::consts::PI);
                self.i(I::F64Mul);
            }
            M1::Fract => {
                let l = self.local(F64);
                self.i(I::LocalTee(l));
                self.get(l);
                self.i(I::F64Floor);
                self.i(I::F64Sub);
            }
            M1::Round => {
                // halves away from zero
                let l = self.local(F64);
                self.i(I::LocalTee(l));
                self.i(I::F64Abs);
                self.f(0.5);
                self.i(I::F64Add);
                self.i(I::F64Floor);
                self.get(l);
                self.i(I::F64Copysign);
            }
            M1::Sign => {
                let l = self.local(F64);
                self.i(I::LocalTee(l));
                self.f(0.0);
                self.i(I::F64Gt);
                self.get(l);
                self.f(0.0);
                self.i(I::F64Lt);
                self.i(I::I32Sub);
                self.i(I::F64ConvertI32S);
            }
            M1::Sin => self.call(helper(SIN)),
            M1::Cos => self.call(helper(COS)),
            M1::Tan => one(self, "tan"),
            M1::Asin => one(self, "asin"),
            M1::Acos => one(self, "acos"),
            M1::Atan => one(self, "atan"),
            M1::Exp => one(self, "exp"),
            M1::Log => one(self, "log"),
        }
    }
    /// `op(a, b)` of two locals.
    fn m2(&mut self, op: M2, a: u32, b: u32, bc: Option<f64>) {
        let bin = |g: &mut Self, i: I<'static>| {
            g.get(a);
            g.get(b);
            g.i(i);
        };
        match op {
            M2::Add => bin(self, I::F64Add),
            M2::Sub => bin(self, I::F64Sub),
            M2::Mul => bin(self, I::F64Mul),
            M2::Div | M2::Mod => {
                let q = |g: &mut Self| {
                    if op == M2::Mod {
                        g.get(a);
                        g.get(b);
                    }
                    bin(g, I::F64Div);
                    if op == M2::Mod {
                        g.i(I::F64Floor);
                        g.i(I::F64Mul);
                        g.i(I::F64Sub);
                    }
                };
                if bc.is_some_and(|c| c != 0.0) {
                    return q(self);
                }
                // x/0 = 0, as in Blender's math node
                self.f(0.0);
                q(self);
                self.get(b);
                self.f(0.0);
                self.i(I::F64Eq);
                self.i(I::Select);
            }
            M2::Pow => match bc {
                Some(2.0) => {
                    self.get(a);
                    self.get(a);
                    self.i(I::F64Mul);
                }
                Some(3.0) => {
                    self.get(a);
                    self.get(a);
                    self.i(I::F64Mul);
                    self.get(a);
                    self.i(I::F64Mul);
                }
                _ => {
                    self.get(a);
                    self.get(b);
                    self.call(imp("pow"));
                }
            },
            M2::Min | M2::Max => {
                self.get(b);
                self.get(a);
                self.get(b);
                self.get(a);
                self.i(if op == M2::Min { I::F64Lt } else { I::F64Gt });
                self.i(I::Select);
            }
            M2::Atan2 => {
                self.get(a);
                self.get(b);
                self.call(imp("atan2"));
            }
            M2::Step => {
                self.get(b);
                self.get(a);
                self.i(I::F64Ge);
                self.i(I::F64ConvertI32U);
            }
            op => {
                self.get(a);
                self.get(b);
                self.cmp(op);
                self.i(I::F64ConvertI32U);
            }
        }
    }

    fn ex(&mut self, n: &N) {
        let old = self.at;
        self.at = n.at as u32;
        self.ex_(n);
        self.at = old;
    }
    fn ex_(&mut self, n: &N) {
        // component k of saved values: numbers spread
        let c = |v: &[u32], k: usize| if v.len() == 1 { v[0] } else { v[k] };
        let width = if n.t == VEC { 3 } else { 1 };
        match &n.k {
            K::Nothing => {}
            K::Num(v) => self.f(*v),
            K::Str(s) => {
                let a = self.strs.get(s);
                self.n(a as i32);
            }
            K::Vec(v) => v.iter().for_each(|x| self.ex(x)),
            K::Splat(a) => {
                let v = self.tmp(a);
                (0..3).for_each(|_| self.get(v[0]));
            }
            K::Var(v) => self.var_get(*v),
            K::M1(op, a) => {
                if width == 1 {
                    self.ex(a);
                    self.m1(*op);
                } else {
                    let v = self.tmp(a);
                    for x in v {
                        self.get(x);
                        self.m1(*op);
                    }
                }
            }
            K::M2(op, a, b) => {
                let (a, bv) = (self.tmp(a), self.tmp(b));
                let bc = if let K::Num(c) = b.k { Some(c) } else { None };
                for k in 0..width {
                    self.m2(*op, c(&a, k), c(&bv, k), bc);
                }
            }
            K::M3(op, v) => {
                let v = [self.tmp(&v[0]), self.tmp(&v[1]), self.tmp(&v[2])];
                for k in 0..width {
                    let (x, y, z) = (c(&v[0], k), c(&v[1], k), c(&v[2], k));
                    match op {
                        M3::Mix => {
                            self.get(x);
                            self.get(y);
                            self.get(x);
                            self.i(I::F64Sub);
                            self.get(z);
                            self.i(I::F64Mul);
                            self.i(I::F64Add);
                        }
                        M3::Clamp => {
                            self.m2(M2::Max, x, y, None);
                            let t = self.local(F64);
                            self.set(t);
                            self.m2(M2::Min, t, z, None);
                        }
                        M3::Smoothstep => {
                            let (w, t) = (self.local(F64), self.local(F64));
                            self.get(y);
                            self.get(x);
                            self.i(I::F64Sub);
                            self.set(w);
                            self.get(z);
                            self.get(x);
                            self.i(I::F64Sub);
                            self.get(w);
                            self.i(I::F64Div);
                            self.f(0.0);
                            self.i(I::F64Max);
                            self.f(1.0);
                            self.i(I::F64Min);
                            // a step when both ends are equal
                            self.m2(M2::Step, y, z, None);
                            self.get(w);
                            self.f(0.0);
                            self.i(I::F64Ne);
                            self.i(I::Select);
                            self.i(I::LocalTee(t));
                            self.get(t);
                            self.i(I::F64Mul);
                            self.f(3.0);
                            self.f(2.0);
                            self.get(t);
                            self.i(I::F64Mul);
                            self.i(I::F64Sub);
                            self.i(I::F64Mul);
                        }
                    }
                }
            }
            K::Vf(op, v) => {
                let v: Vec<Vec<u32>> = v.iter().map(|x| self.tmp(x)).collect();
                let dot = |g: &mut Self, a: &[u32], b: &[u32]| {
                    for k in 0..3 {
                        g.get(a[k]);
                        g.get(b[k]);
                        g.i(I::F64Mul);
                        if k > 0 {
                            g.i(I::F64Add);
                        }
                    }
                };
                match op {
                    Vf::Dot => dot(self, &v[0], &v[1]),
                    Vf::Length => {
                        dot(self, &v[0], &v[0]);
                        self.i(I::F64Sqrt);
                    }
                    Vf::Distance => {
                        let d: Vec<u32> = (0..3).map(|_| self.local(F64)).collect();
                        for (k, l) in d.iter().enumerate() {
                            self.get(v[0][k]);
                            self.get(v[1][k]);
                            self.i(I::F64Sub);
                            self.set(*l);
                        }
                        dot(self, &d, &d);
                        self.i(I::F64Sqrt);
                    }
                    Vf::Normalize => {
                        let l = self.local(F64);
                        dot(self, &v[0], &v[0]);
                        self.i(I::F64Sqrt);
                        self.set(l);
                        for x in &v[0] {
                            self.m2(M2::Div, *x, l, None);
                        }
                    }
                    Vf::Cross => {
                        for k in 0..3 {
                            let (i, j) = ((k + 1) % 3, (k + 2) % 3);
                            for (p, q) in [(i, j), (j, i)] {
                                self.get(v[0][p]);
                                self.get(v[1][q]);
                                self.i(I::F64Mul);
                            }
                            self.i(I::F64Sub);
                        }
                    }
                }
            }
            K::Host(h, v) => {
                v.iter().for_each(|x| self.ex(x));
                self.call(imp(match h {
                    Host::Noise => "noise",
                    Host::White => "white",
                    Host::Fbm => "fbm",
                    Host::Curl => "curl",
                }));
            }
            K::And(..) | K::Or(..) | K::StrEq(..) => {
                self.cond(n);
                self.i(I::F64ConvertI32U);
            }
            K::Cond(q, a, b) => {
                let s = self.shape(n.t);
                let v: Vec<u32> = vals(&s).into_iter().map(|t| self.local(t)).collect();
                self.cond(q);
                self.open(I::If(BlockType::Empty));
                self.ex(a);
                v.iter().rev().for_each(|l| self.set(*l));
                self.i(I::Else);
                self.ex(b);
                v.iter().rev().for_each(|l| self.set(*l));
                self.end();
                v.iter().for_each(|l| self.get(*l));
            }
            K::Swiz(a, ix) => {
                let v = self.tmp(a);
                ix.iter().for_each(|i| self.get(v[*i as usize]));
                if ix.len() == 2 {
                    self.f(0.0);
                }
            }
            K::Comp(a, i) => {
                let v = self.tmp(a);
                let k = self.tmp(i)[0];
                if !matches!(i.k, K::Num(x) if (0.0..3.0).contains(&x)) {
                    self.get(k);
                    self.f(0.0);
                    self.i(I::F64Ge);
                    self.get(k);
                    self.f(3.0);
                    self.i(I::F64Lt);
                    self.i(I::I32And);
                    self.i(I::I32Eqz);
                    self.open(I::If(BlockType::Empty));
                    self.get(k);
                    self.i(I::GlobalSet(G_A));
                    self.f(-1.0);
                    self.i(I::GlobalSet(G_B));
                    self.fail(E_INDEX);
                    self.end();
                }
                self.get(v[0]);
                self.get(v[1]);
                self.get(v[2]);
                self.get(k);
                self.f(2.0);
                self.i(I::F64Lt);
                self.i(I::Select);
                self.get(k);
                self.f(1.0);
                self.i(I::F64Lt);
                self.i(I::Select);
            }
            K::List(v) => {
                let Shape::List(e) = self.shape(n.t) else {
                    unreachable!()
                };
                let (l, d) = (self.local(I32), self.local(I32));
                let bytes = size(&e) * v.len() as u32;
                self.n(16);
                self.call(helper(ALLOC));
                self.set(l);
                if bytes > 0 {
                    self.n(bytes as i32);
                    self.call(helper(ALLOC));
                    self.set(d);
                    if let Some(b) = table(v, &e) {
                        // a copy, as the list may be changed later
                        let from = self.strs.table(&b);
                        self.get(d);
                        self.n(from as i32);
                        self.n(bytes as i32);
                        self.i(I::MemoryCopy { src_mem: 0, dst_mem: 0 });
                    } else {
                        for (k, x) in v.iter().enumerate() {
                            let o = size(&e) * k as u32;
                            if *e == Shape::Vec {
                                let xs = self.tmp(x);
                                self.store(d, o, &xs, &e);
                                continue;
                            }
                            // the address waits below the value: no local for each of them
                            self.get(d);
                            self.ex(x);
                            self.i(if *e == Shape::Num { I::F64Store(mem(o, 3)) } else { I::I32Store(mem(o, 2)) });
                        }
                    }
                }
                self.get(l);
                self.get(d);
                self.i(I::I32Store(mem(0, 2)));
                for o in [4, 8] {
                    self.get(l);
                    self.n(v.len() as i32);
                    self.i(I::I32Store(mem(o, 2)));
                }
                self.get(l);
            }
            K::Rec(v) => {
                let r = self.local(I32);
                let ss: Vec<Shape> = v.iter().map(|x| self.shape(x.t)).collect();
                let vs: Vec<Vec<u32>> = v.iter().map(|x| self.tmp(x)).collect();
                self.n(ss.iter().map(size).sum::<u32>().max(8) as i32);
                self.call(helper(ALLOC));
                self.set(r);
                let mut o = 0;
                for (s, x) in ss.iter().zip(&vs) {
                    self.store(r, o, x, s);
                    o += size(s);
                }
                self.get(r);
            }
            K::Field(r, i) => {
                let Shape::Rec(f) = self.shape(r.t) else {
                    unreachable!()
                };
                let r = self.ptr(r);
                let o = f[..*i].iter().map(|x| size(&x.1)).sum();
                self.load(r, &f[*i].1, o);
            }
            K::Index(l, i) => {
                let s = self.shape(n.t);
                let l = self.ptr(l);
                let a = self.item(l, i, &s);
                self.load(a, &s, 0);
            }
            K::Count(l) => {
                let l = self.ptr(l);
                self.get(l);
                self.i(I::I32Load(mem(4, 2)));
                self.i(I::F64ConvertI32U);
            }
            K::Push(l, x) => {
                let s = self.shape(x.t);
                let l = self.ptr(l);
                let v = self.tmp(x);
                let (k, a) = (self.local(I32), self.local(I32));
                self.get(l);
                self.i(I::I32Load(mem(4, 2)));
                self.i(I::LocalTee(k));
                self.get(l);
                self.i(I::I32Load(mem(8, 2)));
                self.i(I::I32Eq);
                self.open(I::If(BlockType::Empty));
                self.get(l);
                self.n(size(&s) as i32);
                self.call(helper(GROW));
                self.end();
                self.addr(l, k, &s);
                self.set(a);
                self.store(a, 0, &v, &s);
                self.get(l);
                self.get(k);
                self.n(1);
                self.i(I::I32Add);
                self.i(I::I32Store(mem(4, 2)));
            }
            K::Pop(l) => {
                let s = self.shape(n.t);
                let l = self.ptr(l);
                let (k, a) = (self.local(I32), self.local(I32));
                self.get(l);
                self.i(I::I32Load(mem(4, 2)));
                self.n(1);
                self.i(I::I32Sub);
                self.i(I::LocalTee(k));
                self.n(0);
                self.i(I::I32LtS);
                self.open(I::If(BlockType::Empty));
                self.fail(E_EMPTY);
                self.end();
                self.get(l);
                self.get(k);
                self.i(I::I32Store(mem(4, 2)));
                self.addr(l, k, &s);
                self.set(a);
                self.load(a, &s, 0);
            }
            K::Cut(l, x) => {
                let l = self.ptr(l);
                self.ex(x);
                self.f(0.0);
                self.i(I::F64Max);
                self.i(I::I32TruncSatF64S);
                let (k, m) = (self.local(I32), self.local(I32));
                self.set(k);
                self.get(l);
                self.i(I::I32Load(mem(4, 2)));
                self.set(m);
                self.get(l);
                self.get(k);
                self.get(m);
                self.get(k);
                self.get(m);
                self.i(I::I32LtU);
                self.i(I::Select);
                self.i(I::I32Store(mem(4, 2)));
            }
            K::Rand => self.call(helper(RAND)),
            K::Seed(x) => {
                self.ex(x);
                self.i(I::I64ReinterpretF64);
                self.i(I::GlobalSet(G_RAND));
            }
            K::ToStr(x) => {
                self.ex(x);
                self.call(imp(match self.shape(x.t) {
                    Shape::Num => "str_num",
                    Shape::Vec => "str_vec",
                    _ => "str_thing",
                }));
            }
            K::Concat(a, b) => {
                self.ex(a);
                self.ex(b);
                self.call(imp("concat"));
            }
            K::Call(f, v) => {
                v.iter().for_each(|x| self.ex(x));
                self.call(helper(HELPERS) + *f as u32);
            }
            K::Emit(site, v) => {
                let ss: Vec<Shape> = v.iter().map(|x| self.shape(x.t)).collect();
                let vs: Vec<Vec<u32>> = v.iter().map(|x| self.tmp(x)).collect();
                let a = self.local(I32);
                self.n(SCRATCH as i32);
                self.set(a);
                let mut o = 0;
                for (s, x) in ss.iter().zip(&vs) {
                    self.store(a, o, x, s);
                    o += size(s);
                }
                self.n(*site as i32);
                self.n(SCRATCH as i32);
                self.call(imp("emit"));
                if n.t == VOID {
                    self.i(I::Drop);
                }
            }
        }
    }

    fn drop_(&mut self, s: &Shape) {
        vals(s).iter().for_each(|_| self.i(I::Drop));
    }
    fn block(&mut self, b: &[C]) {
        for c in b {
            self.st(c);
        }
    }
    /// `break` leaves to a block opened now; returns after the loop and that block are open.
    fn body(&mut self, b: &[C], brk: u32) {
        self.open(I::Block(BlockType::Empty));
        self.loops.push((brk, self.depth));
        self.block(b);
        self.loops.pop();
        self.end();
    }
    fn leave(&mut self, to: u32) {
        self.i(I::Br(self.depth - to));
    }
    fn st(&mut self, c: &C) {
        match c {
            C::Do(n) => {
                self.ex(n);
                let s = self.shape(n.t);
                self.drop_(&s);
            }
            C::Set(l, sw, op, v) => self.assign(l, sw, *op, v),
            C::State(v, n) => {
                self.i(I::GlobalGet(G_STARTED));
                self.i(I::I32Eqz);
                self.open(I::If(BlockType::Empty));
                self.ex(n);
                let k = vals(&self.vshape(*v)).len() as u32;
                (0..k).rev().for_each(|k| self.var_set(*v, k));
                self.end();
            }
            C::If(q, a, b) => {
                self.at = q.at as u32;
                self.cond(q);
                self.open(I::If(BlockType::Empty));
                self.block(a);
                if !b.is_empty() {
                    self.i(I::Else);
                    self.block(b);
                }
                self.end();
            }
            C::While(q, b) => {
                self.at = q.at as u32;
                self.open(I::Block(BlockType::Empty));
                let brk = self.depth;
                self.open(I::Loop(BlockType::Empty));
                let top = self.depth;
                self.at = q.at as u32;
                self.cond(q);
                self.i(I::I32Eqz);
                self.i(I::BrIf(self.depth - brk));
                self.body(b, brk);
                self.leave(top);
                self.end();
                self.end();
            }
            C::Range(v, a, z, step, incl, b) => {
                let (a_, z_, s_) = (self.tmp(a)[0], self.tmp(z)[0], self.tmp(step)[0]);
                let (n, k) = (self.local(F64), self.local(F64));
                self.at = a.at as u32;
                if !matches!(step.k, K::Num(x) if x != 0.0) {
                    self.get(s_);
                    self.f(0.0);
                    self.i(I::F64Eq);
                    self.open(I::If(BlockType::Empty));
                    self.fail(E_STEP);
                    self.end();
                }
                // counted, so steps like 0.1 neither drift nor gain a turn
                self.get(z_);
                self.get(a_);
                self.i(I::F64Sub);
                self.get(s_);
                self.i(I::F64Div);
                self.f(if *incl { 1e-9 } else { -1e-9 });
                self.i(I::F64Add);
                if *incl {
                    self.i(I::F64Floor);
                    self.f(1.0);
                    self.i(I::F64Add);
                } else {
                    self.i(I::F64Ceil);
                }
                self.set(n);
                self.f(0.0);
                self.set(k);
                self.open(I::Block(BlockType::Empty));
                let brk = self.depth;
                self.open(I::Loop(BlockType::Empty));
                let top = self.depth;
                self.get(k);
                self.get(n);
                self.i(I::F64Lt);
                self.i(I::I32Eqz);
                self.i(I::BrIf(self.depth - brk));
                self.get(a_);
                self.get(k);
                self.get(s_);
                self.i(I::F64Mul);
                self.i(I::F64Add);
                self.var_set(*v, 0);
                self.body(b, brk);
                self.get(k);
                self.f(1.0);
                self.i(I::F64Add);
                self.set(k);
                self.leave(top);
                self.end();
                self.end();
            }
            C::Each(iv, v, l, b) => {
                let s = self.vshape(*v);
                let l = self.ptr(l);
                let (k, a) = (self.local(I32), self.local(I32));
                self.n(0);
                self.set(k);
                self.open(I::Block(BlockType::Empty));
                let brk = self.depth;
                self.open(I::Loop(BlockType::Empty));
                let top = self.depth;
                self.get(k);
                self.get(l);
                self.i(I::I32Load(mem(4, 2)));
                self.i(I::I32GeU);
                self.i(I::BrIf(self.depth - brk));
                self.addr(l, k, &s);
                self.set(a);
                self.load(a, &s, 0);
                (0..vals(&s).len() as u32)
                    .rev()
                    .for_each(|c| self.var_set(*v, c));
                self.get(k);
                self.i(I::F64ConvertI32S);
                self.var_set(*iv, 0);
                self.body(b, brk);
                self.get(k);
                self.n(1);
                self.i(I::I32Add);
                self.set(k);
                self.leave(top);
                self.end();
                self.end();
            }
            C::Break => self.leave(self.loops.last().expect("checked").0),
            C::Continue => self.leave(self.loops.last().expect("checked").1),
            C::Return(v) => {
                if let Some(v) = v {
                    self.ex(v);
                    if self.ret == Shape::Void {
                        let s = self.shape(v.t);
                        self.drop_(&s);
                    }
                }
                match self.top_exit {
                    Some(d) => self.leave(d),
                    None => self.i(I::Return),
                }
            }
        }
    }
    fn assign(&mut self, l: &L, sw: &[u8], op: Option<M2>, v: &N) {
        let vs = self.tmp(v);
        self.at = v.at as u32;
        let bc = if let K::Num(c) = v.k { Some(c) } else { None };
        let c = |k: usize| if vs.len() == 1 { vs[0] } else { vs[k] };
        match l {
            L::Var(i) => {
                let s = self.vshape(*i);
                let ks: Vec<u32> = if sw.is_empty() {
                    (0..vals(&s).len() as u32).collect()
                } else {
                    vec![sw[0] as u32]
                };
                for (j, k) in ks.into_iter().enumerate() {
                    let j = if sw.is_empty() { j } else { 0 };
                    if let Some(op) = op {
                        let t = self.local(F64);
                        self.i(match self.loc[i] {
                            Loc::Local(l) => I::LocalGet(l + k),
                            Loc::Global(g) => I::GlobalGet(g + k),
                        });
                        self.set(t);
                        self.m2(op, t, c(j), bc);
                    } else {
                        self.get(c(j));
                    }
                    self.var_set(*i, k);
                }
            }
            L::Field(..) | L::Index(..) => {
                let (a, off, s) = match l {
                    L::Field(r, i) => {
                        let Shape::Rec(f) = self.shape(r.t) else {
                            unreachable!()
                        };
                        (
                            self.ptr(r),
                            f[..*i].iter().map(|x| size(&x.1)).sum(),
                            f[*i].1.clone(),
                        )
                    }
                    L::Index(x, i) => {
                        let Shape::List(e) = self.shape(x.t) else {
                            unreachable!()
                        };
                        let p = self.ptr(x);
                        (self.item(p, i, &e), 0, *e)
                    }
                    L::Var(_) => unreachable!(),
                };
                if op.is_none() && sw.is_empty() {
                    return self.store(a, off, &vs, &s);
                }
                let ks: Vec<u32> = if sw.is_empty() {
                    (0..vals(&s).len() as u32).collect()
                } else {
                    vec![sw[0] as u32]
                };
                for (j, k) in ks.into_iter().enumerate() {
                    let j = if sw.is_empty() { j } else { 0 };
                    let o = off + 8 * k;
                    let t = self.local(F64);
                    if let Some(op) = op {
                        self.get(a);
                        self.i(I::F64Load(mem(o, 3)));
                        self.set(t);
                        self.m2(op, t, c(j), bc);
                    } else {
                        self.get(c(j));
                    }
                    self.set(t);
                    self.get(a);
                    self.get(t);
                    self.i(I::F64Store(mem(o, 3)));
                }
            }
        }
    }
}

/// Sine or cosine: reduce by quarter turns, then the fdlibm polynomials.
#[allow(clippy::excessive_precision)] // as published
fn trig(cos: bool) -> Function {
    const S: [f64; 6] = [
        -1.66666666666666324348e-01,
        8.33333333332248946124e-03,
        -1.98412698298579493134e-04,
        2.75573137070700676789e-06,
        -2.50507602534068634195e-08,
        1.58969099521155010221e-10,
    ];
    const C: [f64; 6] = [
        4.16666666666666019037e-02,
        -1.38888888888741095749e-03,
        2.48015872894767294178e-05,
        -2.75573143513906633035e-07,
        2.08757232129817482790e-09,
        -1.13596475577881948265e-11,
    ];
    let mut f = Function::new([(4, F64), (1, ValType::I64)]);
    // 0 x, 1 k, 2 r, 3 r2, 4 result, 5 quarter
    let c = |f: &mut Function, v: f64| {
        f.instruction(&I::F64Const(v.into()));
    };
    f.instruction(&I::LocalGet(0));
    c(&mut f, std::f64::consts::FRAC_2_PI);
    for i in [I::F64Mul, I::F64Nearest, I::LocalTee(1), I::I64TruncSatF64S] {
        f.instruction(&i);
    }
    if cos {
        f.instruction(&I::I64Const(1)).instruction(&I::I64Add);
    }
    f.instruction(&I::LocalSet(5));
    f.instruction(&I::LocalGet(0));
    for v in [1.57079632673412561417e+00, 6.07710050650619224932e-11] {
        f.instruction(&I::LocalGet(1));
        c(&mut f, v);
        f.instruction(&I::F64Mul).instruction(&I::F64Sub);
    }
    for i in [I::LocalTee(2), I::LocalGet(2), I::F64Mul, I::LocalSet(3)] {
        f.instruction(&i);
    }
    let poly = |f: &mut Function, p: &[f64; 6]| {
        c(f, p[5]);
        for v in p[..5].iter().rev() {
            f.instruction(&I::LocalGet(3)).instruction(&I::F64Mul);
            c(f, *v);
            f.instruction(&I::F64Add);
        }
    };
    // even quarters: sine
    f.instruction(&I::LocalGet(5))
        .instruction(&I::I64Const(1))
        .instruction(&I::I64And)
        .instruction(&I::I64Eqz);
    f.instruction(&I::If(BlockType::Result(F64)));
    f.instruction(&I::LocalGet(2));
    poly(&mut f, &S);
    for i in [
        I::LocalGet(3),
        I::F64Mul,
        I::LocalGet(2),
        I::F64Mul,
        I::F64Add,
        I::Else,
    ] {
        f.instruction(&i);
    }
    c(&mut f, 1.0);
    f.instruction(&I::LocalGet(3));
    c(&mut f, 0.5);
    f.instruction(&I::F64Mul).instruction(&I::F64Sub);
    poly(&mut f, &C);
    for i in [
        I::LocalGet(3),
        I::F64Mul,
        I::LocalGet(3),
        I::F64Mul,
        I::F64Add,
        I::End,
        I::LocalSet(4),
    ] {
        f.instruction(&i);
    }
    for i in [
        I::LocalGet(4),
        I::F64Neg,
        I::LocalGet(4),
        I::LocalGet(5),
        I::I64Const(2),
        I::I64And,
        I::I64Eqz,
        I::I32Eqz,
        I::Select,
        I::End,
    ] {
        f.instruction(&i);
    }
    f
}

fn helpers() -> Vec<Function> {
    let mut v = vec![];
    let build = |l: Vec<(u32, ValType)>, ins: Vec<I<'static>>| {
        let mut f = Function::new(l);
        ins.iter().for_each(|i| {
            f.instruction(i);
        });
        f
    };
    let e = BlockType::Empty;
    let i64c = I::I64Const;
    // alloc(n) -> address; memory grows by half at least
    v.push(build(
        vec![(1, I32), (1, ValType::I64)],
        vec![
            I::GlobalGet(G_HEAP),
            I::LocalTee(1),
            I::I64ExtendI32U,
            I::LocalGet(0),
            I::I64ExtendI32U,
            I::I64Add,
            i64c(7),
            I::I64Add,
            i64c(-8),
            I::I64And,
            I::LocalSet(2),
            I::LocalGet(2),
            I::MemorySize(0),
            I::I64ExtendI32U,
            i64c(16),
            I::I64Shl,
            I::I64GtU,
            I::If(e),
            I::LocalGet(2),
            i64c(0xffff_0000),
            I::I64GtU,
            I::If(e),
            I::I32Const(E_MEMORY),
            I::GlobalSet(G_ERR),
            I::Unreachable,
            I::End,
            // pages missing, or half of what there is when that is allowed
            I::MemorySize(0),
            I::I32Const(1),
            I::I32ShrU,
            I::LocalGet(2),
            i64c(16),
            I::I64ShrU,
            I::I32WrapI64,
            I::MemorySize(0),
            I::I32Sub,
            I::I32Const(1),
            I::I32Add,
            I::I32Add,
            I::MemoryGrow(0),
            I::I32Const(-1),
            I::I32Eq,
            I::If(e),
            I::LocalGet(2),
            i64c(16),
            I::I64ShrU,
            I::I32WrapI64,
            I::MemorySize(0),
            I::I32Sub,
            I::I32Const(1),
            I::I32Add,
            I::MemoryGrow(0),
            I::I32Const(-1),
            I::I32Eq,
            I::If(e),
            I::I32Const(E_MEMORY),
            I::GlobalSet(G_ERR),
            I::Unreachable,
            I::End,
            I::End,
            I::End,
            I::LocalGet(2),
            I::I32WrapI64,
            I::GlobalSet(G_HEAP),
            I::LocalGet(1),
            I::End,
        ],
    ));
    // grow(list, stride): twice the room, at least 8
    v.push(build(
        vec![(2, I32)],
        vec![
            I::LocalGet(0),
            I::I32Load(mem(8, 2)),
            I::I32Const(1),
            I::I32Shl,
            I::LocalTee(2),
            I::I32Const(8),
            I::LocalGet(2),
            I::I32Const(8),
            I::I32GtU,
            I::Select,
            I::LocalTee(2),
            I::I32Const(0x0800_0000),
            I::I32GtU,
            I::If(e),
            I::I32Const(E_MEMORY),
            I::GlobalSet(G_ERR),
            I::Unreachable,
            I::End,
            I::LocalGet(2),
            I::LocalGet(1),
            I::I32Mul,
            I::Call(helper(ALLOC)),
            I::LocalTee(3),
            I::LocalGet(0),
            I::I32Load(mem(0, 2)),
            I::LocalGet(0),
            I::I32Load(mem(4, 2)),
            I::LocalGet(1),
            I::I32Mul,
            I::MemoryCopy {
                src_mem: 0,
                dst_mem: 0,
            },
            I::LocalGet(0),
            I::LocalGet(3),
            I::I32Store(mem(0, 2)),
            I::LocalGet(0),
            I::LocalGet(2),
            I::I32Store(mem(8, 2)),
            I::End,
        ],
    ));
    v.push(trig(false));
    v.push(trig(true));
    // splitmix64
    let mix = |s: i64, m: u64| {
        vec![
            I::LocalGet(0),
            I::LocalGet(0),
            i64c(s),
            I::I64ShrU,
            I::I64Xor,
            i64c(m as i64),
            I::I64Mul,
            I::LocalSet(0),
        ]
    };
    let mut r = vec![
        I::GlobalGet(G_RAND),
        i64c(0x9e37_79b9_7f4a_7c15u64 as i64),
        I::I64Add,
        I::LocalTee(0),
        I::GlobalSet(G_RAND),
    ];
    r.extend(mix(30, 0xbf58_476d_1ce4_e5b9));
    r.extend(mix(27, 0x94d0_49bb_1331_11eb));
    r.extend([
        I::LocalGet(0),
        I::LocalGet(0),
        i64c(31),
        I::I64ShrU,
        I::I64Xor,
        i64c(11),
        I::I64ShrU,
        I::F64ConvertI64U,
        I::F64Const((1.0 / (1u64 << 53) as f64).into()),
        I::F64Mul,
        I::End,
    ]);
    v.push(build(vec![(1, ValType::I64)], r));
    v
}

fn walk<'c>(b: &'c [C], f: &mut dyn FnMut(&'c C)) {
    for c in b {
        f(c);
        match c {
            C::If(_, a, b) => {
                walk(a, f);
                walk(b, f);
            }
            C::Range(.., b) | C::Each(.., b) | C::While(_, b) => walk(b, f),
            _ => {}
        }
    }
}

/// Compile. With `verts`, the top level runs once per vertex over columns in memory.
pub fn wasm(p: &Prog, verts: bool) -> Wasm {
    let attr = |v: V| {
        verts
            && p.slots.iter().any(|s| {
                s.var == v
                    && s.thing.is_none()
                    && (s.key == "i" || ATTRS.iter().any(|a| a.0 == s.key))
            })
    };
    let slot = |v: V| p.slots.iter().any(|s| s.var == v);
    let scratch = p
        .sites
        .iter()
        .map(|s| s.args.iter().map(|a| size(&a.shape)).sum::<u32>())
        .max()
        .unwrap_or(0);
    let mut strs = Strs {
        base: (SCRATCH + scratch).next_multiple_of(16),
        ..Default::default()
    };
    strs.get("");

    // globals
    let mut globals = GlobalSection::new();
    let mut exports = ExportSection::new();
    let g = |m: &mut GlobalSection, t: ValType, e: ConstExpr| {
        m.global(
            GlobalType {
                val_type: t,
                mutable: true,
                shared: false,
            },
            &e,
        );
    };
    let mut ng = G_FIRST;
    let mut loc: HashMap<V, Loc> = HashMap::new();
    let mut shared: Vec<(V, u32, Vec<ValType>)> = vec![];
    for (i, var) in p.funcs[0].vars.iter().enumerate() {
        if var.global || (slot(i) && !attr(i)) {
            let vt = vals(&shape(&p.tys, var.t));
            loc.insert(i, Loc::Global(ng));
            shared.push((i, ng, vt.clone()));
            ng += vt.len() as u32;
        }
    }
    let cols = ng;
    let mut states = HashSet::new();
    walk(&p.funcs[0].body, &mut |c| {
        if let C::State(v, _) = c {
            states.insert(*v);
        }
    });

    // functions
    let mut types = TypeSection::new();
    let mut funcs = FunctionSection::new();
    let mut code = CodeSection::new();
    let mut nt = 0;
    let mut ty = |types: &mut TypeSection, a: Vec<ValType>, r: Vec<ValType>| {
        types.ty().function(a, r);
        nt += 1;
        nt - 1
    };
    let mut imports = ImportSection::new();
    for (n, a, r) in IMPORTS {
        let t = ty(&mut types, a.to_vec(), r.to_vec());
        imports.import("k", n, EntityType::Function(t));
    }
    let hs = [
        (vec![I32], vec![I32]),
        (vec![I32, I32], vec![]),
        (vec![F64], vec![F64]),
        (vec![F64], vec![F64]),
        (vec![], vec![F64]),
    ];
    for (a, r) in hs {
        let t = ty(&mut types, a, r);
        funcs.function(t);
    }
    for f in helpers() {
        code.function(&f);
    }
    let mut uses_rand = false;
    let mut map = vec![];
    for (fi, f) in p.funcs.iter().enumerate() {
        let mut l = loc.clone();
        let mut params: Vec<ValType> = vec![];
        for v in &f.params {
            l.insert(*v, Loc::Local(params.len() as u32));
            params.extend(vals(&shape(&p.tys, f.vars[v & 0xffff].t)));
        }
        let top = fi == 0;
        if top && verts {
            params = vec![I32, I32]; // first index, count
        }
        let np = params.len() as u32;
        let mut locals = vec![];
        for (i, var) in f.vars.iter().enumerate() {
            let v = (fi << 16) + i;
            if let std::collections::hash_map::Entry::Vacant(e) = l.entry(v) {
                e.insert(Loc::Local(np + locals.len() as u32));
                locals.extend(vals(&shape(&p.tys, var.t)));
            }
        }
        let own = locals.len() as u32;
        let ret = shape(&p.tys, f.ret);
        let mut g = G {
            p,
            strs: &mut strs,
            loc: &l,
            ins: vec![],
            locals,
            params: np,
            at: 0,
            depth: 0,
            loops: vec![],
            ret: ret.clone(),
            top_exit: None,
        };
        let zero = |g: &mut G, k: Loc, t: ValType| {
            g.i(if t == F64 {
                I::F64Const(0.0.into())
            } else {
                I::I32Const(0)
            });
            g.i(match k {
                Loc::Local(l) => I::LocalSet(l),
                Loc::Global(x) => I::GlobalSet(x),
            });
        };
        if top {
            let reset = |g: &mut G| {
                for (v, first, vt) in &shared {
                    if !slot(*v) && !states.contains(v) {
                        vt.iter()
                            .enumerate()
                            .for_each(|(k, t)| zero(g, Loc::Global(first + k as u32), *t));
                    }
                }
            };
            if verts {
                let (k, heap, seed) = (g.local(I32), g.local(I32), g.local(ValType::I64));
                g.i(I::GlobalGet(G_HEAP));
                g.set(heap);
                g.i(I::GlobalGet(G_RAND));
                g.set(seed);
                g.open(I::Block(BlockType::Empty));
                g.open(I::Loop(BlockType::Empty));
                g.get(k);
                g.get(1);
                g.i(I::I32GeU);
                g.i(I::BrIf(1));
                // every vertex starts clean, so the result does not depend on how they are split
                g.get(heap);
                g.i(I::GlobalSet(G_HEAP));
                g.get(seed);
                g.get(0);
                g.get(k);
                g.i(I::I32Add);
                g.i(I::I64ExtendI32U);
                g.i(I::I64Const(0x9e37_79b9_7f4a_7c15u64 as i64));
                g.i(I::I64Mul);
                g.i(I::I64Xor);
                g.i(I::GlobalSet(G_RAND));
                reset(&mut g);
                for i in 0..own {
                    let t = g.locals[i as usize];
                    zero(&mut g, Loc::Local(np + i), t);
                }
                for s in p.slots.iter().filter(|s| attr(s.var)) {
                    if s.key == "i" {
                        g.get(0);
                        g.get(k);
                        g.i(I::I32Add);
                        g.i(I::F64ConvertI32U);
                        g.var_set(s.var, 0);
                        continue;
                    }
                    let (c, w) = ATTRS
                        .iter()
                        .enumerate()
                        .find(|a| a.1 .0 == s.key)
                        .map(|a| (a.0 as u32, a.1 .1))
                        .unwrap();
                    for j in 0..w {
                        g.i(I::GlobalGet(cols + c));
                        g.get(k);
                        g.n(4 * w as i32);
                        g.i(I::I32Mul);
                        g.i(I::I32Add);
                        g.i(I::F32Load(mem(4 * j, 2)));
                        g.i(I::F64PromoteF32);
                        g.var_set(s.var, j);
                    }
                }
                g.open(I::Block(BlockType::Empty));
                g.top_exit = Some(g.depth);
                g.block(&f.body);
                g.end();
                for s in p.slots.iter().filter(|s| attr(s.var) && s.write) {
                    let (c, w) = ATTRS
                        .iter()
                        .enumerate()
                        .find(|a| a.1 .0 == s.key)
                        .map(|a| (a.0 as u32, a.1 .1))
                        .unwrap();
                    let a = g.local(I32);
                    g.i(I::GlobalGet(cols + 4 + c));
                    g.get(k);
                    g.n(4 * w as i32);
                    g.i(I::I32Mul);
                    g.i(I::I32Add);
                    g.set(a);
                    let t: Vec<u32> = (0..3).map(|_| g.local(F64)).collect();
                    g.var_get(s.var);
                    t.iter().rev().for_each(|l| g.set(*l));
                    for j in 0..w {
                        g.get(a);
                        g.get(t[j as usize]);
                        g.i(I::F32DemoteF64);
                        g.i(I::F32Store(mem(4 * j, 2)));
                    }
                }
                g.get(k);
                g.n(1);
                g.i(I::I32Add);
                g.set(k);
                g.i(I::Br(0));
                g.end();
                g.end();
                g.get(seed);
                g.i(I::GlobalSet(G_RAND));
                g.get(heap);
                g.i(I::GlobalSet(G_HEAP));
            } else {
                reset(&mut g);
                g.block(&f.body);
                g.n(1);
                g.i(I::GlobalSet(G_STARTED));
            }
        } else {
            g.block(&f.body);
            if ret != Shape::Void {
                g.fail(E_NORET);
            }
        }
        g.i(I::End);
        let (ins, locals) = (g.ins, g.locals);
        let mut w = Function::new(locals.into_iter().map(|t| (1, t)));
        let mut m: Vec<(u32, u32)> = vec![];
        for (i, at) in &ins {
            if m.last().is_none_or(|l| l.1 != *at) {
                m.push((w.byte_len() as u32, *at));
            }
            uses_rand |= matches!(i, I::Call(c) if *c == helper(RAND));
            w.instruction(i);
        }
        code.function(&w);
        let t = ty(&mut types, params, vals(&ret));
        funcs.function(t);
        map.push((m, f.lib));
    }

    let heap = (strs.base + strs.data.len() as u32).next_multiple_of(16);
    g(&mut globals, I32, ConstExpr::i32_const(heap as i32));
    g(&mut globals, I32, ConstExpr::i32_const(0));
    g(&mut globals, F64, ConstExpr::f64_const(0.0.into()));
    g(&mut globals, F64, ConstExpr::f64_const(0.0.into()));
    g(&mut globals, ValType::I64, ConstExpr::i64_const(0));
    g(&mut globals, I32, ConstExpr::i32_const(0));
    for (k, n) in ["heap", "err", "err_a", "err_b", "rand", "started"]
        .iter()
        .enumerate()
    {
        exports.export(n, ExportKind::Global, k as u32);
    }
    for (v, first, vt) in &shared {
        for (k, t) in vt.iter().enumerate() {
            g(
                &mut globals,
                *t,
                if *t == F64 {
                    ConstExpr::f64_const(0.0.into())
                } else {
                    ConstExpr::i32_const(0)
                },
            );
            exports.export(&format!("v{v}_{k}"), ExportKind::Global, first + k as u32);
        }
    }
    for (k, a) in ATTRS.iter().enumerate() {
        for (o, io) in ["in", "out"].iter().enumerate() {
            exports.export(
                &format!("{io}_{}", a.0),
                ExportKind::Global,
                cols + (o * 4 + k) as u32,
            );
        }
    }
    (0..8).for_each(|_| g(&mut globals, I32, ConstExpr::i32_const(0)));
    exports.export("memory", ExportKind::Memory, 0);
    exports.export("alloc", ExportKind::Func, helper(ALLOC));
    exports.export("main", ExportKind::Func, helper(HELPERS));
    let mut mems = MemorySection::new();
    let pages = (heap as u64 >> 16) + 4;
    mems.memory(MemoryType {
        minimum: pages,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    let mut data = DataSection::new();
    data.active(
        0,
        &ConstExpr::i32_const(strs.base as i32),
        strs.data.iter().copied(),
    );
    let mut m = Module::new();
    m.section(&types)
        .section(&imports)
        .section(&funcs)
        .section(&mems)
        .section(&globals)
        .section(&exports)
        .section(&code)
        .section(&data);
    Wasm {
        bytes: m.finish(),
        map,
        imports: IMPORTS.len() as u32 + HELPERS,
        uses_rand,
    }
}

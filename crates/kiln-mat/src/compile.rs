//! [`MatGraph`] to the word stream the GPU interpreter runs (`kiln_mat.metal`): one linear program per use (surface,
//! alpha test, bump height), registers by linear scan, ramps and curves as 256-entry tables like Cycles.
use crate::ops::*;
use crate::parse::MatError;
use crate::spec::{fun, Fun, BLENDS, CHANNELS, GRADS, INPUTS, MAPS, NOISES, READ, VFEAT, VMETRIC};
use kiln_ir::matgraph::takes;
use kiln_ir::{MatArg, MatGraph, MatNode, Material};

/// Registers of the interpreter (`KM_REGS`).
pub const REGS: usize = 24;
/// Instructions one program may have (`KM_MAX_OPS`).
pub const MAX_OPS: usize = 4096;
/// Texture lookups one point may cost, in lattice points / cells hashed (a default noise is 24).
pub const MAX_COST: u32 = 8000;
/// Header words before the first program.
pub const HEADER: usize = 8;

/// Low-level argument.
#[derive(Clone, Copy, Debug, PartialEq)]
enum A {
    Imm(f32),
    /// Virtual register, component (0 xyz, 1..4 splat).
    R(u32, u8),
    /// A word the interpreter reads itself.
    Raw(u32),
    /// Table index.
    Table(u32),
    /// Image index into [`Program::images`].
    Image(u32),
    /// Patched per frame: seconds or frame number.
    Time(bool),
}

#[derive(Clone, Debug, PartialEq)]
struct L {
    op: u8,
    mode: u8,
    args: Vec<A>,
    flags: u32,
}

/// An image a program samples.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub file: String,
    pub srgb: bool,
}

/// A compiled graph.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Program {
    /// Header, programs, tables. Word 5 (the object table) is filled in by the renderer.
    pub words: Vec<u32>,
    /// Words that hold the time (`true` = seconds, `false` = frame number), as f32 bits.
    pub time: Vec<(u32, bool)>,
    /// Words that hold an image's texture index, by index into `images`.
    pub image_words: Vec<(u32, u32)>,
    pub images: Vec<Image>,
    /// Channels it sets, as a bit per output number.
    pub channels: u32,
    /// Instructions of the surface program.
    pub ops: usize,
    /// Reads generated coordinates (a deforming mesh then needs its rest positions).
    pub uses_gen: bool,
    /// Work per shaded point, at most: 1 per instruction, 8 per lattice lookup. The renderer sizes its dispatches by it.
    pub load: u32,
    /// The same for an alpha test alone.
    pub alpha_load: u32,
}

struct C<'a> {
    follows: Vec<Follow>,
    /// Per node: what is made of it ([`uses`]).
    uses: Vec<Use>,
    g: &'a MatGraph,
    /// Per node: gives a vector; is always 0 or 1.
    vecs: Vec<bool>,
    bools: Vec<bool>,
    code: Vec<L>,
    /// Lowered main (0) and extra outputs of each node.
    done: Vec<[Option<A>; 3]>,
    tables: Vec<Vec<f32>>,
    images: Vec<Image>,
    cost: u32,
    /// The material's own values read (header word 7).
    own: u32,
    toon: bool,
    /// Costliest node, for the message.
    worst: (u32, String),
    uses_gen: bool,
}

fn idx(list: &[&str], a: Option<&MatArg>) -> u8 {
    match a {
        Some(MatArg::Text(w)) => list.iter().position(|x| x == w).unwrap_or(0) as u8,
        _ => 0,
    }
}
fn cf(n: &MatNode, k: &str) -> f32 {
    match n.arg(k) {
        Some(MatArg::F(x)) => *x,
        _ => 0.0,
    }
}
/// Largest value an argument can cost: a constant, else the interpreter's own limit.
fn octaves(n: &MatNode) -> u32 {
    match n.arg("detail") {
        Some(MatArg::F(x)) => x.clamp(0.0, 15.0).ceil() as u32 + 1,
        _ => 16,
    }
}

impl C<'_> {
    fn emit(&mut self, op: u8, mode: u8, args: Vec<A>, flags: u32) -> A {
        let l = L { op, mode, args, flags };
        let i = self.code.iter().position(|x| *x == l).unwrap_or_else(|| {
            self.code.push(l);
            self.code.len() - 1
        });
        A::R(i as u32, 0)
    }
    fn vec(&mut self, v: [f32; 3]) -> A {
        if v[0] == v[1] && v[1] == v[2] {
            return A::Imm(v[0]);
        }
        self.emit(K, 0, v.iter().map(|x| A::Raw(x.to_bits())).collect(), 0)
    }
    fn arg(&mut self, a: &MatArg) -> A {
        match a {
            MatArg::F(x) => A::Imm(*x),
            MatArg::V(v) => self.vec(*v),
            MatArg::N { node, out, comp } => {
                let r = self.node(*node as usize, *out as usize);
                match (r, comp) {
                    (r, 0) => r,
                    (A::R(v, _), c) => A::R(v, *c),
                    (r, _) => r,
                }
            }
            _ => A::Imm(0.0),
        }
    }
    fn spend(&mut self, n: &MatNode, c: u32) {
        self.cost += c;
        if c > self.worst.0 {
            self.worst = (c, n.kind.clone());
        }
    }

    fn node(&mut self, i: usize, out: usize) -> A {
        if let Some(a) = self.done[i][out] {
            return a;
        }
        let g = self.g;
        let n = &g.nodes[i];
        let f = fun(&n.kind);
        let r = self.lower(n, f, out);
        // component of the result inside its register
        let r = match (r, f) {
            (A::R(v, 0), Some(f)) if f.outs.len() > 1 || !f.outs[0].1 => {
                let wide = f.args.iter().any(|(k, t, _)| *t == crate::spec::Ty::A && n.arg(k).is_some_and(|a| self.wide(a)));
                A::R(v, if wide { 0 } else { f.outs[out].2 })
            }
            (r, _) => r,
        };
        self.done[i][out] = Some(r);
        r
    }

    fn wide(&self, a: &MatArg) -> bool {
        is_vec(self.g, &self.vecs, a)
    }

    fn lower(&mut self, n: &MatNode, f: Option<&Fun>, out: usize) -> A {
        if let Some(inp) = INPUTS.iter().find(|x| x.0 == n.kind) {
            if inp.2 >= 100 {
                return A::Time(inp.0 == "time");
            }
            self.uses_gen |= inp.0 == "gen";
            let r = self.emit(IN, inp.2, vec![], 0);
            return if inp.1 { r } else { sel(r, 1) };
        }
        if let Some(c) = n.kind.strip_prefix("mat_") {
            // a toon material keeps its colour in the emission
            let k = READ.iter().find(|r| r.0 == if self.toon && c == "base" { "emit" } else { c }).expect("readable channel");
            self.own |= 1 << (k.1 - READ[0].1);
            let vec = CHANNELS.iter().any(|x| x.0 == c && x.1);
            let r = self.emit(IN, k.1, vec![], 0);
            return if vec { r } else { sel(r, 1) };
        }
        let f = f.expect("known kind");
        let noargs: &[&str] = &["ramp", "curve", "image", "mix", "map", "mapping", "checker", "brick"];
        let a: Vec<A> = if noargs.contains(&f.name) {
            vec![]
        } else {
            f.args
                .iter()
                .zip(&n.args)
                .filter(|((_, t, _), _)| !matches!(t, crate::spec::Ty::E(_) | crate::spec::Ty::I(..)))
                .map(|(_, (_, v))| v.clone())
                .collect::<Vec<_>>()
                .iter()
                .map(|v| self.arg(v))
                .collect()
        };
        let get = |s: &mut Self, k: &str| {
            let v = n.arg(k).cloned().unwrap_or(MatArg::F(0.0));
            s.arg(&v)
        };
        let dim = cf(n, "dim").clamp(1.0, 4.0) as u32;
        let one = |op: u8| (op, 0u8);
        let (op, mode) = match f.name {
            "add" => one(ADD),
            "sub" => one(SUB),
            "mul" => one(MUL),
            "div" => one(DIV),
            "pow" => one(POW),
            "log" => one(LOG),
            "sqrt" => one(SQRT),
            "invsqrt" => one(ISQRT),
            "exp" => one(EXP),
            "abs" => one(ABS),
            "min" => one(MIN),
            "max" => one(MAX),
            "lt" => one(LT),
            "gt" => one(GT),
            "sign" => one(SIGN),
            "compare" => one(CMP),
            "smin" => one(SMIN),
            "smax" => one(SMAX),
            "round" => one(ROUND),
            "floor" => one(FLOOR),
            "ceil" => one(CEIL),
            "trunc" => one(TRUNC),
            "fract" => one(FRACT),
            // the interpreter names them as Blender does
            "mod" => one(FMOD),
            "fmod" => one(MOD),
            "wrap" => one(WRAP),
            "snap" => one(SNAP),
            "pingpong" => one(PINGPONG),
            "sin" => one(SIN),
            "cos" => one(COS),
            "tan" => one(TAN),
            "asin" => one(ASIN),
            "acos" => one(ACOS),
            "atan" => one(ATAN),
            "atan2" => one(ATAN2),
            "sinh" => one(SINH),
            "cosh" => one(COSH),
            "tanh" => one(TANH),
            "clamp" => one(CLAMP),
            "vec" => one(COMB),
            "dot" => one(DOT),
            "cross" => one(CROSS),
            "length" => one(LEN),
            "distance" => one(DIST),
            "normalize" => one(NORM),
            "reflect" => one(REFLECT),
            "refract" => one(REFRACT),
            "faceforward" => one(FACEFWD),
            "project" => one(PROJECT),
            "rotate" => return self.rotate(n),
            "hsv" => one(HSV),
            "gamma" => one(GAMMA),
            "bricon" => one(BRICON),
            "invert" => one(INVERT),
            "to_hsv" => one(TOHSV),
            "from_hsv" => one(FROMHSV),
            "bw" => one(BW),
            "normalmap" => one(NMAP),
            "fresnel" => one(FRESNEL),
            "facing" => one(FACING),
            "gradient" => (GRADIENT, idx(GRADS, n.arg("type")).min(6)),
            "magic" => (MAGIC, cf(n, "depth") as u8),
            "white" => (WHITE, (dim - 1) as u8),
            "mix" => {
                let (x, y, t) = (get(self, "a"), get(self, "b"), get(self, "t"));
                // a condition needs no clamp
                let known = matches!(n.arg("t"), Some(MatArg::N { node, .. }) if self.bools[*node as usize]);
                let t = if known { t } else { self.emit(CLAMP, 0, vec![t, A::Imm(0.0), A::Imm(1.0)], 0) };
                let m = idx(BLENDS, n.arg("mode"));
                return if m == 0 { self.emit(MIX, 0, vec![x, y, sel(t, 1)], 0) } else { self.emit(BLEND, m, vec![x, y, sel(t, 1)], 0) };
            }
            "map" => {
                let v: Vec<A> = ["x", "a", "b", "c", "d", "steps"].iter().map(|k| get(self, k)).collect();
                return self.emit(MAPR, idx(MAPS, n.arg("type")) | if cf(n, "clamp") != 0.0 { 4 } else { 0 }, v, 0);
            }
            "mapping" => return self.mapping(n),
            "ramp" | "curve" => return self.lut(n, f.name == "curve"),
            "image" => {
                let p = get(self, "p");
                let img = Image {
                    file: if let Some(MatArg::Text(f)) = n.arg("file") { f.clone() } else { String::new() },
                    srgb: idx(&["srgb", "data"], n.arg("space")) == 0,
                };
                let k = self.images.iter().position(|x| *x == img).unwrap_or_else(|| {
                    self.images.push(img);
                    self.images.len() - 1
                });
                let mode = idx(&["repeat", "clamp"], n.arg("wrap")) | idx(&["linear", "nearest"], n.arg("filter")) << 1;
                return self.emit(IMAGE, mode, vec![p, A::Image(k as u32)], 0);
            }
            "checker" => {
                let (p, s) = (get(self, "p"), get(self, "scale"));
                let c = self.emit(CHECKER, 0, vec![p, s], 0);
                if out == 1 {
                    return c;
                }
                let (x, y) = (get(self, "a"), get(self, "b"));
                return self.emit(MIX, 0, vec![y, x, sel(c, 1)], 0);
            }
            "brick" => {
                let v: Vec<A> = ["p", "scale", "size", "smooth", "bias", "width", "height", "offset", "squash"].iter().map(|k| get(self, k)).collect();
                let mode = cf(n, "freq") as u8 | (cf(n, "sfreq") as u8) << 4;
                let b = self.emit(BRICK, mode, v, 0);
                if out == 1 {
                    return b;
                }
                let (x, y, m) = (get(self, "a"), get(self, "b"), get(self, "mortar"));
                let c = self.emit(MIX, 0, vec![x, y, sel(b, 1)], 0);
                return self.emit(MIX, 0, vec![c, m, sel(b, 4)], 0);
            }
            "wave" => {
                let dir = idx(&["x", "y", "z", "diagonal", "spherical"], n.arg("dir")).min(3);
                let mode = idx(&["bands", "rings"], n.arg("type")) | dir << 1 | idx(&["sin", "saw", "tri"], n.arg("profile")) << 3;
                if n.arg("distort") != Some(&MatArg::F(0.0)) {
                    self.spend(n, 8 * octaves(n));
                }
                let mut v = a;
                v.extend(self.stretch(n, 3));
                return self.emit(WAVE, mode, v, 0);
            }
            "noise" => {
                let color = out == 1;
                self.spend(n, (1 << dim) * octaves(n) * if color { 3 } else { 1 });
                let norm = (cf(n, "norm") != 0.0) as u8;
                let mode = idx(NOISES, n.arg("type")) | norm << 3 | (color as u8) << 4 | ((dim - 1) as u8) << 5;
                // p, w, scale, detail, rough, lac, distort, offset, gain
                let mut v = vec![a[0], a[6], a[1], a[2], a[3], a[4], a[5], a[7], a[8]];
                v.extend(self.stretch(n, dim.min(3) as usize));
                return self.emit(NOISE, mode, v, 0);
            }
            "voronoi" => {
                let feat = idx(VFEAT, n.arg("feature"));
                let cells = if feat == 2 { 5u32 } else { 3 }.pow(dim) * if feat < 2 { 1 } else { 2 };
                self.spend(n, cells * octaves(n));
                let mode = feat | idx(VMETRIC, n.arg("metric")) << 3 | ((dim - 1) as u8) << 5;
                let flags = ((cf(n, "norm") != 0.0) as u32) << 30 | ((out == 2) as u32) << 31;
                let v = vec![a[0], a[8], a[1], a[2], a[3], a[4], a[5], a[6], a[7]];
                return self.emit(VORONOI, mode, v, flags);
            }
            k => unreachable!("no lowering for {k}"),
        };
        self.emit(op, mode, a, 0)
    }

    /// How much the place a texture reads is stretched against the input it comes from, and the number of that input
    /// (`KmCtx::px`): the shader fades detail finer than a pixel. Nothing when the place comes from elsewhere, or when
    /// the texture goes through a hard edge: there the mean of the noise is not the mean of the picture. 4 more = the
    /// use is bent, the mean is a little off: fades only while a pixel has few samples.
    fn stretch(&self, n: &MatNode, dim: usize) -> Vec<A> {
        let Some(u) = self.g.nodes.iter().position(|x| std::ptr::eq(x, n)).map(|i| self.uses[i]) else { return vec![] };
        if u.steep > 3.0 {
            return vec![];
        }
        let Some((src, k)) = n.arg("p").and_then(|p| follow(p, &self.follows)) else { return vec![] };
        let used: Vec<f32> = k[..dim].iter().copied().filter(|x| *x > 0.0).collect();
        if used.is_empty() {
            return vec![];
        }
        let mean = used.iter().map(|x| x.ln()).sum::<f32>() / used.len() as f32;
        vec![A::Imm(mean.exp()), A::Imm(src as f32 + if u.bent { 4.0 } else { 0.0 })]
    }

    /// Degrees in the text, radians on the GPU.
    fn rad(&mut self, a: A) -> A {
        match a {
            A::Imm(x) => A::Imm(x.to_radians()),
            a => self.emit(MUL, 0, vec![a, A::Imm(std::f32::consts::PI / 180.0)], 0),
        }
    }

    fn rotate(&mut self, n: &MatNode) -> A {
        let g = |k: &str| n.arg(k).cloned().unwrap_or(MatArg::F(0.0));
        let (p, ax, an) = (self.arg(&g("p")), self.arg(&g("axis")), self.arg(&g("angle")));
        let an = self.rad(an);
        self.emit(VROT, 0, vec![p, ax, an], 0)
    }

    /// Blender's Mapping node, type Point: rotate(scale * p) + loc.
    fn mapping(&mut self, n: &MatNode) -> A {
        let g = |k: &str| n.arg(k).cloned().unwrap_or(MatArg::F(0.0));
        let mut p = self.arg(&g("p"));
        if g("scale") != MatArg::V([1.0; 3]) {
            let s = self.arg(&g("scale"));
            p = self.emit(MUL, 0, vec![p, s], 0);
        }
        match g("rot") {
            MatArg::V(r) if r == [0.0; 3] => {}
            MatArg::V(r) => {
                let m = euler(r.map(f32::to_radians));
                let mut a = vec![p];
                a.extend(m.iter().flatten().map(|x| A::Raw(x.to_bits())));
                p = self.emit(MTX, 0, a, 0);
            }
            r => {
                // XYZ euler from three axis turns
                let r = self.arg(&r);
                for (i, ax) in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]].into_iter().enumerate() {
                    let ang = self.rad(sel(r, i as u8 + 1));
                    let ax = self.vec(ax);
                    p = self.emit(VROT, 0, vec![p, ax, sel(ang, 1)], 0);
                }
            }
        }
        if g("loc") != MatArg::V([0.0; 3]) {
            let l = self.arg(&g("loc"));
            p = self.emit(ADD, 0, vec![p, l], 0);
        }
        p
    }

    fn lut(&mut self, n: &MatNode, curve: bool) -> A {
        let x = n.args[0].1.clone();
        let x = self.arg(&x);
        let Some(MatArg::Stops(st)) = n.arg("stops") else { return A::Imm(0.0) };
        let interp = idx(crate::spec::INTERPS, n.arg("interp"));
        let (lo, hi) = if curve { (st[0].0, st[st.len() - 1].0.max(st[0].0 + 1e-6)) } else { (0.0, 1.0) };
        let t: Vec<f32> = (0..256)
            .flat_map(|i| {
                let f = lo + (hi - lo) * i as f32 / 255.0;
                if curve { [crate::ramp::curve(st, f); 3] } else { crate::ramp::ramp(st, interp, f) }
            })
            .collect();
        let k = self.tables.iter().position(|x| *x == t).unwrap_or_else(|| {
            self.tables.push(t);
            self.tables.len() - 1
        });
        let r = self.emit(
            LUT,
            (!curve && interp == 1) as u8,
            vec![x, A::Table(k as u32), A::Raw(lo.to_bits()), A::Raw((1.0 / (hi - lo)).to_bits())],
            0,
        );
        if curve { sel(r, 1) } else { r }
    }
}

fn sel(a: A, c: u8) -> A {
    match a {
        A::R(v, 0) => A::R(v, c),
        a => a,
    }
}

/// A place that follows an input (0 uv, 1 gen, 2 obj, 3 pos), and how fast along each axis.
pub(crate) type Follow = Option<(u8, [f32; 3])>;

fn follow(a: &MatArg, done: &[Follow]) -> Follow {
    let MatArg::N { node, comp, .. } = a else { return None };
    let (src, k) = done[*node as usize]?;
    Some((src, if *comp == 0 { k } else { [k[*comp as usize - 1]; 3] }))
}

/// What is made of a node.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Use {
    /// How fast, at most, a channel or a step goes from one end to the other when the node goes from 0 to 1. 1 = `rough = n`,
    /// 20 = `rough = 20*n`; endless behind a comparison, a floor or anything not listed in [`uses`]. 0 = not used.
    pub steep: f32,
    /// Something on the way to the picture is not a straight line: a ramp, a product, a channel light does not follow evenly.
    pub bent: bool,
}

pub(crate) fn uses(g: &MatGraph) -> Vec<Use> {
    let mut v = vec![Use::default(); g.nodes.len()];
    let raise = |v: &mut Vec<Use>, a: &MatArg, x: f32, bent: bool| {
        if let MatArg::N { node, .. } = a {
            let s = &mut v[*node as usize];
            *s = Use { steep: s.steep.max(x), bent: s.bent || (bent && x > 0.0) };
        }
    };
    let size = |a: Option<&MatArg>| match a {
        Some(MatArg::F(x)) => Some(x.abs()),
        Some(MatArg::V(c)) => Some(c.iter().fold(0.0f32, |m, x| m.max(x.abs()))),
        _ => None,
    };
    for (k, a) in &g.outs {
        // height and light have no upper end
        let open = matches!(k.as_str(), "bump" | "emit" | "emit_strength");
        raise(&mut v, a, if open { 0.01 } else { 1.0 }, !matches!(k.as_str(), "base" | "emit" | "emit_strength"));
    }
    for (i, n) in g.nodes.iter().enumerate().rev() {
        let Use { steep: s, bent } = v[i];
        let word = |k: &str| match n.arg(k) {
            Some(MatArg::Text(t)) => t.as_str(),
            _ => "",
        };
        for (at, (name, a)) in n.args.iter().enumerate() {
            let x = match (n.kind.as_str(), name.as_str()) {
                ("add" | "sub" | "vec" | "bw" | "invert", _) => s,
                ("mul", _) => s * size(n.args.get(1 - at.min(1)).map(|a| &a.1)).unwrap_or(1.0),
                ("div", "a") => s / size(n.arg("b")).unwrap_or(0.0),
                ("mix", _) if matches!(word("mode"), "mix" | "add" | "subtract" | "multiply" | "screen") => s,
                ("map", "x") if word("type") != "stepped" => match (size(n.arg("a")), size(n.arg("b")), n.arg("a"), n.arg("b")) {
                    (Some(_), Some(_), Some(MatArg::F(a)), Some(MatArg::F(b))) => {
                        let most = if word("type") == "linear" { 1.0 } else { 1.9 };
                        (s * size(n.arg("d")).unwrap_or(1.0).max(size(n.arg("c")).unwrap_or(1.0))).max(1.0) * most / (b - a).abs()
                    }
                    _ => f32::INFINITY,
                },
                ("ramp", "t") | ("curve", "x") if word("interp") != "constant" => match n.arg("stops") {
                    Some(MatArg::Stops(st)) => st.windows(2).fold(0.0f32, |m, w| {
                        let step = (0..3).fold(0.0f32, |m, i| m.max((w[1].1[i] - w[0].1[i]).abs()));
                        if step > 0.0 { m.max(s * step / (w[1].0 - w[0].0).max(1e-6)) } else { m }
                    }),
                    _ => f32::INFINITY,
                },
                ("pow", _) if at == 0 => s * size(n.args.get(1).map(|a| &a.1)).unwrap_or(f32::INFINITY).max(2.0),
                ("sqrt" | "gamma" | "bricon", _) => s * 2.0,
                _ => f32::INFINITY,
            };
            let straight = match (n.kind.as_str(), name.as_str()) {
                ("add" | "sub" | "vec" | "bw" | "invert" | "div", _) => true,
                ("mul", _) => size(n.args.get(1 - at.min(1)).map(|a| &a.1)).is_some(),
                ("mix", "t") => word("mode") == "mix" && size(n.arg("a")).and(size(n.arg("b"))).is_some(),
                ("mix", _) => size(n.arg("t")).is_some(),
                _ => false,
            };
            // an unused value is no use
            raise(&mut v, a, if s > 0.0 && x.is_nan() { f32::INFINITY } else if s > 0.0 { x } else { 0.0 }, bent || !straight);
        }
    }
    v
}

pub(crate) fn follows(g: &MatGraph) -> Vec<Follow> {
    let mut done: Vec<Follow> = vec![];
    for n in &g.nodes {
        let of = |k: &str| n.arg(k).and_then(|a| follow(a, &done));
        let by = |k: &str| match n.arg(k) {
            Some(MatArg::F(x)) => Some([x.abs(); 3]),
            Some(MatArg::V(v)) => Some(v.map(f32::abs)),
            _ => None,
        };
        let times = |f: Follow, m: Option<[f32; 3]>| f.zip(m).map(|((s, k), m)| (s, [k[0] * m[0], k[1] * m[1], k[2] * m[2]]));
        // of two places the one that moves; both: the faster
        let both = |a: Follow, b: Follow| match (a, b) {
            (Some((s, a)), Some((_, b))) => Some((s, [a[0].max(b[0]), a[1].max(b[1]), a[2].max(b[2])])),
            (a, b) => a.or(b),
        };
        let r = match n.kind.as_str() {
            "uv" => Some((0, [1.0, 1.0, 0.0])),
            "gen" => Some((1, [1.0; 3])),
            "obj" => Some((2, [1.0; 3])),
            "pos" => Some((3, [1.0; 3])),
            "add" | "sub" | "mix" => both(of("a"), of("b")),
            "mul" => times(of("a"), by("b")).or_else(|| times(of("b"), by("a"))),
            "div" => times(of("a"), by("b").map(|m| m.map(|x| if x > 0.0 { 1.0 / x } else { 0.0 }))),
            "mapping" => times(of("p"), by("scale")),
            "rotate" => of("p"),
            "mod" | "fmod" => of("a"),
            "abs" | "fract" | "wrap" | "pingpong" => of("x"),
            "vec" => {
                let c = [of("x"), of("y"), of("z")];
                c.iter().flatten().next().map(|f| (f.0, [0, 1, 2].map(|i| c[i].map_or(0.0, |(_, k)| k[i]))))
            }
            _ => None,
        };
        done.push(r);
    }
    done
}

/// Blender's XYZ euler as matrix rows.
fn euler(r: [f32; 3]) -> [[f32; 3]; 3] {
    let ((sx, cx), (sy, cy), (sz, cz)) = (r[0].sin_cos(), r[1].sin_cos(), r[2].sin_cos());
    [
        [cy * cz, sy * sx * cz - cx * sz, sy * cx * cz + sx * sz],
        [cy * sz, sy * sx * sz + cx * cz, sy * cx * sz - sx * cz],
        [-sy, cy * sx, cy * cx],
    ]
}

/// Whether an argument is a vector or colour; `vecs` from [`vecs`].
pub fn is_vec(g: &MatGraph, vecs: &[bool], a: &MatArg) -> bool {
    match a {
        MatArg::V(_) => true,
        MatArg::N { node, out: 0, comp: 0 } => vecs[*node as usize],
        MatArg::N { node, out, comp: 0 } => fun(&g.nodes[*node as usize].kind).is_some_and(|f| f.outs[*out as usize].1),
        _ => false,
    }
}

/// Whether the main result of each node is a vector or colour (one pass: a node's arguments come before it).
pub fn vecs(g: &MatGraph) -> Vec<bool> {
    let mut v: Vec<bool> = Vec::with_capacity(g.nodes.len());
    for n in &g.nodes {
        let w = if let Some(i) = INPUTS.iter().find(|i| i.0 == n.kind) {
            i.1
        } else if let Some(c) = n.kind.strip_prefix("mat_") {
            CHANNELS.iter().any(|x| x.0 == c && x.1)
        } else if let Some(f) = fun(&n.kind) {
            f.outs[0].1 || f.args.iter().any(|(k, t, _)| *t == crate::spec::Ty::A && n.arg(k).is_some_and(|a| is_vec(g, &v, a)))
        } else {
            false
        };
        v.push(w);
    }
    v
}

fn bools(g: &MatGraph) -> Vec<bool> {
    let mut v = Vec::with_capacity(g.nodes.len());
    for n in &g.nodes {
        let b = makes_bool(n, &v);
        v.push(b);
    }
    v
}

/// Whether a node is always 0 or 1, given the same of its arguments.
pub(crate) fn makes_bool(n: &MatNode, known: &[bool]) -> bool {
    let arg = |i: usize| match &n.args[i].1 {
        MatArg::F(x) => *x == 0.0 || *x == 1.0,
        MatArg::N { node, out: 0, .. } => known[*node as usize],
        _ => false,
    };
    match n.kind.as_str() {
        "lt" | "gt" | "compare" => true,
        "mul" | "max" | "min" => arg(0) && arg(1),
        "sub" => n.args[0].1 == MatArg::F(1.0) && arg(1),
        "mix" => arg(0) && arg(1) && arg(2) && n.args[3].1 == MatArg::Text("mix".into()),
        _ => false,
    }
}

type Out = (u8, MatArg);

/// One program for `outs`: instructions with physical registers.
fn assemble(c: &mut C, outs: &[Out], scale: &[(u8, f32)], words: &mut Vec<u32>, p: &mut Program, tables: &mut Vec<(u32, u32)>) -> Result<usize, MatError> {
    c.code.clear();
    c.done = vec![[None; 3]; c.g.nodes.len()];
    for (ch, a) in outs {
        let mut r = c.arg(a);
        if let Some((_, k)) = scale.iter().find(|s| s.0 == *ch) {
            r = match r {
                A::Imm(x) => A::Imm(x * k),
                r => c.emit(MUL, 0, vec![r, A::Imm(*k)], 0),
            };
        }
        c.code.push(L { op: OUT, mode: *ch, args: vec![r], flags: 0 });
    }
    if c.code.len() > MAX_OPS {
        return Err(MatError { at: 0, msg: format!("{} operations, the limit is {MAX_OPS}", c.code.len()), hint: "bake part of the look to an image".into() });
    }
    // last use of each virtual register, then a linear scan
    let mut last = vec![0usize; c.code.len()];
    for (i, l) in c.code.iter().enumerate() {
        l.args.iter().for_each(|a| if let A::R(v, _) = a { last[*v as usize] = i });
    }
    let mut free: Vec<u8> = (0..REGS as u8).rev().collect();
    let mut phys = vec![0u8; c.code.len()];
    for i in 0..c.code.len() {
        let l = c.code[i].clone();
        let mut imm = l.flags;
        let mut a = vec![];
        let at = (words.len() + 2) as u32;
        for (k, x) in l.args.iter().enumerate() {
            let w = match x {
                A::Imm(v) => {
                    imm |= 1 << k;
                    v.to_bits()
                }
                A::R(v, s) => phys[*v as usize] as u32 | (*s as u32) << 8,
                A::Raw(w) => *w,
                A::Table(t) => {
                    tables.push((at + k as u32, *t));
                    0
                }
                A::Image(t) => {
                    p.image_words.push((at + k as u32, *t));
                    0
                }
                A::Time(s) => {
                    imm |= 1 << k;
                    p.time.push((at + k as u32, *s));
                    0
                }
            };
            a.push(w);
        }
        let mut seen: Vec<u32> = vec![];
        for x in &l.args {
            if let A::R(v, _) = x {
                if last[*v as usize] == i && !seen.contains(v) {
                    seen.push(*v);
                    free.push(phys[*v as usize]);
                }
            }
        }
        let mut dst = 0;
        if l.op != OUT {
            let Some(r) = free.pop() else {
                return Err(MatError {
                    at: 0,
                    msg: format!("more than {REGS} values are needed at once"),
                    hint: "use fewer values in one expression, or fewer named values far from their use".into(),
                });
            };
            dst = r;
            phys[i] = r;
            if last[i] <= i {
                free.push(r);
            }
        }
        words.push(l.op as u32 | (dst as u32) << 8 | (l.mode as u32) << 16 | (a.len() as u32) << 24);
        words.push(imm);
        words.extend(a);
    }
    Ok(c.code.len())
}

/// Compile the graph of a material; `m` gives the values the graph does not set (`emit_strength=`).
///
/// ```
/// let mut m = kiln_ir::Material::new(kiln_ir::Id(1), "a");
/// let g = kiln_mat::graph("rough = noise(obj)", &[]).unwrap();
/// let p = kiln_mat::compile(&g, &m).unwrap();
/// assert_eq!((p.ops, p.channels), (3, 4)); // object position, noise, roughness
/// m.emit_strength = 2.0;
/// ```
pub fn compile(g: &MatGraph, m: &Material) -> Result<Program, MatError> {
    roomy(g, m, false)
}

/// [`compile`] for whoever asks about a surface point by point: opacity and bump are outputs of the one program too, so the noise they
/// share with the colours is worked out once. [`Program::surface`] gives the bump as number 4. What does not fit into one program
/// comes as `compile` has it, with [`Program::bump`].
///
/// ```
/// let m = kiln_ir::Material::new(kiln_ir::Id(0), "");
/// let g = kiln_mat::graph("n = obj.x*2; rough = n; bump = n*0.01", &[]).unwrap();
/// let at = kiln_mat::At { obj: [0.25, 0.0, 0.0], ..Default::default() };
/// let p = kiln_mat::whole(&g, &m).unwrap();
/// let o = p.surface(&at, &|_, _, _| [1.0; 4]);
/// assert_eq!((o[2].map(|v| v[0]), o[4].map(|v| v[0]), p.has_bump()), (Some(0.5), Some(0.005), false));
/// ```
pub fn whole(g: &MatGraph, m: &Material) -> Result<Program, MatError> {
    roomy(g, m, true).or_else(|_| compile(g, m))
}

fn roomy(g: &MatGraph, m: &Material, one: bool) -> Result<Program, MatError> {
    // `lower` recurses once per chained node, so MAX_NODES bounds the depth: give a long chain a stack that holds it.
    if g.nodes.len() > 200 {
        let big = std::thread::Builder::new().stack_size(256 << 20);
        let r = std::thread::scope(|s| big.spawn_scoped(s, || build(g, m, one)).ok().map(|h| h.join()));
        if let Some(r) = r {
            return r.unwrap_or_else(|e| std::panic::resume_unwind(e));
        }
    }
    build(g, m, one)
}

/// Whether the graph sets the emission of `m` or its strength, or reads the emission. Unlit and toon materials have none of
/// their own.
pub fn emits(g: &MatGraph, m: &Material) -> bool {
    if !takes(m, "emit") {
        return false;
    }
    g.out("emit").is_some() || g.out("emit_strength").is_some() || g.nodes.iter().any(|n| n.kind == "mat_emit")
}

/// `one`: no programs of their own for opacity and bump.
fn build(g: &MatGraph, m: &Material, one: bool) -> Result<Program, MatError> {
    let g = &*crate::with_pictures(g, m);
    let g2;
    let mut c = C { g, follows: follows(g), uses: uses(g), vecs: vecs(g), bools: bools(g), code: vec![], done: vec![], tables: vec![], images: vec![], cost: 0, own: 0, toon: m.toon.is_some(), worst: (0, String::new()), uses_gen: false };
    let mut p = Program { words: vec![0; HEADER], ..Program::default() };
    let num = |k: &str| CHANNELS.iter().find(|x| x.0 == k).expect("channel").2;
    let (mut main, mut alpha, mut bump) = (vec![], vec![], vec![]);
    for (k, a) in g.outs.iter().filter(|o| takes(m, &o.0)) {
        p.channels |= 1 << num(k);
        match k.as_str() {
            // the ramp of a toon material shades the emission
            "base" if m.toon.is_some() => main.push((num("emit"), a.clone())),
            "alpha" if !one => alpha.push((num(k), a.clone())),
            "bump" if !one => bump.push((num(k), a.clone())),
            "emit" | "emit_strength" => {}
            "relief" => p.channels &= !(1 << num(k)), // the mesh has it
            _ => main.push((num(k), a.clone())),
        }
    }
    // Emission is colour times strength, one output. The renderer keeps the material's own emission without its strength when a
    // graph sets or reads it, so the strength is applied here and nowhere else.
    let mut scale = vec![(num("aniso_rot"), 1.0 / 360.0)];
    if emits(g, m) {
        let mut t = g.clone();
        let col = g.out("emit").cloned().unwrap_or_else(|| {
            t.nodes.push(MatNode { kind: "mat_emit".into(), args: vec![] });
            MatArg::N { node: t.nodes.len() as u32 - 1, out: 0, comp: 0 }
        });
        let col = match g.out("emit_strength") {
            None | Some(MatArg::F(_)) => {
                scale.push((num("emit"), if let Some(MatArg::F(s)) = g.out("emit_strength") { *s } else { m.emit_strength }));
                col
            }
            Some(s) => {
                t.nodes.push(MatNode { kind: "mul".into(), args: vec![("a".into(), col), ("b".into(), s.clone())] });
                MatArg::N { node: t.nodes.len() as u32 - 1, out: 0, comp: 0 }
            }
        };
        main.push((num("emit"), col));
        g2 = t;
        c.vecs = vecs(&g2);
        c.follows = follows(&g2);
        c.uses = uses(&g2);
        c.bools = bools(&g2);
        c.g = &g2;
    }
    let mut tables = vec![];
    let mut words = std::mem::take(&mut p.words);
    for (part, outs) in [main, alpha, bump].iter().enumerate() {
        let pc = words.len() as u32;
        let cost = c.cost;
        let n = if outs.is_empty() { 0 } else { assemble(&mut c, outs, &scale, &mut words, &mut p, &mut tables)? };
        if part == 2 {
            c.cost += 2 * (c.cost - cost); // three samples
        }
        p.load += n as u32 * if part == 2 { 3 } else { 1 };
        if part == 1 {
            p.alpha_load = n as u32 + 8 * (c.cost - cost);
        }
        let at = [(6, 0), (1, 2), (3, 4)][part];
        words[at.0] = pc;
        words[at.1] = n as u32;
        if part == 0 {
            p.ops = n;
        }
    }
    if c.cost > MAX_COST {
        return Err(MatError {
            at: 0,
            msg: format!("too heavy: {} lattice lookups per point, the limit is {MAX_COST}", c.cost),
            hint: format!("the costliest node is {} ({}): lower its detail, use dim=3 without w, or feature=f1", c.worst.1, c.worst.0),
        });
    }
    let starts: Vec<u32> = c
        .tables
        .iter()
        .map(|t| {
            let s = words.len() as u32;
            words.extend(t.iter().map(|x| x.to_bits()));
            s
        })
        .collect();
    for (w, t) in tables {
        // read relative to the start of the program that uses it
        let pc = [6usize, 1, 3].iter().filter(|h| words[**h] <= w).map(|h| words[*h]).max().unwrap_or(0);
        words[w as usize] = starts[t as usize] - pc;
    }
    p.words = words;
    p.words[7] = c.own;
    p.images = std::mem::take(&mut c.images);
    p.uses_gen = c.uses_gen;
    p.load += 8 * c.cost;
    Ok(p)
}

/// The limits, checked when a graph is parsed.
pub(crate) fn check(g: &MatGraph) -> Result<(), MatError> {
    // `Blend`: with every channel
    compile(g, &Material { alpha: kiln_ir::AlphaMode::Blend, ..Material::new(kiln_ir::Id(0), "") }).map(|_| ())
}

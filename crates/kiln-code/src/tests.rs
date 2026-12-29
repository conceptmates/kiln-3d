use crate::check::*;
use crate::run::*;
use kiln_ir::code::{parse, parse_expr, CodeError};

struct T;
impl Env for T {
    fn key(&self, _: &str, k: &str) -> Result<(String, Want), (String, String)> {
        Ok((
            k.into(),
            match k {
                "pos" | "rot" | "size" => Want::Vec,
                "mat" | "name" => Want::Text,
                "r" => Want::Num,
                "nope" => return Err(("no key 'nope'".into(), "valid: pos".into())),
                _ => Want::Any,
            },
        ))
    }
    fn statement(&self, k: &str) -> bool {
        ["box", "obj", "mesh", "out"].contains(&k)
    }
    fn prop(&self, n: &str, k: &str) -> Option<Result<(bool, bool), (String, String)>> {
        (n == "Ball").then(|| {
            if k == "pos" {
                Ok((true, true))
            } else {
                Err((format!("no {k}"), "pos".into()))
            }
        })
    }
    fn thing(&self, n: &str) -> bool {
        n == "Ball"
    }
    fn inputs(&self) -> Vec<(&'static str, bool, bool)> {
        vec![
            ("time", false, false),
            ("i", false, false),
            ("pos", true, true),
            ("uv", true, true),
        ]
    }
    fn frames(&self) -> bool {
        true
    }
    fn names(&self) -> Vec<String> {
        vec!["Ball".into(), "box".into()]
    }
}

fn compile(src: &str, verts: bool) -> Result<Compiled, CodeError> {
    let lib = parse("fn twice(x) { return x*2 }\nfn boom(xs) { return xs[9] }").unwrap();
    let ps = vec![
        ("amp".to_string(), parse_expr("0.5").unwrap()),
        ("seed".into(), parse_expr("4").unwrap()),
    ];
    Compiled::new(&check(&T, &lib, &parse(src)?, &ps)?, verts)
}
fn typed(src: &str) -> crate::check::Prog {
    let lib = parse("fn twice(x) { return x*2 }").unwrap();
    let ps = vec![("amp".to_string(), parse_expr("0.5").unwrap())];
    check(&T, &lib, &parse(src).unwrap(), &ps).unwrap()
}
fn sandboxed(src: &str) -> Result<Compiled, CodeError> {
    Compiled::sandboxed(&typed(src), true)
}
const LIM: Limits = Limits {
    ms: 20_000,
    memory_mb: 64,
    calls: 5000,
    bytes: 1 << 20,
};
/// For code that never ends; the others must not depend on how busy the machine is.
const SHORT: Limits = Limits { ms: 300, ..LIM };
fn run(src: &str) -> Result<Vec<Made>, CodeError> {
    compile(src, false)?.start(LIM).main()
}
fn val(e: &str) -> Val {
    let r = run(&format!("out({e})")).unwrap_or_else(|x| panic!("{e}: {x:?}"));
    r[0].vals[0].clone()
}
fn num(e: &str) -> f64 {
    match val(e) {
        Val::Num(v) => v,
        v => panic!("{e}: {v:?}"),
    }
}
fn e(src: &str) -> String {
    let e = run(src).unwrap_err();
    format!("{}: {} ({})", e.at, e.msg, e.hint)
}

#[test]
fn expressions_match_the_expression_language() {
    use kiln_ir::expr;
    // the same text gives the same value in rule lines and in code
    for s in [
        "1 + 2*3 - 4/2",
        "-(1-3)*2",
        "5 % 3",
        "-5 % 3",
        "1/0",
        "7 % 0",
        "2e-1",
        "x < 0.5 ? 1 : 2",
        "x < 0.5 && p.z > 5 ? 1 : 2",
        "x || 0",
        "!x",
        "sin(x*9)",
        "cos(x*9)",
        "tan(x)",
        "asin(x)",
        "acos(2)",
        "atan(x)",
        "atan2(x, 3)",
        "abs(-x)",
        "sign(-x)",
        "floor(-x)",
        "ceil(x)",
        "round(2.5)",
        "round(-2.5)",
        "fract(3.25)",
        "sqrt(x)",
        "sqrt(-1)",
        "exp(x)",
        "log(x)",
        "log(-1)",
        "pow(x, 3)",
        "pow(-2, 0.5)",
        "pow(2, -1.5)",
        "min(x, 1)",
        "max(x, 1)",
        "clamp(3, 0, x)",
        "mix(1, 5, x)",
        "step(1, x)",
        "smoothstep(0, 1, x)",
        "smoothstep(1, 1, x)",
        "length(p)",
        "dot(p, p)",
        "distance(p, vec3(0))",
        "noise(p*0.37)",
        "fbm(p*0.37, 4)",
        "fbm(p*0.37)",
        "white(p)",
        "p.y",
    ] {
        let p = expr::compile(
            &expr::parse(&format!("v = {s}")).unwrap(),
            &[("x", expr::Ty::Num), ("p", expr::Ty::Vec)],
            &[("v", expr::Ty::Num)],
        )
        .unwrap();
        let mut r = p.regs::<1>();
        p.run(&[[[0.25]; 3], [[1.0], [2.0], [3.0]]], &mut r);
        let made = run(&format!("x = 0.25; p = [1, 2, 3]; out({s})"))
            .unwrap_or_else(|x| panic!("{s}: {x:?}"));
        let Val::Num(b) = made[0].vals[0] else {
            panic!("{s}: {made:?}")
        };
        let a = p.out(&r, 0)[0][0] as f64;
        assert!((a - b).abs() < 2e-5 * a.abs().max(1.0), "{s}: {a} {b}");
    }
    assert_eq!(val("cross([1,0,0], [0,1,0])"), Val::Vec([0.0, 0.0, 1.0]));
    assert_eq!(val("#f00 * 2"), Val::Vec([2.0, 0.0, 0.0]));
    assert_eq!(val("normalize([0,0,5])"), Val::Vec([0.0, 0.0, 1.0]));
    for x in [0.0f64, 1e-9, 0.7, 1.6, 3.2, -8.1, 100.5, 12345.678] {
        assert!(
            (num(&format!("sin({x})")) - x.sin()).abs() < 1e-14
                && (num(&format!("cos({x})")) - x.cos()).abs() < 1e-14,
            "{x}"
        );
    }
}

#[test]
fn language() {
    let r = |s: &str| match &run(s)
        .unwrap_or_else(|x| panic!("{s}: {x:?}"))
        .last()
        .unwrap()
        .vals[0]
    {
        Val::Num(v) => *v,
        v => panic!("{v:?}"),
    };
    assert_eq!(
        r("x = 0\nfor i in 0..5 { if i == 3 { continue }\n x += i }\nout(x)"),
        7.0
    );
    assert_eq!(r("n = 0\nfor t in 0..1 step 0.1 { n += 1 }\nout(n)"), 10.0);
    assert_eq!(r("n = 0\nfor t in 0..=1 step 0.1 { n += 1 }\nout(n)"), 11.0);
    assert_eq!(
        r("s = 0; for i in 5..0 step -1 { s = s*10 + i }; out(s)"),
        54321.0
    );
    assert_eq!(
        r("fn fib(n) { if n < 2 { return n }; return fib(n-1) + fib(n-2) }\nout(fib(20))"),
        6765.0
    );
    assert_eq!(
        r("xs = []\nfor i in 0..100 { xs.push(i*i) }\nout(xs[-1] + xs[3] + xs.count)"),
        9910.0
    );
    assert_eq!(r("fn fill(xs, n) { for i in 0..n { xs.push([i,0,0]) } }\nps = []; fill(ps, 4); out(ps[3].x)"), 3.0);
    assert_eq!(
        r("a = {p=[1,2,3], n=1}; a.p.y = 9; a.n += 4; b = a; out(b.p.y + a.n)"),
        14.0
    );
    assert_eq!(
        r("xs = [[1,2,3],[4,5,6]]; xs[1].z += 1; xs[0] *= 2; out(xs[1].z + xs[0].x)"),
        9.0
    );
    assert_eq!(
        r("n = 0; while 1 { n++; if n > 9 { break } }; out(n)"),
        10.0
    );
    assert_eq!(
        r("total = 0\nfn add(k) { total += k }\nadd(2); add(3)\nout(total)"),
        5.0
    );
    assert_eq!(
        r("a = 1\nfn f() { a = 7; return a }\nb = f(); out(a*10 + b)"),
        17.0
    );
    assert_eq!(
        r("fn ap(f, x) { return f(x) }\nfn sq(x) { return x*x }\nout(ap(sq, 5) + ap(twice, 1))"),
        27.0
    );
    assert_eq!(
        r("s = 0; for k, v in [10, 20] { s += k*v }; for v in [[1,2,3]] { s += v.z }; out(s)"),
        23.0
    );
    assert_eq!(
        r("fn f(a, b=a_, c=3) { return a*100 + b*10 + c }\na_ = 2\nout(f(1, c=5))"),
        125.0
    );
    assert_eq!(r("out(\"ab\" + 1 == \"ab1\" ? 1 : 0)"), 1.0);
    assert_eq!(
        r("xs = [1,2,3,4]; xs.cut(2); y = xs.pop(); out(y*10 + xs.count)"),
        21.0
    );
    assert_eq!(
        r("v = [5,6,7]; s = 0; for i in 0..3 { s = s*10 + v[i] }; out(s)"),
        567.0
    );
    assert_eq!(val("\"Leaf{1+1}-{0.5}\""), Val::Str("Leaf2-0.5".into()));
    assert_eq!(
        val("[[0,1,2,3],[3,4,0],[1,2]]"),
        Val::List(vec![
            Val::Nums(vec![0.0, 1.0, 2.0, 3.0]),
            Val::Nums(vec![3.0, 4.0, 0.0]),
            Val::Nums(vec![1.0, 2.0])
        ])
    );
    assert_eq!(val("list(1, 2, 3)"), Val::Nums(vec![1.0, 2.0, 3.0]));
    // the seed parameter starts the random numbers; the same text gives the same numbers
    let a = run("for i in 0..50 { out(rand(2, 3)) }").unwrap();
    assert_eq!(a, run("for i in 0..50 { out(rand(2, 3)) }").unwrap());
    assert!(
        a.iter()
            .all(|m| matches!(m.vals[0], Val::Num(v) if (2.0..3.0).contains(&v)))
            && a[0] != a[1]
    );
    // calls: bare names, things, lists and records
    let m = run("a = box(size=2, mat=Red)\nobj(Kid, parent=a, pos=[amp,0,1], mat=[Red, Blue], frames=0..9)\nmesh(M, verts=[[0,0,0]], data={n=1})").unwrap();
    assert_eq!(m[0].vals, [Val::Vec([2.0; 3]), Val::Str("Red".into())]);
    assert_eq!(m[1].vals[1..3], [Val::Thing(0), Val::Vec([0.5, 0.0, 1.0])]);
    assert_eq!(m[1].vals[4], Val::Str("0..9".into()));
    assert_eq!(m[2].vals[1], Val::Vecs(vec![[0.0; 3]]));
}

#[test]
fn mistakes_have_a_place_and_a_fix() {
    let has = |s: &str, w: &str| {
        let m = e(s);
        assert!(m.contains(w), "{s}\n  {m}\n  want {w}");
    };
    has(
        "x = siin(1)",
        "4: unknown function 'siin' (did you mean sin(...)?)",
    );
    has("x = 1\ny = xx + 1", "10: unknown name 'xx'");
    has("x = Math.PI", "no Math.");
    has(
        "x = 1; x = [1,2,3]",
        "'x' is a number, this is a vector (start it as a vector: x = vec3(0), or use .x)",
    );
    has("box(nope=1)", "4: no key 'nope'");
    has("box(pos=\"a\", pos=1)", "second pos=");
    has("p = [1,2,3]; p.push(4)", "use list(a, b, c)");
    has(
        "xs = [1,2,3,4]\ny = xs[7]",
        "no item 7: the list has 4 (valid: 0..4; the last one is xs[-1])",
    );
    has(
        "v = [1,2]\ny = v[2+3]",
        "15: no part 5: a vector has 0, 1 and 2 ([1, 2] is a vector; list(1, 2)",
    );
    has("xs = [1,2,3,4]\ny = xs[7]", "21:");
    has("xs = []\nxs.pop()", "pop from an empty list");
    let c = compile("while 1 { }", false).unwrap();
    let r = c.start(SHORT).main().unwrap_err().msg;
    assert!(r.contains("still running after 0.3 s"), "{r}");
    has(
        "fn f(n) { return f(n+1) }\nout(f(0))",
        "too deeply (stop the recursion",
    );
    has(
        "xs = []; while 1 { xs.push([1,2,3]) }",
        "out of memory (limit 64 MB)",
    );
    has(
        "s = \"ab\"; while 1 { s += s }",
        "out of memory (limit 64 MB)",
    );
    has("while 1 { box() }", "too many things (more than 5000)");
    has(
        "xs = []; for i in 0..100000 { xs.push([1,2,3]) }\nout(xs)",
        "too much data",
    );
    has("xs = []; xs.push(xs)", "an item of this list");
    has("for i in 0..1 step 0 { }", "a range step of 0");
    has(
        "fn f(x) { if x > 1 { return \"a\" } }\ny = f(0)",
        "ended without return",
    );
    has("if 0 { xs = [1] }\nfor x in xs { }", "never set");
    has(
        "y = boom([1,2,3,4])",
        "4: no item 9: the list has 4 in boom",
    );
    has("fn box(x) { }", "already a Kiln function");
    has("x = f(1)\nfn f(a, b) { return a }", "f needs 'b' (f(a, b))");
    has("break", "belong in a loop");
    has("time = 3", "'time' cannot be set (settable: pos uv)");
    has("Ball.pso = 1", "no pso");
    has("x = 0/0 > 1; y = nan", "unknown name 'nan'");
    has("a = \"x\" * 2", "text has only + and ==");
}

#[test]
fn frames_keep_state_and_set_things() {
    let c = compile(
        "state v = 1\nv *= 2\nBall.pos.z = v + time\nBall.pos.x += 1",
        false,
    )
    .unwrap();
    let mut r = c.start(LIM);
    let (b, t) = (
        c.slots.iter().position(|s| s.thing.is_some()).unwrap(),
        c.slots.iter().position(|s| s.key == "time").unwrap(),
    );
    assert!(c.slots[b].read && c.slots[b].write && !c.slots[t].write);
    for k in 0..3 {
        r.set(t, [k as f64, 0.0, 0.0]);
        r.set(b, [5.0, 0.0, 0.0]);
        r.main().unwrap();
        assert_eq!(r.get(b), [6.0, 0.0, (2 << k) as f64 + k as f64]);
    }
}

#[test]
fn vertices_do_not_depend_on_the_split() {
    let c = sandboxed("fn wob(a) { return sin(a.x*3 + time) }\nif i % 7 == 0 { k = 1 }\npos.z += amp*wob(pos) + rand()*0.1 + k; uv = [pos.x, i]\nif pos.x > 5 { return }\npos.y = 9").unwrap();
    let n = 1000usize;
    let pos: Vec<f32> = (0..n * 3).map(|k| (k % 97) as f32 * 0.1).collect();
    let uv = vec![0f32; n * 2];
    let go = |parts: &[usize]| {
        let (mut p, mut u) = (vec![0f32; n * 3], vec![0f32; n * 2]);
        let mut a = 0;
        for &k in parts {
            let mut r = c.start(LIM);
            r.load(
                k,
                [&pos[a * 3..(a + k) * 3], &[], &uv[a * 2..(a + k) * 2], &[]],
            )
            .unwrap();
            for _ in 0..2 {
                r.verts(a as u32, k as u32).unwrap();
            }
            r.column(0, &mut p[a * 3..(a + k) * 3]);
            r.column(2, &mut u[a * 2..(a + k) * 2]);
            a += k;
        }
        (p, u)
    };
    let whole = go(&[n]);
    assert_eq!(whole, go(&[1, 333, 666]));
    assert_eq!(whole.1[5 * 2 + 1], 5.0);
    let z = |i: usize| {
        whole.0[i * 3 + 2] as f64 - pos[i * 3 + 2] as f64 - 0.5 * (pos[i * 3] as f64 * 3.0).sin()
    };
    assert!(
        (1.0..1.1).contains(&z(0)) && (0.0..0.1).contains(&z(1)),
        "{} {}",
        z(0),
        z(1)
    );
}

#[test]
fn arithmetic_vertex_code_is_the_same_without_the_sandbox() {
    let n = 200usize;
    let pos: Vec<f32> = (0..n * 3)
        .map(|k| ((k * 37) % 97) as f32 * 0.1 - 4.0)
        .collect();
    let uv: Vec<f32> = (0..n * 2).map(|k| ((k * 11) % 50) as f32 * 0.02).collect();
    for src in [
        "pos.z += amp*sin(pos.x*3 + time*2)*cos(pos.y)",
        "fn wob(a) { k = a.x*3; return sin(k + time) }\nif i % 7 == 0 { k = 1 }\npos.z += amp*wob(pos) + twice(k); uv = [pos.x, i]\nif pos.x > 1 { return }\npos.y = 9",
        "fn f(x) { if x > 1 { return 2 } else if x > 0 { return x*x }\n return -x }\npos.x = f(pos.x) + f(pos.y)",
        "for k, w in [[1, 0.2, 0], [2.5, 0.1, 1]] { pos.z += w.y*sin(pos.x*w.x + time*(k + 1)) }",
        "h = 0; a = 1\nfor k in 0..4 { h += a*noise(pos*2**k); a *= 0.5 }\npos += normalize(pos)*h",
        "waves = [{a: 0.1, f: 2}, {a: 0.05, f: 7}]\nfor w in waves { pos.z += w.a*sin(pos.y*w.f) }\npos.x += waves[-1].a*waves.count",
        "pos = pos.zyx*2 + 1; pos.y -= length(pos) + length(pos.xy)",
        "pos = mix(pos, cross(pos, [0, 0, 1]), smoothstep(0, 1, uv.x)) + curl(pos)*0.1 + white(pos)",
        "t = pos.x > 0 && !(pos.y < 1) || i < 5 ? 1 : 2\npos.z = t + pos[1] + fbm(pos, 3) + radians(90) + atan2(pos.y, pos.x)",
        "for k in 0..=1 step 0.25 { pos.x += k }\npos.y = clamp(pos.y, -1, 1); pos.z = max(pos.z, 0) + min(uv.y, 0.5) + (pos.x % 3) + round(pos.y) + sign(pos.x)",
    ] {
        let p = typed(src);
        let f = crate::flat::Flat::new(&p).unwrap_or_else(|| panic!("not flat: {src}"));
        let c = Compiled::sandboxed(&p, true).unwrap();
        let mut r = c.start(LIM);
        r.load(n, [&pos, &[], &uv, &[]]).unwrap();
        let time = |i: usize| if c.slots[i].key == "time" { [0.7; 3] } else { [0.0; 3] };
        (0..c.slots.len()).for_each(|i| r.set(i, time(i)));
        r.verts(3, n as u32).unwrap();
        let wide = |k: usize| if c.slots.iter().any(|s| s.write && s.key == crate::gen::ATTRS[k].0) { n * crate::gen::ATTRS[k].1 as usize } else { 0 };
        let mut got = vec![0f32; wide(0) + wide(2)];
        f.run(3, n, c.slots.len(), time, [&pos, &[], &uv, &[]], &mut got);
        let mut want = got.clone();
        r.column(0, &mut want[..wide(0)]);
        if wide(2) > 0 {
            r.column(2, &mut want[wide(0)..]);
        }
        for (k, (a, b)) in got.iter().zip(&want).enumerate() {
            assert!((a - b).abs() < 2e-4 * b.abs().max(1.0), "{src}\n{k}: {a} {b}");
        }
        // any split gives the same bytes
        let mut two = vec![0f32; got.len()];
        if wide(2) == 0 {
            for (a, b) in [(0, 77), (77, n)] {
                f.run(3 + a, b - a, c.slots.len(), time, [&pos[a * 3..b * 3], &[], &uv[a * 2..b * 2], &[]], &mut two[a * 3..b * 3]);
            }
            assert_eq!(got, two);
        }
    }
    // what may loop long, fail or ask for a random number stays in the sandbox
    for src in [
        "while pos.x < 0 { pos.x += 1 }",
        "for k in 0..i { pos.x += 1 }",
        "pos.x = rand()",
        "xs = [1, 2, 3]; pos.x = xs[i]",
        "for k in 0..60 { for j in 0..60 { pos.x += sin(pos.y*k + j) } }",
        "fn f(x) { return x < 1 ? 0 : f(x - 1) }\npos.x = f(i)",
        "pos.x = [1, 2, 3][7]",
    ] {
        assert!(crate::flat::Flat::new(&typed(src)).is_none(), "{src}");
    }
}

// ---------------------------------------------------------------- scenes

use crate::lower::{lower, Host, Stat};
use kiln_ir::{Id, MeshSrc, ObjKind, Prop, Scene, Track};

fn sample(t: &Track, f: f32) -> Vec<f32> {
    let w = t.width();
    let i = t.times.partition_point(|x| *x <= f).clamp(1, t.times.len()) - 1;
    let j = (i + 1).min(t.times.len() - 1);
    let u = if j > i {
        ((f - t.times[i]) / (t.times[j] - t.times[i])).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (0..w)
        .map(|k| t.values[i * w + k] * (1.0 - u) + t.values[j * w + k] * u)
        .collect()
}
fn cube() -> kiln_ir::MeshData {
    let v = |i: usize| {
        [
            (i & 1) as f32 - 0.5,
            (i >> 1 & 1) as f32 - 0.5,
            (i >> 2) as f32 - 0.5,
        ]
    };
    let q = [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ];
    let n = [
        [0.0, 0.0, -1.0],
        [0.0, 0.0, 1.0],
        [0.0, -1.0, 0.0],
        [0.0, 1.0, 0.0],
        [-1.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
    ];
    let mut p = kiln_ir::PrimData::default();
    for (f, n) in q.iter().zip(n) {
        let a = p.positions.len() as u32;
        p.positions.extend(f.map(v));
        p.normals.extend([n; 4]);
        p.indices.extend([a, a + 1, a + 2, a, a + 2, a + 3]);
    }
    kiln_ir::MeshData { prims: vec![p] }
}
fn low(src: &str) -> Result<(Scene, Vec<Stat>), String> {
    low_at(src, None)
}
fn low_at(src: &str, frames: Option<(i32, i32)>) -> Result<(Scene, Vec<Stat>), String> {
    let s = kiln_lang::parse(src).map_err(|e| e[0].to_string())?;
    let tracks = s.clips.iter().flat_map(|c| c.tracks.clone()).collect();
    let mut mesh = |m: &kiln_ir::Mesh| match &m.src {
        MeshSrc::Inline(d) => Ok((**d).clone()),
        _ => Ok(cube()),
    };
    lower(
        &s,
        &mut Host {
            mesh: &mut mesh,
            tracks,
            sample: &sample,
            dir: None,
            cache: None,
            draw: Some(&|w, px, p| Ok(format!("{p:?}-{w}x{}.png", px.len() / w))),
            frames,
        },
    )
    .map_err(|e| e[0].to_string())
}
fn ok(src: &str) -> Scene {
    low(src).unwrap_or_else(|e| panic!("{e}\n{src}")).0
}
fn no(src: &str) -> String {
    low(src).err().unwrap_or_else(|| panic!("no error: {src}"))
}

#[test]
fn build_code_makes_every_kind_of_thing() {
    let s = ok("scene s\nmat Concrete base=0.5,0.5,0.5\nobj City pos=0,0,1\n\
code City seed=4 {\n  for i in 0..200 { box(pos=[rand(-20,20), rand(-20,20), 0], size=[1, 1, rand(2,12)], mat=Concrete) }\n\
  red = mat(Red, base=#f00, rough=0.3)\n  b = sphere(Ball, r=0.4, pos=[0, 0, 3], mat=red)\n  sphere(color=#0f0, metal=1); sphere(color=#0f0, metal=1)\n\
  light(sun, strength=3, rot=[40, 0, 0]); light(Key, area, power=200, size=[1, 2], pos=[2, 0, 4])\n  cam(Eye, pos=[0, -8, 2], rot=[80, 0, 0], lens=40)\n\
  key(b, 0, pos=[0, 0, 3], scale=1); key(Ball, 10, pos=[0, 0, 5], ease=smooth, scale=2); key(Ball, 30, pos=[0, 0, 3])\n\
  world(color=[0.1, 0.1, 0.2])\n  timeline(frames=\"0..30\")\n  copies(b, pos=[[1, 0, 0], [2, 0, 0]], scale=[1, 2])\n  kiln(\"obj Extra pos=0,0,9\")\n\
  body(Ball, active, mass=2)\n  log(\"made\", 200)\n}\n");
    let o = |n: &str| {
        s.objects
            .iter()
            .find(|o| o.name == n)
            .unwrap_or_else(|| panic!("{n}"))
    };
    assert_eq!(
        s.objects
            .iter()
            .filter(|x| x.name.starts_with("City.") && x.parent == Some(o("City").id))
            .count(),
        200 + 2 + 1 + 2
    );
    assert_eq!(s.materials.len(), 3);
    assert_eq!(
        s.meshes.len(),
        3,
        "{:?}",
        s.meshes.iter().map(|m| &m.name).collect::<Vec<_>>()
    );
    assert!(matches!(&o("Key").kind, ObjKind::Light(l) if l.power == 200.0));
    assert!(matches!(&o("Eye").kind, ObjKind::Camera(c) if c.lens == 40.0));
    assert_eq!(s.timeline.end, 30);
    assert!(s.has_phys() && s.objects.iter().any(|o| o.name == "Extra"));
    let t = s
        .clips
        .iter()
        .flat_map(|c| &c.tracks)
        .find(|t| t.prop == Prop::Pos)
        .unwrap();
    assert_eq!((t.times[0], *t.times.last().unwrap()), (0.0, 30.0));
    assert_eq!(sample(t, 10.0), [0.0, 0.0, 5.0]);
    assert!((sample(t, 20.0)[2] - 4.0).abs() < 1e-5);
    // the same block gives the same scene
    assert_eq!(
        low("code A seed=2 { box(size=rand()) }").unwrap().0,
        low("code A seed=2 { box(size=rand()) }").unwrap().0
    );
}

#[test]
fn meshes_from_arrays() {
    let s = ok("mat A\nmat B\ncode M {\n  fn grid2() { return 1 }\n  fn circle(r) { return r }\n  log(circle(grid2()))\n  m = mesh(Tent, verts=[[0,0,0],[1,0,0],[1,1,0],[0,1,0],[0.5,0.5,1]], faces=[[0,3,2],[0,2,1],[0,1,4],[1,2,4],[2,3,4],[3,0,4]], slots=[0,0,1,1,1,1], mat=[A,B])\n\
  obj(mesh=m, pos=[0,0,1])\n  obj(Vase, mesh=lathe([[0.1,0],[0.4,0.3],[0.2,1]], n=32), mat=A)\n  obj(mesh=extrude([[0,0],[2,0],[2,1],[1,0.2],[0,1]], 0.3))\n\
  obj(mesh=tube(curve([[0,0,0],[1,0,1],[2,1,0]]), r=0.1))\n  obj(mesh=extrude([[0,1],[1,0.2],[2,1],[2,0],[0,0]], 0.3)); obj(mesh=sweep([[0,0.1],[0.1,-0.1],[-0.1,-0.1]], [[0,0,0],[0,0,1],[0,1,3]]))\n\
  obj(mesh=lathe([[0,1],[0.3,0.9],[0.3,0]]))\n  fn hill(u, v) { return [u, v, noise([u*3, v*3, 0])] }\n  obj(mesh=surface(hill, 20, 10))\n\
  obj(mesh=join(moved(grid(2, 4, 4), pos=[0,0,1]), grid()))\n}\n");
    let tent = s.meshes.iter().find(|m| m.name == "Tent").unwrap();
    let MeshSrc::Inline(d) = &tent.src else {
        panic!()
    };
    assert_eq!(
        (
            d.prims.len(),
            tent.mats.len(),
            d.prims[0].indices.len(),
            d.prims[1].indices.len()
        ),
        (2, 2, 6, 12)
    );
    assert_eq!(d.prims[0].normals[0], [0.0, 0.0, -1.0]);
    for m in &s.meshes {
        let MeshSrc::Inline(d) = &m.src else { panic!() };
        for p in &d.prims {
            assert!(
                p.normals
                    .iter()
                    .all(|n| (n.iter().map(|x| x * x).sum::<f32>() - 1.0).abs() < 1e-3),
                "{}",
                m.name
            );
            assert!(p.indices.iter().all(|i| (*i as usize) < p.positions.len()));
        }
    }
    // closed shapes point outwards: their signed volume is positive
    for (n, want) in [
        ("M.2.mesh", 0.3 * 1.2),
        ("M.3.mesh", 0.05),
        ("M.4.mesh", 0.36),
        ("M.5.mesh", 0.05),
        ("M.6.mesh", 0.2),
    ] {
        let m = s.meshes.iter().find(|m| m.name == n).unwrap_or_else(|| {
            panic!("{:?}", s.meshes.iter().map(|m| &m.name).collect::<Vec<_>>())
        });
        let MeshSrc::Inline(d) = &m.src else { panic!() };
        let v: f32 = d.prims[0]
            .indices
            .chunks(3)
            .map(|t| {
                let [a, b, c] = [0, 1, 2].map(|k| d.prims[0].positions[t[k] as usize]);
                (a[0] * (b[1] * c[2] - b[2] * c[1])
                    + a[1] * (b[2] * c[0] - b[0] * c[2])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]))
                    / 6.0
            })
            .sum();
        assert!(v > want * 0.95, "{n}: {v}");
    }
}

#[test]
fn frame_code_moves_things() {
    let s = ok("timeline fps=10 frames=0..20\nmesh c cube size=1\nobj Ball mesh=c pos=0,0,1\nobj Still mesh=c\nlight Lamp point power=10\nclip k\ntrack k Ball.pos linear 0:0,0,1 20:2,0,1\n\
code Bob frame amp=2 { Ball.pos.z += amp*sin(time); Lamp.power = Ball.pos.x*100; Still.pos.x = 3; Ball.rot.z = frame*90 }\n");
    let tr = |n: &str, p: Prop| {
        let id = s.objects.iter().find(|o| o.name == n).unwrap().id;
        let v: Vec<&Track> = s
            .clips
            .iter()
            .flat_map(|c| &c.tracks)
            .filter(|t| t.target == id && t.prop == p)
            .collect();
        assert!(v.len() < 2);
        v.first().copied()
    };
    let p = sample(tr("Ball", Prop::Pos).unwrap(), 10.0);
    assert!(
        (p[0] - 1.0).abs() < 1e-5 && (p[2] as f64 - (1.0 + 2.0 * 1f64.sin())).abs() < 1e-5,
        "{p:?}"
    );
    // code reads the keys of the scene
    assert_eq!(sample(tr("Lamp", Prop::Power).unwrap(), 20.0), [200.0]);
    assert!(
        (sample(tr("Ball", Prop::Rot).unwrap(), 20.0)[2] - (1800f32).to_radians()).abs() < 1e-3
    );
    assert!(tr("Still", Prop::Pos).is_none());
    assert_eq!(
        s.objects.iter().find(|o| o.name == "Still").unwrap().xf.pos,
        [3.0, 0.0, 0.0]
    );
    // one block over many things, and state
    let s = ok("timeline fps=10 frames=0..5\ncode Row { for i in 0..4 { box(pos=[i, 0, 0]) } }\ncode Up frame on=Row { pos.z = i + n*frame }\ncode Fall sim on=Row.1 { state v = 0; v += 1; pos.y += v }\n");
    let t = |k: usize, p: Prop| {
        s.clips
            .iter()
            .flat_map(|c| &c.tracks)
            .find(|t| t.target == s.objects[k].id && t.prop == p)
            .cloned()
            .unwrap()
    };
    assert_eq!(sample(&t(3, Prop::Pos), 5.0), [3.0, 0.0, 23.0]);
    assert_eq!(sample(&t(0, Prop::Pos), 5.0), [0.0, 21.0, 20.0]);
}

#[test]
fn verts_code_bends_meshes() {
    let src = "timeline fps=10 frames=0..4\nmesh c cube size=1\nobj Sea mesh=c\nobj Sea2 mesh=c\ncode Wave verts on=Sea,Sea2 amp=0.5 { pos.z += amp*pos.x*time; color = [i/n, 0, 0] }\n";
    let s = ok(src);
    let id = |o: usize| match &s.objects[o].kind {
        ObjKind::Mesh(m) => m.mesh,
        _ => panic!(),
    };
    assert_eq!(id(0), id(1));
    let MeshSrc::Inline(d) = &s.mesh(id(0)).unwrap().src else {
        panic!()
    };
    let p = &d.prims[0];
    assert_eq!((p.targets.len(), p.colors[12][0]), (4, 0.5));
    let k = p
        .positions
        .iter()
        .position(|p| *p == [0.5, 0.5, 0.5])
        .unwrap();
    assert!((p.targets[3].positions[k][2] - 0.5 * 0.5 * 0.4).abs() < 1e-6);
    // the top leans: its normal follows, still flat over the face
    let top = p
        .normals
        .iter()
        .position(|n| *n == [0.0, 0.0, 1.0])
        .unwrap();
    assert!(p.targets[3].normals[top][0] < -0.1);
    // a second block works on the result of the first
    let s2 = ok(&format!("{src}code Up verts on=Sea {{ pos.z += 1 }}\n"));
    let ObjKind::Mesh(m) = &s2.objects[0].kind else {
        panic!()
    };
    let MeshSrc::Inline(d2) = &s2.mesh(m.mesh).unwrap().src else {
        panic!()
    };
    let z = |d: &kiln_ir::MeshData, f: usize| {
        d.prims[0].positions[k][2] + d.prims[0].targets[f].positions[k][2]
    };
    assert!((z(d2, 3) - z(d, 3) - 1.0).abs() < 1e-5);
    let note = low(src).unwrap().1.remove(0).log.join(" ");
    assert!(note.contains("a material with vcol=true"), "{note}");
    // without time there are no shape keys
    let s3 = ok("mesh c cube size=1\nobj A mesh=c\ncode B verts on=A { pos *= 2 }");
    assert!(
        s3.clips.is_empty()
            && matches!(&s3.meshes[1].src, MeshSrc::Inline(d) if d.prims[0].targets.is_empty() && d.prims[0].positions[0] == [-1.0; 3])
    );
}

/// The last ring of a closed tube meets the first one without a turn.
#[test]
fn closed_tubes_have_no_seam() {
    let s = ok("code A {\n  p = []\n  for i in 0..120 { a = tau*i/120; p.push([(2 + cos(3*a))*cos(2*a), (2 + cos(3*a))*sin(2*a), sin(3*a)]) }\n  obj(K, mesh=tube(p, r=0.2, n=16, closed=true))\n}");
    let MeshSrc::Inline(d) = &s.meshes[0].src else {
        panic!()
    };
    let p = &d.prims[0].positions;
    assert_eq!(p.len(), 120 * 16);
    let gap = |a: usize, b: usize| {
        (0..16)
            .map(|i| {
                (0..3)
                    .map(|k| (p[a * 16 + i][k] - p[b * 16 + i][k]).powi(2))
                    .sum::<f32>()
            })
            .fold(0.0, f32::max)
    };
    let most = (0..119).map(|j| gap(j, j + 1)).fold(0.0, f32::max);
    assert!(gap(119, 0) < most * 1.05, "{} {most}", gap(119, 0));
}

/// A drawn line: as wide as it says, thin at its ends, off its way by the wobble only, and it grows from its start.
#[test]
fn strokes_are_drawn_lines() {
    let line = |more: &str| {
        let s = ok(&format!(
            "code A {{ obj(K, mesh=stroke([[0,0,0],[0,0,1],[0,0,2]], width=0.1, n=8{more})) }}"
        ));
        let MeshSrc::Inline(d) = &s.meshes[0].src else {
            panic!()
        };
        let rings: Vec<([f32; 3], f32)> = d.prims[0]
            .positions
            .chunks(8)
            .map(|r| {
                let mid = [0, 1, 2].map(|k| r.iter().map(|p| p[k]).sum::<f32>() / 8.0);
                let d2 = (0..3).map(|k| (r[0][k] - mid[k]).powi(2)).sum::<f32>();
                (mid, d2.sqrt())
            })
            .collect();
        rings
    };
    let even = line(", taper=0");
    let (first, last) = (even[0], *even.last().unwrap());
    assert!(first.1 < 1e-5 && last.1 < 1e-5, "round ends: {first:?} {last:?}");
    assert!(first.0[2].abs() < 1e-5 && (last.0[2] - 2.0).abs() < 1e-5);
    assert!((even[even.len() / 2].1 - 0.05).abs() < 1e-4);
    let thin = line("");
    assert!(thin[3].1 < 0.6 * even[3].1 && (thin[thin.len() / 2].1 - 0.05).abs() < 1e-4);
    let (a, b) = (line(", wobble=0.03"), line(", wobble=0.03, seed=5"));
    let off = a.iter().map(|r| r.0[0].abs().max(r.0[1].abs())).fold(0.0, f32::max);
    assert!(off > 0.004 && off <= 0.031, "{off}");
    assert!(a != b && a == line(", wobble=0.03"));

    // a point 0.05 beside the middle of the line, at half its way
    let (_, st) = low("code A {
  fn d(k, boil, beat) { return drawn([0.05,0,1], [1,0,0], [0.5,0.05], part=k, boil=boil, beat=beat) }
          still = length(d(1, 0.01, 2.9) - d(1, 0.01, 2))
  moved = length(d(1, 0.01, 3) - d(1, 0.01, 2))
          log(d(0, 0, 0), d(0.4, 0, 0), d(0.6, 0, 0), d(1, 0, 0), still, moved > 0.0001 && moved < 0.04)
}")
    .unwrap();
    assert_eq!(st[0].log, ["0,0,1 0,0,1 0.05,0,1 0.05,0,1 0 1"]);
}

#[test]
fn names_to_choose_from() {
    let s = ok("mat Red\nmat Blue\ncode A { for i in 0..3 { box(mat=i == 0 ? Red : i == 1 ? Blue : \"Red\") } }");
    let m: Vec<Id> = s.objects.iter().flat_map(|o| o.mats.clone()).collect();
    assert_eq!(m, [s.materials[0].id, s.materials[1].id, s.materials[0].id]);
}

#[test]
fn scene_mistakes_say_where() {
    for (src, want) in [
        (
            "scene s\ncode A {\n  box(pos=[0,0,1], siez=2)\n}",
            "3:20: code A: box has no key 'siez' (did you mean 'size'?)",
        ),
        (
            "scene s\ncode A {\n  box(mat=Rde)\n}\nmat Red",
            "3:11: code A: unknown material 'Rde' (did you mean 'Red'?)",
        ),
        (
            "code A {\n  x = 1\n  light(L, sun, powr=2)\n}",
            "3:17: code A: light has no key 'powr' (did you mean 'power'?)",
        ),
        ("code A { light(L, sun, radius=\"big\") }", "1:31: code A:"),
        (
            "code A { obj(B, mesh=nothere) }",
            "1:22: code A: unknown mesh 'nothere'",
        ),
        (
            "code A { mesh(M, verts=[[0,0,0],[1,0,0],[0,1,0]], faces=[[0,1,7]]) }",
            "1:57: code A: face 0 uses vertex 7, there are 3",
        ),
        (
            "obj Ball\ncode A frame { Bal.pos.z = 1 }",
            "did you mean 'Ball'?",
        ),
        (
            "obj Ball\ncode A frame { Ball.power = 1 }",
            "'Ball' has no 'power'",
        ),
        (
            "obj Ball\ncode A frame { box() }",
            "makes a thing; frame code only changes things",
        ),
        ("obj Ball\ncode A frame { x = 1 }", "code sets nothing"),
        (
            "obj Ball\ncode A frame { Ball.pos.x = exp(9999*time) }",
            "is not a finite number (frame 1)",
        ),
        (
            "obj Ball\ncode A verts on=Ball { pos.z = 1 }",
            "it has no mesh",
        ),
        (
            "obj Ball\ncode A frame on=Bll { pos.z = 1 }",
            "did you mean 'Ball'?",
        ),
        ("obj Ball\ncode A { box(Ball) }", "second object 'Ball'"),
        (
            "mat Red\ncode A { box(mat=Red, bevel=0.1) }",
            "both mat= and bevel=, a value of the material",
        ),
        ("code A file=../x.kc", "outside the scene's folder"),
        ("code A file=/etc/passwd", "outside the scene's folder"),
        ("code A { while true { } }", "1:16: code A: "),
        ("code A { box(r=exp(1000)) }", "box has no key 'r'"),
        (
            "code A { sphere(r=exp(1000)) }",
            "r= is not a finite number",
        ),
        ("code A { sphere(seg=1e9) }", "out of range"),
        ("code A { key(Nope, 1, pos=1) }", "unknown object 'Nope'"),
        ("code A frame { state x = 0 }", "state"),
    ] {
        let e = no(src);
        assert!(e.contains(want), "{src}\n got: {e}\nwant: {want}");
    }
}

#[test]
fn examples_in_the_docs_run() {
    let doc = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../../docs/CODE.md"))
        .unwrap();
    let ex: Vec<&str> = doc
        .split("```kiln\n")
        .skip(1)
        .map(|b| b.split("```").next().unwrap())
        .collect();
    assert!(ex.len() >= 9);
    for e in ex {
        let (s, st) = low(e).unwrap_or_else(|m| panic!("{m}\n{e}"));
        assert!(!s.objects.is_empty() && !st.is_empty(), "{e}");
        let p = kiln_lang::print(&kiln_lang::parse(e).unwrap());
        assert_eq!(p, kiln_lang::print(&kiln_lang::parse(&p).unwrap()));
    }
    // the ball stays above the floor
    let (s, _) = low(doc
        .split("```kiln\n")
        .last()
        .unwrap()
        .split("```")
        .next()
        .unwrap())
    .unwrap();
    let t = s
        .clips
        .iter()
        .flat_map(|c| &c.tracks)
        .find(|t| t.prop == Prop::Pos)
        .unwrap();
    let z: Vec<f32> = t.values.chunks(3).map(|v| v[2]).collect();
    assert!(
        z.iter().all(|z| *z >= 0.3 - 1e-5) && z.contains(&0.3) && z[119] < 2.5,
        "{z:?}"
    );
}

/// `water`, `wave` and `float` became statements late: a block may still have functions of these names.
#[test]
fn a_block_keeps_its_own_wave() {
    let (s, _) = low("code A { fn wave(u, v) { return [u, v, 0] }\nfn float(x) { return x*2 }\nobj(Sheet, mesh=surface(wave, 4, 4), pos=[float(1), 0, 0]) }").unwrap();
    assert_eq!(s.objects[0].xf.pos, [2.0, 0.0, 0.0]);
    // without them they make a sea
    let (s, _) = low("code A { water(Sea, wind=6); wave(Sea, height=4); box(Buoy); float(Buoy, on=Sea) }").unwrap();
    let sea = s.objects.iter().find_map(|o| o.phys.as_ref()?.water.as_ref()).unwrap();
    assert_eq!((sea.wind, sea.waves.len(), sea.floats.len()), (6.0, 1, 1));
}

#[test]
fn functions_that_are_named_exist() {
    for w in BUILTINS
        .split(' ')
        .filter(|w| w.chars().next().is_some_and(char::is_alphabetic) && !w.ends_with([',', ')']))
    {
        let f = w.split('(').next().unwrap();
        let e = low(&format!(
            "code A {{ x = {f}(\"a\", \"b\", \"c\", \"d\", \"e\") }}"
        ))
        .map_or_else(|e| e, |_| String::new());
        assert!(!e.contains("unknown function"), "{f}: {e}");
    }
    let (_, st) =
        low("code A { log(hsv(0, 1, 1), hsv(1/3, 0.5, 0.8), hsv(0.5, 0, 0.3)) }").unwrap();
    assert_eq!(st[0].log, ["1,0,0 0.4,0.8,0.4 0.3,0.3,0.3"]);
}

#[test]
fn the_card_is_right() {
    // every call the card shows exists, and its examples run
    let c = crate::CARD;
    low("mat Red base=1,0,0\ncode City n=9 seed=4 { for i in 0..n { box(pos=[i*2, 0, 1], size=[1, 1, rand(1, 3)], mat=Red) } }").unwrap();
    for f in crate::library() {
        let name = f.split('(').next().unwrap();
        assert!(
            c.contains(name) || ["fill", "turn", "circle"].contains(&name),
            "{name} is not on the card"
        );
    }
}

#[test]
fn hostile_scenes_stop_with_an_error() {
    for (src, want) in [
        ("code A { for i in 0..1e9 { box() } }", "1:"),
        ("code A { xs = []; while true { xs.push([1, 2, 3]) } }", "1:"),
        ("code A { s = \"ab\"; while true { s = s + s } }", "1:"),
        ("code A { fn f(n) { return f(n + 1) }; log(f(0), 1) }", "too deeply"),
        ("timeline frames=0..2000000000\nobj A\ncode B frame { A.pos.x = time }", "more than 100000 frames"),
        ("timeline frames=0..90000\ncode A { obj(S, mesh=grid(1, 100, 100)) }\ncode B verts on=S { pos.z = time }", "too much to bake"),
        ("timeline frames=0..9000\ncode A { for i in 0..9000 { box() } }\ncode B frame on=A { pos.z = time; rot.z = 1; scale.x = 2 }", "too much to bake"),
        ("code A { obj(mesh={verts=[[0,0,0]], faces=[[0,0,1e12]]}) }", "face 0 uses vertex"),
        ("code A { obj(mesh={verts=[[0,0,0],[1e300*1e10,0,0],[0,1,0]], faces=[[0,1,2]]}) }", "not a finite number"),
        ("code A { timeline(fps=0) ; box() }\ncode B frame { A.1.pos.x = time/0 }", ""),
    ] {
        let t = std::time::Instant::now();
        let r = low(src);
        // only a safety net (the script limits stop these scenes); a busy machine needs more than 30 s
        assert!(t.elapsed().as_secs() < 180, "{src}");
        if !want.is_empty() {
            let e = r.err().unwrap_or_else(|| panic!("no error: {src}"));
            assert!(e.contains(want), "{src}\n got: {e}\nwant: {want}");
        }
    }
}

/// `light X only=` names what code makes: one thing, or all of a block.
#[test]
fn a_lamp_for_what_code_makes() {
    let src = "mesh Cube cube\nobj Floor mesh=Cube\nlight A area only=Hero\nlight B area only=Row,Floor\n\
        code Row { for i in 0..3 { obj(mesh=Cube, pos=[i*2, 0, 0]) } }\ncode One { obj(Hero, mesh=Cube) }";
    let (s, _) = low(src).unwrap();
    let id = |n: &str| s.objects.iter().find(|o| o.name == n).unwrap().id;
    let lit = s.lit_only();
    assert_eq!(lit[0], (id("A"), vec![id("Hero")]));
    assert!(lit[1].1.len() == 4 && lit[1].1.contains(&id("Floor")) && !lit[1].1.contains(&id("Hero")), "{lit:?}");
    // the text keeps the names, a wrong one is an error
    let t = kiln_lang::print(&kiln_lang::parse(src).unwrap());
    assert!(t.contains(" only=Hero") && t.contains(" only=Floor,Row"), "{t}");
    assert!(kiln_lang::parse(&src.replace("only=Hero", "only=Hera")).is_err());
}

/// Rows of docs/THREEJS.md that say `native` or `code` hold text that runs.
#[test]
fn threejs_rows_run() {
    let doc = include_str!("../../../docs/THREEJS.md");
    let mut ran = 0;
    let mut bad = vec![];
    for l in doc.lines().filter(|l| l.starts_with("| ")) {
        let c: Vec<&str> = l.trim_matches('|').split(" | ").map(str::trim).collect();
        assert_eq!(c.len(), 3, "{l}");
        if !["native", "code", "native, code"].contains(&c[2].trim_end_matches(['|', ' '])) {
            continue;
        }
        let text: Vec<&str> = c[1].split('`').skip(1).step_by(2).collect();
        if text.is_empty() || text[0].starts_with("examples/") {
            continue;
        }
        let src = format!("timeline fps=30 frames=0..30\nmat Red base=1,0,0\nmesh Cube cube\nobj Ball mesh=Cube mat=Red\nlight Key area power=100 pos=0,-3,3\ncam Cam pos=0,-8,1 rot=85,0,0\n{}\n", text.join("\n"));
        ran += 1;
        if let Err(e) = low(&src) {
            bad.push(format!("{}: {e}", c[0]));
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(ran > 60, "{ran}");
}

/// Position of every vertex and object at a frame.
fn seen(s: &Scene, f: i32) -> Vec<f32> {
    let mut v = vec![];
    for o in &s.objects {
        let at = |p: Prop| {
            let mut t = s.clips.iter().flat_map(|c| &c.tracks);
            t.find(|t| t.target == o.id && t.prop == p)
                .map(|t| sample(t, f as f32))
        };
        v.extend(at(Prop::Pos).unwrap_or(o.xf.pos.to_vec()));
        let ObjKind::Mesh(m) = &o.kind else { continue };
        let MeshSrc::Inline(d) = &s.mesh(m.mesh).unwrap().src else {
            continue;
        };
        let w = at(Prop::Morph).unwrap_or_default();
        for p in &d.prims {
            let mut x: Vec<f32> = p
                .positions
                .iter()
                .chain(&p.normals)
                .flatten()
                .copied()
                .collect();
            for (t, w) in p.targets.iter().zip(&w) {
                let d = t.positions.iter().chain(&t.normals).flatten();
                x.iter_mut().zip(d).for_each(|(x, d)| *x += w * d);
            }
            v.extend(x);
        }
    }
    v
}

#[test]
fn a_part_of_the_timeline_looks_like_the_whole() {
    let src = "timeline fps=10 frames=2..40\n\
        code Sea { obj(Sea, mesh=grid(4, 6, 6)); box(Buoy, size=0.2); box(Rock, size=0.2) }\n\
        code Up frame { Buoy.pos.z = sin(time) }\n\
        code Fall sim on=Rock { state v = 0; v -= dt; pos.z += v*dt + Buoy.pos.z*0.01 }\n\
        code Wave verts on=Sea { pos.z += 0.2*sin(pos.x*3 + time*2) + 0.1*Rock.pos.z }\n";
    let whole = low(src).unwrap();
    for (a, b) in [(2, 2), (17, 17), (30, 33), (40, 40), (90, 90)] {
        let part = low_at(src, Some((a, b))).unwrap();
        assert!(part.1.iter().all(|s| s.frames < 39 || b >= 40));
        let f = b.min(40);
        let (x, y) = (seen(&whole.0, f), seen(&part.0, f));
        assert_eq!(x.len(), y.len());
        let far = x
            .iter()
            .zip(&y)
            .fold(0.0f32, |m, (a, b)| m.max((a - b).abs()));
        assert!(far < 1e-6, "frames {a}..{b}: {far}");
    }
    // one frame needs no shape keys
    let one = low_at(src, Some((17, 17))).unwrap().0;
    assert!(one.meshes.iter().all(|m| m.targets.is_empty()));
}

#[test]
fn a_list_is_read_above_its_first_push() {
    let src = |p: &str, d: &str| {
        format!("code A {{\n  xs = []; ys = []; n = 0\n  while xs.count < 5 && n < 500 {{\n    n += 1; p = {p}; ok = true\n    for q in xs {{ if {d} < 0.1 {{ ok = false }} }}\n    for y in ys {{ if y - 1 > 9 {{ ok = false }} }}\n    if ok {{ xs.push(p); ys.push(n) }}\n  }}\n  for x in xs {{ sphere(pos=[0, 0, 1]*x) }}\n}}")
    };
    for (p, d) in [
        ("rand(0, 1)", "abs(p - q)"),
        ("rand([0, 0, 0], [1, 1, 1])", "length(p - q)"),
        ("rand([0, 0, 0], [1, 1, 1])", "abs(p.x - q.x)"),
    ] {
        assert_eq!(low(&src(p, d)).unwrap().0.objects.len(), 5, "{p} {d}");
    }
    // a mistake further down is still the one that is told
    let e = no(&src("rand(0, 1)", "abs(p - q)").replace("[0, 0, 1]*x", "[0, 0, 1]*zz"));
    assert!(e.contains("zz"), "{e}");
    let e = no("code A { xs = []; for x in xs { log(\"x\", x - 1) }; xs.push(\"a\") }");
    assert!(e.contains("text"), "{e}");
}

#[test]
fn a_list_that_stays_empty_can_be_of_anything() {
    // what a row is only the other call says
    ok("code A {\n  fn wide(rows) { n = 0; for r in rows { if r.w > 1 { n += r.w*r.at.x } }; return n }\n  log(\"n\", wide([]), wide([{w=2, at=[1, 0, 0]}, {w=1, at=[9, 0, 0]}]))\n}");
    let (_, made) = low("code A {\n  fn sum(rows) { n = 0; for r in rows { n += r[0].x + r[1].y }; return n }\n  none = []\n  log(\"n\", sum(none), sum([[[1, 2, 3], [4, 5, 6]]]), none.count)\n}").unwrap();
    assert!(made[0].log.join(" ").contains("0 6 0"), "{:?}", made[0].log);
    // but something comes into this one, too late to know it above
    let e = no("code A { xs = []; for x in xs { log(\"x\", x.w) }; xs.push({w=1}) }");
    assert!(e.contains("still empty here"), "{e}");
}

#[test]
fn hints_for_what_agents_wrote() {
    let e = no("obj A\ncode B frame on=A { self.pos = [1, 0, 0] }");
    assert!(e.contains("plain names"), "{e}");
    let e = no("code A { obj(mesh=grid(1, 2, 2), colors=[[1, 0, 0]]) }");
    assert!(e.contains("belongs in the mesh"), "{e}");
    let e = no("code A { for h in [[\"a\", 0.5], [\"b\", 1]] { log(h[0], h[1]) } }");
    assert!(e.contains("record"), "{e}");
    let e = no("code A { for b in [[1, 2, [1, 0, 0]], [3, 4, [0, 1, 0]]] { if b[0] < 2 { log(b[2]) } } }");
    assert!(e.contains("a condition is a number, this is a vector") && e.contains("go in a record"), "{e}");
    ok("code A { for b in [{r=1, tone=[1, 0, 0]}, {r=3, tone=[0, 1, 0]}] { if b.r < 2 { log(b.tone) } } }");
    assert!(!no("code A { if [1, 2, 3] < 2 { log(1) } }").contains("record"));
}

#[test]
fn two_numbers_for_a_range() {
    let (s, _) = low("code A { cam(Eye, pos=[0, -5, 0], clip=[1, 5000]) }").unwrap();
    assert!(format!("{s:?}").contains("clip: [1.0, 5000.0]"));
}

#[test]
fn pictures_by_formula() {
    let s = ok("code A {\n  px = []\n  for y in 0..4 { for x in 0..8 { px.push([x/8, y/4, 0]) } }\n  image(Pic, 8, px)\n  sky = image(Sky, 4, px)\n\
        mat(Block, base_tex=Pic, base_tex_filter=nearest, mr_tex=Pic)\n  world(hdri=sky, strength=2)\n  box(B, base_tex=Pic)\n}");
    let m = |n: &str| s.materials.iter().find(|m| m.name == n).unwrap();
    let files: Vec<&str> = m("Block").tex.iter().map(|t| t.src.file.as_str()).collect();
    assert_eq!(files, ["Color-8x4.png", "Data-8x4.png"]);
    assert_eq!(s.world.hdri.as_deref(), Some("Light-4x8.png"));
    assert_eq!(s.materials.last().unwrap().tex[0].src.file, "Color-8x4.png");
    let e = no("code A { image(Pic, 3, [[0, 0, 0], [1, 1, 1]]) }");
    assert!(e.contains("2 pixels are not whole rows of 3"), "{e}");
}

#[test]
fn colours_nobody_sees_are_said() {
    let logs = |mat: &str| {
        let src = format!("mat A vcol=true\nmat B\ncode X {{ obj(mesh={{verts=[[0, 0, 0], [1, 0, 0], [0, 1, 0]], faces=[[0, 1, 2]], colors=[[1, 0, 0], [0, 1, 0], [0, 0, 1]]}}{mat}) }}");
        low(&src).unwrap().1.remove(0).log.join(" ")
    };
    assert_eq!(logs(", mat=A"), "");
    assert!(logs(", mat=B").contains("add vcol=true to mat B"));
    assert!(logs("").contains("give it a material with vcol=true"));
    // code that moves the points leaves the still mesh on no object: nothing to say about that one
    let moved = |mat: &str| {
        let src = format!("timeline fps=10 frames=0..4\nmat A vcol=true\nmat B\ncode X {{ obj(P, mesh={{verts=[[0, 0, 0], [1, 0, 0], [0, 1, 0]], faces=[[0, 1, 2]], colors=[[1, 0, 0], [0, 1, 0], [0, 0, 1]]}}, mat={mat}) }}\ncode Y verts on=P {{ pos.z += time }}");
        low(&src).unwrap().1.iter().flat_map(|s| s.log.clone()).collect::<Vec<_>>().join(" ")
    };
    assert_eq!(moved("A"), "");
    assert!(moved("B").contains("add vcol=true to mat B"));
}

#[test]
fn long_tables_of_numbers_are_data() {
    // more numbers than a function may have values, plain ones and vectors with signs
    let n = 60_000;
    let t = (0..n).map(|i| if i % 2 == 0 { format!("{i}") } else { format!("-{i}.5") }).collect::<Vec<_>>().join(", ");
    let v = (0..20).map(|i| format!("[{i}, -{i}, 0.5]")).collect::<Vec<_>>().join(", ");
    let src = format!(
        "code A {{\n  a = [{t}]\n  s = 0\n  for x in a {{ s += x }}\n  log(a.count, s, a[1], a[-1])\n  \
         for k in 0..2 {{ v = [{v}]; log(v[3], v.count); v[3] = [9, 9, 9]; v.push([1, 1, 1]) }}\n  \
         b = 7; w = [{}]; log(w[0], w[19])\n}}",
        (0..20).map(|i| if i == 19 { "b*2".into() } else { format!("{i}") }).collect::<Vec<_>>().join(", ")
    );
    let log = low(&src).unwrap().1.remove(0).log;
    let sum: f64 = (0..n).map(|i| if i % 2 == 0 { f64::from(i) } else { -f64::from(i) - 0.5 }).sum();
    assert_eq!(log[0], format!("60000 {sum} -1.5 -59999.5"));
    // the list is a new one each time
    assert_eq!(log[1], log[2]);
    assert!(log[1].contains("20") && log[1].contains("-3"), "{}", log[1]);
    assert_eq!(log[3], "0 14");
}

#[test]
fn copies_keep_the_strands_of_their_original() {
    let src = |n: u32| {
        format!("scene s\nmesh b sphere\nobj Tuft mesh=b scale=2\nstrands Tuft count={n} length=0.1\nobj Field\n\
                 code Field {{\n  copies(Tuft, pos=[[1, 0, 0], [2, 0, 0]], scale=0.5)\n}}\n")
    };
    let s = ok(&src(500));
    let len: Vec<f32> = s.objects.iter().filter(|o| o.name.starts_with("Field.")).map(|o| o.strands[0].length).collect();
    assert_eq!(len, [0.05, 0.05]);
    let e = no(&src(1_000_000));
    assert!(e.contains("1 copies of 'Tuft' have no strands: all together need 3.6 GB"), "{e}");
}

#[test]
fn copies_take_a_size_per_point_or_per_axis() {
    let src = |pos: &str, scale: &str| {
        format!("scene s\nmesh b sphere\nobj Ball mesh=b\nobj F\ncode F {{\n  two = [1, 0.5]\n  copies(Ball, pos=[{pos}], scale={scale})\n}}\n")
    };
    let sizes = |pos: &str, scale: &str| -> Vec<[f32; 3]> {
        ok(&src(pos, scale)).objects.iter().filter(|o| o.name.starts_with("F.")).map(|o| o.xf.scale).collect()
    };
    let (p2, p3) = ("[1, 0, 0], [2, 0, 0]", "[1, 0, 0], [2, 0, 0], [3, 0, 0]");
    assert_eq!(sizes(p2, "[1, 0.5]"), [[1.0; 3], [0.5; 3]]);
    assert_eq!(sizes(p2, "list(1, 0.5)"), [[1.0; 3], [0.5; 3]]);
    assert_eq!(sizes(p2, "[1, 0.5, 2]"), [[1.0, 0.5, 2.0]; 2]);
    // three numbers for three points: per axis; list() says per point
    assert_eq!(sizes(p3, "[1, 0.5, 2]"), [[1.0, 0.5, 2.0]; 3]);
    assert_eq!(sizes(p3, "list(1, 0.5, 2)"), [[1.0; 3], [0.5; 3], [2.0; 3]]);
    let e = no(&src(p3, "[1, 0.5]"));
    assert!(e.contains("scale= has 2 items for 3 points"), "{e}");
    // behind a name the two numbers are a vector without z: said, not flat
    let e = no(&src(p2, "two"));
    assert!(e.contains("scale= is [1, 0.5, 0]: flat copies") && e.contains("scale=list(1, 0.5)"), "{e}");
}

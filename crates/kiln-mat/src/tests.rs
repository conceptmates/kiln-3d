use super::*;

fn first(src: &str) -> (usize, String, String) {
    let e = graph(src, &[]).expect_err(src).remove(0);
    (e.at, e.msg, e.hint)
}

#[test]
fn ops_match_the_interpreter() {
    let msl = include_str!("../../../vendor/jolteon/crates/jolteon-gpu/src/kiln_mat.metal");
    for (n, v) in ops::ALL {
        assert!(msl.contains(&format!("#define KM_{n} {v}u\n")), "KM_{n}");
        assert!(msl.contains(&format!("KM_{n}:")) || msl.contains(&format!("op == KM_{n}")), "KM_{n} has no case");
    }
    assert!(msl.contains(&format!("#define KM_REGS {}\n", compile::REGS)));
    assert!(msl.contains(&format!("#define KM_MAX_OPS {}u\n", compile::MAX_OPS)));
}

#[test]
fn errors_name_the_place_the_value_and_a_fix() {
    for (src, at, msg, hint) in [
        ("base = nois(obj)", 7, "unknown function 'nois'", "did you mean 'noise'?"),
        ("rough = a*2; a = rough", 8, "unknown value 'a'", "a value cannot use itself or a later one"),
        ("a = a + 1; base = a", 4, "unknown value 'a'", "earlier line"),
        ("rough = noise(obj).color", 0, "rough is a number", "bw(colour)"),
        ("roughnes = 0.5; base = #fff", 0, "'roughnes' is never used", "'rough'"),
        ("base = noise(obj, scael=3)", 18, "no input 'scael'", "did you mean scale"),
        ("base = voronoi(obj, feature=f3)", 20, "feature=f3: unknown", "f1 f2 smooth edge radius"),
        ("base = #12345", 7, "bad colour '#12345'", "#rrggbb"),
        ("base = mix(#fff, #000", 21, "expected ')'", "commas"),
        ("base = ramp(noise(obj), #fff)", 7, "two stops", "ramp("),
        ("rough = sin(obj) < 1", 17, "compares two numbers", ".x"),
        ("noise(obj)", 0, "goes nowhere", "assign it"),
        ("x = 1", 0, "sets no channel", "channels: base"),
        ("base = 1 2", 9, "one statement per line", ";"),
        ("rough = 1.x", 8, "", ""),
    ] {
        let (a, m, h) = first(src);
        assert!(m.contains(msg) && h.contains(hint), "{src}: {a} {m} | {h}");
        if !msg.is_empty() {
            assert_eq!(a, at, "{src}: {m}");
        }
    }
}

#[test]
fn limits_are_errors() {
    // a chain that cannot be folded or shared
    let long: String = (0..5000).map(|i| format!("a{i} = {} + {i}.5\n", if i == 0 { "rand".into() } else { format!("a{}", i - 1) })).collect();
    assert!(first(&format!("{long}rough = a4999")).1.contains("4096"));
    let (_, m, h) = first("rough = voronoi(obj, feature=smooth, w=time, detail=15)");
    assert!(m.contains("too heavy") && h.contains("voronoi"), "{m} {h}");
    let wide: String = (0..40).map(|i| format!("a{i} = noise(obj, scale={i}.5, detail=0)\n")).collect();
    let sum: Vec<String> = (0..40).map(|i| format!("a{i}")).collect();
    let g = graph(&format!("{wide}rough = {}", sum.join("+")), &[]).unwrap();
    assert!(compile(&g, &kiln_ir::Material::new(kiln_ir::Id(1), "m")).is_ok(), "values are computed where they are used");
    let loops = [def("a1", "", "rough = 1", &[]).unwrap(), MatDef { name: "a1b".into(), params: "".into(), src: "a1b()".into() }];
    assert!(graph("a1b()", &loops).unwrap_err()[0].msg.contains("calls itself"));
}

#[test]
fn constants_fold_and_equal_nodes_merge() {
    let g = graph("a = noise(obj, scale=2*3+1); b = noise(obj, scale=7); rough = a+b; metal = 0.25*2; base = (1,2,3)*2", &[]).unwrap();
    assert_eq!(g.nodes.len(), 3, "{:?}", g.nodes);
    assert_eq!(g.out("metal"), Some(&kiln_ir::MatArg::F(0.5)));
    assert_eq!(g.out("base"), Some(&kiln_ir::MatArg::V([2.0, 4.0, 6.0])));
}

#[test]
fn source_survives_comments_and_lines() {
    let s = squeeze("  n = noise(obj, # coords\n    scale=4)\n\n # note\n base = ramp(n, #000, #fff);\n");
    assert_eq!(s, "n = noise(obj, scale=4); base = ramp(n, #000, #fff)");
    assert_eq!(graph(&s, &[]).unwrap().src, s);
}

#[test]
fn the_library_compiles() {
    assert_eq!(library().len(), 15);
    let m = kiln_ir::Material::new(kiln_ir::Id(1), "m");
    for d in library() {
        def(&d.name, &d.params, &d.src, &[]).unwrap_or_else(|e| panic!("{}: {e:?}", d.name));
        let g = graph(&format!("{}({})", d.name, if d.params.contains("scale=1") { "scale=2" } else { "" }), &[]).unwrap();
        let p = compile(&g, &m).unwrap();
        assert!(p.ops > 3 && p.words.len() > HEADER, "{}", d.name);
        println!("{}: {} nodes, {} ops, {} words", d.name, g.nodes.len(), p.ops, p.words.len());
    }
    let e = graph("base = marble(vien=#000)", &[]).unwrap_err();
    assert!(e[0].hint.contains("vein"), "{e:?}");
}

#[test]
fn time_is_patched_not_baked() {
    let m = kiln_ir::Material::new(kiln_ir::Id(1), "m");
    let p = compile(&graph("rough = noise(obj, w=time*0.5); metal = frame", &[]).unwrap(), &m).unwrap();
    assert_eq!(p.time.iter().map(|t| t.1).collect::<Vec<_>>(), [false, true]); // channel order: metal, rough
}

use compile::HEADER;
use kiln_ir::{MatArg, MatDef};

/// `rough` of a graph without inputs folds to a number: the control flow can be checked without a GPU.
fn value(src: &str) -> f32 {
    let g = graph(src, &[]).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    match g.out("rough") {
        Some(kiln_ir::MatArg::F(x)) => *x,
        o => panic!("{src}: {o:?}"),
    }
}

#[test]
fn loops_conditions_and_functions() {
    for (src, want) in [
        ("s = 0; for i in 0..5 { s += i }; rough = s", 10.0),
        ("s = 0\nfor i in 0..3 {\n for j in 0..i { s += 1 }\n}\nrough = s", 3.0),
        ("s = 0; for i in 0..100 { if i == 4 { break }\n s += 1 }; rough = s", 4.0),
        ("s = 1; for i in 0..8 { s *= 2; if s > 10 { s = s+0.5; break; s = 0 }; s -= 0 } rough = s", 16.5),
        ("a = 3; if a > 2 && a <= 3 { b = 1; rough = 0.25 } else { rough = 0.75 }", 0.25),
        ("a = 3; if a < 2 { rough = 1 } else if a == 3 { rough = 2 } else { rough = 3 }", 2.0),
        ("a = 5; if a < 2 { rough = 1 }\nelse if a == 3 { rough = 2 }\nelse { rough = 3 }\nmetal = 0", 3.0),
        ("fn f(x, k=2) { y = x*k; return y+1 }; rough = f(3)+f(1, k=0)", 8.0),
        ("fn f(x) { return x*x }\nfn g(x) { return f(x)+1 }\nrough = g(3)", 10.0),
        ("rough = !(1 > 2) ? 0.5 : 0.1", 0.5),
        ("rough = 2 != 2 || 3 >= 3", 1.0),
        ("rough = select(0, 1, 2) + step(1, 1) + vec3(4).y", 7.0),
        ("rough = vec(4).z + vec(1, 2).z", 4.0),
        ("rough = 1; rough /= 4", 0.25),
        ("rough = (0-1) % 4 + fmod(0-1, 4)*10", -7.0),
        ("s = 0; for i in 0..6 { if i % 2 == 0 { s += i } }; rough = s + sign(0-3)", 5.0),
    ] {
        assert!((value(src) - want).abs() < 1e-6, "{src}: {} not {want}", value(src));
    }
}

#[test]
fn a_changing_condition_picks_a_value_per_point() {
    // both sides are computed; a name first set inside one side stays there
    let g = graph("x = 1; if obj.x > 0 { t = 5; x = t } else { x += 1 }; rough = x", &[]).unwrap();
    assert_eq!(g.nodes.iter().map(|n| n.kind.as_str()).collect::<Vec<_>>(), ["obj", "gt", "mix"]);
    // an escape loop: the count stops where |z| > 2
    let m = "z = vec(0,0,0); n = 0; for i in 0..32 { z = vec(z.x*z.x-z.y*z.y+obj.x, 2*z.x*z.y+obj.y, 0); if dot(z,z) > 4 { break }; n += 1 }; base = vec3(n/32)";
    let g = graph(m, &[]).unwrap();
    let p = compile(&g, &kiln_ir::Material::new(kiln_ir::Id(1), "m")).unwrap();
    assert!(p.ops < 600, "{} ops", p.ops);
}

#[test]
fn control_flow_errors_say_what_to_write() {
    for (src, msg, hint) in [
        ("while 1 { a = 1 }", "fixed length", "for i in"),
        ("for i in 0..rand { a = i }", "whole numbers", "for i in"),
        ("for i in 0..5000 { a = i }", "5000 turns", "1024"),
        ("a = 0; for i in 0..1000 { for j in 0..1000 { a += 1 } }; rough = a", "too long", "statements"),
        ("fn f(x) { return f(x) }; rough = f(1)", "calls itself", "recurse"),
        ("fn f(x) { rough = x; return x }; rough = f(1)", "is a channel", "outside"),
        ("fn f(x) { y = x }; rough = f(1)", "returns nothing", "return"),
        ("if obj.x > 0 { rough = 1", "not closed", "}"),
        ("if obj { rough = 1 }", "a condition is a number", "length"),
        ("break", "outside a loop", "for i in"),
        ("fn f(x) { return x }; rough = f()", "needs x", "f(x)"),
    ] {
        let (_, m, h) = first(src);
        assert!(m.contains(msg) && h.contains(hint), "{src}: {m} / {h}");
    }
}

#[test]
fn the_proof_materials_compile_in_a_moment() {
    // two breaks in one loop once took exponential time
    let m = "fn beads(p) { return length(fract(p*6)-0.5)/6 - 0.045 }; t = 0.02; hit = 0; for i in 0..60 { d = beads(pos - view*t); if d < 0.0015 { hit = 1; break }; if t > 0.5 { break }; t += d }; rough = hit*t";
    let t = std::time::Instant::now();
    let g = graph(m, &[]).unwrap();
    let p = compile(&g, &kiln_ir::Material::new(kiln_ir::Id(1), "m")).unwrap();
    assert!(p.ops > 400 && t.elapsed().as_secs() < 5, "{} ops in {:?}", p.ops, t.elapsed());
    // vectors that feed themselves twice a turn
    let m = "z = obj; for i in 0..60 { z = vec(z.x*z.x-z.y*z.y, 2*z.x*z.y, 0) + z*0.5 + z }; p = obj; for i in 0..60 { p += sin(p)*p }; base = z+p";
    let p = compile(&graph(m, &[]).unwrap(), &kiln_ir::Material::new(kiln_ir::Id(1), "m")).unwrap();
    assert!(p.ops > 300 && t.elapsed().as_secs() < 5, "{} ops in {:?}", p.ops, t.elapsed());
}

/// A chain as long as the node limit allows compiles on a small thread stack (it overflowed one of 2 MB).
#[test]
fn the_longest_chain_compiles() {
    let src = "s = 0; for k in 0..810 { s += sin(s*1.3+obj.x+k) }; base = vec3(s)";
    let run = move || {
        let g = crate::graph(src, &[]).expect("within the limits");
        assert!(g.nodes.len() > 4000, "{}", g.nodes.len());
        compile::compile(&g, &kiln_ir::Material::new(kiln_ir::Id(1), "m")).expect("compile").ops
    };
    let ops = std::thread::Builder::new().stack_size(1 << 20).spawn(run).expect("thread").join().expect("no overflow");
    assert!(ops > 1000 && ops <= compile::MAX_OPS, "{ops}");
}

/// `print` writes `src` on one line: it must say what the lines said.
#[test]
fn the_one_line_form_means_the_same() {
    for src in [
        "rough = 0.5\nbase = ramp(noise(obj),\n  0:#000, 1:#fff)",
        "rough = clamp(uv.x*0.5 +\n  uv.y*0.5)\nmetal = 1",
        "a = 1\nelsewhere = 0.3\nrough = a*elsewhere",
        "if obj.x > 0 {\n  rough = 1\n}\nelse {\n  rough = 0\n}\nmetal = 0.2",
        "x = mix(\n  obj.x, # first (left\n  obj.y, // second \"right\n  0.5\n)\nrough = x; metal = x",
        "fn f(\n  p,\n  r=1\n) {\n  return length(p)*r\n}\nrough = f(obj,\n  2)",
    ] {
        let a = graph(src, &[]).unwrap_or_else(|e| panic!("{src}: {e:?}"));
        let b = graph(&a.src, &[]).unwrap_or_else(|e| panic!("{}: {e:?}", a.src));
        assert_eq!(a, b, "{src}");
        def("w", "", src, &[]).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    }
}

#[test]
fn what_one_side_of_an_if_sets_stays_there() {
    let same = |a: &str, b: &str| {
        let [x, y] = [a, b].map(|s| graph(s, &[]).unwrap_or_else(|e| panic!("{s}: {e:?}")));
        let m = kiln_ir::Material::new(kiln_ir::Id(1), "m");
        assert_eq!(compile(&x, &m).unwrap().words, compile(&y, &m).unwrap().words, "{a} | {b}");
    };
    // the side that says nothing keeps the material's own value
    same("if obj.x > 0 { base = #f00 } else { rough = 0.1 }", "rough = obj.x > 0 ? rough : 0.1; base = obj.x > 0 ? #f00 : base");
    same("if obj.x > 0 { rough = 0.1 } else { base = #f00 }", "rough = obj.x > 0 ? 0.1 : rough; base = obj.x > 0 ? base : #f00");
    for src in ["if obj.x > 0 { base = #f00 } else { bump = 0.01 }", "if obj.x > 0 { bump = 0.01 } else { base = #f00 }"] {
        assert!(first(src).1.contains("bump is set on one side"), "{src}: {:?}", first(src));
    }
    for src in ["if obj.x > 0 { rough = 1 } else { yy = 0.2; rough = yy }; metal = yy", "if obj.x > 0 { yy = 0.2; rough = yy } else { rough = 1 }; metal = yy"] {
        assert!(first(src).1.contains("unknown value 'yy'"), "{src}: {:?}", first(src));
    }
}

#[test]
fn a_loop_may_change_a_value_last() {
    for src in [
        "p = obj; amp = 0.5; n = 0; for i in 0..5 { n += amp*noise(p, scale=2); p = p*2; amp *= 0.5 }; rough = n",
        "oct = 1; n = 0; for i in 0..3 { n += noise(obj, oct); oct = oct*2 }; rough = n",
        "r = 1; n = 0; for i in 0..3 { n += r; r = r*0.5 }; rough = n",
    ] {
        graph(src, &[]).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    }
    // a misspelt channel is still caught, also when it is set on both sides
    for src in ["roughnes = 0.5; base = #fff", "base = #fff; if obj.x > 0 { roughnes = 0.5 } else { roughnes = 0.1 }"] {
        assert!(first(src).1.contains("'roughnes' is never used"), "{src}: {:?}", first(src));
    }
}

/// Broken text is an answer with words, never a crash.
#[test]
fn broken_text_never_panics() {
    for (src, msg) in [
        ("if uv.x > 0.5 { rough = 1 }\nelse if uv.y > 0.5\nrough = 0.2", "expected '{'"),
        ("if uv.x > 0.5 { rough = 1 } else if uv.y > 0.5; if uv.x > 0 { rough = 0.2 }", "expected '{'"),
        ("fn f(x) { return noise( } ) ; base = f(1)", ""),
        ("bark(", ""),
        ("bark(a", ""),
    ] {
        assert!(first(src).1.contains(msg), "{src}: {:?}", first(src));
    }
    // words of the language in any order
    let words = [
        "if", "else", "for", "in", "fn", "return", "break", "f", "x", "base", "rough", "noise", "ramp", "bark", "obj", "0", "1", "3", "0..3", "#f00", "{", "}", "(", ")",
        "=", ";", "\n", ",", ":", "?", "+", "-", "*", "^", "%", "!", ".", ".x", "<", "&&", "*=", "\"a\"", "{", "}", "(", ")", "=",
    ];
    let mut z = 7u64;
    let mut next = |n: usize| {
        z = z.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (z >> 33) as usize % n
    };
    for _ in 0..60_000 {
        let src: Vec<&str> = (0..1 + next(14)).map(|_| words[next(words.len())]).collect();
        let _ = graph(&src.join(" "), &[]);
    }
}

#[test]
fn deep_or_long_text_is_an_error_in_a_moment() {
    let deep = |a: &str, b: &str| format!("rough = {}1{}", a.repeat(3000), b.repeat(3000));
    for src in [
        deep("(", ")"), deep("-", ""), deep("!", ""), deep("1 ? 1 : ", ""), deep("sin(", ")"), deep("2^", ""),
        format!("{}rough = 1{}", "if obj.x > 0 { ".repeat(3000), " }".repeat(3000)),
    ] {
        assert!(first(&src).1.contains("nested too deeply"), "{}: {:?}", &src[..40], first(&src).1);
    }
    let t = std::time::Instant::now();
    let long: Vec<String> = (0..20_000).map(|i| format!("obj.x*{i}")).collect();
    assert!(!first(&format!("rough = {}", long.join("+"))).1.is_empty());
    assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
    // what people write stays far below the limit
    let arms: String = (0..40).map(|i| format!("if obj.x > {i} {{ rough = {} }} else ", i as f32 / 40.0)).collect();
    graph(&format!("{arms} {{ rough = 1 }}"), &[]).unwrap();
}

#[test]
fn a_shader_keeps_its_functions_to_itself() {
    let ring = def("ring", "r=0.3", "fn sq(x) { return x*x }; rough = sq(r)", &[]).unwrap();
    for src in ["ring(0.1); ring(0.2)", "for i in 0..3 { ring(i) }", "fn sq(x) { return x+1 }; ring(0.1); metal = sq(2)", "for i in 0..3 { fn g(x) { return x*2 }; rough = g(i) }"] {
        graph(src, std::slice::from_ref(&ring)).unwrap_or_else(|e| panic!("{src}: {e:?}"));
    }
    let e = graph("ring(0.1); metal = sq(0.5)", std::slice::from_ref(&ring)).unwrap_err();
    assert!(e[0].msg.contains("unknown function 'sq'"), "{e:?}");
}

#[test]
fn errors_in_box_point_at_the_call() {
    let src = "rough = 0.5\nw = box(uv)\nbase = w";
    let (at, msg, _) = first(src);
    assert_eq!(&src[at..at + 3], "box", "{msg}");
    assert!(msg.contains("box"), "{msg}");
}

#[test]
fn image_takes_a_file_of_its_own() {
    for name in ["wood.png", "a//b #{.png", "no #1.png"] {
        assert!(graph(&format!("base = image(\"{name}\")"), &[]).is_ok(), "{name}");
    }
    let (at, msg, hint) = first("base = image(\"car.glb#img:Paint\")");
    assert!(at == 13 && msg.contains("car.glb#img:Paint") && hint.contains("base_tex="), "{at} {msg} {hint}");
}

#[test]
fn a_texture_knows_how_far_its_place_is_stretched() {
    let of = |p: &str| {
        let g = graph(&format!("p = {p}\nbase = noise(p).color"), &[]).unwrap();
        let k = g.nodes.iter().position(|n| n.kind == "noise").expect("noise");
        let Some(kiln_ir::MatArg::N { node, .. }) = g.nodes[k].arg("p") else { panic!("{p}") };
        compile::follows(&g)[*node as usize]
    };
    assert_eq!(of("obj*vec(1,2,9)"), Some((2, [1.0, 2.0, 9.0])));
    assert_eq!(of("pos/4 + vec(0,0,time)"), Some((3, [0.25; 3])));
    assert_eq!(of("mapping(uv, scale=vec(3,3,1))"), Some((0, [3.0, 3.0, 0.0])));
    // a push by another noise leaves the place where it is; one axis taken alone counts for all three
    assert_eq!(of("gen + 0.1*noise(gen, scale=5).color"), Some((1, [1.0; 3])));
    assert_eq!(of("vec(obj.x*2, 0, obj.z)"), Some((2, [2.0, 0.0, 1.0])));
    assert_eq!(of("nrm*3"), None);
}

#[test]
fn noise_behind_a_hard_edge_does_not_fade() {
    let of = |src: &str| {
        let g = graph(src, &[]).unwrap_or_else(|e| panic!("{src}: {e:?}"));
        let k = g.nodes.iter().position(|n| n.kind == "noise").expect("noise");
        compile::uses(&g)[k]
    };
    for soft in ["rough = 0.3 + 0.4*noise(obj)", "bump = 5*noise(obj)", "base = mix(#222, #ccc, noise(obj))", "base = ramp(noise(obj), 0.3:#000, 0.7:#fff)"] {
        assert!(of(soft).steep <= 3.0, "{soft}: {:?}", of(soft));
    }
    for hard in [
        "rough = noise(obj) > 0.5",
        "rough = 20*noise(obj) - 10",
        "rough = smoothstep(0.5, 0.55, noise(obj))",
        "base = ramp(noise(obj), 0.5:#000, 0.52:#fff)",
        "base = ramp(noise(obj), 0:#000, 0.5:#fff, interp=constant)",
        "n = noise(obj); rough = n; bump = floor(n*4)",
        "base = voronoi(obj + noise(obj, 9).color).color",
    ] {
        assert!(of(hard).steep > 3.0, "{hard}: {:?}", of(hard));
    }
    // straight into colour or glow: the mean is right at any number of samples
    for straight in ["base = mix(#222, #ccc, noise(obj))", "base = 0.2 + 0.5*noise(obj).color", "emit = 3*noise(obj).color"] {
        assert!(!of(straight).bent, "{straight}");
    }
    for bent in ["rough = noise(obj)", "bump = noise(obj)", "base = ramp(noise(obj), 0.3:#000, 0.7:#fff)", "n = noise(obj); base = vec(n)*wave(obj)"] {
        assert!(of(bent).bent, "{bent}");
    }
}

#[test]
fn the_threads_of_weave_fade_far_away() {
    let g = graph("weave(scale=16)", library()).unwrap();
    let u = compile::uses(&g);
    let fine: Vec<_> = g.nodes.iter().zip(&u).filter(|(n, _)| matches!(n.kind.as_str(), "wave" | "noise")).collect();
    assert_eq!(fine.len(), 5);
    assert!(fine.iter().all(|(_, u)| u.steep <= 3.0), "{fine:?}");
    assert!(!g.nodes.iter().any(|n| matches!(n.kind.as_str(), "checker" | "fract" | "floor")));
}

/// A material with a colour, a normal and a height picture, repeated, turned and moved.
fn pictured() -> kiln_ir::Material {
    use kiln_ir::{AssetRef, Tex, TexSlot, TexXf};
    let mut m = kiln_ir::Material::new(kiln_ir::Id(1), "m");
    for (slot, f) in [(TexSlot::Base, "c.jpg"), (TexSlot::Normal, "n.jpg"), (TexSlot::Height, "h.png")] {
        let xf = Some(TexXf { offset: [0.3, 0.1], rotation: 0.4, scale: [3.0, 2.0] });
        m.tex.push(Tex { slot, src: AssetRef::parse(f), uv: 0, xf, wrap: Default::default(), filter: Default::default() });
    }
    m
}

type Pictures<'a> = &'a (dyn Fn(&str, [f32; 2]) -> [f32; 4] + Sync);

/// One number of a graph over the UVs (v up): what `bump` gives when it is set to it.
fn number<'a>(g: &kiln_ir::MatGraph, a: &MatArg, m: &kiln_ir::Material, look: Pictures<'a>) -> impl Fn([f32; 2]) -> f32 + 'a {
    let g = kiln_ir::MatGraph { outs: vec![("bump".into(), a.clone())], ..g.clone() };
    let p = compile(&g, m).unwrap();
    move |uv| p.bump(&At { uv, pos: [uv[0], uv[1], 0.0], ..Default::default() }, &|i, uv, _| look(&p.images[i].file, uv))
}

#[test]
fn a_graph_reads_the_pictures_of_its_line() {
    let mut m = pictured();
    m.base = [1.0; 4];
    let of = |src: &str, m: &kiln_ir::Material, uv| {
        let g = graph(src, &[]).unwrap_or_else(|e| panic!("{src}: {e:?}"));
        number(&g, g.out("bump").unwrap(), m, &|f, uv| [uv[0] + 10.0 * uv[1] + if f == "c.jpg" { 0.0 } else { 100.0 }; 4])(uv)
    };
    // as glTF lays them: v from the top, repeated, turned, moved
    for uv in [[0.0f32, 0.0], [0.7, 0.2], [0.25, 0.9]] {
        let (a, b) = (uv[0] * 3.0, (1.0 - uv[1]) * 2.0);
        let (s, c) = 0.4f32.sin_cos();
        let want = [a * c - b * s + 0.3, 1.0 - (a * s + b * c + 0.1)];
        assert!((of("bump = tex_uv.x", &m, uv) - want[0]).abs() < 1e-5);
        assert!((of("bump = tex_uv.y", &m, uv) - want[1]).abs() < 1e-5);
        assert!((of("bump = image(base_tex).color.x", &m, uv) - want[0] - 10.0 * want[1]).abs() < 1e-4);
        assert!((of("bump = image(height_tex, uv).alpha", &m, uv) - uv[0] - 10.0 * uv[1] - 100.0).abs() < 1e-4);
    }
    // the numbers of the line go with it, and stand alone where it has no picture
    (m.base, m.rough, m.metal) = ([0.5, 1.0, 1.0, 1.0], 0.25, 0.75);
    assert!((of("bump = image(base_tex, uv).color.x", &m, [0.5, 0.0]) - 0.25).abs() < 1e-6);
    assert_eq!(of("bump = image(mr_tex, uv).color.y*10 + image(mr_tex, uv).color.z", &m, [0.5, 0.0]), 3.25);
    let (_, msg, hint) = first("base = image(wood)");
    assert!(msg.contains("wood") || hint.contains("base_tex"), "{msg} {hint}");
}

/// Three turned copies: no seam between them, and the slopes of the normal picture turned back with them.
#[test]
fn loose_things_lie_without_a_seam() {
    let tau = std::f32::consts::TAU;
    let mut m = pictured();
    m.tex.iter_mut().for_each(|t| t.xf = None);
    let g = graph("loose()", &[]).unwrap();
    let relief = g.out("relief").unwrap();
    let Some(MatArg::N { node, .. }) = g.out("normal") else { panic!("no normal") };
    let Some(MatArg::N { node, out, .. }) = g.nodes[*node as usize].arg("c") else { panic!("no picture") };
    let slope = [1, 2].map(|comp| MatArg::N { node: *node, out: *out, comp });
    // hills, and their slopes as a normal picture has them
    let look = |f: &str, [u, v]: [f32; 2]| match f {
        "n.jpg" => [0.5 - 0.1 * (tau * u).cos(), 0.5 + 0.1 * (tau * v).sin(), 1.0, 1.0],
        _ => [0.5 + 0.25 * ((tau * u).sin() + (tau * v).cos()); 4],
    };
    let height = number(&g, relief, &m, &look);
    let (mut last, mut lo, mut hi) = (height([0.0, 0.33]), 1.0f32, 0.0f32);
    for i in 1..2000 {
        let h = height([i as f32 * 1e-3, 0.33]);
        // the picture itself changes by 0.0016 at most in such a step, the weights by a little more
        assert!((h - last).abs() < 0.03, "a step of {} at {i}", (h - last).abs());
        (last, lo, hi) = (h, lo.min(h), hi.max(h));
    }
    assert!(lo < 0.25 && hi > 0.75, "as deep as the picture: {lo} {hi}");
    // in the middle of a copy the others count nothing: there the normal is the slope of the height
    let slope = slope.map(|a| number(&g, &a, &m, &look));
    for i in 0..60 {
        let (x, y) = ((i % 10) as f32, (i / 10) as f32);
        let uv = [(x + 0.5 * y) / 3.4641 + 0.01, 0.866025 * y / 3.4641 - 0.015];
        let e = 2e-3;
        let d = [[e, 0.0], [0.0, e]].map(|d| (height([uv[0] + d[0], uv[1] + d[1]]) - height([uv[0] - d[0], uv[1] - d[1]])) / (2.0 * e));
        // the picture's steepest slope is 0.25 tau, 0.1 in the normal picture
        let n = [0, 1].map(|k| (0.5 - slope[k](uv)) * 2.5 * tau);
        assert!((d[0] - n[0]).hypot(d[1] - n[1]) < 0.03 * 0.25 * tau, "{uv:?}: {d:?} {n:?}");
    }
}

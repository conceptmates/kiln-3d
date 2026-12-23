//! Material graphs in `.kiln` text: blocks over lines, `shader` lines, round trip, error places.
use kiln_lang::{parse, print};

const SRC: &str = "kiln 1
scene t
shader wood(scale=1, dark=#2b1a10) {
  n = noise(obj, scale=4*scale)   # grain
  base = ramp(n, dark, #8a6a4a)
}
mat Floor wood(scale=2) rough=0.4
mat Bark {
  n = noise(obj, scale=4, detail=5)
  base = ramp(n, #2b1a10, #8a6a4a)
  rough = 0.6+0.3*n; bump = n*0.02
} metal=0.1
mesh c cube mat=Bark
obj C mesh=c
";

#[test]
fn blocks_parse_print_and_round_trip() {
    let s = parse(SRC).unwrap();
    let bark = s.materials.iter().find(|m| m.name == "Bark").unwrap();
    assert_eq!(bark.graph.as_ref().unwrap().outs.len(), 3);
    assert_eq!(bark.metal, 0.1);
    assert!(s.materials.iter().find(|m| m.name == "Floor").unwrap().graph.is_some());
    let t = print(&s);
    assert!(t.contains("mat Bark { n = noise(obj, scale=4, detail=5); base = ramp(n, #2b1a10, #8a6a4a); rough"), "{t}");
    assert!(t.contains("shader wood(scale=1, dark=#2b1a10) { n = noise"), "{t}");
    assert_eq!(parse(&t).unwrap(), s);
}

#[test]
fn errors_point_into_the_block() {
    let e = parse("scene t\nmat A {\n  n = noise(obj)\n  base = rampp(n, #000, #fff)\n}\nobj X mesh=nope\n").unwrap_err();
    assert_eq!(e[0].to_string(), "4:10: unknown function 'rampp' (did you mean 'ramp'?)");
    assert_eq!(e[1].line, 6);
    let e = parse("scene t\nmat A { base = noise(obj).fog } rough=0.2\n").unwrap_err();
    assert_eq!((e[0].line, e[0].col), (2, 27), "{}", e[0]);
    let e = parse("scene t\nmat A lava(sped=2)\n").unwrap_err();
    assert!(e[0].hint.contains("did you mean speed"), "{}", e[0]);
}

#[test]
fn blocks_inside_a_graph_survive_a_round_trip() {
    let t = "kiln 1\nscene s\nmat m {\n  fn ring(p, r=0.3) {\n    return abs(length(p)-r)\n  }\n  s = 0\n  for i in 0..3 {\n    s += ring(obj*(i+1))\n    if s > 2 { break }\n  }\n  if s > 1 {\n    base = #f00\n  }\n  else {\n    base = #00f\n  }\n} rough=0.4\n";
    let a = kiln_lang::parse(t).unwrap_or_else(|e| panic!("{e:?}"));
    let p = kiln_lang::print(&a);
    let line = p.lines().find(|l| l.starts_with("mat m")).expect("one line");
    assert!(!line.contains("{;") && !line.contains("; }"), "{line}");
    let b = kiln_lang::parse(&p).unwrap_or_else(|e| panic!("{e:?}\n{line}"));
    assert_eq!(a.materials[0], b.materials[0]);
}

const REST: &str = "mat B base=0,1,0\nmesh c cube mat=B\nobj C mesh=c\nlight L sun\n";

/// A comment ends where its line ends, whatever brackets and quotes it holds.
#[test]
fn comments_may_hold_brackets_and_quotes() {
    // on a plain line the scene after it was dropped without a word
    for note in ["#was {x", "# was {x", "#was }", "# \"", "#{ // ("] {
        let s = parse(&format!("kiln 1\nscene t\nmat A base=1,0,0 {note}\n{REST}")).unwrap_or_else(|e| panic!("{note}: {e:?}"));
        assert_eq!((s.materials.len(), s.objects.len()), (2, 2), "{note}");
        let s = parse(&format!("kiln 1\nscene t\nmat A {{ rough = 0.5 }} base=1,0,0 {note}\n{REST}")).unwrap_or_else(|e| panic!("{note}: {e:?}"));
        assert_eq!((s.materials.len(), s.objects.len()), (2, 2), "{note}");
    }
    for note in ["# 1) colour", "# (see note", "# see {x", "# } done", "# 5\" pipe", "// 1) colour", "// {", "// it's \"", "#"] {
        for kw in ["mat A", "shader w(a=1)"] {
            let s = parse(&format!("kiln 1\nscene t\n{kw} {{ {note}\n  {note}\n  rough = 0.5 {note}\n  base = mix(#f00, #00f, {note}\n    0.5)\n}} {note}\n{REST}"));
            if note.starts_with("//") {
                assert!(s.is_err(), "after the block `//` is no comment, as on every other line");
                continue;
            }
            let s = s.unwrap_or_else(|e| panic!("{kw} {note}: {e:?}"));
            assert_eq!(s.objects.len(), 2, "{kw} {note}");
            assert_eq!(parse(&print(&s)).unwrap(), s);
        }
    }
    // text and colours are no comments
    let s = parse("kiln 1\nscene t\nmat A { base = mix(#ff0000,#00f, 0.5); bump = image(\"a//b #{.png\", space=data).x } x={\"n\":\"a // # {\"}\n").unwrap();
    assert_eq!(s.materials[0].graph.as_ref().unwrap().outs.len(), 2);
}

#[test]
fn errors_point_at_the_line_in_a_shader_and_at_the_open_bracket() {
    let place = |t: &str| parse(t).unwrap_err().iter().map(|e| e.to_string()).collect::<Vec<_>>();
    let e = place("scene t\nshader wood(scale=1) {\n  n = noise(obj, scale)\n  # brown\n  base = rampp(n, #000, #fff)\n  rough = nn\n}\nmat A wood()\nmat B { wood(2); metal = 1 }\n");
    assert!(e[0].starts_with("5:10: ") && e[0].contains("unknown function 'rampp'"), "{e:?}");
    assert!(e[1].starts_with("6:11: ") && e[1].contains("unknown value 'nn'"), "{e:?}");
    assert_eq!(e.len(), 2, "its users are not to blame: {e:?}");
    let e = place("scene t\nshader wood(scale=1, 3) { rough = scale }\n");
    assert!(e[0].starts_with("2:22: "), "{e:?}");
    let e = place("scene t\nmat A {\n  rough = 0.5\n  w = 1\n  base = mix(#f00, vec3(w, 0.5)\n  metal = 0\n}\n");
    assert!(e[0].starts_with("5:13: unclosed bracket") && !e[0].contains("same line"), "{e:?}");
    let e = place("scene t\nmat A {\n  w = box(uv)\n  base = w\n}\n");
    assert!(e[0].starts_with("3:7: ") && e[0].contains("box"), "{e:?}");
    // elsewhere as before
    let e = place("scene t\nobj A pos=(1,2,3\n");
    assert!(e[0].contains("unclosed bracket (close every { [ ( on the same line)"), "{e:?}");
}

#[test]
fn a_shader_cannot_take_the_name_an_earlier_material_used() {
    let e = parse("scene t\nmat A bark(scale=2)\nshader bark(scale=1) { base = #f00 }\n").unwrap_err();
    assert!(e[0].msg.contains("mat A") && e[0].line == 3, "{e:?}");
    let s = parse("scene t\nshader bark(scale=1) { base = #f00 }\nmat A bark(scale=2)\n").unwrap();
    assert_eq!(parse(&print(&s)).unwrap(), s);
}

/// The alpha of a graph blends unless the line says otherwise, and print says otherwise too.
#[test]
fn alpha_opaque_next_to_a_graph_survives() {
    let s = parse("scene t\nmat A { alpha = noise(obj) } alpha=opaque\nmat B { alpha = noise(obj) }\n").unwrap();
    assert_eq!(s.materials[0].alpha, kiln_ir::AlphaMode::Opaque);
    assert_eq!(s.materials[1].alpha, kiln_ir::AlphaMode::Blend);
    let t = print(&s);
    assert_eq!(parse(&t).unwrap().materials, s.materials, "{t}");
}

/// A line of a block may start with any word.
#[test]
fn sequencer_words_name_values_inside_a_block() {
    for w in ["strip", "sound", "seq"] {
        let d = kiln_lang::seq::parse_doc(&format!("kiln 1\nscene t\nmat A {{\n  {w} = fract(obj.x*4)\n  base = mix(#fff, #f00, {w})\n}}\n")).unwrap_or_else(|e| panic!("{w}: {e:?}"));
        assert_eq!(d.scene.unwrap().materials.len(), 1);
    }
}

/// kiln.gbnf is the grammar of the canonical form: what print writes for the examples of the docs and the starter shaders
/// is made of its `gexpr`.
#[test]
fn the_grammar_takes_every_graph_print_writes() {
    let g = kiln_lang::gbnf_generate();
    let class = g.lines().find_map(|l| l.strip_prefix("gexpr ::= [")).expect("rule").split_once(']').expect("class").0;
    let takes = |c: char| c.is_ascii_alphanumeric() || class[class.find("9").expect("0-9") + 1..].contains(c);
    let docs = include_str!("../../../docs/MATERIALS.md");
    let mut texts: Vec<String> = docs.split("```").skip(1).step_by(2).filter_map(|b| b.split_once('\n')).map(|b| b.1.to_string()).filter(|b| b.contains("mat ")).collect();
    assert!(texts.len() >= 2, "examples");
    texts.extend(kiln_mat::library().iter().map(|d| format!("shader my_{}({}) {{ {} }}", d.name, d.params, d.src)));
    texts.push("mat T { rough = obj.x > 0 && obj.y != 1 || !(obj.z < 0) ? 0.2 : 0.8; if rough > 0.5 { metal = 1 } else { metal = 0 } }".into());
    let mut seen = String::new();
    for t in texts {
        let s = parse(&format!("scene t\n{t}")).unwrap_or_else(|e| panic!("{e:?}\n{t}"));
        for l in print(&s).lines().filter(|l| l.starts_with("mat ") || l.starts_with("shader ")) {
            let (mut quoted, mut open) = (false, 0);
            for c in l.chars() {
                quoted ^= c == '"';
                open += i32::from(c == '{' && !quoted) - i32::from(c == '}' && !quoted);
                assert!(quoted || "\"{}".contains(c) || takes(c), "'{c}' in {l}");
            }
            assert_eq!(open, 0, "{l}");
            seen += l;
        }
    }
    assert!(g.contains("gblock ::= \"{\" gexpr* \"}\"") && seen.contains("for ") && seen.contains(" ? "), "nested blocks");
}

/// Words after a picture work one after the other, and are printed as the block they are.
#[test]
fn several_words_on_a_line() {
    let of = |t: &str| kiln_lang::parse(&format!("kiln 1\nscene s\nmat W {t}\n")).unwrap_or_else(|e| panic!("{t}: {e:?}"));
    let a = of("base_tex=\"w.jpg\" laid(patches=0.1) dust()");
    assert_eq!(a, of("{ laid(patches=0.1); dust() } base_tex=\"w.jpg\""));
    assert_eq!(kiln_lang::parse(&kiln_lang::print(&a)).unwrap(), a);
    let e = kiln_lang::parse("kiln 1\nscene s\nmat W laid() dusty()\n").unwrap_err();
    assert!(e[0].msg.contains("dusty"), "{e:?}");
}

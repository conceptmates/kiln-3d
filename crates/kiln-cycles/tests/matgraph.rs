//! Material graphs as Blender nodes: where each channel goes, and what a graph reads of the material's own values.
use kiln_cycles::graph::{material, sk, Graph, Kind, Sock, Val};
use kiln_ir::Scene;

fn scene(text: &str) -> Scene {
    kiln_lang::parse(&format!("kiln 1\nscene t\n{text}\n")).unwrap_or_else(|e| panic!("{e:?}\n{text}"))
}
fn graph(text: &str) -> Graph {
    let s = scene(text);
    material(&s, &s.materials[0])
}
fn key(g: &Graph, k: &Kind) -> String {
    g.nodes.iter().find(|n| n.kind == *k).unwrap_or_else(|| panic!("no {k:?}")).key.clone()
}
fn val(g: &Graph, node: &str, s: Sock) -> Option<Val> {
    g.nodes.iter().find(|n| n.key == node)?.inputs.iter().find(|i| i.0.bl == s.bl).map(|i| i.1.clone())
}
/// The `bl_idname` of the node linked to an input, and its key.
fn from(g: &Graph, node: &str, s: Sock) -> Option<(&'static str, String)> {
    let all: Vec<_> = g.links.iter().filter(|l| l.to == node && l.inp.bl == s.bl).collect();
    assert!(all.len() < 2, "one link per input: {all:?}");
    all.first().map(|l| (g.nodes.iter().find(|n| n.key == l.from).expect("node").kind.bl(), l.from.clone()))
}
fn rgb(v: f32) -> Option<Val> {
    Some(Val::Rgba([v, v, v, 1.0]))
}

/// The plain graph folds a grey emission into the strength; a graph that touches either sees both as written.
#[test]
fn emission_a_graph_touches_keeps_its_colour_and_strength() {
    let g = graph("mat m { emit_strength = 3 }");
    let p = key(&g, &Kind::Principled);
    assert_eq!((val(&g, &p, sk::EMIT), val(&g, &p, sk::EMIT_STR)), (rgb(0.0), Some(Val::F(3.0))), "black stays black");
    let g = graph("mat m { emit_strength = 1+obj.x } emit=0.2,0.2,0.2 emit_strength=9");
    let p = key(&g, &Kind::Principled);
    assert_eq!(val(&g, &p, sk::EMIT), rgb(0.2));
    assert_eq!(from(&g, &p, sk::EMIT_STR).expect("link").0, "ShaderNodeMath");
    // a branch that leaves the emission alone keeps the material's, here none
    let g = graph("mat m { if obj.x > 0 { emit = #f40 } }");
    let p = key(&g, &Kind::Principled);
    assert_eq!(val(&g, &p, sk::EMIT_STR), Some(Val::F(1.0)));
    let own = g.nodes.iter().find(|n| n.key.ends_with("_own")).expect("own emission");
    assert!(own.inputs.iter().all(|i| i.1 == Val::F(0.0)), "{own:?}");
    // untouched: as the importer builds it
    let g = graph("mat m { rough = 0.4 } emit=0.2,0.2,0.2 emit_strength=5");
    let p = key(&g, &Kind::Principled);
    assert_eq!((val(&g, &p, sk::EMIT), val(&g, &p, sk::EMIT_STR)), (rgb(1.0), Some(Val::F(1.0))));
}

/// Blender's object space is the mesh's own; Kiln's `obj` is in metres, so the size of the object goes in.
#[test]
fn obj_carries_the_size_of_the_object() {
    let g = graph("mat m { base = noise(obj, 20).color*obj_nrm }");
    let of = |id: &str| g.nodes.iter().filter(|n| n.kind.bl() == id).map(|n| n.key.as_str()).collect::<Vec<_>>();
    assert_eq!((of("ShaderNodeTexCoord").len(), of("ShaderNodeVectorTransform").len()), (1, 3), "shared by all that read it");
    let noise = of("ShaderNodeTexNoise")[0];
    let (kind, place) = from(&g, noise, Sock { bl: kiln_cycles::graph::Bl::N("Vector"), cy: "" }).or(from(&g, noise, Sock { bl: kiln_cycles::graph::Bl::I(0), cy: "" })).expect("linked");
    assert_eq!((kind, from(&g, &place, sk::V2).expect("size").1.as_str()), ("ShaderNodeVectorMath", "obj_size"));
}

/// `alpha=mask` cuts the graph's alpha at `cutoff` as it cuts a texture's.
#[test]
fn mask_cuts_the_alpha_of_a_graph() {
    let cut = |g: &Graph, node: &str, s: Sock| {
        let (k, solid) = from(g, node, s).expect("alpha link");
        assert_eq!((k, val(g, &solid, sk::V1)), ("ShaderNodeMath", Some(Val::F(1.0))));
        let (_, hole) = from(g, &solid, sk::V2).expect("less than");
        val(g, &hole, sk::V2)
    };
    let g = graph("mat m { alpha = noise(obj, 20) } alpha=mask cutoff=0.3");
    assert_eq!(cut(&g, &key(&g, &Kind::Principled), sk::ALPHA), Some(Val::F(0.3)));
    // a graph that only reads the alpha leaves the cut to the material
    let g = graph("mat m { rough = alpha } base=1,1,1,0.8 alpha=mask cutoff=0.3");
    let p = key(&g, &Kind::Principled);
    assert_eq!(cut(&g, &p, sk::ALPHA), Some(Val::F(0.3)));
    let own = g.nodes.iter().find(|n| n.key.ends_with("_own")).expect("own alpha");
    assert_eq!(own.inputs[0].1, Val::F(0.8), "read uncut");
    for (keys, want) in [("alpha=mask cutoff=0", 1.0), ("alpha=mask cutoff=2", 0.0), ("alpha=opaque", 1.0)] {
        let g = graph(&format!("mat m {{ alpha = noise(obj) }} {keys}"));
        assert_eq!(val(&g, &key(&g, &Kind::Principled), sk::ALPHA), Some(Val::F(want)), "{keys}");
    }
    let g = graph("mat m { alpha = noise(obj) }");
    assert_eq!(from(&g, &key(&g, &Kind::Principled), sk::ALPHA).expect("link").0, "ShaderNodeTexNoise");
}

/// Materials without a Principled BSDF: unlit, toon and outline ink take the base colour where they keep it.
#[test]
fn unlit_toon_and_ink_take_the_base_colour_of_a_graph() {
    let g = graph("mat m { base = checker(uv, scale=8).color; alpha = noise(obj) } unlit=true alpha=mask");
    let em = key(&g, &Kind::Emission);
    assert_eq!(from(&g, &em, sk::COLOR).expect("link").0, "ShaderNodeTexChecker");
    let cut = g.nodes.iter().filter(|n| n.kind == Kind::MixShader).find_map(|n| from(&g, &n.key, sk::FAC).filter(|f| f.0 == "ShaderNodeMath"));
    assert!(cut.is_some(), "the alpha cuts the unlit surface");
    let g = graph("ramp R constant 0:#333333 0.5:#ffffff\nmat m { base = noise(obj, 4).color } toon=R");
    let mul = key(&g, &Kind::MixMul);
    assert_eq!(from(&g, &mul, sk::MIX_B).expect("link").0, "ShaderNodeTexNoise");
    let g = graph("mat m { base = noise(obj, 4).color }\nmesh b cube size=1 mat=m\nobj B mesh=b outline=0.02 ink=m");
    assert_eq!(from(&g, &key(&g, &Kind::Emission), sk::COLOR).expect("link").0, "ShaderNodeTexNoise");
}

/// `translucency=`: light through the leaf has the graph's colour and relief, and the holes cut both halves.
#[test]
fn a_translucent_material_takes_the_graph_on_both_sides() {
    let leaf = "base = ramp(noise(obj), #143, #6a2); alpha = noise(obj, 20); bump = noise(obj)*0.01";
    let g = graph(&format!("mat m {{ {leaf} }} translucency=0.5 alpha=mask"));
    let (p, t) = (key(&g, &Kind::Principled), key(&g, &Kind::Translucent));
    assert_eq!(from(&g, &t, sk::COLOR).expect("link"), from(&g, &p, sk::BASE).expect("link"));
    for (node, s) in [(&p, sk::NORMAL), (&t, sk::TRANSL_NORMAL)] {
        assert_eq!(from(&g, node, s).expect("link").0, "ShaderNodeBump");
    }
    assert!(from(&g, &p, sk::ALPHA).is_none(), "the cut-out goes around both");
    let hole = g.nodes.iter().filter(|n| n.kind == Kind::MixShader).any(|n| from(&g, &n.key, sk::FAC).is_some_and(|f| f.0 == "ShaderNodeMath"));
    assert!(hole);
    // a colour of its own for the light that comes through stays
    let g = graph("mat m { base = noise(obj).color } translucency=0.5 translucency_color=0.1,0.6,0.2");
    assert_eq!(val(&g, &key(&g, &Kind::Translucent), sk::COLOR), Some(Val::Rgba([0.1, 0.6, 0.2, 1.0])));
}

/// `image()` takes a file, so a `#` in it is part of the name, as for the native renderers.
#[test]
fn a_hash_in_a_picture_name_stays_in_the_name() {
    let g = graph("mat m { base = image(\"no #1.png\") }");
    let file = g.nodes.iter().find_map(|n| if let Kind::Image(r) = &n.kind { Some(r.src.file.clone()) } else { None });
    assert_eq!(file.as_deref(), Some("no #1.png"));
}

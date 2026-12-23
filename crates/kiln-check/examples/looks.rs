//! `looks find <words>` · `looks card <name>` · `looks use <name> <scene.kiln> <out.kiln> [frame]` · `looks without
//! <name> <out.kiln>` (the look's own scene without its main effect).
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let w = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
    let read = |p: &str| {
        kiln_lang::parse(&std::fs::read_to_string(p).expect("read"))
            .unwrap_or_else(|e| panic!("{p}: {e:?}"))
    };
    let put = |s: &kiln_ir::Scene, p: &str| std::fs::write(p, kiln_lang::print(s)).expect("write");
    match w(0) {
        "find" => println!("{}", kiln_check::looks::find_text(&a[1..].join(" "))),
        "card" => println!("{}", kiln_check::looks::card(w(1)).unwrap_or_else(|e| e)),
        "use" => {
            let s = read(w(2));
            let mut c =
                kiln_oracle::MeshCache::new(std::path::Path::new(w(2)).parent().expect("dir"));
            let l = kiln_check::looks::use_look(w(1), &s, &mut c, w(4).parse().ok())
                .unwrap_or_else(|e| panic!("{e}"));
            l.iter().for_each(|x| println!("{x}"));
            put(
                &kiln_check::apply(&s, &l).unwrap_or_else(|e| panic!("{e}")),
                w(3),
            );
        }
        "without" => {
            let l = kiln_check::looks::get(w(1)).unwrap_or_else(|e| panic!("{e}"));
            let s = kiln_lang::parse(l.scene).expect("look");
            put(
                &kiln_check::apply(&s, &l.without).unwrap_or_else(|e| panic!("{e}")),
                w(2),
            );
        }
        _ => kiln_check::looks::LOOKS
            .iter()
            .for_each(|l| println!("{}: {}", l.name, l.title)),
    }
}

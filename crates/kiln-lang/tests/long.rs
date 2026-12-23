//! Big scenes: what is remembered of the last texts and scenes never shows, whatever changed in between.
use kiln_lang::seq::parse_doc;

/// 4000 objects and a motion with 3000 keys.
fn big() -> String {
    let mut t = String::from("kiln 1\nscene big\nmesh b cube size=1\n");
    for i in 0..4000 {
        t += &format!("obj O{i} mesh=b pos={i},0,0.5 rot=0,0,{}\n", i % 90);
    }
    t += "clip c\n";
    for o in ["O1", "O2", "O3"] {
        t += &format!("track c {o}.pos linear");
        (0..1000).for_each(|k| t += &format!(" {k}:{k},0,{o}", o = k % 7));
        t.push('\n');
    }
    t
}

#[test]
fn a_long_text_is_read_and_printed_as_it_is_now() {
    let text = big();
    let first = parse_doc(&text).unwrap();
    let s = first.scene.clone().unwrap();
    assert_eq!((s.objects.len(), s.clips[0].tracks.len()), (4000, 3));
    let out = kiln_lang::print(&s);
    // in the order of the scene, every line of it
    let lines: Vec<&str> = out.lines().filter(|l| l.starts_with("obj ")).collect();
    assert!(lines.iter().enumerate().all(|(i, l)| l.starts_with(&format!("obj O{i} "))) && lines.len() == 4000);
    assert_eq!(out.lines().filter(|l| l.starts_with("track ")).count(), 3);
    assert_eq!((parse_doc(&text).unwrap(), kiln_lang::print(&s)), (first, out.clone()));
    // one number changes: the file and the scene are other ones
    let moved = text.replace("obj O2222 mesh=b pos=2222,", "obj O2222 mesh=b pos=-1,");
    let t = parse_doc(&moved).unwrap().scene.unwrap();
    let new = kiln_lang::print(&t);
    assert!(new != out && new.contains("obj O2222 mesh=b pos=-1,0,0.5"));
    let mut u = s.clone();
    u.clips[0].tracks[1].values[5] += 1.0;
    assert_ne!(kiln_lang::print(&u), out);
    // and back: more scenes than are remembered
    for _ in 0..2 {
        assert_eq!((kiln_lang::print(&s), kiln_lang::print(&t)), (out.clone(), new.clone()));
        assert_eq!(parse_doc(&out).unwrap().scene.unwrap().objects, s.objects);
    }
    // a mistake is told every time, with its place
    let bad = text.replace("obj O7 mesh=b", "obj O7 mesh=c");
    let e = parse_doc(&bad).unwrap_err();
    assert!(e[0].line == 11 && parse_doc(&bad).unwrap_err() == e, "{e:?}");
}

#[test]
fn the_names_in_a_hint_have_an_order() {
    let names = ["Zed", "Moon", "Ground", "Cam", "Flies", "Meadow"];
    let t: String = names.iter().map(|n| format!("obj {n} mesh=b\n")).collect();
    let t = String::from("mesh b cube size=1\n") + &t;
    let e = kiln_lang::parse(&(t + "obj Quux mesh=b parent=Nothing\n")).unwrap_err();
    assert!(e[0].hint.contains("valid: Cam Flies Ground Meadow Moon"), "{:?}", e[0]);
}

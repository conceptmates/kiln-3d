//! Kiln code through the edit call: one call writes and runs it, errors name the line, mistakes change nothing.
use kiln_mcp::project::Project;

fn open(name: &str) -> Project {
    let d = std::env::temp_dir().join(format!("kiln_code_{name}_{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("s.kiln");
    std::fs::write(&f, "kiln 1\nscene s\nmat Red base=0.8,0.1,0.1\nobj Hub\n").unwrap();
    Project::open(&f).unwrap().0
}
fn err(p: &mut Project, src: &str) -> String {
    p.edit(src)
        .err()
        .unwrap_or_else(|| panic!("no error: {src}"))[0]
        .to_string()
}

#[test]
fn one_call_writes_and_runs() {
    let mut p = open("run");
    let c = p.edit("obj A; obj B\ncode City n=3 {\n  # { a brace; in a comment\n  for i in 0..n { box(pos=[i*2, 0, 0], mat=Red) }\n  log(\"boxes: {n}\")\n}\nobj C").unwrap().unwrap();
    assert!(
        c.notes
            .iter()
            .any(|n| n.starts_with("code City: 3 objects") && n.ends_with("boxes: 3")),
        "{:?}",
        c.notes
    );
    assert_eq!((p.scene.objects.len(), p.scene.code.len()), (4, 1));
    // one parameter: the block stays
    let c = p.edit("code City n=5").unwrap().unwrap();
    assert!(
        c.notes
            .iter()
            .any(|n| n.starts_with("code City: 5 objects")),
        "{:?}",
        c.notes
    );
    // an edit of something else does not run it again
    let c = p.edit("obj C pos=0,0,3").unwrap().unwrap();
    assert!(c.notes.is_empty(), "{:?}", c.notes);
    p.save(&[]).unwrap();
    // a new block for the old one
    p.edit("code City {\n  sphere(Dot, r=n)\n}")
        .unwrap()
        .unwrap();
    assert_eq!(p.scene.code[0].text, "\n  sphere(Dot, r=n)\n");
    assert_eq!(p.scene.code[0].params, [("n".to_string(), "5".to_string())]);
    // what is on disk is the same scene
    let t = p.text();
    assert_eq!(kiln_lang::parse(&t).unwrap().code, p.scene.code);
    p.edit("undo").unwrap().unwrap();
    assert!(p.scene.code[0].text.contains("for i in 0..n"));
    p.edit("rm code City").unwrap().unwrap();
    assert!(p.scene.code.is_empty());
}

#[test]
fn mistakes_name_the_line_and_change_nothing() {
    let mut p = open("err");
    let rev = p.scene.rev;
    let e = err(&mut p, "obj A\ncode City {\n  box()\n  bx()\n}");
    assert!(
        e.starts_with("E_CODE at 4:3: ") && e.contains("did you mean box(...)?"),
        "{e}"
    );
    let e = err(&mut p, "obj A\ncode City { box(mat=Rde) }");
    assert!(
        e.starts_with("E_CODE at 2:21: ") && e.contains("did you mean 'Red'?"),
        "{e}"
    );
    let e = err(&mut p, "code City {\n  x = (1\n}\nobj A");
    assert!(e.starts_with("E_CODE at 3:"), "{e}");
    let e = err(&mut p, "code City {\n  xs = [1,2,3,4]\n  log(xs[5])\n}");
    assert!(e.starts_with("E_CODE at 3:"), "{e}");
    assert_eq!(
        (p.scene.rev, p.scene.objects.len(), p.scene.code.len()),
        (rev, 1, 0)
    );
    // an edit elsewhere that breaks a block says which
    p.edit("mesh m cube\nobj Sea mesh=m\ncode Wave verts on=Sea {\n  pos.z += 0.1*sin(time)\n}")
        .unwrap();
    let e = err(&mut p, "rm Sea");
    assert!(e.contains("code Wave: on=Sea: no such object"), "{e}");
    assert_eq!(p.scene.code.len(), 1);
}

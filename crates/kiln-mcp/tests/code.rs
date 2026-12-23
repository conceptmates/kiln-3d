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
fn paint_lines_are_edited_by_name_and_go_with_their_object() {
    let mut p = open("paint");
    p.edit("mesh c cube\nobj Box mesh=c\npaint hit splat on=Box at=0,-1,0 r=0.2\npaint mud dirt on=Box").unwrap().unwrap();
    p.edit("paint hit r=0.3 drip=0.4").unwrap().unwrap();
    let hit = |p: &Project| p.scene.objects.iter().find(|o| o.name == "Box").unwrap().paint[0].clone();
    assert_eq!((hit(&p).r, hit(&p).drip, hit(&p).at), (0.3, 0.4, vec![[0.0, -1.0, 0.0]]));
    let e = err(&mut p, "paint hit amount=0.5");
    assert!(e.contains("'amount' does not apply") && e.contains("a splat takes"), "{e}");
    p.edit("rm paint hit").unwrap().unwrap();
    assert_eq!(hit(&p).name, "mud");
    p.edit("rm Box").unwrap().unwrap();
    assert!(!p.text().contains("paint"), "{}", p.text());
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

/// The reply checks what a block makes as it checks written objects: out of view, floating, sunk; many alike are one line.
#[test]
fn the_reply_checks_what_code_makes() {
    let d = std::env::temp_dir().join(format!("kiln_code_lint_{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    let f = d.join("s.kiln");
    let head = "kiln 1\nscene s\nmesh Ground plane size=60\nobj Ground mesh=Ground\ncam Eye pos=0,-12,3 rot=80,0,0 lens=35\n";
    std::fs::write(&f, head).unwrap();
    let mut p = Project::open(&f).unwrap().0;
    let has = |v: &[String], a: &[&str]| v.iter().any(|l| a.iter().all(|x| l.contains(x)));
    // on the ground and in view: nothing to say
    let c = p
        .edit("code City { for i in 0..5 { box(pos=[i*1.2-2.4, 0, 0.5]) } }")
        .unwrap()
        .unwrap();
    assert!(c.findings.is_empty(), "{:?}", c.findings);
    // five that float are one line; a sunk one of its own
    let c = p.edit("code City { for i in 0..5 { box(pos=[i*1.2-2.4, 0, 0.9]) }\n sphere(Ball, r=0.5, pos=[0, 3, 0.1]) }").unwrap().unwrap();
    assert!(
        has(&c.findings, &["5 of City.* floats", "0.4 above Ground"]),
        "{:?}",
        c.findings
    );
    assert!(
        has(&c.findings, &["Ball sunk 0.4 into Ground"]),
        "{:?}",
        c.findings
    );
    assert_eq!(c.findings.len(), 2, "{:?}", c.findings);
    // the same again: only what changed is told
    let c = p.edit("code City { for i in 0..5 { box(pos=[i*1.2-2.4, 0, 0.9]) }\n sphere(Ball, r=0.5, pos=[0, 3, 0.5]) }").unwrap().unwrap();
    assert!(c.findings.is_empty(), "{:?}", c.findings);
    // out of the picture
    let c = p
        .edit("code Far { for i in 0..4 { box(pos=[20 + i*2, 0, 0.5]) } }")
        .unwrap()
        .unwrap();
    assert!(
        has(&c.findings, &["4 new objects", "Far.*(4)"]),
        "{:?}",
        c.findings
    );
    // written objects with numbers fold too
    let t: Vec<String> = (1..=5)
        .map(|i| format!("obj Post{i} mesh=Ground scale=0.01 pos={i},-3,2"))
        .collect();
    let c = p.edit(&t.join("\n")).unwrap().unwrap();
    assert!(
        has(
            &c.findings,
            &["5 of Post* floats", "Post1 floats 2 above Ground"]
        ),
        "{:?}",
        c.findings
    );
    // very many: a part of them is checked, and the reply says so
    let t = std::time::Instant::now();
    let c = p.edit("code Rain { for i in 0..3000 { box(size=[0.05,0.05,0.05], pos=[(i%60)*0.1-3, floor(i/60)*0.1, 1]) } }").unwrap().unwrap();
    eprintln!(
        "3000 objects: {} ms, {:?}",
        t.elapsed().as_millis(),
        c.findings
    );
    assert!(
        has(&c.findings, &["of Rain.* floats"])
            && has(&c.findings, &["of 3000 objects made by code"]),
        "{:?}",
        c.findings
    );
    std::fs::remove_dir_all(&d).ok();
}

//! Every example of scene lines in docs/ is sent as an edit: it runs as it stands, or it lacks only a thing or a file of
//! the reader's. A block counts when each of its lines starts with a statement; plain text, code and tables do not.
use kiln_mcp::{Config, Server};
use serde_json::json;

const SCENE: &str = "kiln 1\nscene docs\nmesh ball sphere r=0.3\nmat Red base=0.6,0.05,0.03\nobj Hero mesh=ball mat=Red pos=0,0,0.3\ncam Cam pos=0,-5,1 rot=80,0,0\nlight Lamp0 area power=100 pos=1,-2,3\n";

/// CAMERAS.md calls its camera Hero.
const CAMERAS: &str = "kiln 1\nscene docs\nmesh ball sphere r=0.3\nobj Rabbit mesh=ball pos=0,0,0.3\ncam Hero pos=0,-5,1 rot=80,0,0\n";

/// What an example may lack: `unknown obj 'Table'`, a file, the network.
fn lacks(l: &str) -> bool {
    let miss = [
        "unknown obj '", "unknown mat '", "unknown mesh '", "unknown clip '", "unknown cam '", "nothing named '", "no object", "no obj ",
        "no material '", "no part or object", "no file ", "No such file", "(os error 2)", "not found", "E_ASSET", "does not exist", "has no legs", "no bone", "no armature", "downloads are off",
    ];
    miss.iter().any(|m| l.contains(m))
}

fn blocks(t: &str) -> Vec<(usize, String)> {
    let mut out: Vec<(usize, String)> = vec![];
    let (mut at, mut kiln) = (None, false);
    for (i, l) in t.lines().enumerate() {
        if let Some(lang) = l.trim_start().strip_prefix("```") {
            at = match at {
                Some(_) => None,
                None => {
                    kiln = matches!(lang.trim(), "" | "kiln");
                    if kiln {
                        out.push((i + 2, String::new()));
                    }
                    Some(i)
                }
            };
        } else if let (Some(_), true, Some(b)) = (at, kiln, out.last_mut()) {
            b.1 += l;
            b.1 += "\n";
        }
    }
    out
}

#[test]
fn every_example_of_the_docs_runs() {
    // links of the examples are read, not fetched. The only test of this file: no other thread reads the environment
    unsafe { std::env::set_var("KILN_ASSETS_NET", "off") };
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
    let mut files: Vec<_> = std::fs::read_dir(root).unwrap().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "md")).collect();
    files.sort();
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("docs-lines");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (mut n, mut wrong) = (0, vec![]);
    for f in files {
        let name = f.file_name().unwrap().to_string_lossy().into_owned();
        for (at, b) in blocks(&std::fs::read_to_string(&f).unwrap()) {
            let st = kiln_mcp::text::statements(&b);
            let known = |l: &str| kiln_lang::keys::shape(&kiln_mcp::text::keyword(l.split_whitespace().next().unwrap_or(""))).is_some();
            let head = |l: &str| l.starts_with("kiln 1") || l.starts_with("scene ");
            // `obj Name key=..` with `..` or `<..>` is a form, no example
            if st.is_empty() || !st.iter().all(|s| if s.1.starts_with("kiln ") { s.1 == "kiln 1" } else { known(&s.1) || head(&s.1) }) || b.contains("..\n") || b.contains(".. ") || b.contains('<') || b.contains('…') {
                continue;
            }
            n += 1;
            // minutes of work in a test build: read only
            if ["terrain", "paint ", "verts on="].iter().any(|w| b.contains(w)) {
                let text = format!("{SCENE}{}", b.lines().filter(|l| !head(l.trim())).map(|l| format!("{l}\n")).collect::<String>());
                for e in kiln_lang::seq::parse_doc(&text).err().unwrap_or_default().iter().filter(|e| !lacks(&e.msg)) {
                    wrong.push(format!("{name}:{at}: {} ({})", e.msg, e.hint));
                }
                continue;
            }
            let t0 = std::time::Instant::now();
            std::fs::write(dir.join("s.kiln"), if name == "CAMERAS.md" { CAMERAS } else { SCENE }).unwrap();
            let mut s = Server::new(Config::stub(dir.clone(), 0));
            s.call("scene", &json!({"open": "s.kiln"}));
            let lines: Vec<&str> = b.lines().map(|l| if head(l.trim()) { "" } else { l }).collect();
            let (t, _) = s.call("edit", &json!({"kiln": lines.join("\n")}));
            println!("{name}:{at} {:.1}s", t0.elapsed().as_secs_f32());
            for l in t.lines().filter(|l| l.starts_with("E_") && !lacks(l) || l.starts_with("read ")) {
                wrong.push(format!("{name}:{at}: {l}"));
            }
        }
    }
    println!("{n} examples");
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
    assert!(n >= 28, "only {n} examples found");
}

//! `kiln guide`: everything it names exists in this build. The card is read back as an agent reads it, line by line.
use kiln_mcp::{guide, tools, Config, Server};
use serde_json::{json, Value};
use std::collections::BTreeSet;

fn start(name: &str) -> (Server, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("kiln-guide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Server::new(Config::stub(dir.clone(), 0));
    ask(&mut s, "scene", json!({"open": "a.kiln"})).unwrap();
    (s, dir)
}

fn ask(s: &mut Server, tool: &str, a: Value) -> Result<String, String> {
    let (t, err) = s.call(tool, &a);
    if err {
        Err(t)
    } else {
        Ok(t)
    }
}

/// Things the texts may name: the lines run as they are, whoever writes them.
const SCENE: &str = "mesh ball sphere r=0.3
mesh sheet plane size=1
mesh floor plane size=6
mat Red base=0.6,0.05,0.03
obj Hero mesh=ball mat=Red pos=0,0,0.3
obj Table mesh=sheet pos=2,0,0.7
obj Head mesh=ball pos=0,0,1.6";

/// The reasons a right line may still fail here: a file, the library or a thing of the reader's.
fn only_missing(t: &str) -> bool {
    let miss = [
        "No such file",
        "(os error 2)",
        "not found",
        "unknown obj '",
        "unknown mat '",
        "nothing named '",
        "no object",
        "no obj ",
        "no part or object",
        "KILN_ASSETS_NET",
        "E_ASSET",
        "unknown clip '",
        "unknown cam '",
        "does not exist",
        "nothing in the scene matches",
        "unknown mesh '",
    ];
    t.lines()
        .filter(|l| l.starts_with("E_"))
        .all(|l| miss.iter().any(|m| l.contains(m)))
}

/// The card's lines in the order of the card, those of each artist topic in a scene of their own.
#[test]
fn every_line_of_the_texts_runs() {
    let card = guide::card();
    let mut texts = vec![("card".to_string(), card.clone())];
    for w in guide::artist_words() {
        texts.push((w.to_string(), guide::artist(w).unwrap()));
    }
    let mut wrong = vec![];
    for (name, text) in &texts {
        let lines = guide::lines(text);
        assert!(name != "card" || lines.len() > 20, "{lines:?}");
        if lines.is_empty() {
            continue;
        }
        let (mut s, dir) = start(&format!("run-{name}"));
        ask(&mut s, "edit", json!({"kiln": SCENE})).unwrap();
        for l in lines {
            match ask(&mut s, "edit", json!({"kiln": l})) {
                // under the rain the floor is solid already
                Ok(t) if t.starts_with("ok rev") || t.starts_with("unchanged") => {}
                Err(t) if only_missing(&t) => {}
                Ok(t) | Err(t) => wrong.push(format!("{name}: {l}\n   {t}")),
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// `key=` in a text: the words before an equals sign, outside quotes.
fn keys(text: &str) -> BTreeSet<String> {
    let mut v = BTreeSet::new();
    for l in text.lines() {
        for part in l.split('"').step_by(2) {
            let at = part.match_indices('=').map(|x| x.0);
            for i in at {
                let w = part[..i]
                    .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .next();
                let w = w.unwrap().trim_start_matches(|c: char| c.is_ascii_digit());
                if !w.is_empty() {
                    v.insert(w.to_string());
                }
            }
        }
    }
    v
}

/// Keys that the parser of a file does not know: of the lines only an edit has, and of the tools.
fn more_keys() -> BTreeSet<String> {
    let mut v = keys("aim= look_at= on= tex= tex_repeat= preset= part= asset= lights= window= photo= at= name= mat= rot= scale= pattern=");
    if tools::INSPECT_HELP.contains("\nrealism") {
        v.extend(keys("fix= ignore="));
    }
    let tools: Value = serde_json::from_str(tools::TOOLS_JSON).unwrap();
    let list = tools["tools"].as_array().or(tools.as_array()).unwrap();
    for t in list {
        v.extend(
            t["inputSchema"]["properties"]
                .as_object()
                .unwrap()
                .keys()
                .cloned(),
        );
    }
    for (p, _) in kiln_mcp::parts::lookup("")
        .lines()
        .filter_map(|l| l.split_once(": "))
    {
        if !p.contains(' ') {
            v.extend(keys(&kiln_mcp::parts::lookup(&format!("{p},{p},{p},{p}"))));
        }
    }
    v
}

fn more_and(mut v: BTreeSet<String>, k: &str) -> BTreeSet<String> {
    v.insert(k.to_string());
    v
}

/// The help of a word lists every key its line takes: what a person sees in a panel, an agent sees here.
#[test]
fn every_setting_is_in_the_help() {
    // these take no keys, or their help is the whole list
    let other = [
        "geo", "code", "import", "add", "presets", "fog", "pano", "comp", "effects", "finish", "track",
        "key", "wind", "rule", "scene", "extra", "rm", "undo", "ramp", "time", "graph", "shader",
        "try", "use", "save", "layers", "game", "ref",
    ];
    let mut lost = vec![];
    for w in guide::words() {
        if other.contains(&w) {
            continue;
        }
        let own = own_keys(w);
        if own.is_empty() {
            lost.push(format!("{w}: no keys found"));
        }
        let help = tools::help(Some(w));
        let said: BTreeSet<&str> = help
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .collect();
        let not = own.iter().filter(|k| !said.contains(k.as_str()));
        lost.extend(not.map(|k| format!("{w}: {k}=")));
    }
    assert!(lost.is_empty(), "not in the help: {}", lost.join(", "));
}

fn own_keys(kind: &str) -> BTreeSet<String> {
    let k = tools::statement_keys(kind).unwrap_or_default();
    // `base_tex (slot: ..)`: the names only
    let k = k
        .split(' ')
        .filter(|w| !w.is_empty() && w.chars().all(|c| c.is_alphanumeric() || c == '_'));
    k.map(str::to_string).collect()
}

/// Calls of a tool in the texts (`inspect what=light sel=Hero`) are understood.
#[test]
fn every_call_of_the_texts_is_known() {
    let mut text = guide::card();
    for w in guide::artist_words() {
        text += &format!("\n{}", guide::artist(w).unwrap());
    }
    let (mut s, dir) = start("calls");
    ask(&mut s, "edit", json!({"kiln": SCENE})).unwrap();
    let mut n = 0;
    for tool in ["inspect", "render"] {
        for at in text.split(&format!("{tool} ")).skip(1) {
            let mut a = json!({});
            for w in at.split_whitespace() {
                let Some((k, v)) = w.split_once('=') else {
                    break;
                };
                let v = v.trim_end_matches(|c: char| ";.,:)`".contains(c));
                a[k] = match v {
                    "true" | "false" => json!(v == "true"),
                    _ if k == "frame" => json!(v.parse::<i32>().unwrap()),
                    _ => json!(v.trim_matches('"')),
                };
            }
            let known =
                |k: &str| ["what", "sel", "frame", "frames", "mode", "inline", "res"].contains(&k);
            let a_ = a.as_object().unwrap();
            // `<word>` is for the reader to fill in; `render look=` is a line
            if a_.is_empty()
                || at.contains("=<") && a.to_string().contains('<')
                || !a_.keys().all(|k| known(k))
            {
                continue;
            }
            n += 1;
            if tool == "render" {
                // the folder goes away afterwards
                a["wait"] = json!(true);
            }
            if let Err(t) = ask(&mut s, tool, a.clone()) {
                assert!(
                    !t.contains("E_ARG") && !t.contains("unknown check"),
                    "{tool} {a}: {t}"
                );
            }
        }
    }
    assert!(n > 0, "the texts call no tool");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Every key the texts name exists; in a first-use line it is a key of that kind.
#[test]
fn every_key_of_the_texts_exists() {
    let more = more_keys();
    assert!(
        more.len() > 40 && more.contains("frames") && more.contains("window"),
        "{more:?}"
    );
    let mut all = more.clone();
    for w in guide::words() {
        all.extend(own_keys(w));
        // words a line takes without `K x=` before its keys
        let t = tools::help(Some(w));
        let ex = t.split_once("example:\n").map_or("", |x| x.1);
        let whole = ["geo", "comp", "seq"].contains(&w);
        all.extend(keys(if whole { &t } else { ex }));
    }
    let mut wrong = vec![];
    let mut text = guide::card();
    for w in guide::artist_words() {
        text += &format!("\n{}", guide::artist(w).unwrap());
    }
    // the lines that run are proven by running; x, y and z are places
    for l in guide::lines(&text) {
        text = text.replacen(&l, "", 1);
    }
    // `key=value`: any
    all.extend(["x", "y", "z", "key"].map(String::from));
    let more = more_and(more, "key");
    wrong.extend(keys(&text).difference(&all).map(|k| format!("{k}=")));
    for (kind, line) in guide::first() {
        assert!(guide::words().contains(kind), "'{kind}' starts no line");
        let mut own = own_keys(kind);
        own.extend(more.iter().cloned());
        // what the other lines it names take: `cloth: .. physics frames=`
        for w in line
            .split(|c: char| !c.is_alphanumeric())
            .filter(|w| guide::words().contains(w))
        {
            own.extend(own_keys(w));
        }
        wrong.extend(keys(line).difference(&own).map(|k| format!("{kind}: {k}=")));
    }
    assert!(wrong.is_empty(), "no such key: {}", wrong.join(", "));
}

/// Written into a file by hand, without MCP, the lines stand as they are (an edit has a few more).
#[test]
fn the_lines_make_a_file() {
    let card = guide::card();
    let Some(head) = card.split("these lines: ").nth(1) else {
        // the card shows no file
        return;
    };
    let mut text = String::new();
    for l in head.lines().next().unwrap().split("; ") {
        text += &format!("{l}\n");
    }
    let mut seen = BTreeSet::from(["render", "cam", "timeline"]);
    let lines = guide::lines(&card);
    for l in &lines {
        let w = l.split(' ').next().unwrap();
        let edit = ["add", "import", "key"].contains(&w)
            || l.contains("man.glb")
            || l.contains("pattern=");
        // lines there is one of: the first that says it
        if !edit
            && !text.contains(l.as_str())
            && (!["world", "render", "cam", "timeline"].contains(&w) || seen.insert(w))
        {
            text += &format!("{l}\n");
        }
    }
    if let Err(e) = kiln_lang::seq::parse_doc(&text) {
        panic!("{e:?}\n{text}");
    }
}

/// A topic shows its artist lines, a word that is no topic shows them alone, and all are short.
#[test]
fn artist_lines_are_in_the_help() {
    let mut seen = BTreeSet::new();
    for w in guide::artist_words() {
        assert!(seen.insert(w), "'{w}' twice");
        let a = guide::artist(w).unwrap_or_else(|| panic!("'{w}' has no lines"));
        assert!(a.lines().count() <= 5, "{w}: more than 5 lines");
        let t = tools::help(Some(w));
        assert_eq!(t.matches(&a).count(), 1, "{w}: {t}");
    }
}

/// The edit reply has the line of a kind once.
#[test]
fn a_first_use_is_in_the_reply_once() {
    for (i, (kind, line)) in guide::first().into_iter().enumerate() {
        let help = tools::help(Some(kind));
        let ex = help.split_once("example:\n").map_or("", |x| x.1);
        let ex = ex.split("\nmore keys").next().unwrap();
        let ex = match kind {
            // topics without an example of their own line
            _ if ex.lines().any(|l| l.split(' ').next() == Some(kind)) => ex,
            "cam" => "cam Cam lens=50",
            "light" => "light Key power=100",
            "obj" => "obj Empty pos=0,0,1",
            "seq" => "seq loudness=-14",
            "code" => "code Row n=3 { for i in 0..n { box(pos=[i,0,0.2], size=0.3) } }",
            _ => panic!("{kind}: no example to try it with"),
        };
        let (mut s, dir) = start(&format!("first-{i}"));
        let t = ask(&mut s, "edit", json!({"kiln": ex})).unwrap();
        assert_eq!(t.matches(line).count(), 1, "{kind}: {t}");
        let last = ex
            .lines()
            .find(|l| l.split(' ').next() == Some(kind))
            .unwrap();
        let again = last.replace(['1', '2', '3'], "4");
        let (t, _) = s.call("edit", &json!({"kiln": again}));
        assert!(!t.contains(line), "{kind}, the second time: {t}");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

/// Every `sel=`, `what=` and `kiln guide` word in the card answers, and every word of the language is in it.
#[test]
fn every_word_of_the_card_is_explained() {
    let card = guide::card();
    for at in card
        .split(": see ")
        .skip(1)
        .chain(card.split("(see ").skip(1))
    {
        let w = at.split(')').next().unwrap();
        assert!(
            !tools::help(Some(w)).starts_with("no help topic"),
            "see {w}"
        );
    }
    let cut = |c: char| !(c.is_alphanumeric() || c == '_');
    for at in card.split("help sel=").skip(1) {
        let w = at.split(cut).next().unwrap();
        if !w.is_empty() && w != "hdri" {
            assert!(
                !tools::help(Some(w)).starts_with("no help topic"),
                "sel={w}"
            );
        }
    }
    let has: BTreeSet<&str> = card.split(cut).collect();
    let g = kiln_lang::gbnf_generate();
    let l = g.lines().find(|l| l.starts_with("stmt ::= ")).unwrap();
    for w in l["stmt ::= ".len()..].split(" | ") {
        let w = w.trim_start_matches("st-");
        assert!(has.contains(w), "'{w}' is not in the card");
    }
    for w in kiln_lang::seq::SEQ_KEYWORDS {
        assert!(has.contains(w), "'{w}' is not in the card");
    }
    // the same text by MCP
    let (mut s, dir) = start("words");
    let t = ask(&mut s, "inspect", json!({"what": "help", "sel": "guide"})).unwrap();
    assert_eq!(t.trim(), card.trim());
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Words an agent asks with that are no line of the language lead to the row that does it, whatever the card says there.
#[test]
fn plain_words_find_their_row() {
    let mut lost = vec![];
    for (to, words) in guide::SAME {
        for w in words.split(' ') {
            if tools::help(Some(w)).starts_with("no help topic") {
                lost.push(format!("{w} (looked for: {to})"));
            }
        }
    }
    assert!(
        lost.is_empty(),
        "guide::SAME leads nowhere: {}",
        lost.join(", ")
    );
    for (w, says) in [
        ("boolean", "cut"),
        ("ocean", "liquid"),
        ("sunset", "world "),
        ("lookat", "look"),
    ] {
        let t = tools::help(Some(w));
        assert!(t.contains(says), "{w}: {t}");
    }
    assert!(tools::help(Some("blob")).starts_with("no help topic"));
}

/// What people who know Blender or three.js write first: the hint is the Kiln way, not a list to search.
#[test]
fn first_guesses_get_the_right_word() {
    let (mut s, dir) = start("guesses");
    ask(&mut s, "edit", json!({"kiln": "mesh postShape cube size=0.1\nobj Post mesh=postShape pos=9,9,0"})).unwrap();
    for (l, hint) in [
        (
            "sphere Ball r=0.5",
            "`mesh BallMesh sphere r=0.5; obj Ball mesh=BallMesh`",
        ),
        ("obj Ball mesh=sphere", "`mesh BallMesh sphere; obj Ball mesh=BallMesh`"),
        ("track Cam target=Mug", "move Cam look of=Ball"),
        ("box Crate", "`mesh CrateMesh cube; obj Crate mesh=CrateMesh"),
        ("fog thick", "world fog=0.05"),
        ("background color=0,0,0", "world color="),
        ("text Title \"Hello\"", "strip Title text="),
        ("animate Ball pos=0,0,1", "track Go Ball.pos"),
        ("light L point intensity=100", "power= in W"),
        ("cam Cam dof=2", "fstop= blurs, 2.8 much"),
        ("obj Post color=1,0,0", "`mat PostMat base=1,0,0; obj Post mat=PostMat`"),
        ("timeline fps=24 duration=4", "frames=1..96"),
        ("render shutter=180", "shutter=0.5 is 180 degrees"),
        ("render look=moody", "cinematic"),
        ("add sphere at=0,0,1", "add part=sphere"),
        ("add part=horse at=0,0,1", "what=assets"),
    ] {
        let t = ask(&mut s, "edit", json!({"kiln": l})).unwrap_err();
        assert!(t.contains(hint), "{l}: {t}");
    }
    // these can mean only one thing: taken, and said
    for (l, said) in [
        ("mat Red base=red", "read base=red as base=#ff0000"),
        ("fog density=0.1", "read fog density=0.1 as world fog=0.1"),
        ("mesh C cylinder r=0.2 height=1", "read height as depth"),
    ] {
        let t = ask(&mut s, "edit", json!({"kiln": l})).unwrap();
        assert!(t.contains(said), "{l}: {t}");
    }
    // the one line for a shape works for each of them
    let mut n = 0;
    for shape in [
        "cube", "plane", "sphere", "ico", "cylinder", "cone", "torus", "star", "poly", "rrect",
    ] {
        let l = format!("obj Ball mesh={shape}");
        let t = ask(&mut s, "edit", json!({"kiln": l})).unwrap_err();
        let one = t
            .split("a shape and a thing: `")
            .nth(1)
            .and_then(|x| x.split('`').next());
        if let Some(l) = one {
            n += 1;
            let r = ask(&mut s, "edit", json!({"kiln": l}));
            assert!(r.is_ok(), "{l}: {r:?}");
            ask(&mut s, "edit", json!({"kiln": "rm Ball BallMesh"})).unwrap();
        }
    }
    assert!(n == 10, "{n}");
    // these are understood as they are
    ask(&mut s, "edit", json!({"kiln": "cam Cam lookat=0,0,1"})).unwrap();
    ask(
        &mut s,
        "edit",
        json!({"kiln": "add part=mug as=Cup at=0,0,1"}),
    )
    .unwrap();
    let t = ask(&mut s, "scene", json!({})).unwrap();
    assert!(t.contains("obj Cup "), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The line for a lamp that looks at a thing does turn it there.
#[test]
fn the_look_at_line_hits() {
    let (mut s, dir) = start("look");
    let lines = guide::lines(&guide::card());
    let Some(l) = lines.iter().find(|l| l.starts_with("con Lamp track_to")) else {
        // the card shows another way
        return;
    };
    let scene = "mesh ball sphere r=0.5\nobj Ball mesh=ball pos=3,1,0.5\nlight Lamp spot power=300 pos=-2,-2,3\ncam Cam pos=0,-9,2 rot=85,0,0";
    ask(&mut s, "edit", json!({"kiln": format!("{scene}\n{l}")})).unwrap();
    let t = ask(&mut s, "inspect", json!({"what": "light", "sel": "Lamp"})).unwrap();
    assert!(t.contains("-> Ball"), "{t}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The start text sends nobody to Blender, and to the card.
#[test]
fn the_start_text_leads_to_the_card() {
    let t = tools::INSTRUCTIONS;
    assert!(!t.contains("blender") && !t.contains("Blender"), "{t}");
    assert!(t.contains("sel=guide"), "{t}");
}

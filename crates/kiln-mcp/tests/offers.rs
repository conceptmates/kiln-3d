//! Every line a refused edit offers is sent as it stands: it goes in, and changes nothing the edit was not about.
use kiln_mcp::{Config, Server};
use serde_json::json;

const SCENE: &str = "kiln 1\nscene offers\nmat Red base=0.8,0.1,0.1\nmat Oak base=0.4,0.2,0.1\nmesh Ball sphere r=0.5\nmesh Top cube size=1\nmesh Can cylinder r=0.5 depth=1\n\
obj Ball mesh=Ball mat=Red\nobj \"Old Lamp\" mesh=Top pos=2,0,0\nobj Leg1 mesh=Can pos=0,2,0\nobj Leg2 mesh=Can pos=1,2,0\nlight Key area power=100 pos=0,-3,3\nlight Sun sun strength=3\ncam Hero pos=0,-5,1 rot=80,0,0\n";

/// Wrong lines of every kind: slips, words of other programs, names that are not there, two mistakes at once.
const WRONG: &[&str] = &[
    "obj Ball matt=Red", "obj Ball mat=Redd", "obj Ball mesh=Topp", "obj Ball psos+=0,0,1", "obj Ball scale*=2", "obj Ball rotation=0,0,1.57",
    "obj Ball color=red", "obj Ball rough=0.3", "obj Ball radius=2", "obj Ball shape=cube", "obj New shape=sphere", "obj New radius=2", "obj Ball lookat=Leg1",
    "obj \"Old Lamp\" color=red", "obj \"Old Lamp\" opacity=0.5", "obj \"Old Lamp\" matt=Red", "obj Leg3 pos+=0,0,1", "obj Bal pos+=0,0,1",
    "mesh Plate cube size=1 pos=0,0,1", "mesh Box box size=1", "mesh=plane", "obj Floor mesh=plane", "mesh Can segments=32 h=2 colour=red",
    "mat Red ruogh=0.4", "mat Red ruogh=0.4 mettal=1", "mat Red base=redd", "mat Red opacity=0.5", "mat Red bump=0.1", "mat Red base=copper opacity=0.5", "mat Red repeat=4",
    "light Dir sun intensity=5", "light Fill area intensity=5 penumbra=0.2", "light Key intensity=high", "light Key pwoer=50", "light Sun power=5", "light Spot2 spot angle=0.5",
    "cam Hero fieldOfView=50", "cam Hero near=0.1", "cam Hero focus_obj=Bal", "cam Hero lnes=50", "cam Hero active=true", "cam Shot2 shot=closup of=Ball",
    "world fogDensity=0.05", "world skyColor=blue", "world exposure=1", "world hdri=#88aaff", "render width=1280", "render motion_blur=1", "render background=red", "render sampels=64", "render dof=true",
    "timeline duration=4", "body Ball dynamic=true mass=2", "body Ball active linear_damping=0.1", "body Bal active", "key Ball fram=5 pos=0,0,1", "key Bal frame=5 pos=0,0,1",
    "strip t text=\"Hi\" start=1 end=20", "strip t text=\"Hi\" layer=2", "strip t text=\"Hi\" background=black", "track Go Ball.pos linaer 1:0,0,0 9:0,0,1",
    "key Leg1 frame=24 easing=linear", "key Leg9 frame=10 pos=0,0,1 easing=linear", "key Ball frame=24 rotation=0,0,3.14159", "key Sun frame=1 color=255,0,0", "strip Title text=\"Kiln | 3D\" start=1 end=48",
    "obj Ball lookat=0,0,0", "obj New mesh=stick pos=1,2,3", "obj New mesh=Ball mat=Gold", "obj New sphere r=2", "obj New mesh=Ball color=red roughness=0.3 metallic=1", "obj Ball color=red mass=2",
    "rm key Ball", "rm material Ball", "delete rigidbody Ball", "rm Leg3", "rm mat Redd", "add part=tabel", "add part=mug nmae=Cup", "add part=armchair mat.default=Red", "ambientLight A x=1", "PerspectiveCamera Cam2 fov=50", "gravity y=-9.8", "tonemapping agx",
    "obj Ball pos=1,0,0, rot=0,0,90", "obj Ball pos=1 0 0", "obj Ball pos=1,0", "obj Ball parent=Nobody", "con Ball track_too target=Leg1",
];

fn lines(reply: &str) -> Vec<String> {
    let mut out = vec![];
    // `fix 2: ..` of a held list; quoted text is no form
    let line = |s: &str| {
        let s = s.strip_prefix("fix ").and_then(|s| s.split_once(": ")).filter(|s| s.0.chars().all(|c| c.is_ascii_digit() || c == '.')).map_or(s, |s| s.1);
        let bare: String = s.split('"').step_by(2).collect();
        let form = ["NAME", "<", "=..", " ..", "…", "|"].iter().any(|f| bare.contains(f));
        let known = s.split(' ').next().is_some_and(|w| ["add", "rm", "key"].contains(&w) || kiln_lang::keys::shape(w).is_some());
        (s.contains(' ') && known && !form).then(|| s.to_string())
    };
    for l in reply.lines() {
        if l.starts_with("fix ") {
            out.extend(line(l));
        }
        let Some((_, h)) = l.split_once("; hint: ").filter(|_| l.starts_with("E_")) else { continue };
        if let Some(s) = h.strip_prefix("send: ") {
            out.push(s.split("; also near: ").next().unwrap().to_string());
        }
        out.extend(h.split('`').skip(1).step_by(2).filter_map(line));
    }
    out
}

#[test]
fn every_line_that_is_offered_goes_in() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("offers");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("s.kiln"), SCENE).unwrap();
    let mut s = Server::new(Config::stub(dir.clone(), 0));
    s.call("scene", &json!({"open": "s.kiln"}));
    let mut send = |k: &str| {
        std::fs::write(dir.join("s.kiln"), SCENE).unwrap();
        let (t, e) = s.call("edit", &json!({ "kiln": k }));
        (t, e, std::fs::read_to_string(dir.join("s.kiln")).unwrap())
    };
    let (mut n, mut wrong) = (0, vec![]);
    for l in WRONG {
        // alone, and in a list where it is held
        for k in [l.to_string(), format!("obj Tree mesh=Top pos=9,0,0\n{l}\nmat Leaf base=0,1,0")] {
            let (t, bad, now) = send(&k);
            println!("> {l}\n{t}\n");
            if !bad {
                continue;
            }
            assert_eq!(now, SCENE, "{l}");
            for x in lines(&t) {
                n += 1;
                let (r, bad, now) = send(&x);
                let lost: Vec<&str> = SCENE.lines().filter(|o| !now.contains(o)).filter(|o| {
                    // a line of the scene may change only when the offered line is about it
                    let name = kiln_mcp::text::unquote(&kiln_mcp::text::tokens(o)[1].text);
                    !x.contains(&name)
                }).collect();
                if bad || !lost.is_empty() {
                    wrong.push(format!("{l}\n   offers {x}\n   {} {lost:?}", r.lines().next().unwrap_or("")));
                }
            }
        }
    }
    println!("{n} lines offered");
    assert!(wrong.is_empty(), "{} of {n} offered lines are wrong:\n{}", wrong.len(), wrong.join("\n"));
    // a line with an example in the place of a value is none: those are said in words
    assert!(n >= 75, "only {n} lines offered");
}

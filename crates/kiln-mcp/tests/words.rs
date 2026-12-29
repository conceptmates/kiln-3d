//! Every foreign word of the tables, sent as an agent sends it: read as the Kiln word, or answered with lines that run.
use kiln_mcp::words::{doubts, read, How, Things, LAMPS, STARTS, TAKEN, TOLD, VALUES};
use kiln_mcp::{Config, Server};
use serde_json::json;

const SCENE: &str = "kiln 1\nscene words\nmat Red base=0.8,0.1,0.1\nmat Wood base=1,1,1 base_tex=\"a.png\"\nmat Glow base=0,0,0 emit=1,1,1\nmat Cut base=0,1,0 alpha=mask\nmesh Ball sphere r=0.5\nmesh Can cylinder r=0.5 depth=1\n\
obj Ball mesh=Ball mat=Red\nobj Can mesh=Can pos=2,0,0\nlight Key area power=100 pos=0,-3,3\nlight Spot spot power=100 pos=0,-3,3\nlight Sun sun strength=3\n\
cam Cam pos=0,-5,1 rot=80,0,0\nbody Ball active\nbody Can passive\nstrip Title text=Hi frames=1..9 ch=2\n";

struct Kiln {
    s: Server,
    dir: std::path::PathBuf,
}

fn open(name: &str) -> Kiln {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("words-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let grey = image::RgbImage::from_pixel(8, 8, image::Rgb([128, 128, 128]));
    for f in ["relief.png", "mr.png", "a.png"] {
        grey.save(dir.join(f)).unwrap();
    }
    std::fs::write(dir.join("s.kiln"), SCENE).unwrap();
    let mut s = Server::new(Config::stub(dir.clone(), 0));
    let (t, e) = s.call("scene", &json!({"open": "s.kiln"}));
    assert!(!e, "{t}");
    Kiln { s, dir }
}

impl Kiln {
    /// The scene as it was, then `lines`: the reply, and whether it was refused.
    fn send(&mut self, lines: &str) -> (String, bool) {
        std::fs::write(self.dir.join("s.kiln"), SCENE).unwrap();
        let (t, e) = self.s.call("edit", &json!({ "kiln": lines }));
        (t, e)
    }
}

/// A thing of the scene for a statement.
fn head(kw: &str, key: &str) -> &'static str {
    match (kw, key) {
        ("mat", "tile") => "mat Wood",
        ("mat", "emit_strength") => "mat Glow",
        ("mat", "cutoff") => "mat Cut",
        ("mat", _) => "mat Red",
        ("obj", "bare") => "obj Can",
        ("obj", _) => "obj Ball",
        ("light", "cone" | "blend") => "light Spot",
        ("light", "radius" | "range") => "light Spot",
        ("light", _) => "light Key",
        ("cam", _) => "cam Cam",
        ("mesh", _) => "mesh Ball",
        ("key", _) => "key Ball frame=5 pos=0,0,1",
        ("body", _) => "body Ball active",
        ("strip", _) => "strip Title",
        ("world", "fog_color") => "world fog=0.05",
        ("world", _) => "world",
        ("render", _) => "render",
        ("timeline", _) => "timeline",
        _ => panic!("{kw}"),
    }
}

/// A value the Kiln key takes.
fn value(kw: &str, key: &str) -> &'static str {
    match key {
        "base" | "color" | "fog_color" => "tomato",
        "emit" => "orange",
        "alpha" => "BLEND",
        "cull" | "unlit" | "vcol" | "shadow" | "hide" | "camera" | "transparent" => "true",
        "base_tex" | "normal_tex" | "emit_tex" | "ao_tex" | "hdri" => "\"a.png\"",
        "pos" if kw == "strip" => "0.5,0.5",
        "rot" => "10,20,30",
        // so many are no radians
        "spin" => "0,0,90",
        "pos" | "scale" | "vel" => "1,2,3",
        "fstop" => "2.8",
        "pct" => "2",
        "mat" => "Red",
        "mesh" => "Can",
        "parent" | "aim" | "focus_obj" => "Can",
        "clip" => "0.1..100",
        "res" => "640x360",
        "spp" | "fps" | "bounces" => "8",
        "view" => "agx",
        "frames" => "1..48",
        "interp" => "linear",
        "vis" => "false",
        "shape" if kw == "body" => "hull",
        "size" => "90",
        "font" => "DejaVuSans",
        "text" => "Hello",
        "ch" => "3",
        "fade_in" | "fade_out" => "4",
        "subsurf" => "1",
        "lens" => "50",
        "temp" => "4000",
        "cone" => "40",
        _ => "0.5",
    }
}

/// Every row on a server of its own (a word is said once), rows side by side.
fn each<T: Sync>(name: &str, rows: &[T], test: &(dyn Fn(&mut Kiln, &T) -> Vec<String> + Sync)) {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let wrong = std::sync::Mutex::new(vec![]);
    let one = || loop {
        let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let Some(r) = rows.get(i) else { break };
        let w = test(&mut open(&format!("{name}{i}")), r);
        wrong.lock().unwrap().extend(w);
    };
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(one);
        }
    });
    let wrong = wrong.into_inner().unwrap();
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// The start of a reply on one line.
fn short(t: &str) -> String {
    t.lines().take(3).collect::<Vec<_>>().join(" / ")
}

#[test]
fn every_certain_word_is_read_and_said() {
    each("taken", TAKEN, &|k, (kw, words, key, how)| {
        let mut wrong = vec![];
        for w in words.split(' ') {
            let h = if (*kw, *key) == ("key", "pos") { "key Ball frame=5" } else { head(kw, key) };
            let v = if *how == How::Blur { "true" } else { value(kw, key) };
            let l = format!("{h} {}={v}", w.to_uppercase());
            let (t, bad) = k.send(&l);
            if bad || !t.contains("\nread ") {
                wrong.push(format!("{l}\n   {}", short(&t)));
            }
        }
        wrong
    });
}

/// Values people write: a number, a switch, a point, a colour, a name, a turn, a size, frames, a picture, a shape, a curve.
const VALUE: &[&str] = &["0.37", "true", "false", "7", "0.5,2,0.25", "red", "Can", "0,0,90", "640x360", "3..48", "\"a.png\"", "cube", "easeInOut", "5200"];

/// The numbers and words of a value as they stand in a line of Kiln.
fn holds(line: &str, v: &str) -> bool {
    // 0 to 255 has only one meaning for a colour that is no light
    let c = if v == "0,0,90" { Some("#00005a".into()) } else { kiln_mcp::words::colour(v) };
    let v = v.trim_matches('"');
    line.contains(v) || c.is_some_and(|c| line.contains(&c)) || v == "true" || v == "easeInOut" && line.contains("cubic")
}

#[test]
fn every_other_word_is_answered_with_lines_that_run() {
    each("told", TOLD, &|k, (kw, words, says)| {
        let (mut wrong, mut lines_of_row) = (vec![], 0);
        for w in words.split(' ') {
            // whoever has a material gets words: others may use it, too
            let about = if says.contains("tex_xf") { "tile" } else if says.contains("Mat ") { "bare" } else { "" };
            for v in if kw.is_empty() { &VALUE[..1] } else { VALUE } {
                let l = if kw.is_empty() { format!("{w} A x={v}") } else { format!("{} {w}={v}", head(kw, about)) };
                let (t, bad) = k.send(&l);
                let hint = t.lines().next().unwrap_or("").to_string();
                let lines: Vec<&str> = hint.split('`').skip(1).step_by(2).collect();
                if !bad || !hint.contains("; hint: ") {
                    wrong.push(format!("{l}: no answer\n   {hint}"));
                }
                lines_of_row += lines.len();
                for x in lines {
                    // no example in the place of what was sent
                    if !holds(x, v) && !x.starts_with("add preset") {
                        wrong.push(format!("{l} -> {x}: without {v}"));
                    }
                    let (t, bad) = k.send(x);
                    if bad {
                        wrong.push(format!("{l} -> {x}\n   {}", short(&t)));
                    }
                }
            }
        }
        if says.contains('`') && lines_of_row == 0 {
            wrong.push(format!("{kw} {words}: no line for any value"));
        }
        wrong
    });
}

/// Brackets round numbers are those of Python: the same is asked and read as without them.
#[test]
fn brackets_change_nothing() {
    let mut k = open("brackets");
    for l in ["obj Ball rotation_euler=(1.5708, 0, 0)", "obj Ball rotation+=[0,0,1.57]", "light Sun color=(255,200,150)", "mat Red color=(255,0,0)", "mat Red emissive=[255,128,0]", "mat New base_color=(0.8,0.2,0.1) opacity=0.5"] {
        let (a, b) = (k.send(l), std::fs::read_to_string(k.dir.join("s.kiln")).unwrap());
        let (c, e) = (k.send(&l.replace(['(', ')', '[', ']'], "").replace(", ", ",")), std::fs::read_to_string(k.dir.join("s.kiln")).unwrap());
        assert!(a.1 == c.1 && (!a.1 || a.0.lines().next() == c.0.lines().next()) && b == e, "{l}\n{}\n{}", a.0, c.0);
    }
}

/// A text, a name and a file keep theirs.
#[test]
fn brackets_of_a_text_stay() {
    let mut k = open("bracket-text");
    for (l, has) in [("strip Title text=(2025)", "text=\"(2025)\""), ("strip Title text=[1]", "text=\"[1]\""), ("mesh \"(2)\" cube\nobj Ball mesh=(2)", "mesh=\"(2)\""), ("obj \"(1)\" mesh=Can\nobj Ball parent=(1)", "parent=\"(1)\"")] {
        let (t, e) = k.send(l);
        let file = std::fs::read_to_string(k.dir.join("s.kiln")).unwrap();
        assert!(!e && file.contains(has), "{l}\n{t}\n{file}");
    }
    // a number still loses them
    assert!(!k.send("obj Ball pos=(0,0,2)").1);
}

/// `(a line with a foreign word, the same in Kiln)`, one for every row of [`TAKEN`]: they make the same scene.
const MEANS: &[(&str, &str)] = &[
    ("mat Red baseColorFactor=0.2,0.4,0.6", "mat Red base=0.2,0.4,0.6"),
    ("mat Red metalness=0.7", "mat Red metal=0.7"),
    ("mat Red roughnessFactor=0.3", "mat Red rough=0.3"),
    ("mat Red smoothness=0.9", "mat Red rough=0.1"),
    ("mat Red specularIntensity=0.4", "mat Red specular=0.4"),
    // Blender: 0.5 is a plain surface, in Kiln 1
    ("mat Red specular_level=0.5", "mat Red specular=1"),
    ("mat Red index_of_refraction=1.33", "mat Red ior=1.33"),
    ("mat Red transmission_weight=0.8", "mat Red transmission=0.8"),
    ("mat Red coat_weight=0.5", "mat Red clearcoat=0.5"),
    ("mat Red sheen_weight=0.5", "mat Red sheen=0.5"),
    // the same word in the units and defaults of OpenPBR
    ("mat Red openpbr coat_weight=0.5", "mat Red metal=0 rough=0.3 ior=1.5 specular=1 clearcoat=0.5 clearcoat_rough=0 clearcoat_ior=1.6 clearcoat_dark=1 base=0.8,0.8,0.8"),
    ("mat Red clearcoatRoughness=0.1", "mat Red clearcoat_rough=0.1"),
    ("mat Red anisotropy=0.6", "mat Red aniso=0.6"),
    ("mat Red emissive=0.5,0.2,0", "mat Red emit=0.5,0.2,0"),
    // three.js: 0 is switched off
    ("mat Red alphaTest=0 rough=0.4", "mat Red rough=0.4"),
    ("mat Glow emissiveIntensity=3", "mat Glow emit_strength=3"),
    ("mat Red alphaMode=BLEND", "mat Red alpha=blend"),
    // three.js: the limit alone cuts
    ("mat Red alphaTest=0.4", "mat Red alpha=mask cutoff=0.4"),
    ("mat Cut alphaCutoff=0.4", "mat Cut cutoff=0.4"),
    ("mat Red backfaceCulling=true", "mat Red cull=true"),
    ("mat Red doubleSided=false", "mat Red cull=true"),
    ("mat Red shadeless=true", "mat Red unlit=true"),
    ("mat Red normalScale=0.5", "mat Red normal_scale=0.5"),
    ("mat Red occlusionStrength=0.5", "mat Red ao=0.5"),
    ("mat Red vertexColors=true", "mat Red vcol=true"),
    ("mat Red subsurface_weight=0.5", "mat Red subsurface=0.5"),
    ("mat Red baseColorTexture=\"a.png\"", "mat Red base_tex=\"a.png\""),
    ("mat Red normalMap=\"a.png\"", "mat Red normal_tex=\"a.png\""),
    ("mat Red emissiveMap=\"a.png\"", "mat Red emit_tex=\"a.png\""),
    ("mat Red aoMap=\"a.png\"", "mat Red ao_tex=\"a.png\""),
    ("obj Ball translation=1,2,3", "obj Ball pos=1,2,3"),
    ("obj Ball worldPosition=1,2,3", "obj Ball pos=1,2,3"),
    ("obj Ball rotation=0,0,90", "obj Ball rot=0,0,90"),
    ("obj Ball rotation_degrees=0,0,5", "obj Ball rot=0,0,5"),
    ("obj Ball localScale=2,2,2", "obj Ball scale=2,2,2"),
    ("obj Ball material=Wood", "obj Ball mat=Wood"),
    ("obj Ball geometry=Can", "obj Ball mesh=Can"),
    ("obj Ball childOf=Can", "obj Ball parent=Can"),
    ("obj Ball castShadow=false", "obj Ball shadow=false"),
    ("obj Ball receiveShadow=true pos=0,0,1", "obj Ball pos=0,0,1"),
    ("obj Ball hide_render=true", "obj Ball hide=true"),
    ("obj Ball visible=false", "obj Ball hide=true"),
    ("obj Ball visible_camera=false", "obj Ball camera=false"),
    ("obj Ball subdivisionLevels=2", "obj Ball subsurf=2"),
    ("light Key location=1,2,3", "light Key pos=1,2,3"),
    ("light Key eulerAngles=45,0,0", "light Key rot=45,0,0"),
    ("light Key rotation_degrees=5,0,0", "light Key rot=5,0,0"),
    ("light Key watts=60", "light Key power=60"),
    ("light Key colour=1,0.5,0.2", "light Key color=1,0.5,0.2"),
    ("light Key kelvin=3000", "light Key temp=3000"),
    ("light Spot shadow_soft_size=0.2", "light Spot radius=0.2"),
    ("light Spot spotAngle=40", "light Spot cone=40"),
    ("light Spot spot_blend=0.3", "light Spot blend=0.3"),
    ("light Key castShadow=false", "light Key shadow=false"),
    ("light Key enabled=false", "light Key hide=true"),
    ("light Key lookAt=0,0,0", "light Key aim=0,0,0"),
    ("cam Cam position=0,-6,2", "cam Cam pos=0,-6,2"),
    ("cam Cam rotation=80,0,0", "cam Cam rot=80,0,0"),
    ("cam Cam rotation_degrees=2,0,0", "cam Cam rot=2,0,0"),
    ("cam Cam focalLength=85", "cam Cam lens=85"),
    ("cam Cam fNumber=2.8", "cam Cam fstop=2.8"),
    ("cam Cam aperture=2.8", "cam Cam fstop=2.8"),
    ("cam Cam focus_distance=4", "cam Cam focus=4"),
    ("cam Cam dofObject=Ball", "cam Cam focus_obj=Ball"),
    ("cam Cam sensorWidth=24", "cam Cam sensor=24"),
    ("cam Cam clippingRange=0.1..50", "cam Cam clip=0.1..50"),
    ("cam Cam ortho_scale=6", "cam Cam ortho=6"),
    ("cam Cam target=0,0,1", "cam Cam aim=0,0,1"),
    ("world background=0.1,0.2,0.3", "world color=0.1,0.2,0.3"),
    ("world background_strength=0.5", "world strength=0.5"),
    ("world envMap=\"a.png\"", "world hdri=\"a.png\""),
    ("world hdri=\"a.png\" hdriRotation=0,0,90", "world hdri=\"a.png\" rot=0,0,90"),
    ("world fog=0.05 fogColour=1,0,0", "world fog=0.05 fog_color=1,0,0"),
    ("render resolution=640x360", "render res=640x360"),
    ("render samples=64", "render spp=64"),
    ("render view_transform=agx", "render view=agx"),
    ("render film_transparent=true", "render transparent=true"),
    ("render use_motion_blur=1", "render shutter=0.5"),
    ("render motion_blur_shutter=0.3", "render shutter=0.3"),
    ("render maxBounces=6", "render bounces=6"),
    ("render resolution_percentage=50", "render pct=50"),
    ("render resolution_scale=0.5", "render pct=50"),
    ("timeline frameRate=30", "timeline fps=30"),
    ("timeline frameRange=1..48", "timeline frames=1..48"),
    ("mesh Ball radius=0.7", "mesh Ball r=0.7"),
    ("mesh Ball material=Red", "mesh Ball mat=Red"),
    ("key Ball frame=5 pos=0,0,1 interpolation=linear", "key Ball frame=5 pos=0,0,1 interp=linear"),
    ("key Ball frame=5 location=0,0,1", "key Ball frame=5 pos=0,0,1"),
    ("key Ball frame=5 rotation=0,0,90", "key Ball frame=5 rot=0,0,90"),
    ("key Ball frame=5 visible=false", "key Ball frame=5 vis=false"),
    ("body Ball active restitution=0.4", "body Ball active bounce=0.4"),
    ("body Ball active linearVelocity=1,0,0", "body Ball active vel=1,0,0"),
    // the same word is Kiln's own for degrees; so many are no radians
    ("body Ball active angularVelocity=0,0,360", "body Ball active spin=0,0,360"),
    ("light Key width=2 height=1", "light Key size=2,1"),
    ("cam Cam near=0.01 far=500", "cam Cam clip=0.01..500"),
    ("render width=1920 height=1080", "render res=1920x1080"),
    ("light Key temp=3.2k", "light Key temp=3200"),
    ("mat Red type=gold color=#ffd700 roughness=0.2", "mat Red metal=1 base=#ffd700 rough=0.2"),
    ("mat Red base_color=0.8,0.2,0.1,1.0 alpha=1.0", "mat Red base=0.8,0.2,0.1,1.0"),
    ("key Ball frame=5 rot=0,0,1.5707963rad", "key Ball frame=5 rot=0,0,90"),
    ("key Key frame=5 color=#ff0000", "key Key frame=5 color=1,0,0"),
    ("body Ball active collision_shape=hull", "body Ball active shape=hull"),
    ("strip Title fontSize=90", "strip Title size=90"),
    ("strip Title fontFamily=DejaVuSans", "strip Title font=DejaVuSans"),
    ("strip Title textColor=1,0,0", "strip Title color=1,0,0"),
    ("strip Title position=0.5,0.2", "strip Title pos=0.5,0.2"),
    ("strip Title content=Hello", "strip Title text=Hello"),
    ("strip Title channel=3", "strip Title ch=3"),
    ("strip Title fadeIn=4", "strip Title fade_in=4"),
    ("strip Title fadeOut=4", "strip Title fade_out=4"),
];

#[test]
fn a_word_that_is_read_makes_the_scene_of_the_kiln_line() {
    let norm = |w: &str| w.chars().filter(|c| *c != '_').flat_map(char::to_lowercase).collect::<String>();
    let used = |kw: &str, words: &str| {
        MEANS.iter().any(|m| m.0.starts_with(kw) && kiln_mcp::text::tokens(m.0).iter().filter_map(|t| kiln_mcp::text::kv(&t.text)).any(|k| words.split(' ').any(|w| w == norm(k.0))))
    };
    let open_rows: Vec<&str> = TAKEN.iter().filter(|r| !used(r.0, r.1)).map(|r| r.1).collect();
    assert!(open_rows.is_empty(), "rows without a meaning: {open_rows:?}");
    each("means", MEANS, &|k, (l, kiln)| {
        let mut made = |l: &str| {
            let (t, bad) = k.send(l);
            (if bad { t } else { String::new() }, std::fs::read_to_string(k.dir.join("s.kiln")).unwrap())
        };
        let (got, want) = (made(l), made(kiln));
        if got == want && got.0.is_empty() { vec![] } else { vec![format!("{l}\n   {}{}\n   {}{}", got.0, got.1, want.0, want.1)] }
    });
}

/// Words that are not the same thing: nothing is written, and what is offered goes in.
#[test]
fn a_word_that_is_not_the_same_is_asked_about() {
    each("doubt", &[
        // radians or degrees
        ("obj Ball rotation_euler=0,0,1.5708", "0,0,1.5708rad"),
        ("light Spot spot_size=0.8", "cone=0.8rad"),
        ("cam Cam rotation=1.2,0,0", "rot=1.2rad,0,0"),
        ("obj Ball rotation+=0,0,1.5708", "radians: `obj Ball rot+=0,0,90`; degrees: `obj Ball rot+=0,0,1.5708`"),
        ("obj Ball rotation-=0,0,1.5708", "radians: `obj Ball rot+=0,0,-90`"),
        ("obj Ball rotation=0,0,6.2832", "obj Ball rot=0,0,6.2832rad"),
        ("key Ball frame=9 rotation=0,0,6.28319", "key Ball frame=9 rot=0,0,6.28319rad"),
        ("body Ball active angular_velocity=0,0,3.14159265", "spin=0,0,180"),
        ("body Ball active angular_velocity=0,0,3.14159265", "spin=0,0,3.14159265"),
        ("mat Red emissive=40,20,0", "emit=#281400"),
        ("mat Red emissive=40,20,0", "emit=40,20,0"),
        ("light Spot angle=80", "cone=80"),
        ("light Spot spot rotation_euler=0.5,0,0 spot_size=0.8 power=70", "`light Spot spot rot=0.5rad,0,0 cone=0.8rad power=70`"),
        ("mat Red emission=2 opacity=0.4", "with a 4th number"),
        ("strip Title start=1 end=30", "frames=1..30"),
        ("render fps=60", "`timeline fps=60`"),
        ("obj Ball mass=8", "`body Ball mass=8`"),
        ("render vignette=0.3", "amount=0.3"),
        ("mat Red specular_level=0.8", "specular=1"),
        ("render resolution_scale=50", "pct=50"),
        ("render motion_blur=1", "shutter=0.5"),
        ("mat Red alpha_cutoff=0.5", "alpha=mask cutoff=0.5"),
        ("world skybox=#88aaff", "world color=#88aaff"),
        ("mat Red emission_strength=5", "emit=1,1,1 emit_strength=5"),
        ("mat Red emission=5", "emit=1,1,1 emit_strength=5"),
        ("light Sun shadow_soft_size=0.1", "angle=2"),
        ("light Key shadow_soft_size=0.5", "size=1"),
        ("cam Cam aperture=0.025", "fstop=2.8"),
        ("mat Red color=gold", "base=gold"),
        // nothing for a sun, no file, half an angle in radians, 0 to 255 in Kiln's own key
        ("light Sun watts=100", "strength=3"),
        ("world skybox=true", "world sky=true"),
        ("world environment=city", "world sky=true"),
        ("SpotLight Hot angle=0.5 power=50 pos=0,0,3", "cone=57"),
        ("mat Red base=255,128,0", "base=#ff8000"),
        ("mat Red opacity=0.4", "base=0.8,0.1,0.1,0.4 alpha=blend"),
        ("obj Can scale=2,2,2\nobj Can scale*=2", "scale=4,4,4"),
    ], &|k, (l, line)| {
        let (t, bad) = k.send(l);
        let now = std::fs::read_to_string(k.dir.join("s.kiln")).unwrap();
        if !bad || now != SCENE || !t.contains(line) {
            return vec![format!("{l}\n   {t}")];
        }
        let ways: Vec<String> = t.lines().filter(|l| l.starts_with("E_")).flat_map(|l| l.split('`').skip(1).step_by(2).map(String::from).collect::<Vec<_>>()).collect();
        let fails = |w: &String| {
            let (t, bad) = k.send(w);
            bad.then(|| format!("{l} -> {w}\n   {t}"))
        };
        ways.iter().filter_map(fails).collect()
    });
}

#[test]
fn exact_conversions_are_shown() {
    let st = |l: &str| {
        let (l, said) = read(vec![(1, l.into())], &Things::new(SCENE.into()));
        format!("{} | {}", l[0].1, said.join("; "))
    };
    assert_eq!(st("mat New color=255,128,0"), "mat New base=#ff8000 | color=255,128,0 as base=#ff8000");
    assert_eq!(st("obj Ball pos-=0,0,1"), "obj Ball pos+=0,0,-1 | pos-=0,0,1 as pos+=0,0,-1");
    assert_eq!(st("body Ball active angular_velocity=0,0,360"), "body Ball active spin=0,0,360 | angular_velocity as spin");
    assert_eq!(st("strip Title fadeIn=4"), "strip Title fade_in=4 | fadeIn as fade_in (frames)");
    assert_eq!(st("mat Red opacity=1 rough=0.2"), "mat Red rough=0.2 | opacity=1 is so already");
    assert_eq!(st("light Sun energy=3"), "light Sun strength=3 | energy as strength");
    // the shape of a mesh, not its name
    assert_eq!(st("mesh cylinder sphere r=1 seg=32"), "mesh cylinder sphere r=1 seg=32 | ");
    assert_eq!(st("mesh Can height=2"), "mesh Can depth=2 | height as depth");
    // the colour the line before it gave
    let l = read(vec![(1, "mat New base=1,0,0".into()), (2, "mat New opacity=0.5".into())], &Things::default());
    let e = doubts(&l.0, &Things::default());
    assert!(e.len() == 1 && e[0].at.unwrap().0 == 2 && e[0].hint.contains("base=1,0,0,0.5 alpha=blend"), "{e:?}");
    // no colour of theirs: copper is a metal, 8 digits have an alpha, glass is not faded
    for l in ["mat New base=copper opacity=0.5", "mat New base=1,1,1 transmission=1 opacity=0.5", "mat Cut base=1,1,1 opacity=0.5", "obj Ball parent=Can world_position=0,0,1"] {
        assert_eq!(doubts(&[(1, l.into())], &Things::new(SCENE.into())).len(), 1, "{l}");
    }
    assert!(st("mat New base=0x80ff8800").ends_with("| "));
}

/// Whatever Kiln itself understands means the same afterwards; an old alias may be written as the word of today.
#[test]
fn no_line_of_kiln_changes_its_meaning() {
    fn kiln_files(d: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            let skip = ["target", "vendor", "node_modules", ".git"].iter().any(|s| p.ends_with(s));
            if p.is_dir() && !skip {
                kiln_files(&p, out);
            } else if p.extension().is_some_and(|x| x == "kiln") {
                out.push(p);
            }
        }
    }
    let mut files = vec![];
    kiln_files(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."), &mut files);
    let mut texts: Vec<String> = files.iter().filter_map(|f| std::fs::read_to_string(f).ok()).filter(|t| kiln_lang::seq::parse_doc(t).is_ok()).collect();
    assert!(texts.len() > 5, "{}", texts.len());
    // names that are shapes, metals and foreign words
    texts.push("kiln 1\nscene s\nmat gold base=gold\nmat rotation base=#ff8000\nmesh cylinder sphere r=1 seg=32\nmesh cone cube size=1\nobj sun mesh=cone\nobj cylinder mesh=cylinder mat=gold\nlight area sun strength=3\ncam position pos=0,-5,1 rot=1,0,0\n".into());
    let (mut n, mut wrong) = (0, vec![]);
    for t in &texts {
        let st = kiln_mcp::text::statements(t);
        let things = Things::new(t.clone());
        n += st.len();
        let (now, _) = read(st.clone(), &things);
        let scene = |st: &[(usize, String)]| {
            let t: Vec<String> = st.iter().map(|s| kiln_lang::code::unfold(&s.1)).collect();
            kiln_lang::seq::parse_doc(&t.join("\n")).map(|d| (d.scene.map(|s| kiln_lang::print(&s)), format!("{:?}", d.seq)))
        };
        let changed: Vec<String> = st.iter().zip(&now).filter(|(a, b)| a != b).map(|(a, b)| format!("{} -> {}", a.1, b.1)).collect();
        if !changed.is_empty() && scene(&st).ok() != scene(&now).ok() {
            wrong.extend(changed);
        }
        wrong.extend(doubts(&st, &things).iter().map(|e| e.to_string()));
    }
    println!("{n} lines");
    assert!(wrong.is_empty() && n > 300, "{n} lines, {} changed:\n{}", wrong.len(), wrong[..wrong.len().min(20)].join("\n"));
}

#[test]
fn values_and_first_words_are_read_too() {
    let mut k = open("values");
    let mut wrong = vec![];
    let mut try_it = |l: String| {
        let (t, bad) = k.send(&l);
        if bad || !t.contains("\nread ") {
            wrong.push(format!("{l}\n   {}", t.lines().take(3).collect::<Vec<_>>().join(" / ")));
        }
    };
    for (kw, key, words, _) in VALUES {
        for w in words.split(' ') {
            try_it(format!("{} {key}={w}", head(kw, "")));
        }
    }
    for (words, to) in STARTS {
        let rest = match *to {
            "rm" => "Can",
            "mesh" => "New cube size=1",
            "body" => "Ball active mass=2",
            "key" => "Ball frame=3 pos=0,0,2",
            "con" => "Can track_to target=Ball track=-y",
            _ => "Two pos=0,-4,1",
        };
        for w in words.split(' ') {
            try_it(format!("{w} {rest}"));
        }
    }
    for (words, _) in LAMPS {
        for w in words.split(' ') {
            try_it(format!("{w} Lamp pos=0,0,3"));
        }
    }
    try_it("mat New base=0.5,0.5,0.5 opacity=0.4".into());
    try_it("mat New base=0.5,0.5,0.5 alpha=0.4".into());
    try_it("mesh Can cylinder segments=32 height=2".into());
    try_it("render motion_blur=true".into());
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn a_short_hex_colour_is_read() {
    let mut s = open("hex").s;
    let (t, e) = s.call("edit", &json!({"kiln": "mat A base=#f80"}));
    assert!(!e && t.contains("base=#f80 as base=#ff8800"), "{t}");
    let (t, e) = s.call("edit", &json!({"kiln": "mat B base=#f8"}));
    assert!(e && t.contains("bad hex colour"), "{t}");
}

/// A lamp that is called nearly like one that is there: asked about, or said.
#[test]
fn a_near_lamp_name_makes_no_second_lamp() {
    let mut k = open("lamps");
    for l in ["light sun strength=5", "light Sum strength=1", "light key size=2", "light spot cone=40 blend=0.5"] {
        let (t, bad) = k.send(l);
        assert!(bad && t.contains("did you mean '"), "{l}: {t}");
        assert_eq!(std::fs::read_to_string(k.dir.join("s.kiln")).unwrap(), SCENE);
    }
    let (t, bad) = k.send("light sun sun strength=5");
    assert!(!bad && t.contains("! sun is one more lamp; if Sun was meant: undo"), "{t}");
    let (t, bad) = k.send("light Sun2 sun strength=5");
    assert!(!bad && !t.contains("one more lamp"), "{t}");
}

/// The value that is in the file already changes nothing.
#[test]
fn angular_velocity_is_what_it_is_in_the_file() {
    let mut k = open("spin");
    let scene = SCENE.replace("body Ball active", "body Ball active angular_velocity=0,0,3");
    std::fs::write(k.dir.join("s.kiln"), &scene).unwrap();
    let (t, bad) = k.s.call("edit", &json!({"kiln": "body Ball angular_velocity=0,0,3"}));
    assert!(!bad && t.starts_with("unchanged"), "{t}");
}

/// A picture of the scene that is called like a metal.
#[test]
fn a_picture_of_the_scene_wins_over_a_preset() {
    let mut k = open("picture");
    let scene = format!("{SCENE}tex gold rect w=1 h=1 fill=#112233\n");
    std::fs::write(k.dir.join("s.kiln"), &scene).unwrap();
    let (t, bad) = k.s.call("edit", &json!({"kiln": "mat Red base_tex=gold smoothness=0.4"}));
    let now = std::fs::read_to_string(k.dir.join("s.kiln")).unwrap();
    assert!(!bad && now.contains("gold.png") && now.contains("rough=0.6") && !now.contains("metal=1"), "{t}\n{now}");
}

/// The words that are certain are read beside one that is not.
#[test]
fn only_the_word_in_doubt_is_named() {
    let mut k = open("beside");
    for l in ["spotlight Two power=100 rotation=0.5,0,0 pos=0,0,3", "mat Glow base_color=1,1,1 opacity=0.3 alphaTest=0 rotation=2", "mat Red metallic=1 emission=5"] {
        let (t, bad) = k.send(l);
        assert!(bad && !t.contains("unknown statement") && !t.contains("alphaTest") && !t.contains("metallic"), "{l}: {t}");
    }
}

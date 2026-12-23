//! Plain words for how things look, sent as an agent sends them that has never seen Kiln: what is certain makes the scene of
//! the Kiln line; everything else is refused, writes nothing and has a line to send.
use kiln_mcp::plain::{offer, read, STUFF, SURFACES};
use kiln_mcp::words::Things;
use kiln_mcp::{Config, Server};
use serde_json::json;

const SCENE: &str = "kiln 1\nscene s\nmat Wall base=0.6,0.5,0.4\nmat Blue base=0,0,1\nmesh ball sphere r=0.3\nobj Ball mesh=ball mat=Wall pos=0,0,0.3\n\
light Lamp area power=100 size=1 pos=2,-2,3 rot=43,0,45\ncam Cam pos=0,-5,1.2 rot=82,0,0\n";

/// The scene, then one line: the reply, whether it was refused, the file afterwards.
fn send(name: &str, line: &str) -> (String, bool, String) {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("plain-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    image::RgbImage::from_pixel(8, 8, image::Rgb([128, 128, 128])).save(dir.join("wall.png")).unwrap();
    std::fs::write(dir.join("s.kiln"), SCENE).unwrap();
    let mut s = Server::new(Config::stub(dir.clone(), 0));
    let (t, e) = s.call("scene", &json!({"open": "s.kiln"}));
    assert!(!e, "{t}");
    let (t, e) = s.call("edit", &json!({ "kiln": line }));
    (t, e, std::fs::read_to_string(dir.join("s.kiln")).unwrap())
}

/// `(what is sent, the same in Kiln)`: they make the same scene.
const MEANS: &[(&str, &str)] = &[
    ("mat Wall gold", "mat Wall base=gold"),
    ("mat Wall material=copper rough=0.5", "mat Wall base=copper rough=0.5"),
    ("mat Wall base=0.8", "mat Wall base=0.8,0.8,0.8"),
    ("sky physical", "world sky=true"),
    ("sky sunset", "world time=sunset"),
    ("sky preset=sunset", "world time=sunset"),
    ("sky elevation=15", "world sun=15"),
    ("world sky=overcast", "world sky=true clouds=overcast"),
    ("world time_of_day=golden_hour", "world time=golden"),
    ("world sun_elevation=15 azimuth=250", "world sun=15,250"),
    ("fog density=0.05", "world fog=0.05"),
    ("light Day strength=3 rot=50,0,-30", "light Day sun strength=3 rot=50,0,-30"),
    ("light Day directional strength=3", "light Day sun strength=3"),
    ("light Fill size=2 power=20 pos=1,1,1", "light Fill area size=2 power=20 pos=1,1,1"),
    ("light Fill rect power=100W temp=3200K size=1x2", "light Fill area power=100 temp=3200 size=1,2"),
    ("render res=720p denoise=false", "render res=1280x720 denoise=off"),
    ("render res=1920,1080", "render res=1920x1080"),
    ("render engine=pt", "render mode=pt"),
    ("render mode=cycles", "render mode=pt"),
    ("render tonemapping=aces", "render view=aces"),
    ("add look=realistic", "render look=realistic"),
    ("add look=golden_hour", "add look=golden-hour"),
    ("add lights=three_point of=Ball", "add lights=main,soft,edge of=Ball"),
    ("cam Cam lens=35mm fstop=f/2.8", "cam Cam lens=35 fstop=2.8"),
    ("cam Cam look=0,0,0.3", "cam Cam aim=0,0,0.3"),
    ("mesh ball sphere r=30cm", "mesh ball sphere r=0.3"),
    ("Ball pos=1,0,0.3", "obj Ball pos=1,0,0.3"),
    ("Lamp power=50", "light Lamp power=50"),
];

#[test]
fn what_is_certain_makes_the_scene_of_the_kiln_line() {
    let mut wrong = vec![];
    for (i, (l, kiln)) in MEANS.iter().enumerate() {
        let (got, want) = (send(&format!("a{i}"), l), send(&format!("b{i}"), kiln));
        if got.1 || want.1 || got.2 != want.2 || !got.0.contains("read ") {
            wrong.push(format!("{l}\n   {}\n   {}\n   {}", got.0.lines().take(3).collect::<Vec<_>>().join(" / "), got.2.replace('\n', " | "), want.2.replace('\n', " | ")));
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// `(what is sent, the line that is offered)`.
const OFFERS: &[(&str, &str)] = &[
    ("mat Wall brick", "mat Wall tex=polyhaven:brick_wall_001"),
    ("mat Wall preset=glass", "mat Wall base=1,1,1 transmission=1 rough=0 ior=1.5"),
    ("mat Wall photo=wall.png", "mat Wall tex=wall.png"),
    ("mat Wall base_tex=wall.png base_tex_xf=4,4", "mat Wall base_tex=wall.png base_tex_xf=0,0,0,4,4"),
    ("world sky=cloudy", "world sky=true clouds=broken"),
    ("world fog=thin", "world fog=0.01"),
    ("world fog=true", "world fog=0.02"),
    ("world clouds=true sky=true", "world clouds=broken sky=true"),
    ("world sun_elevation=0.26", "world sun=0.26"),
    ("sun strength=3 rot=50,0,-30", "light Sun sun strength=3 rot=50,0,-30"),
    ("light Day sun power=3", "light Day sun strength=3"),
    ("light Fill softbox power=100", "light Fill area power=100"),
    ("light Fill power=20 pos=1,1,1", "light Fill area power=20 pos=1,1,1"),
    ("light Lamp color=warm", "light Lamp temp=3000"),
    ("render res=4k", "render res=3840x2160"),
    ("render look=photorealistic", "render look=realistic"),
    ("add preset=photorealistic", "render look=realistic"),
    ("add lights=studio of=Ball", "add lights=main,soft,edge of=Ball"),
    ("add mat=brick", "mat Brick tex=polyhaven:brick_wall_001"),
    ("cam Cam look=Ball", "cam Cam aim=Ball"),
    ("post vignette=0.3", "comp Edge vignette amount=0.3"),
    ("vignette 0.3", "comp Edge vignette amount=0.3"),
    ("comp grain amount=0.1", "comp Film grain amount=0.1"),
    ("bloom on strength=0.2", "bloom threshold=1 strength=0.2"),
    ("bloom 0.3", "bloom threshold=1 strength=0.3"),
    ("lights studio of=Ball", "add lights=main,soft,edge of=Ball"),
];

#[test]
fn what_is_not_certain_is_refused_with_a_line_that_goes_in() {
    let mut wrong = vec![];
    for (i, (l, line)) in OFFERS.iter().enumerate() {
        let (t, bad, file) = send(&format!("c{i}"), l);
        // the scan itself is not fetched, neither to try the line nor in a test
        let fetched = line.contains("polyhaven:");
        if !bad || file != SCENE || !t.contains(line) {
            wrong.push(format!("{l}: {line}\n   {t}"));
        }
        if offer(l, &Things::new(SCENE.into())).is_none_or(|o| !o.contains(&format!("`{line}`"))) {
            wrong.push(format!("{l}: {line}\n   {:?}", offer(l, &Things::new(SCENE.into()))));
        }
        let (t, bad, _) = if fetched { Default::default() } else { send(&format!("d{i}"), line) };
        if bad {
            wrong.push(format!("{l} -> {line}\n   {t}"));
        }
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

/// Kiln's words in the wrong place: what is sent, and what stands in the answer.
const MISTAKES: &[(&str, &[&str])] = &[
    ("obj Ball mesh=none", &["obj Ball hide=true"]),
    ("mesh ball cube size=1", &["rm ball; mesh ball cube size=1"]),
    ("obj Pivot mesh=none pos=0,0,1", &["obj Pivot pos=0,0,1"]),
    ("add part=drinking_glass name=Cup at=1,0,0 mat.body=Wall", &["add part=drinking_glass name=Cup at=1,0,0 mat.glass=Wall"]),
    ("light Lamp sun strength=3", &["rm Lamp; light Lamp sun strength=3 rot=43,0,45"]),
    ("strip prev scene=room frames=1..1", &["strip prev scene=s frames=1..1"]),
];

#[test]
fn a_right_word_in_the_wrong_place_is_answered_with_the_line_for_it() {
    let mut wrong = vec![];
    for (i, (l, lines)) in MISTAKES.iter().enumerate() {
        let (t, bad, file) = send(&format!("e{i}"), l);
        if !bad || file != SCENE {
            wrong.push(format!("{l}: written\n   {t}"));
        }
        for (j, line) in lines.iter().enumerate() {
            let (r, bad, now) = send(&format!("e{i}_{j}"), line);
            if !t.contains(&format!("`{line}`")) || bad || now == SCENE {
                wrong.push(format!("{l}: {line}\n   {t}\n   {r}"));
            }
        }
    }
    // a line about other things than the sent one is not offered
    for (i, (l, says)) in [("mat Wall cast_shadow=false", "obj NAME shadow=false"), ("mat Wall shadow=false", "obj NAME shadow=false"), ("mesh Ball mat=Blue", "obj NAME mat=Blue")].iter().enumerate() {
        let (t, bad, file) = send(&format!("f{i}"), l);
        if !bad || file != SCENE || !t.contains(says) || t.contains("`obj ") {
            wrong.push(format!("{l}: {t}"));
        }
    }
    let (t, bad, _) = send("size", "mesh Card plane size=6,4");
    if !bad || !t.contains("size=1 here, and scale=6,4,1 on its obj") {
        wrong.push(t);
    }
    assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
}

#[test]
fn no_surface_word_is_written_and_none_is_there_twice() {
    let mut seen = std::collections::BTreeSet::new();
    let none = Things::default();
    for (words, to) in SURFACES.iter().chain(STUFF) {
        for w in words.split(' ') {
            assert!(seen.insert(w), "{w} twice");
            let l = format!("mat Thing {w}");
            assert_eq!(read(&l, &none), None, "{l}");
            assert!(offer(&l, &none).is_some_and(|o| o.contains(to)), "{l}");
        }
    }
}

/// Every line of every scene in the repository, and what looks like a plain word but is Kiln's own.
#[test]
fn kilns_own_lines_stay_as_they_are() {
    fn files(d: &std::path::Path, out: &mut Vec<String>) {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() && !["target", "vendor", "node_modules", ".git"].iter().any(|s| p.ends_with(s)) {
                files(&p, out);
            } else if p.extension().is_some_and(|x| x == "kiln") {
                out.extend(std::fs::read_to_string(p));
            }
        }
    }
    let mut all = vec!["mat Wall bricks(scale=2)\nmat Gold base=1,0.77,0.34 metal=1\nmat Wall base=gold\nmat gold base=0.5,0.5,0.5\nmat Hot emit=5,3,1\n\
        mat Wall tex=polyhaven:brick_wall_001 size=2\nworld sky=true clouds=0.4\nworld time=sunset\nworld color=0.5,0.6,0.8 fog=0.02\nlight Lamp strength=2 rot=1,2,3 only=Ball\n\
        bloom threshold=1 strength=0.2\ncomp Edge vignette amount=0.2\nrender look=cinematic res=1280x720 denoise=oidn\nadd look=golden-hour\nadd lights=interior window=Win\ncam Cam lens=wide focus=Ball".to_string()];
    files(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."), &mut all);
    let mut n = 0;
    for t in &all {
        let things = Things::new(if n == 0 { SCENE.into() } else { t.clone() });
        for (_, l) in kiln_mcp::text::statements(t) {
            n += 1;
            assert_eq!(read(&l, &things), None, "{l}");
        }
    }
    assert!(n > 300, "{n}");
}

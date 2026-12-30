//! The six tools, in frozen order with frozen descriptions (prompt-cache friendly), and the
//! server state they act on.
use crate::backend::*;
use crate::jobs::*;
use crate::out::{self, ToolError, CAP, SCENE_CAP};
use crate::project::{self, Project};
use crate::view::View;
use kiln_ir::{Id, Kind, ObjKind, Scene};
use kiln_oracle::Image;
use kiln_oracle::{self as oracle, report};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::{Duration, Instant};

mod reads;
#[cfg(feature = "render")]
pub(crate) use seqrender::quicker;
mod seqrender;
pub(crate) use seqrender::QUICK_SPP;
pub use seqrender::seq_res;

/// Tool names, in `tools/list` order.
pub const NAMES: [&str; 6] = ["scene", "edit", "inspect", "render", "wait", "run"];

/// The `tools/list` result, byte for byte (never edit in place: append-only changes keep the
/// prompt cache).
pub const TOOLS_JSON: &str = concat!(
    r#"{"tools":["#,
    r#"{"name":"scene","description":"Read the scene as .kiln lines, stamped @rev N. open=<file.kiln|.glb|.fbx|.blend> opens a project first (a new .kiln name starts a scene). since=N: only lines changed after rev N. sel: names, globs, type=/tag=/mat=.","inputSchema":{"type":"object","properties":{"open":{"type":"string"},"sel":{"type":"string"},"since":{"type":"integer"},"cursor":{"type":"integer"}}}},"#,
    r#"{"name":"edit","description":"Apply .kiln lines (newline or ; separated), all or none; after a mistake send only `fix N: <line>`. A name that exists changes only the keys given (`obj Bottle pos=0,0,1`). `pos+=dx,dy,dz` (also rot in degrees, scale). `rm Name`; `import \"x.glb|fbx|obj|bvh\" at=x,y,z`; `add part=<name> k=v at=x,y,z` (what=parts); `add asset=polyhaven:<id> at=x,y`, `mat M tex=polyhaven:<id>`, `world hdri=polyhaven:<id>`: CC0 models, textures, skies (what=assets); `fix=1,3` (what=realism); `add look=<name>` (what=looks); `undo [N]` alone; `key Obj frame=N pos= rot= scale= vis=off interp=cubic` sets keys (also lens, power, color). Replies `ok rev N`, `!` for new problems. check=fast: preview exposure, framing, support (frames=: which); image: plus its JPEG; blender: Blender render at 50% (frames=0,30,59: one sheet).","inputSchema":{"type":"object","properties":{"kiln":{"type":"string"},"check":{"type":"string","enum":["fast","image","blender"]},"frames":{"type":"string"}},"required":["kiln"]}},"#,
    r#"{"name":"inspect","description":"One line per object. what=a,b: bbox, contacts (support, gaps, hits), frame (framing, occluder), exposure, anim, color, render, all, realism (what looks fake + its fix), ref (a video or photo to follow: depth, camera, colours; sel=real.mp4), looks, parts, assets (catalogs; sel=words), help. Default bbox,contacts,frame. frames=0,30,59: world pos/rot per frame. image=true: JPEG.","inputSchema":{"type":"object","properties":{"sel":{"type":"string"},"what":{"type":"string"},"frame":{"type":"integer"},"frames":{"type":"string"},"image":{"type":"boolean"},"cursor":{"type":"integer"}}}},"#,
    r#"{"name":"render","description":"To renders/. mode: fast (EEVEE-like), pt (Cycles-like), blender. Default: the scene's, else fast/pt if they keep all. frames: `12`, `0..59` or `0,30` (default first). A range: MP4, else PNGs. res: WxH or N%. pt/blender: a job id for wait (wait=true: the result). inline=true: JPEG. stills=0,30: also PNGs. finish=a.kiln: its comp lines on an edit.","inputSchema":{"type":"object","properties":{"mode":{"enum":["fast","pt","blender"]},"engine":{"enum":["cycles","eevee"]},"denoise":{"enum":["oidn","kiln","off"]},"frames":{"type":"string"},"res":{"type":"string"},"out":{"type":"string"},"inline":{"type":"boolean"},"stills":{"type":"string"},"layers":{"type":"string"},"spp":{"type":"integer"},"finish":{"type":"string"},"wait":{"type":"boolean"}}}},"#,
    r#"{"name":"wait","description":"Wait for jobs `2,3` (default all), timeout s (600). stop=true ends them; the same render goes on.","inputSchema":{"type":"object","properties":{"jobs":{"type":"string"},"timeout":{"type":"integer"},"stop":{"type":"boolean"}}}},"#,
    r#"{"name":"run","description":"code: a bpy snippet run in headless Blender with the scene loaded; changes last until the next render. Or code=`plugin:<name>[.<op>] {json args}`: a plugin from scene open's list (args.sel = selector).","inputSchema":{"type":"object","properties":{"code":{"type":"string"},"check":{"type":"string","enum":["fast","image"]}},"required":["code"]}}"#,
    r#"]}"#
);

/// Server instructions (sent once at `initialize`).
pub const INSTRUCTIONS: &str = "Kiln builds 3D scenes and videos as text. New to it: inspect what=help sel=guide (one card: what you want, the line that does it). Loop: scene open=<file> (read once) -> edit, 20-60 .kiln lines at once, with check=image: a draft picture and what is wrong come in the same reply; look at it -> inspect for numbers, what=realism for what looks fake -> render for finals (no mode = the scene's; it runs on while you go on) -> wait. A real video or photo to follow or copy: inspect what=ref sel=<file> before the first line, and with vs=<your render> after each render. Real things before building by hand: search the web for a photo (mat M tex=<link>, 360 degrees: world pano=<link>), then parts and models (what=parts, assets). Say done only for what you saw in a picture. New scenes render fast: work and deliver so, no question about it; the user asks for best quality: render mode=pt (light bounces, slower). Z up, metres, degrees. Colour numbers are linear, #rrggbb is sRGB; view AgX (default) turns bright saturated colour pastel, render view=Standard keeps it vivid. After context compaction read PROJECT.kiln.md next to the scene, then scene since=<rev>. Video edits (shots, titles, images, music): strip/sound lines, inspect what=seq.";

/// Samples per pixel of a `render mode=fast` final (`RenderRequest::fast_final`). We
/// measured fast vs EEVEE at 32: toon .985, motion .993, character .988 (1 sample: .954-.989).
pub const FAST_FINAL_SPP: u32 = 32;

/// After the first render of this build here: how long preparing the renderer took.
fn first_line(m: NativeMode) -> String {
    match crate::first::took(m) {
        Some(s) if s >= 2.0 => format!(
            "\nfirst run: {} went into preparing the renderer, once",
            crate::jobs::span(s)
        ),
        _ => String::new(),
    }
}

/// How long the first reply of a pt film waits for the frames its time is measured on.
const FIRST_FRAMES: Duration = Duration::from_secs(90);

/// Seconds `wait stop=true` gives a job to end its frame.
const STOP_S: i64 = 60;

/// Seconds `render wait=true` blocks.
const BLOCK_S: u64 = 600;

/// Pictures of jobs in one reply: the newest; the others are named and wait for their turn.
const PICTURES: usize = 3;

/// `inspect what=help`: a short index plus the keys of the common statements (P2 room rm6
/// read 9.7 KB of help at call 1, carried every turn after, and still probed `X foo=1` three
/// times for key lists); `sel=<topic>[,..]` gives the full text of those topics.
///
/// ```
/// let t = kiln_mcp::tools::help(None);
/// assert!(t.len() < 3500 && t.contains("\nmat: ") && t.contains("\nlight: "), "{t}");
/// assert!(kiln_mcp::tools::help(Some("bbox,seq")).starts_with("bbox: "));
/// // every move there is
/// assert!(kiln_ir::moves::MoveKind::NAMES.iter().all(|n| kiln_mcp::tools::help(Some("move")).contains(n)));
/// assert!(kiln_mcp::tools::help(Some("all")).len() > 5000);
/// // `save lib=` under the word it starts with
/// assert!(["save", "library", "lib"].iter().all(|w| kiln_mcp::tools::help(Some(w)).starts_with("lib: your own library")));
/// ```
pub fn help(sel: Option<&str>) -> String {
    let blocks = [
        ("seq", crate::seqcheck::SEQ_HELP.to_string()),
        ("geo", kiln_lang::geo::help()),
        ("graph", kiln_mat::help()),
        ("comp", kiln_lang::comp::help()),
        ("code", kiln_code::CARD.trim_end().to_string()),
        ("move", MOVE_HELP.to_string()),
        ("import", crate::filein::HELP.to_string()),
        ("layers", crate::layerfile::HELP.to_string()),
        ("ref", format!("{}\nOver MCP: inspect what=ref sel=\"real.mp4 vs=renders/mine.mp4\"; image=true shows the sheet with it.", kiln_ref::USAGE)),
        ("lib", crate::library::HELP.to_string()),
        ("smoke", kiln_lang::SMOKE_HELP.trim_end().to_string()),
        ("liquid", kiln_lang::LIQUID_HELP.trim_end().to_string()),
    ];
    let topic = |l: &str| l.split([':', ' ', '(']).next().unwrap_or("").to_string();
    let read = |w: &str| {
        let l = INSPECT_HELP.lines().filter(|l| topic(l) == w);
        let v: Vec<String> = l.map(str::to_string).collect();
        (!v.is_empty()).then_some(v)
    };
    match sel.map(str::trim).filter(|s| !s.is_empty()) {
        Some("all" | "full" | "*") => format!(
            "{INSPECT_HELP}\n{}\n{}\n{}",
            crate::topics::index(),
            crate::topics::TOPICS
                .iter()
                .map(crate::topics::text)
                .collect::<Vec<_>>()
                .join("\n"),
            blocks
                .iter()
                .map(|b| b.1.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        ),
        Some(q) => {
            let mut out = vec![];
            for w in q.split(',').map(str::trim) {
                if matches!(w, "guide" | "start" | "tutorial") {
                    out.push(crate::guide::card());
                    continue;
                }
                // the word the line starts with, and what one calls it
                let w = match w {
                    "save" | "library" => "lib",
                    "reference" | "references" | "recreate" | "remake" | "trace" | "anime" | "cartoon" | "depth map" | "depthmap" | "depth_map" | "colour graph" | "color graph" => "ref",
                    w => w,
                };
                if let Some(b) = blocks.iter().find(|b| b.0 == w) {
                    out.push(b.1.clone());
                    out.extend(crate::guide::artist(w));
                    continue;
                }
                // a word a line starts with, then what a check of that name reads, then other names of a topic
                let line = crate::topics::find(w);
                // artist lines of a word that is no topic, or another name of one
                let own = crate::guide::artist(w).filter(|_| line.is_none_or(|t| t.names[0] != w));
                match (line, read(w)) {
                    (Some(t), _) if t.names[0] == w => out.push(crate::topics::text(t)),
                    (_, Some(l)) => out.extend(l),
                    (Some(t), None) => out.push(crate::topics::text(t)),
                    (None, None) if own.is_some() => {}
                    (None, None) => out.extend(crate::guide::find(w)),
                }
                out.extend(own.map(|a| format!("{w}:\n{a}")));
            }
            if out.is_empty() {
                return format!("no help topic '{q}'\n{}", help(None));
            }
            out.join("\n")
        }
        None => {
            let mut names: Vec<String> = INSPECT_HELP
                .lines()
                .skip(1)
                .map(topic)
                .filter(|t| !t.is_empty())
                .collect();
            let mut seen = std::collections::HashSet::new();
            names.retain(|n| {
                n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && seen.insert(n.clone())
            });
            let mut t = format!(
                "{}\nNew here? sel=guide: one card, what you want and the line that does it.\nwhat= topics: {} (inspect what=help sel=<topic>,.. for each one's fields; sel=all: everything)\n{}\nKeys of the common lines:",
                INSPECT_HELP.lines().next().unwrap_or(""),
                names.join(" "),
                crate::topics::index()
            );
            for kw in ["obj", "mat", "light", "cam", "world", "render"] {
                if let Some(k) = statement_keys(kw) {
                    t += &format!("\n{kw}: {k}");
                }
            }
            t
        }
    }
}

/// `inspect what=help sel=move`.
const MOVE_HELP: &str = "move: how a camera or a thing travels: `move Cam orbit of=Rabbit by=90 frames=0..60`, `move Car path via=0,0,0/4,-2,0/6,-8,1 frames=1..72`. Lines of one object add up in order; all take frames=a..b (else all) and ease=linear|in|out|smooth|snap. They stay text and become keys when drawn.
- along: path via=x,y,z/Object/.. (2 points or more; ahead= s it looks ahead), drone (a path that leans into turns), dolly truck crane by=m, orbit of= by=deg rise=m, push pull of= by=part of the distance, follow chase of= lag=s, pov of= (through its eyes; at=x,y,z: where they are on it).
- turn: pan tilt roll by=deg, look of=, whip of= or by=.
- figures with two or four legs (add part=biped_rig|quadruped_rig|bird_rig, fit; biped full=on: neck, hands, toes; four trot when fast): walk, run via=points after the place it stands | by=m ahead (neither: its own keys, path or parent take it, else straight on), speed=m/s or frames= (one gives the other), idle; amount= sway of the body. `move Hero walk via=2,-3,0/6,-3,0` then `move Hero run via=12,-6,0`: lines that touch do not stop between; feet stay where they land. A bone's own pose keys win while they last. The reply says length, speed, steps and when it stands.
- wings (upper_arm, forearm, hand; bird_rig): `move Bird flap` on top of a path or drone; beats go with the span, speed=2 twice as fast, amount= how far, frames= else it glides.
- hair, tails, straps: `move Hero.tail_1 spring` on a bone; it and those that hang on it swing with what carries them. amount= how far (1), decay= s until it is still, speed= 2 swings twice as fast.
- on top: bank (leans into turns), spring lag=s (late), handheld amount= seed=, shake hits=frames or bpm=.
- cameras only: zoom lens=, dollyzoom of= lens=, focus of= or by=m.
- things: the front is -y. rot= x and y stay, the way sets z (a lying rocket stays lying); own pos and rot keys under a path do nothing. They go before the physics (`body X animated` pushes others) and before cameras, so a camera can follow a car, not the other way round.
- to edit by hand: `rm move Hero keep=true` turns the moves of a thing into keys; the feet of a figure get targets (Hero.step_L, Hero.toe_L), so a footstep moves with their keys. Bigger file, and the ground is no longer found.
A film with moves has motion blur (shutter 0.5) unless render shutter= says else.";

/// The valid keys of a statement (`mat`, `light`, ...), as kiln-lang lists them in errors.
pub fn statement_keys(kw: &str) -> Option<String> {
    let probe = match kw {
        "world" | "render" | "timeline" | "scene" | "bloom" | "physics" => {
            format!("{kw} zz_probe=1")
        }
        "light" => "light K point zz_probe=1".to_string(),
        "mesh" => "mesh K cube zz_probe=1".to_string(),
        "tex" => "tex K star zz_probe=1".to_string(),
        "strands" => "mesh M cube\nobj K mesh=M\nstrands K zz_probe=1".to_string(),
        "paint" => "obj K\npaint K dirt on=K zz_probe=1".to_string(),
        "body" => "obj K\nbody K active zz_probe=1".to_string(),
        "cloth" => "obj K\ncloth K cotton zz_probe=1".to_string(),
        "joint" => "obj K\njoint K hinge zz_probe=1".to_string(),
        "force" => "particles K rate=1\nforce K turbulence zz_probe=1".to_string(),
        "wave" => "water K\nwave K zz_probe=1".to_string(),
        "float" => "obj K\nwater S\nfloat K zz_probe=1".to_string(),
        "move" => "cam K\nmove K orbit zz_probe=1".to_string(),
        "con" => "obj K\ncon K track_to zz_probe=1".to_string(),
        "bone" | "pose" | "ik" => format!("obj K\n{kw} K.b zz_probe=1"),
        "seq" => "seq zz_probe=1".to_string(),
        _ => format!("{kw} K zz_probe=1"),
    };
    let es = kiln_lang::seq::parse_doc(&probe).err()?;
    let e = es.iter().find(|e| e.msg.contains("zz_probe"))?;
    // the film lines say `keys: `
    let h = ["valid: ", "keys: "]
        .iter()
        .find_map(|k| e.hint.split(k).nth(1))?;
    let h = h.split("; x=").next().unwrap_or(h).trim();
    Some(h.to_string())
}

/// The full `inspect what=help sel=all` text: what each check reports (kept out of `tools/list`).
pub const INSPECT_HELP: &str = "inspect: one line per object; metres, % of frame.
bbox: bb=min..max size=x,y,z (world).
contacts: on X (support), hangs on X (+y) (touching a wall/ceiling, nothing below), floats G above X / sunk D into X, nothing below; hits = intersecting objects.
frame: % of frame, centre c=x,y in % from top-left, visible %, occluder, cut edges, camera distance. frames=1,24,72: at each of them, with a ! line for what leaves the picture on the way.
subject (frame, checks): the in-frame objects minus the set (floors, walls, table tops) or sel=: centre, offset from frame centre, fill %, cut edges, camera pitch, horizon % from top (negative: no sky).
light lands (frame, sel=<light>): % of the view the light reaches, the most lit objects (% of each lit, centre in frame %, world point), what shades the rest (casters, own far side, outside a spot/area beam).
exposure: fast render luma mean and p5/p50/p95, clip/crush % (frame, then per object).
anim: keys and motion (path, span) or static; frames=0,30,59 gives evaluated world pos/rot per frame, cameras too; of simulated things the baked positions, of cloth its centre and size, of particles how many are alive and where.
keys: each clip (source, objects, range) and per object the clip moving it and every track: keys, range, interpolation, values at up to 5 keys (rotations as XYZ Euler °), how a rotation spins or swings. Many objects: counts only; sel= gives values.
rot (frames=, default 5 across the timeline): per object the rotation mode (euler / quaternion keys), parent, local rot ° and quaternion w,x,y,z, world rot °; skin joints also pose (rotation from rest, Blender pose bone).
joints (frames=, sel= joints or the rig/mesh): each skin joint's world head and tail (child joint head) and length per frame, Blender matrix_world @ pose_bone.head/tail.
mesh: verts, distinct points, tris, dims (Blender dimensions), world bounds, materials (sel=); planes (or mesh with sel= of up to 4): the distinct world x/y/z of the vertices (wall openings, steps) and a small mesh's points.
lineart: lineart lines with every setting (radius, crease °, edges, material, source; Blender Line Art, mode=blender only) and outline= objects grouped by thickness and ink.
color: rendered vs material base colour per object, final renderer at thumbnail size; ! washed out / dark / blown.
light: the lights (or sel=): aim, where each lands, power, colour, and what each gives the thing in view (sel=<thing>: that one): the main lamp in W/m2, the others in stops against it (+1 = twice), its side from the camera, height and width in degrees, what hides it. Without sky and bounced light.
mat: .kiln line of each material (sel= material or object names); toon ones also their ramp, Blender graph and band coverage.
tex: each material image (sel= materials): size, opaque %, the shape its alpha draws (disc, ring, N-point star, N-gon, rect), top/bottom colour. `tex <name> star points=5 inner=0.4 fill=#ff4fa0 fill2=#9e2f5f` writes tex/<name>.png (shapes rect w,h,round / disc r / ring r,inner / star r,inner,points / poly r,sides; fill2: top-to-bottom gradient; bg default transparent); `mat X base_tex=<name>` uses it. Flat meshes: `mesh M star|poly|rrect` (r inner points / r sides / w h round).
all: bbox,contacts,frame,exposure,anim (color renders a frame, so ask for it by name).
realism (frame=): what looks fake (light, camera, materials, shape, motion), biggest visible gain first, each with the line that fixes it. edit `fix=1,3` applies them, `fix=all` those that only change small numbers of materials and edges, `ignore=2` (or a rule id) keeps one as it is.
looks: sel=<words>: three looks (studio, glass, neon, golden hour, mist, clay, paper, toon, halftone, blueprint, shadow, interior); sel=<name>: its card; edit `add look=<name>` puts its light and materials on your scene.
ref: a real film or photo to follow, shot by shot: how far everything stands, the camera with its lens and way, the colours as a graph, each frame. sel=\"real.mp4\"; then sel=\"real.mp4 vs=renders/mine.mp4\": your render against it, every frame and pixel, worst shot first. A drawn one (anime, cartoon): sel=\"clip.mp4 trace\" makes a 3D scene of it with the same faces and colours.
parts: the parts catalog for edit `add part=`; sel=<part> gives its slots and params.
render: engine, resolution, samples per engine (cycles uses 128 while samples is unset), view/look, bloom, world.
toon: `mat X toon=3` (2..8 bands) makes ramp toon3 with band edges fitted to the scene's lights; rim=0.3 adds a lit silhouette band. Edits report each toon ramp's band coverage. Light temp=3200 (kelvin) tints its colour.
dof: cam X focus=<object> fstop=2.8 focuses on the object (distance set from the view; focus=<metres> goes back to a distance).
try (edit): versions side by side, the scene stays: `try night: world color=0.01,0.02,0.05; light Sun strength=0.2` `try noon: light Sun strength=6` (each `try` starts a version; its lines follow) gives one numbered sheet; `use 2` takes one, `use 1` afterwards takes the other instead and keeps the edits you made since. `try cams of=Rabbit` (cam= n=1..9): the usual shots of a thing. Up to 24 in one edit; last line `use all out=box_*.glb game` (or `use 1,4..6 out=..`): each one as a file for a game (without `game` a plain .glb; .png: a picture), * = its name. `use scene out=box.glb game`: the scene itself (sel=game).
edit keys: an unknown key's error lists every valid key. obj shadow=off (casts no shadow), camera=off (unseen by the camera, still lights and shadows); outline ink never shadows its object.
x= passthrough on any line: x={json} keeps data; on obj also sets matching Blender object props (x={\"hide_select\":true}); x={\"bpy\":{\"<path>\":{\"attr\":v}}} sets Blender attributes (path \"\" = the object, or the scene on render/world lines), e.g. render x={\"bpy\":{\"eevee\":{\"use_shadows\":false}}}.
sel: names, globs, type=/tag=/mat=, `children of X`. frame: timeline frame. image=true: fast-render PNG path + small JPEG.";

/// Hint for a bpy `KeyError` on a name that is a skin joint in Kiln: Blender has no object of
/// that name, it is a pose bone of the armature (v7 character r2 :46, `objects['hips']`).
///
/// ```
/// let s = kiln_lang::parse("kiln 1\nscene s\nobj hips\n").unwrap();
/// assert!(kiln_mcp::tools::bone_hint(&s, "snippet raised KeyError: 'bpy_prop_collection[key]: key \"hips\" not found'").is_none());
/// ```
pub fn bone_hint(s: &kiln_ir::Scene, msg: &str) -> Option<String> {
    let i = msg.find("key \"")? + 5;
    let name = &msg[i..i + msg[i..].find('"')?];
    let id = s.objects.iter().find(|o| o.name == name)?.id;
    let sk = s.skins.iter().find(|k| k.joints.contains(&id))?;
    Some(format!(
        "'{name}' is a joint of skin {}: in Blender it is a pose bone, not an object: [o for o in bpy.data.objects if o.type=='ARMATURE'][0].pose.bones['{name}']",
        sk.name
    ))
}

/// Backend choice.
pub struct Config {
    pub render: RenderFactory,
    /// `kiln-render`, `stub` or `none` (labels; `none` fails fast).
    pub render_name: String,
    pub render_engine: String,
    pub bridge: BridgeFactory,
    pub bridge_name: String,
    /// Can `mode=blender` and `run` work here (`Err(why)`: said once at `scene open`)?
    pub blender: Result<(), String>,
    /// Paths in tool arguments resolve against this.
    pub cwd: PathBuf,
    /// Look presets on new things (`look::preset_stmts`): on for the built-in backends, off for
    /// the stubs (tests); `KILN_LOOKS=0|1` overrides.
    pub looks: bool,
    /// Every call comes from a process of its own (`kiln edit`): all of them together are one caller.
    pub shell: bool,
    /// How long `inspect` waits for a simulation before it answers without it.
    pub sim_wait: Duration,
    /// The CC0 asset library (`crate::assets`): cache and fetcher.
    pub assets: crate::assets::Lib,
}

/// [`Config::sim_wait`] unless a test sets it.
const SIM_WAIT: Duration = Duration::from_secs(20);

impl Config {
    /// Stub backends (tests): instant, deterministic; `ms` sleep per frame.
    pub fn stub(cwd: PathBuf, ms: u64) -> Config {
        Config {
            render: Box::new(move || {
                Ok(Box::new(StubRender { ms, synced: 0 }) as Box<dyn RenderBackend>)
            }),
            render_name: "stub".into(),
            render_engine: "stub".into(),
            bridge: Box::new(move || Ok(Box::new(StubBridge { ms }) as Box<dyn BlenderBridge>)),
            bridge_name: "stub".into(),
            blender: Ok(()),
            cwd,
            looks: false,
            shell: false,
            sim_wait: SIM_WAIT,
            assets: crate::assets::Lib::from_env(),
        }
    }

    /// The built-in backends: `kiln-render` with feature `render`, `kiln-bridge` (warm Blender,
    /// standalone Cycles) with feature `bridge`; `none` placeholders otherwise.
    pub fn native(cwd: PathBuf) -> Config {
        #[cfg(feature = "bridge")]
        let (bridge, bridge_name): (BridgeFactory, &str) = (
            Box::new(|| {
                Ok(Box::new(crate::bridge::KilnBridge::default()) as Box<dyn BlenderBridge>)
            }),
            "kiln-bridge",
        );
        #[cfg(feature = "bridge")]
        let blender = kiln_bridge::session::find_blender(None)
            .map(|_| ())
            .map_err(|e| match e {
                kiln_bridge::BridgeError::NeedsBlender { msg, .. } => msg,
                e => e.to_string(),
            });
        #[cfg(not(feature = "bridge"))]
        let blender = Err("not built into this kiln-mcp".to_string());
        #[cfg(not(feature = "bridge"))]
        let (bridge, bridge_name): (BridgeFactory, &str) = (
            Box::new(|| Ok(Box::new(NoBridge) as Box<dyn BlenderBridge>)),
            "none",
        );
        #[cfg(feature = "render")]
        let (render, name, engine): (RenderFactory, &str, &str) = (
            Box::new(|| {
                crate::gpu::GpuRender::new().map(|g| Box::new(g) as Box<dyn RenderBackend>)
            }),
            "kiln-render",
            kiln_render::ENGINE,
        );
        #[cfg(not(feature = "render"))]
        let (render, name, engine): (RenderFactory, &str, &str) = (
            Box::new(|| {
                Ok(Box::new(NoRender(BackendError::new(
                    "E_NO_RENDER",
                    "native renderer not built into this kiln-mcp",
                    "rebuild with --features render, or use mode=blender",
                ))) as Box<dyn RenderBackend>)
            }),
            "none",
            "none",
        );
        Config {
            render,
            render_name: name.into(),
            render_engine: engine.into(),
            bridge,
            bridge_name: bridge_name.into(),
            blender,
            cwd,
            looks: true,
            shell: false,
            sim_wait: SIM_WAIT,
            assets: crate::assets::Lib::from_env(),
        }
    }

    /// From the environment: `KILN_MCP_BACKEND=stub` (+ `KILN_MCP_STUB_MS`, and
    /// `KILN_MCP_STUB_BLENDER=0` to act as if Blender were missing) or the built-ins.
    pub fn from_env() -> Config {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let mut c = Config::env_backends(cwd);
        if let Ok(v) = std::env::var("KILN_LOOKS") {
            c.looks = v != "0";
        }
        c
    }

    fn env_backends(cwd: PathBuf) -> Config {
        match std::env::var("KILN_MCP_BACKEND").as_deref() {
            Ok("stub") => {
                let ms = std::env::var("KILN_MCP_STUB_MS")
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0);
                let mut c = Config::stub(cwd, ms);
                if std::env::var("KILN_MCP_STUB_BLENDER").as_deref() == Ok("0") {
                    c.blender = Err("stub without Blender".into());
                }
                c
            }
            _ => Config::native(cwd),
        }
    }
}

/// Server state: the open project, jobs and backend workers.
pub struct Server {
    pub proj: Option<Project>,
    pub jobs: Arc<Jobs>,
    /// Jobs whose end a reply has told: `wait` without a number tells of the others.
    told: std::collections::BTreeSet<u32>,
    render: Lazy<NativeWork>,
    bridge: Lazy<BridgeWork>,
    render_name: String,
    render_engine: String,
    /// The first picture of this build in a mode: said once, before or after ([`crate::first`]).
    first: Option<NativeMode>,
    bridge_name: String,
    blender: Result<(), String>,
    cwd: PathBuf,
    looks: bool,
    shell: bool,
    /// The reply about a list that is held now ([`crate::held`]).
    not_in: Option<String>,
    /// Foreign words that were read as Kiln's: each is said once.
    heard: std::collections::BTreeSet<String>,
    /// Changed since the last picture ([`crate::unseen`]).
    unseen: Vec<String>,
    sim_wait: Duration,
    assets: Arc<crate::assets::Lib>,
    /// Inline JPEGs for the current tool result (`render inline=true`), taken by the transport.
    images: Vec<Vec<u8>>,
    /// Plugins of the open project (`run code=plugin:...`).
    plugins: Option<crate::plugins::Plugins>,
    /// Engine of the last `render mode=blender` (the engine `edit check=blender` previews with).
    last_engine: Option<kiln_ir::Engine>,
    /// What replies already said, and the last fix block ([`crate::digest`]).
    digest: crate::digest::Digest,
    /// Realism findings shown last ([`crate::realism`]).
    real: crate::realism::State,
    /// Mode of the last render, for [`Self::fake_line`].
    seen_in: kiln_ir::Mode,
    /// The caller can wait on its own: a call that would block on jobs leaves them in `pending`.
    pub(crate) defer: bool,
    pub(crate) pending: Option<Pending>,
    /// The versions of the last sheet ([`crate::tries`]).
    tries: crate::tries::Tries,
}

/// What a deferred `wait` or `render wait=true` waits for ([`crate::rpc`]).
#[derive(Clone, Debug)]
pub(crate) struct Pending {
    pub ids: Vec<u32>,
    pub timeout: Duration,
    /// Rest of the reply, after the jobs' lines.
    tail: String,
    stop: bool,
    /// See [`Server::first`].
    first: Option<NativeMode>,
}

type R = Result<String, Vec<ToolError>>;

/// How versions are made.
const NO_TRIES: &str = "try night: world color=0.01,0.02,0.05; try day: light Sun strength=5";

/// What versions become as files.
enum Goal {
    /// `.glb` for a game engine.
    Game(Box<kiln_io::game::How>),
    /// `.glb`
    Model,
    /// `.png`
    Picture,
}

/// `use .. out=..`: number and file of each version.
struct Goals {
    goal: Goal,
    /// As it was asked for, with `*`.
    out: String,
    files: Vec<(usize, PathBuf)>,
}

/// A revision of its own for a version, so that the renderer keeps what it has of the others.
fn version_rev(base: u64, n: usize) -> u64 {
    (1 << 40) + base * 32 + n as u64
}

/// The files of its `tex` lines, before anything reads them: versions draw theirs under the same names.
fn drawn(s: &Scene, dir: &Path) {
    let _ = kiln_io::tex2d::write_all(s, dir);
}

/// What changed since the last picture, for the next call from a shell.
pub(crate) fn unseen_file(scene: &Path) -> Option<PathBuf> {
    kiln_lang::filetext::beside(scene, ".unseen").ok()
}

fn tries_file(scene: &Path) -> Option<PathBuf> {
    kiln_lang::filetext::beside(scene, ".tries").ok()
}

fn e1(code: &'static str, msg: impl Into<String>, hint: impl Into<String>) -> Vec<ToolError> {
    vec![ToolError::new(code, msg, hint)]
}

fn no_project() -> Vec<ToolError> {
    e1(
        "E_NO_PROJECT",
        "no scene is open",
        "call scene open=path/to/scene.kiln first",
    )
}

fn args<'a>(v: &'a Value, allowed: &[&str]) -> Result<&'a Map<String, Value>, Vec<ToolError>> {
    static EMPTY: std::sync::OnceLock<Map<String, Value>> = std::sync::OnceLock::new();
    let m = match v {
        Value::Object(m) => m,
        Value::Null => EMPTY.get_or_init(Map::new),
        _ => return Err(e1("E_ARG", "arguments must be an object", "")),
    };
    for k in m.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(e1(
                "E_ARG",
                format!("unknown argument '{k}'"),
                format!("valid: {}", allowed.join(", ")),
            ));
        }
    }
    Ok(m)
}

fn s(m: &Map<String, Value>, k: &str) -> Result<Option<String>, Vec<ToolError>> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(x)) => Ok(Some(x.clone())),
        Some(Value::Number(n)) => Ok(Some(n.to_string())),
        Some(Value::Bool(b)) => Ok(Some(b.to_string())),
        Some(Value::Array(a)) => Ok(Some(
            a.iter()
                .map(|x| x.as_str().map(|s| s.to_string()).unwrap_or(x.to_string()))
                .collect::<Vec<_>>()
                .join(","),
        )),
        _ => Err(e1("E_ARG", format!("{k} must be a string"), "")),
    }
}

fn int(m: &Map<String, Value>, k: &str) -> Result<Option<i64>, Vec<ToolError>> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => n
            .as_i64()
            .or_else(|| n.as_f64().map(|f| f as i64))
            .map(Some)
            .ok_or_else(|| e1("E_ARG", format!("{k} must be an integer"), "")),
        Some(Value::String(x)) => x
            .trim()
            .parse()
            .map(Some)
            .map_err(|_| e1("E_ARG", format!("{k} must be an integer, got '{x}'"), "")),
        _ => Err(e1("E_ARG", format!("{k} must be an integer"), "")),
    }
}

fn boolean(m: &Map<String, Value>, k: &str) -> Result<bool, Vec<ToolError>> {
    match m.get(k) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(Value::String(x)) if x == "true" || x == "false" => Ok(x == "true"),
        _ => Err(e1("E_ARG", format!("{k} must be true or false"), "")),
    }
}

/// Parse `12`, `0..59`, `0,30,59` (a range must be ascending, at most 100000 frames).
///
/// ```
/// assert_eq!(kiln_mcp::tools::frames("0..3").unwrap(), vec![0, 1, 2, 3]);
/// assert_eq!(kiln_mcp::tools::frames("5, 1").unwrap(), vec![5, 1]);
/// assert!(kiln_mcp::tools::frames("3..1").is_err());
/// ```
pub fn frames(s: &str) -> Result<Vec<i32>, ToolError> {
    let bad = || {
        ToolError::new(
            "E_ARG",
            format!("bad frames '{s}'"),
            "use 12, 0..59 or 0,30,59",
        )
    };
    let mut out = vec![];
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        if let Some((a, b)) = part.split_once("..") {
            let a: i32 = a.trim().parse().map_err(|_| bad())?;
            let b: i32 = b.trim().parse().map_err(|_| bad())?;
            if b < a || b - a > 100_000 {
                return Err(bad());
            }
            out.extend(a..=b);
        } else {
            out.push(part.parse().map_err(|_| bad())?);
        }
    }
    if out.is_empty() {
        return Err(bad());
    }
    Ok(out)
}

/// Output size from `WxH` or `N%` of the scene resolution.
///
/// ```
/// let s = kiln_ir::Scene::new("s");
/// assert_eq!(kiln_mcp::tools::resolution(&s, Some("50%")).unwrap(), [960, 540]);
/// assert_eq!(kiln_mcp::tools::resolution(&s, Some("640x360")).unwrap(), [640, 360]);
/// assert_eq!(kiln_mcp::tools::resolution(&s, None).unwrap(), [1920, 1080]);
/// ```
pub fn resolution(s: &Scene, r: Option<&str>) -> Result<[u32; 2], ToolError> {
    let base = [
        (s.render.res[0] * s.render.pct / 100).max(1),
        (s.render.res[1] * s.render.pct / 100).max(1),
    ];
    let Some(r) = r.map(str::trim) else {
        return Ok(base);
    };
    let bad = || ToolError::new("E_ARG", format!("bad res '{r}'"), "use 1280x720 or 50%");
    let out = if let Some(p) = r.strip_suffix('%') {
        let p: f64 = p.trim().parse().map_err(|_| bad())?;
        [
            ((base[0] as f64 * p / 100.0).round() as u32).max(1),
            ((base[1] as f64 * p / 100.0).round() as u32).max(1),
        ]
    } else {
        let (w, h) = r.split_once(['x', 'X']).ok_or_else(bad)?;
        [
            w.trim().parse().map_err(|_| bad())?,
            h.trim().parse().map_err(|_| bad())?,
        ]
    };
    if out[0] == 0 || out[1] == 0 || out[0] > 8192 || out[1] > 8192 {
        return Err(bad());
    }
    Ok(out)
}

/// Preview size: 448 px wide (16 image tiles of 28 px), height by the scene aspect.
pub fn thumb(s: &Scene) -> (u32, u32) {
    let w = 448u32;
    let h = ((w as f64 * s.render.res[1] as f64 / s.render.res[0].max(1) as f64).round() as u32)
        .clamp(16, 1024);
    (w, h + h % 2)
}

/// The renderer of a server that has ended, with the scene it has loaded.
pub struct Kept {
    render: Lazy<NativeWork>,
    jobs: Arc<Jobs>,
}

impl Server {
    /// New server.
    pub fn new(mut c: Config) -> Server {
        let jobs = Arc::new(Jobs::default());
        let none: RenderFactory = Box::new(|| Err(BackendError::new("E_RENDER", "no backend", "")));
        let render = render_worker(std::mem::replace(&mut c.render, none), jobs.clone());
        Server::with(c, Kept { render, jobs })
    }

    /// The end of this server; the renderer stays, unless it still has a job before it after five seconds.
    pub fn leave(self) -> Option<Kept> {
        let (render, jobs) = (self.render, self.jobs);
        jobs.forget(std::time::Duration::from_secs(5)).then_some(Kept { render, jobs })
    }

    /// A new server that draws with the renderer of an earlier one instead of `c`'s. It knows nothing of what the earlier
    /// one did; only what is loaded already is not loaded again.
    ///
    /// ```
    /// use kiln_mcp::{Config, Server};
    /// let one = Server::new(Config::stub(".".into(), 0));
    /// let two = Server::with(Config::stub(".".into(), 0), one.leave().unwrap());
    /// assert!(two.proj.is_none() && two.jobs.get(&[]).is_empty());
    /// ```
    pub fn with(c: Config, kept: Kept) -> Server {
        let Kept { render, jobs } = kept;
        let native = c.blender.is_err();
        Server {
            proj: None,
            render,
            bridge: bridge_worker(c.bridge, jobs.clone()),
            jobs,
            told: Default::default(),
            render_name: c.render_name,
            first: None,
            render_engine: c.render_engine,
            bridge_name: c.bridge_name,
            blender: c.blender,
            cwd: c.cwd,
            looks: c.looks,
            shell: c.shell,
            not_in: None,
            heard: Default::default(),
            unseen: vec![],
            sim_wait: c.sim_wait,
            assets: Arc::new(c.assets),
            tries: Default::default(),
            images: vec![],
            plugins: None,
            last_engine: None,
            digest: Default::default(),
            defer: false,
            pending: None,
            real: crate::realism::State::new(native),
            seen_in: kiln_ir::Mode::Pt,
        }
    }

    /// Take the inline JPEGs produced by the last tool call (MCP image content).
    ///
    /// ```
    /// let mut s = kiln_mcp::Server::new(kiln_mcp::Config::stub(".".into(), 0));
    /// assert!(s.take_images().is_empty());
    /// ```
    pub fn take_images(&mut self) -> Vec<Vec<u8>> {
        std::mem::take(&mut self.images)
    }

    /// The reply of a deferred call, now that its jobs are finished or its time is over.
    pub(crate) fn finish(&mut self, p: &Pending) -> (String, bool) {
        self.images.clear();
        let first = p.first.map_or(String::new(), first_line);
        let t = self.job_reply(&p.ids, Duration::ZERO, p.stop) + &first + &p.tail;
        (self.digested(&t), false)
    }

    /// [`Server::call`] for a terminal: while it waits for jobs, `say` gets their lines, at most one in `every`.
    pub fn call_telling(&mut self, tool: &str, a: &Value, every: Duration, say: &mut dyn FnMut(&str)) -> (String, bool) {
        self.defer = true;
        let r = self.call(tool, a);
        self.defer = false;
        let Some(p) = self.pending.take() else {
            return r;
        };
        let jobs = self.jobs.clone();
        let _ = crate::rpc::watch(&jobs, &p, every, &|| false, &mut |_, _, l| {
            say(l);
            Ok(())
        });
        self.finish(&p)
    }

    /// `t` without what earlier replies said.
    fn digested(&mut self, t: &str) -> String {
        let mut dg = std::mem::take(&mut self.digest);
        let proj = &mut self.proj;
        let t = dg.apply(t, &mut |e| proj.as_mut().is_some_and(|p| p.dry_edit(e)));
        self.digest = dg;
        t
    }

    /// Call a tool: `(text, is_error)`.
    pub fn call(&mut self, tool: &str, a: &Value) -> (String, bool) {
        self.images.clear();
        // the scene file is the truth: what somebody else wrote comes in first
        let now = match (&mut self.proj, reads_scene(tool, a)) {
            (Some(p), true) => p.refresh().map_err(|e| vec![e]),
            _ => Ok(()),
        };
        let r = now.and_then(|_| match tool {
            "scene" => self.t_scene(a),
            "edit" => self.t_edit(a),
            "inspect" => self.t_inspect(a),
            "render" => {
                self.first = None;
                let r = self.t_render(a);
                if r.is_ok() {
                    self.unseen.clear();
                }
                let first = match (&mut self.pending, self.first.take()) {
                    (Some(p), m) => {
                        p.first = m;
                        String::new()
                    }
                    (None, m) => m.map_or(String::new(), first_line),
                };
                r.map(|t| t + &self.fake_line(a) + &first)
            }
            "wait" => self.t_wait(a),
            "run" => self.t_run(a),
            _ => Err(e1(
                "E_ARG",
                format!("unknown tool '{tool}'"),
                NAMES.join(", "),
            )),
        });
        let (mut t, err) = match r {
            // inspect answers what was asked; only its motion block is digested (t_inspect)
            // the reply comes later: Server::finish
            Ok(t) if self.pending.is_some() => (t, false),
            Ok(t) if matches!(tool, "edit" | "render" | "wait") => (self.digested(&t), false),
            Ok(t) => (t, false),
            Err(e) => (self.not_in.take().unwrap_or_else(|| out::errors(&e)), true),
        };
        // whoever looks at the scene knows what is not in it
        if matches!(tool, "edit" | "render") || tool == "inspect" && a.get("image").is_some() || tool == "scene" && a.get("open").is_some() {
            let held = self.proj.as_ref().and_then(|p| crate::held::note(&p.path)).filter(|_| !t.starts_with("not in yet"));
            t += &held.map_or(String::new(), |l| format!("\n{l}"));
        }
        for l in self.proj.iter_mut().flat_map(Project::take_said) {
            t += "\n";
            t += &l;
        }
        // what belongs after the jobs' lines waits with them
        if let Some(p) = &mut self.pending {
            p.tail += &std::mem::take(&mut t);
        }
        (t, err)
    }

    /// After a render: the worst thing left that looks fake ([`crate::realism`]).
    fn fake_line(&mut self, a: &Value) -> String {
        let f = a.get("frames").and_then(|f| match f {
            Value::String(s) => s.trim().parse().ok(),
            f => f.as_i64().map(|f| f as i32),
        });
        match self.proj.as_mut() {
            Some(pr) if pr.seq.strips.is_empty() => self.real.hint(pr, f, self.seen_in),
            _ => String::new(),
        }
    }

    /// Open a project (as `scene open=`).
    pub fn open(&mut self, path: &str) -> Result<String, Vec<ToolError>> {
        let p = self.cwd.join(path);
        if p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("blend"))
        {
            return self.open_blend(&p);
        }
        let kiln = match p.extension().and_then(|e| e.to_str()) {
            _ if crate::filein::opens(&p) => p.with_extension("kiln"),
            _ => p.clone(),
        };
        if let Some(pr) = &mut self.proj {
            let same = std::fs::canonicalize(&pr.path).ok() == std::fs::canonicalize(&kiln).ok();
            if same && kiln.exists() {
                pr.refresh().map_err(|e| vec![e])?;
                return Ok(String::new());
            }
        }
        let (mut pr, mut note) = Project::open(&p).map_err(|e| vec![e])?;
        pr.looks = self.looks;
        pr.assets = self.assets.clone();
        self.digest.reset();
        self.real.opened();
        note += &crate::look::open_lines(&pr.scene, &pr.dir, self.blender.is_ok());
        for l in crate::look::toon_lines(&pr.scene)
            .lines()
            .filter(|l| l.starts_with("! "))
        {
            note += "\n";
            note += l;
        }
        for l in [
            crate::look::view_line(&pr.scene),
            crate::look::toon_line(&pr.scene),
            crate::look::metal_line(&pr.scene),
        ]
        .into_iter()
        .flatten()
        .chain(crate::place::wrong(&pr.scene, &pr.dir))
        {
            note += "\n";
            note += &l;
        }
        note += &crate::look::glow_note(&pr.scene);
        note += &crate::texinfo::shape_lines(&pr.scene, &pr.dir);
        note += &pr.solid();
        if self.looks {
            note += "\n";
            note += &crate::look::look_hint(&pr.scene);
        }
        if let Err(why) = &self.blender {
            note += &format!(
                "\n! no Blender ({why}): mode=blender and bpy run are off; finals use mode=pt"
            );
        }
        for (done, all, call) in kiln_io::film::open_films(&pr.dir.join("renders"))
            .iter()
            .take(2)
        {
            note += &format!(
                "\n! unfinished film, {done} of {all} frames kept: `{call}` goes on with it"
            );
        }
        let pl = crate::plugins::Plugins::discover(&pr.dir);
        let line = pl.line();
        if !line.is_empty() {
            note += "\n";
            note += &line;
        }
        self.plugins = Some(pl);
        // a session of the MCP server is a caller of its own
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let who = match self.shell {
            true => "shell".into(),
            false => {
                let since = std::time::UNIX_EPOCH.elapsed().map_or(0, |t| t.as_micros());
                let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                format!("mcp {}.{since}.{n}", std::process::id())
            }
        };
        pr.recall(&who);
        let sheet = self.shell.then(|| std::fs::read_to_string(tries_file(&pr.path)?).ok()).flatten();
        let sheet = sheet.and_then(|t| crate::tries::Tries::read(&serde_json::from_str(&t).ok()?));
        self.tries = sheet.unwrap_or_default();
        let names = self.shell.then(|| std::fs::read_to_string(unseen_file(&pr.path)?).ok()).flatten();
        self.unseen = names.map_or(vec![], |t| t.lines().map(String::from).collect());
        self.proj = Some(pr);
        Ok(note)
    }

    /// For the next call from a shell: the versions of the last sheet.
    pub(crate) fn keep_tries(&self) {
        if let Some(f) = self.proj.as_ref().and_then(|p| unseen_file(&p.path)) {
            let _ = match self.unseen.is_empty() {
                true => std::fs::remove_file(f),
                false => std::fs::write(f, self.unseen.join("\n")),
            };
        }
        let file = self.proj.as_ref().and_then(|p| tries_file(&p.path));
        if let (Some(f), false) = (file, self.tries.all.is_empty()) {
            // without it `use N` says that there is no sheet
            let _ = std::fs::write(f, self.tries.json().to_string());
        }
    }

    /// `scene open=<file.blend>`: Blender exports it, kiln-io imports it as `<file>.kiln` next to
    /// it, which is then opened. An existing `<file>.kiln` is opened as is (it may hold edits).
    fn open_blend(&mut self, p: &Path) -> Result<String, Vec<ToolError>> {
        let kiln = p.with_extension("kiln");
        let name = |p: &Path| {
            p.file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default()
        };
        if kiln.is_file() {
            let note = self.open(&kiln.to_string_lossy())?;
            let (head, rest) = note.split_at(note.find('\n').unwrap_or(note.len()));
            // the .blend saved after the import: this reopens the old import (mcp5 follow-up)
            let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
            let newer = match (mtime(p), mtime(&kiln)) {
                (Some(b), Some(k)) => b.duration_since(k).ok().filter(|d| d.as_secs() >= 1),
                _ => None,
            };
            let warn = newer
                .map(|d| {
                    format!(
                        "\n! {} is {} newer than {}: this is the earlier import; rm {} and open again to import the new one",
                        name(p),
                        age(d.as_secs()),
                        name(&kiln),
                        name(&kiln)
                    )
                })
                .unwrap_or_default();
            return Ok(format!(
                "{head} (from {}, imported before: rm {} to import again){warn}{rest}",
                name(p),
                name(&kiln)
            ));
        }
        if !p.is_file() {
            return Err(e1(
                "E_ARG",
                format!("no file {}", p.display()),
                "open=<file.blend> needs an existing .blend",
            ));
        }
        if let Err(why) = &self.blender {
            return Err(e1(
                "E_NO_BLENDER",
                format!("importing a .blend needs Blender ({why})"),
                "export glTF from Blender and open the .glb, or install Blender",
            ));
        }
        #[cfg(feature = "bridge")]
        {
            let sum = crate::blend::import(p, &kiln).map_err(|e| vec![ToolError::from(e)])?;
            let note = self.open(&kiln.to_string_lossy())?;
            let (head, rest) = note.split_at(note.find('\n').unwrap_or(note.len()));
            let (s1, s2) = sum.split_at(sum.find('\n').unwrap_or(sum.len()));
            Ok(format!("{head}{s1}{s2}{rest}"))
        }
        #[cfg(not(feature = "bridge"))]
        Err(e1(
            "E_NO_BLENDER",
            "importing a .blend needs the bridge feature",
            "export glTF from Blender and open the .glb",
        ))
    }

    fn job_lines(&self) -> Vec<String> {
        let line = |j: &crate::jobs::Job| match j.line() {
            // the page about a real film is in its folder, which the first line names
            l if j.what.starts_with("ref ") => l.lines().take(2).collect::<Vec<_>>().join(" "),
            l => l,
        };
        self.jobs.get(&[]).iter().map(line).collect()
    }

    fn t_scene(&mut self, a: &Value) -> R {
        let m = args(a, &["open", "sel", "since", "cursor"])?;
        let note = match s(m, "open")? {
            Some(p) => self.open(&p)?,
            None => String::new(),
        };
        let pr = self.proj.as_ref().ok_or_else(no_project)?;
        let rev = pr.scene.rev;
        let txt = pr.text();
        let cursor = int(m, "cursor")?.unwrap_or(0).max(0) as usize;
        // `!` lines (drops, no Blender) go after the head line
        let (note, bang) = note.split_at(note.find('\n').unwrap_or(note.len()));
        let mut head = format!("@rev {rev} {}{note}", pr.file());
        if let Some(since) = int(m, "since")? {
            let since = since.max(0) as u64;
            if since == rev {
                return Ok(format!("unchanged @rev {rev}"));
            }
            if since > rev {
                return Err(e1(
                    "E_ARG",
                    format!("since={since} is ahead of @rev {rev}"),
                    format!("use since={rev} or less"),
                ));
            }
            match pr.snapshot(since) {
                Some(old) => {
                    let lines = project::changed_lines(&old, &txt);
                    let head = format!("@rev {rev} since {since}: {} lines", lines.len());
                    let lines: Vec<String> =
                        lines.iter().map(|l| kiln_lang::code::unfold(l)).collect();
                    return Ok(format!("{head}\n{}", out::page(&lines, cursor, SCENE_CAP)));
                }
                None => head += &format!(" (rev {since} not kept: full text)"),
            }
        }
        let mut lines = project::body(&txt);
        if let Some(sel) = s(m, "sel")? {
            let want = sel_keys(&pr.scene, &sel)?;
            lines.retain(|l| want.has(l));
            head += &format!(" sel {}: {} lines", sel, lines.len());
        }
        let lines: Vec<String> = lines.iter().map(|l| kiln_lang::code::unfold(l)).collect();
        Ok(format!(
            "{head}{bang}\n{}",
            out::page(&lines, cursor, SCENE_CAP)
        ))
    }

    fn t_edit(&mut self, a: &Value) -> R {
        let m = args(a, &["kiln", "check", "frames"])?;
        let src = s(m, "kiln")?
            .ok_or_else(|| e1("E_ARG", "kiln is required", "kiln=\"obj Cube pos=0,0,1\""))?;
        let look = s(m, "check")?.is_some_and(|c| c == "blender");
        let look_frames = s(m, "frames")?;
        if let Some(f) = &look_frames {
            frames(f).map_err(|e| vec![e])?;
        }
        let (check, jpeg) = if look { (false, false) } else { check_arg(m)? };
        let look_frames = if look {
            look_frames
        } else {
            look_frames.filter(|_| check)
        };
        // `try ..` versions and `use N`
        let file = self.proj.as_ref().and_then(|p| crate::held::file(&p.path));
        let old = file.as_deref().and_then(crate::held::List::load);
        let fixes = crate::held::asked(&src, old.is_some()).map(|f| f.map_err(|e| vec![e]));
        let is_fix = fixes.is_some();
        let ask = match is_fix {
            true => None,
            false => crate::tries::parse(&src, &self.proj.as_ref().ok_or_else(no_project)?.scene).map_err(|e| vec![e])?,
        };
        let (src, taken) = match ask {
            None => (src, None),
            Some(crate::tries::Ask::Show(v, None)) => return self.show_versions(v, look_frames.as_deref()),
            Some(crate::tries::Ask::Show(v, Some(f))) => {
                // what is wrong with the last line is said before anything is drawn
                let goals = self.goals(&f, &v)?;
                let sheet = self.show_versions(v, look_frames.as_deref())?;
                let files = self.write_versions(goals).unwrap_or_else(|e| out::errors(&e));
                return Ok(format!("{sheet}\n{files}"));
            }
            Some(crate::tries::Ask::Write(f)) => {
                if self.tries.all.is_empty() && f.which != [0] {
                    return Err(e1("E_TRY", "there are no versions to write yet; `use scene out=a.glb game` writes the scene itself", NO_TRIES));
                }
                let goals = self.goals(&f, &self.tries.all)?;
                return self.write_versions(goals);
            }
            Some(crate::tries::Ask::Take(n, rest)) => {
                let rev = self.proj.as_ref().ok_or_else(no_project)?.scene.rev;
                let t = self.take_version(n, rest)?;
                (t.0, Some((t.1, t.2, rev)))
            }
        };
        let jobs = self.job_lines();
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        let was = pr.scene.rev;
        // `fix=2,5`, `ignore=1`, `add look=clay`, `add preset=rain`: the lines they stand for. A `use` that fails leaves
        // the scene as it was: `apply` takes the way back to it, too
        // a line that stands for nothing is left out like any other wrong one
        let drop_list = || file.iter().for_each(|f| _ = std::fs::remove_file(f));
        let things = pr.things();
        // `ends`: with this edit the held list is done; `free`: no other list is held, so this one can be
        let (mut ends, mut free, mut out) = (is_fix, true, String::new());
        // corrected lines of the held list came by themselves
        let mut waits = None;
        let mut new = vec![];
        let (mut list, rest) = match fixes {
            Some(f) => {
                let mut f = f?;
                let mut l = old.ok_or_else(|| e1("E_FIX", "no list is held for this scene", "send the lines themselves"))?;
                let around: Vec<crate::text::Stmt> = l.lines.iter().map(|l| (0, l.1.clone())).collect();
                let mut said = vec![];
                for (nos, st) in &mut f.put {
                    // each is one statement already
                    let r = crate::words::read_each(st.iter().map(|s| (0, s.clone())).collect(), &things.with(&around));
                    *st = r.0.into_iter().map(|s| s.1).collect();
                    said.extend(r.1.into_iter().filter_map(|s| Some((*nos.first()?, s.1))));
                }
                new = l.fix(&f).map_err(|e| vec![e])?;
                l.said.extend(said);
                (l, f.rest)
            }
            None => {
                let (st, said) = crate::words::read_each(crate::text::statements(&src), &things);
                // nothing of the list was in, so the scene stays; what was done before it stays, too
                if let (Some(l), [(_, one)]) = (&old, &st[..]) {
                    let one = one.to_lowercase();
                    if one.starts_with("undo ") {
                        out = format!("\nthe held list of {} lines is gone, too", l.lines.len());
                        ends = true;
                    } else if one == "undo" {
                        drop_list();
                        return Ok(format!("the held list of {} lines is gone; nothing of it was in the scene (rev {}). `undo` again takes back the last edit", l.lines.len(), pr.scene.rev));
                    }
                }
                if let Some(o) = old.as_ref().filter(|_| !ends) {
                    let a = o.again(&st);
                    let of = |v: &[crate::held::No]| v.iter().map(ToString::to_string).collect::<Vec<_>>().join(",");
                    (ends, free) = (a.same, a.same);
                    if a.same {
                        out = "\nin place of the held list".into();
                        if !a.missing.is_empty() {
                            out += &format!("; not in this one:\n{}", o.show(&a.missing));
                        }
                    } else {
                        if !a.right.is_empty() {
                            out = format!("\nin the held list, too: {}; `fix` would do them again", of(&a.right));
                        }
                        if !a.wrong.is_empty() {
                            waits = Some(o.rest(&a));
                        }
                    }
                }
                let mut l = crate::held::List::new(st);
                l.said = said.into_iter().map(|(i, s)| (l.lines[i].0, s)).collect();
                (l, false)
            }
        };
        // the lines alone, or a list: an edit of one line, `undo` and `use N` are not held
        let several = is_fix || list.lines.len() > 1;
        let holds = taken.is_none() && several && !list.lines.iter().any(|l| l.1.to_lowercase().starts_with("undo"));
        let mut all = list.numbered();
        // what is to be removed and is not there: done, and said
        if taken.is_none() {
            let none = crate::held::gone(&mut all, &pr.text(), &mut || pr.made_names());
            if !none.is_empty() {
                out += &format!("\n! rm {}: nothing has that name", none.join(", "));
            }
            if all.is_empty() && !none.is_empty() {
                if ends {
                    drop_list();
                }
                return Ok(format!("unchanged @rev {}{out}", pr.scene.rev));
            }
        }
        let real = &mut self.real;
        let expand = |real: &mut crate::realism::State, pr: &mut Project, st: Vec<crate::text::Stmt>| -> Result<_, Vec<ToolError>> {
            // `comp Match grade like=real.jpg` and `cam Cam1 like=real.mp4` are measured when all the rest is right
            let st = crate::likeness::take(&st).map_err(|e| vec![e])?.map_or(st, |g| g.1);
            let st = crate::samecam::take(&st).map_err(|e| vec![e])?.map_or(st, |g| g.1);
            // a word that means something else in Kiln is a mistake, too
            let odd = crate::words::doubts(&st, &things);
            if !odd.is_empty() {
                return Err(odd);
            }
            real.expand(pr, st).and_then(|(l, real)| Ok((crate::presets::expand(pr, l)?, real))).map_err(|mut e| {
                crate::near::name(&mut e, &|k| pr.names_of(k));
                vec![e]
            })
        };
        let wrong = |real: &mut crate::realism::State, pr: &mut Project, st: Vec<crate::text::Stmt>| match expand(real, pr, st) {
            Ok(((st, _), _)) => pr.mistakes(st),
            Err(e) => e,
        };
        let mut left = std::collections::BTreeSet::new();
        let (done, kept) = loop {
            let r = expand(real, pr, all.clone()).and_then(|((l, brought), said)| {
                let (l, stood) = match crate::samecam::take(&all) {
                    Ok(Some((cams, _))) => cam_like(real, &mut self.render, pr, &cams, l).map(|(l, t)| (l, Some(t)))?,
                    _ => (l, None),
                };
                let (measured, stood) = (stood.is_some(), stood.unwrap_or_default());
                match crate::likeness::take(&all) {
                    Ok(Some((like, _))) => grade_like(real, &mut self.render, pr, &like, l).map(|(l, graded)| (l, brought, stood + &graded + &said, true)),
                    _ => Ok((l, brought, stood + &said, measured)),
                }
            });
            let first = match r {
                Ok((l, brought, said, graded)) => {
                    if l.is_empty() && !said.is_empty() && taken.is_none() {
                        if ends {
                            drop_list();
                        }
                        return Ok(format!("unchanged @rev {}{said}", pr.scene.rev));
                    }
                    let there = pr.names_of("obj");
                    match pr.apply(l.clone(), &jobs) {
                        Ok(d) => break (d, (l, brought, said, there, graded)),
                        Err(e) => e,
                    }
                }
                Err(e) => {
                    pr.drop_unsaved();
                    e
                }
            };
            let there: Vec<Vec<String>> = ["obj", "mesh", "mat"].iter().map(|k| pr.names_of(k).into_iter().map(|n| n.0).collect()).collect();
            let there = |sp: &str, n: &str| there[["", "mesh", "mat"].iter().position(|s| *s == sp).unwrap_or(0)].iter().any(|x| x == n);
            let mut found = crate::held::find(&all, first.clone(), &things.with(&all), &there, &mut |st| wrong(real, pr, st));
            if let Some(f) = found.as_ref().filter(|_| rest) {
                let leave = f.leave(&all);
                all.retain(|s| !leave.contains(&s.0));
                left.extend(leave);
                if all.is_empty() {
                    return Err(e1("E_FIX", "nothing would be left of the list", "send the right lines, or `undo` to drop the list"));
                }
                continue;
            }
            // a line that is printed was tried, together with the rest of the list
            let mut scene = |st: Vec<crate::text::Stmt>| {
                if st.is_empty() {
                    return Some(kiln_lang::print(&pr.scene));
                }
                let st = st.into_iter().map(|(no, l)| (no, crate::plain::unfetched(&l))).collect();
                let ((l, _), _) = expand(real, pr, st).ok()?;
                let r = pr.tried(&l).map(|s| kiln_lang::print(&s));
                pr.drop_unsaved();
                // a constraint to nothing goes in and does nothing
                let things = r.as_deref().filter(|_| l.iter().any(|l| ["con ", "ik "].iter().any(|k| l.1.starts_with(k)))).map(|t| {
                    let names = crate::words::Things::new(t.into());
                    ["obj", "light", "cam"].iter().flat_map(|k| names.names(k)).map(|n| (n, String::new())).collect::<Vec<_>>()
                });
                let dead = things.is_some_and(|t| crate::near::missing(&l, &pr.dir, &t).iter().any(|m| m.starts_with("! con ") || m.starts_with("! ik ")));
                r.filter(|_| !dead)
            };
            if let Some(f) = &mut found {
                f.prove(&all, &things.with(&all), &mut scene);
            }
            let mut e: Vec<ToolError> = match &found {
                Some(f) => f.errors(&list),
                None => {
                    // nobody knows what it is about, so no line is known to answer it
                    let alone = |mut e: ToolError| {
                        e.hint = crate::held::proven(&e.hint, &mut |_| None);
                        list.to_line(e)
                    };
                    first.into_iter().map(alone).collect()
                }
            };
            if holds && !free {
                // the list that waits is not lost for another one with a mistake
                real.blame(&mut e);
                self.not_in = Some(format!("{}\nnothing of this edit is in, and it is not held: another list is", out::errors(&e)));
                return Err(e);
            }
            if let Some(f) = found.filter(|_| holds) {
                (list.bad, list.hang) = (f.numbers(&list), f.hanging(&list));
                // the numbers of `fix=2` are those of the last list of findings, and there may be another one by then
                list.lines.iter_mut().for_each(|l| l.1 = real.pinned(&l.1));
                // without a place for it nothing is held, and the reply does not say so
                if file.as_ref().is_some_and(|p| std::fs::write(p, list.json()).is_ok()) {
                    self.not_in = Some(f.text(&list, &new) + &out);
                }
            }
            real.blame(&mut e);
            return Err(e);
        };
        if !left.is_empty() {
            out += "
left out, send again what is still wanted:";
            let off: Vec<crate::held::No> = list.numbered().iter().zip(&list.lines).filter(|(s, _)| left.contains(&s.0)).map(|x| x.1 .0).collect();
            list.said.retain(|s| !off.contains(&s.0));
            for (_, l) in list.numbered().iter().zip(&list.lines).filter(|(s, _)| left.contains(&s.0)) {
                out += &format!("
{}: {}", l.0, crate::out::clip(&l.1, 90));
            }
        }
        let (st, brought, real, there, graded) = kept;
        let kinds = crate::guide::kinds(&all);
        let text_of = |st: &[crate::text::Stmt]| st.iter().map(|l| kiln_lang::code::unfold(&l.1)).collect::<Vec<_>>().join("\n");
        let src = match (graded, is_fix) {
            // the numbers that were measured, not the picture
            (true, _) => text_of(&st),
            (_, true) => text_of(&all),
            _ => src,
        };
        if ends {
            drop_list();
        }
        match &taken {
            Some((_, u, _)) => self.tries.set(pr.scene.rev, Some(u.clone())),
            // more than one: somebody else changed the file too, and that is no edit of a version
            None if pr.scene.rev <= was + 1 => match pr.went_to {
                Some(to) => self.tries.edited(was, pr.scene.rev, &format!("undo {}", was.saturating_sub(to))),
                None => self.tries.edited(was, pr.scene.rev, &src),
            },
            None => {}
        }
        let (done_some, pictures) = (done.is_some(), self.images.len());
        let (mut text, touched) = match done {
            // a version that is the scene as it was: the one taken before it is undone
            None if taken.as_ref().is_some_and(|t| t.2 != was) => {
                (format!("ok rev {}: as before the sheet", pr.scene.rev), vec![])
            }
            None => (format!("unchanged @rev {}", pr.scene.rev), vec![]),
            Some(c) => {
                let mut t = format!("ok rev {}: {}{brought}", c.rev, c.summary);
                // the preset this edit switched to
                if pr.looks
                    && st.iter().any(|x| x.1.contains("look="))
                    && crate::look::preset_stmts(&st, &pr.scene, &pr.dir).1.is_some()
                {
                    t += "\n";
                    t += &crate::look::look_hint(&pr.scene);
                }
                // toon bands against the lights, when ramps, lights or mats changed
                if ["ramp", "light", "world", "mat "]
                    .iter()
                    .any(|k| c.summary.contains(k))
                    && pr.scene.materials.iter().any(|m| m.toon.is_some())
                {
                    t += &crate::look::toon_lines(&pr.scene);
                }
                // saturated emission / light tints the view turns pastel (agent test v5 motion)
                if ["light", "render", "mat "]
                    .iter()
                    .any(|k| c.summary.contains(k))
                {
                    t += &crate::look::glow_note(&pr.scene);
                }
                // stroke widths, when this edit touched line art
                if c.summary.contains("lineart") {
                    let scene = pr.scene.clone();
                    let f = scene.timeline.start;
                    let geo = pr.geo(&scene, f);
                    if let Some(cam) = pr.camera(&scene, &geo, f) {
                        t += &crate::look::lineart_lines(&scene, &geo, &cam);
                    }
                }
                for f in &c.findings {
                    t += "\n";
                    t += f;
                }
                // geo graphs this edit touched: what they made (or why not)
                let hosts: Vec<String> = pr
                    .scene
                    .objects
                    .iter()
                    .filter(|o| {
                        o.geo.is_some() && (c.touched.contains(&o.id) || c.summary.contains("geo"))
                    })
                    .map(|o| o.name.clone())
                    .collect();
                if !hosts.is_empty() {
                    let (_, st) = crate::geolower::lowered(&pr.scene, &pr.dir);
                    let st: Vec<kiln_geo::Stat> =
                        st.into_iter().filter(|x| hosts.contains(&x.obj)).collect();
                    t += &crate::geolower::untimed(&crate::geolower::stat_lines(&st));
                    t += &crate::geolower::grove_lines(&pr.scene, &hosts);
                }
                for n in &c.notes {
                    t += "\n";
                    t += n;
                }
                t += &crate::relief::lines(&pr.scene, &pr.dir, &c.changed);
                t += &pr.bodies_out();
                t += &pr.first_use(&kinds);
                t += &pr.solid();
                t += &crate::views::lines(&pr.scene, &pr.dir, &c.changed);
                // added parts: world bbox, so the next part can sit on this one
                if !c.parts.is_empty() {
                    let scene = pr.scene.clone();
                    let geo = pr.geo(&scene, scene.timeline.start);
                    let bbs: Vec<(&String, &kiln_oracle::Aabb)> = c
                        .parts
                        .iter()
                        .filter_map(|n| geo.insts.iter().find(|i| &i.name == n).map(|i| (n, &i.bb)))
                        .collect();
                    // a big batch: one line of top heights (P2 room: 30-60 bbox lines a batch
                    // repeated the agent's own numbers and stayed in context for every turn)
                    if bbs.len() > 6 {
                        let tops: Vec<String> = bbs
                            .iter()
                            .take(16)
                            .map(|(n, b)| format!("{n} {}", report::num(b.max[2] as f64, 3)))
                            .collect();
                        let more = bbs.len().saturating_sub(16);
                        t += &format!(
                            "\ntop z: {}{} (inspect what=bbox sel=.. for boxes)",
                            tops.join(", "),
                            if more > 0 {
                                format!(" +{more}")
                            } else {
                                String::new()
                            }
                        );
                    } else {
                        for (n, bb) in bbs {
                            t += &format!("\n{n} {}", report::bbox(bb));
                        }
                    }
                }
                (t, c.touched)
            }
        };
        text += &real;
        if let Some((say, ..)) = taken {
            text = format!("{say}{text}");
        }
        for l in crate::near::slips(&st, &there) {
            // a part of the same edit may have given it a shape
            let empty = |o: &kiln_ir::Object| matches!(o.kind, kiln_ir::ObjKind::Empty) && l.starts_with(&format!("! {} ", o.name));
            if l.contains(" is one more lamp;") || self.proj.as_ref().is_some_and(|p| p.scene.objects.iter().any(empty)) {
                text += &format!("\n{l}");
            }
        }
        if let Some(p) = &self.proj {
            let asks = |l: &crate::text::Stmt| ["_tex=", "hdri=", "disp=", "displace", "scene=", "target=", "pole="].iter().any(|k| l.1.contains(k));
            if st.iter().any(asks) {
                let made = crate::geolower::lowered(&p.scene, &p.dir).0;
                let things: Vec<(String, String)> = made.objects.iter().map(|o| (o.name.clone(), String::new())).collect();
                for l in crate::near::missing(&st, &p.dir, &things) {
                    text += &format!("\n{l}");
                }
            }
        }
        let mut read: Vec<String> = list.said.iter().map(|s| s.1.clone()).collect();
        read.retain(|w| self.heard.insert(w.clone()));
        if !read.is_empty() {
            text += &format!("\nread {}", read.join("; "));
        }
        text += &out;
        if let (Some(r), Some(pr)) = (waits, self.proj.as_mut()) {
            let real = &mut self.real;
            let mut goes = |st: &[crate::text::Stmt]| {
                if st.is_empty() {
                    return Some(kiln_lang::print(&pr.scene));
                }
                let ((l, _), _) = expand(real, pr, st.to_vec()).ok()?;
                // no trial scene: a mistake, or nothing would change
                let same = |pr: &mut Project| pr.mistakes(l.clone()).is_empty().then(|| kiln_lang::print(&pr.scene));
                let rev = pr.scene.rev;
                pr.tried(&l).map(|s| kiln_lang::print(&kiln_ir::Scene { rev, ..s })).or_else(|| same(pr))
            };
            // what is in already is done again by every way on: only when that changes nothing
            let now = goes(&[]);
            let how = if !r.alone.is_empty() && goes(&r.right) == now && goes(&r.alone).is_some() {
                ": `fix` alone puts in the rest, without the wrong lines".into()
            } else if !r.whole.is_empty() && goes(&r.right) == now && goes(&r.put) == now && goes(&r.whole).is_some() {
                format!(": with the rest `{}`", r.line)
            } else {
                String::new()
            };
            let n = r.wrong.iter().map(ToString::to_string).collect::<Vec<_>>().join(",");
            text += &format!("\nline {n} of the held list seems to be in this edit{how}");
        }
        if check {
            // the check frame: the middle of frames= when given, else the middle of the timeline
            // of an animated scene (f0 is often the before state: P2 motion titles at scale 0.01)
            let cf = self.check_frame(look_frames.as_deref());
            text += "\n";
            text += &self.fast_check_at(&touched, jpeg, cf);

            if let Some(pr) = self.proj.as_mut() {
                let sc = pr.scene.clone();
                let r = crate::review::build(pr, &sc, cf.unwrap_or(sc.timeline.start), false, &[]);
                text += &crate::review::text(None, &r);
            }
        }
        if look {
            text += "\n";
            text += &self.blender_check(look_frames);
        }
        if done_some {
            for n in crate::unseen::of(&st) {
                self.unseen.retain(|x| *x != n);
                self.unseen.push(n);
            }
        }
        if jpeg && self.images.len() > pictures || look {
            self.unseen.clear();
        }
        if let (true, Some(pr)) = (done_some && !self.unseen.is_empty(), self.proj.as_mut()) {
            let sc = pr.scene.clone();
            let (geo, f) = (pr.geo(&sc, sc.timeline.start), sc.timeline.start);
            let cam = pr.camera(&sc, &geo, f);
            // what was removed since needs no look
            let there = |n: &String| n.contains(' ') || matches!(n.as_str(), "world" | "bloom" | "comp") || sc.objects.iter().any(|o| &o.name == n);
            self.unseen.retain(there);
            if let Some(l) = crate::unseen::line(&self.unseen, &sc, &geo, cam.as_ref()) {
                text += &format!("\n{l}");
            }
        }
        Ok(text)
    }

    /// `try ...`: every version small on one numbered sheet, and what an edit with it would say.
    fn show_versions(&mut self, mut all: Vec<crate::tries::Version>, fr: Option<&str>) -> R {
        /// Lines a version may take in the reply.
        const LINES: usize = 3;
        let many = all.len() >= crate::tries::MANY;
        // the sheet is 960 wide
        let (cols, tile) = match all.len() {
            1 | 2 | 4 => (2, 478),
            _ if !many => (3, 318),
            n if n <= 16 => (4, 237),
            _ => (5, 188),
        };
        let f0 = self.check_frame(fr);
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        let (dir, base, text0) = (pr.dir.clone(), pr.scene.rev, pr.text().into());
        let f0 = f0.unwrap_or(pr.scene.timeline.start);
        let mut made = vec![];
        for v in &mut all {
            // `add look=clay`, `fix=2`: the version is the lines they stand for
            let (l, _) = crate::words::read(crate::text::statements(&v.lines), &pr.things());
            let st = self.real.expand(pr, l);
            made.push(st.map_err(|e| vec![e]).and_then(|(st, _)| {
                let l: Vec<String> = st.iter().map(|l| kiln_lang::code::unfold(&l.1)).collect();
                v.lines = l.join("\n");
                pr.trial(&v.lines)
            }));
        }
        if let Some(i) = made.iter().position(|r| r.is_err()).filter(|_| made.iter().all(|r| r.is_err())) {
            return made.swap_remove(i).map(|_| String::new());
        }
        let (mut tiles, mut text, mut shown, mut rows) = (vec![], String::new(), false, vec![]);
        for (i, (v, r)) in all.iter().zip(made).enumerate() {
            let n = i + 1;
            let name = if v.name.is_empty() { String::new() } else { format!(" {}", v.name) };
            let (mut img, line) = match r {
                Err(es) => (None, es.iter().take(LINES).map(|e| format!("{} {}", e.code, e.msg)).collect::<Vec<_>>().join("; ")),
                Ok((mut s, c)) => {
                    // the scene as it is, to compare with
                    let c = c.unwrap_or_else(|| crate::project::Committed { summary: "as it is now".into(), ..Default::default() });
                    // of many only what is wrong
                    let views = if many { String::new() } else { crate::views::lines(&s, &dir, &c.changed) };
                    let notes = c.notes.iter().filter(|_| !many);
                    let said = views.lines().filter(|l| !l.is_empty()).chain(c.findings.iter().chain(notes).map(String::as_str));
                    let mut line = [c.summary.as_str()].into_iter().chain(said.take(LINES)).collect::<Vec<_>>().join("\n   ");
                    if let Some(c) = crate::tries::through(&s, &c.changed, f0) {
                        s.look_through(&c);
                    }
                    drawn(&s, &dir);
                    // a revision of its own: the renderer keeps what it has of the others
                    s.rev = version_rev(base, n);
                    let h = (u64::from(tile) * u64::from(s.render.res[1]) / u64::from(s.render.res[0].max(1))).clamp(16, 1024) as u32;
                    let req = FrameReq::new(NativeMode::Fast, [tile, h + h % 2], 24, Default::default());
                    match native_inline(&mut self.render, &Arc::new(s), &dir, vec![f0], req, None) {
                        Ok(d) => (d.image, line),
                        Err(e) => {
                            line += &format!("\n   no picture: {}", e.msg);
                            (None, line)
                        }
                    }
                }
            };
            shown |= img.is_some();
            let mut t = img.take().unwrap_or_else(|| oracle::Image { w: tile, h: 180, rgba: [24, 24, 24, 255].repeat(tile as usize * 180) });
            crate::preview::number(&mut t, n);
            tiles.push(t);
            if many {
                rows.push((n, line));
            } else {
                text += &format!("\n{n}{name}: {line}");
            }
        }
        self.proj.iter().for_each(|p| drawn(&p.scene, &dir));
        if many {
            let names = all.iter().enumerate().filter(|v| !v.1.name.is_empty()).map(|(i, v)| format!("{} {}", i + 1, v.name));
            let names = names.collect::<Vec<_>>().join(", ");
            text = Some(names).filter(|n| !n.is_empty()).map_or(String::new(), |n| format!("\n{n}")) + &crate::tries::once(&rows);
        }
        let mut at = String::new();
        if shown {
            let sheet = crate::preview::grid(&tiles, tile, cols);
            let file = dir.join(".kiln").join(format!("try_r{base}.png"));
            if std::fs::create_dir_all(dir.join(".kiln")).is_ok() && std::fs::write(&file, crate::backend::png_bytes(&sheet)).is_ok() {
                at = format!(" sheet={}", files_txt(&dir, &[file]).trim_start_matches("-> "));
            }
            self.images.extend(crate::preview::sheet_image(&sheet).ok());
        }
        let (n, s) = (all.len(), if all.len() == 1 { "" } else { "s" });
        self.tries = crate::tries::Tries::new(all, base, text0);
        Ok(format!("{n} version{s}, fast previews of f{f0}; the scene is unchanged @rev {base}. `use N` takes one.{at}{text}"))
    }

    /// What `use .. out=..` asks for: every file, and what it shall be. Nothing is written yet.
    fn goals(&self, f: &crate::tries::Files, all: &[crate::tries::Version]) -> Result<Goals, Vec<ToolError>> {
        let pr = self.proj.as_ref().ok_or_else(no_project)?;
        let bad = |m: String| e1("E_TRY", m, "use all out=crate_*.glb game base tris=500");
        let end = Path::new(&f.out).extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let goal = match (end.as_str(), &f.words[..]) {
            ("glb", []) => Goal::Model,
            ("glb", words) => {
                let words: Vec<&String> = words.iter().filter(|w| *w != "game").collect();
                Goal::Game(Box::new(kiln_io::game::How::parse(&words).map_err(bad)?))
            }
            ("png", []) => Goal::Picture,
            ("png", words) => return Err(bad(format!("no word '{}' for a picture of a version", words[0]))),
            _ => return Err(bad(format!("out={}: a version is written as .glb or .png", f.out))),
        };
        let files: Vec<(usize, PathBuf)> = f.paths(all).map_err(bad)?.into_iter().map(|(n, p)| (n, pr.dir.join(p))).collect();
        // never over a file that the scene or one of the versions is made of
        let text = all.iter().fold(pr.text(), |t, v| t + "\n" + &v.lines);
        let words = text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '=' | ',')).chain(text.split('"'));
        let names = words.filter_map(|w| w.split('#').next()).filter(|w| w.contains('.') && !w.contains('\n'));
        let own: std::collections::HashSet<PathBuf> = names.filter_map(|w| pr.dir.join(w).canonicalize().ok()).collect();
        for (_, p) in &files {
            if p.canonicalize().is_ok_and(|p| own.contains(&p)) {
                return Err(e1("E_KEEP", format!("the scene is made of {}: nothing written", rel(&pr.dir, p)), "out= with another name"));
            }
            if matches!(goal, Goal::Picture) {
                crate::backend::may_write(p, false).map_err(|e| vec![e.into()])?;
            }
        }
        Ok(Goals { goal, out: f.out.clone(), files })
    }

    /// `use .. out=..`: versions as files, each as `use N` would make it. The scene stays as it is.
    fn write_versions(&mut self, g: Goals) -> R {
        let all = self.tries.all.clone();
        let f0 = self.check_frame(None);
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        let (dir, rev, keep) = (pr.dir.clone(), pr.scene.rev, pr.state());
        let used = self.tries.at(rev).cloned().flatten();
        // the scene itself, as it stands now
        let (own, versions): (Vec<_>, Vec<_>) = g.files.iter().partition(|f| f.0 == 0);
        let mut made: Vec<_> = own.iter().map(|f| (0, &f.1, Ok((pr.scene.clone(), None)))).collect();
        let on = match (self.tries.at(rev), self.tries.last()) {
            _ if versions.is_empty() => String::new(),
            (Some(Some(_)), _) => String::new(),
            (Some(None), _) if self.tries.is_base(&pr.text()) => String::new(),
            (None, Some(u)) => format!(", on top of version {} (something else than an edit changed the scene since)", u.n),
            _ => ", with what changed in the scene since the sheet".into(),
        };
        // each starts from the scene before the first `use`
        let back = used.as_ref().filter(|u| !versions.is_empty() && !crate::tries::same(&u.before, &pr.text()));
        let back = back.map_or(Ok(None), |u| pr.back_to(&u.before, String::new()));
        for (n, to) in versions.iter().filter(|_| back.is_ok()) {
            let v = &all[*n - 1].lines;
            let own = match &used {
                Some(u) if u.n != *n && !u.own.is_empty() => crate::tries::fitting(pr, &all[u.n - 1].lines, v, u.own.clone()).0,
                Some(u) => u.own.clone(),
                None => vec![],
            };
            made.push((*n, to, pr.trial(&crate::tries::joined(v, &own))));
        }
        pr.restore(keep);
        back?;
        let (mut assets, mut rows, mut kb, mut wrong) = (kiln_io::glb::Assets::new(&dir), vec![], vec![], vec![]);
        for (n, to, r) in made {
            let r = r.and_then(|(mut s, c)| {
                s.rev = version_rev(rev, n);
                drawn(&s, &dir);
                // a picture looks where the sheet looked
                let at = f0.unwrap_or(s.timeline.start);
                let c = c.filter(|_| matches!(g.goal, Goal::Picture));
                if let Some(cam) = c.and_then(|c| crate::tries::through(&s, &c.changed, at)) {
                    s.look_through(&cam);
                }
                self.write_version(&g.goal, s, &dir, to, f0, &mut assets).map_err(|e| vec![e])
            });
            match r {
                Ok((size, said)) => {
                    kb.push(size.div_ceil(1024));
                    rows.push((n, said));
                }
                Err(e) => {
                    rows.push((n, e.iter().take(3).map(|e| format!("{} {}", e.code, e.msg)).collect::<Vec<_>>().join("; ")));
                    wrong.push(e);
                }
            }
        }
        self.proj.iter().for_each(|p| drawn(&p.scene, &dir));
        if kb.is_empty() {
            return Err(wrong.swap_remove(0));
        }
        let size = match (kb.iter().min(), kb.iter().max()) {
            (Some(a), Some(b)) if a < b => format!("{a} to {b}"),
            (a, _) => a.copied().unwrap_or(0).to_string(),
        };
        // a file that does not bear the name of its version is named
        let named = |n: usize| g.out.replace('*', &crate::tries::called(&all, n));
        let others = g.files.iter().filter(|(n, p)| dir.join(named(*n)) != *p).map(|(n, p)| format!("; {n} is {}", rel(&dir, p)));
        let s = if kb.len() == 1 { "" } else { "s" };
        let head = format!("{} file{s} {}, {size} KB{}", kb.len(), g.out, others.collect::<String>());
        Ok(format!("{head}{on}; the scene is unchanged @rev {rev}{}", crate::tries::once(&rows)))
    }

    /// One version as a file: its bytes, and what is to be said about it.
    fn write_version(
        &mut self,
        goal: &Goal,
        s: Scene,
        dir: &Path,
        to: &Path,
        f0: Option<i32>,
        assets: &mut kiln_io::glb::Assets,
    ) -> Result<(usize, String), ToolError> {
        let bad = |e: kiln_io::Error| ToolError::new("E_EXPORT", e.to_string(), "");
        if let Some(d) = to.parent() {
            std::fs::create_dir_all(d).map_err(|e| ToolError::new("E_IO", format!("{}: {e}", d.display()), ""))?;
        }
        match goal {
            Goal::Game(how) => {
                let name = to.file_stem().map_or("scene".into(), |n| n.to_string_lossy());
                let g = kiln_io::game::export_with(&s, &name, how, assets, crate::light::tracer().as_deref_mut()).map_err(bad)?;
                crate::backend::write_file(to, &g.glb)?;
                // size and time stand in front of its first line; the list of its meshes and pictures is for a file alone
                let first = g.says[0].split_once(": ").map_or(&*g.says[0], |x| x.1);
                let more = g.says[1..].iter().filter(|l| !l.starts_with(' ') && !l.starts_with("pictures: ")).map(|l| format!("\n   {l}"));
                Ok((g.glb.len(), more.fold(first.to_string(), |t, l| t + &l)))
            }
            Goal::Model => {
                let r = kiln_io::export::export_glb(&s, assets, to).map_err(bad)?;
                let left = r.dropped.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
                let more = r.dropped.len().saturating_sub(3);
                let left = if more > 0 { format!("{left} +{more} more") } else { left };
                Ok((r.glb.len(), if left.is_empty() { left } else { format!("dropped: {left}") }))
            }
            Goal::Picture => {
                let res = resolution(&s, None)?;
                let ask = crate::route::Ask { mode: Some(NativeMode::Fast), spp: None, denoise: None, draft: false };
                let (req, f) = (crate::route::native(&s, &ask, res), f0.unwrap_or(s.timeline.start));
                let (s, to_) = (Arc::new(s), to.to_path_buf());
                native_job_or_inline(&mut self.render, &s, dir, vec![f], req, to_, false, None, false, vec![], None, None, None, None)?;
                let size = std::fs::metadata(to).map_or(0, |m| m.len() as usize);
                Ok((size, format!("fast, {}x{}", res[0], res[1])))
            }
        }
    }

    /// `use N`: the edit that makes the version, from the scene before the first `use`, with the edits made since then after it;
    /// a word on what happens; and what the edit leaves in use.
    fn take_version(&mut self, n: usize, rest: String) -> Result<(String, String, crate::tries::Used), Vec<ToolError>> {
        if self.tries.all.is_empty() {
            return Err(e1("E_TRY", "there are no versions to use yet", NO_TRIES));
        }
        let Some(v) = n.checked_sub(1).and_then(|i| self.tries.all.get(i)).cloned() else {
            return Err(e1("E_TRY", format!("no version {n}; the last sheet has 1 to {}", self.tries.all.len()), NO_TRIES));
        };
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        let name = if v.name.is_empty() { String::new() } else { format!(" ({})", v.name) };
        let text = pr.text();
        let (used, mut say) = match (self.tries.at(pr.scene.rev).cloned(), self.tries.last()) {
            (Some(Some(u)), _) if u.n == n => (Some(u), " again".to_string()),
            (Some(Some(u)), _) => {
                let s = format!(" instead of {}", u.n);
                (Some(u), s)
            }
            (Some(None), _) if self.tries.is_base(&text) => (None, String::new()),
            (None, Some(u)) => (None, format!(" on top of {} (something else than an edit changed the scene since)", u.n)),
            _ => (None, " (the scene changed since the sheet was made)".into()),
        };
        let (mut own, mut old) = (vec![], None);
        let mut before: Arc<str> = text.as_str().into();
        if let Some(u) = used {
            old = Some(u.n).filter(|o| *o != n);
            if !crate::tries::same(&u.before, &text) && pr.back_to(&u.before, "back to before the version".into())?.is_some() {
                pr.keep_snapshot();
                self.tries.set(pr.scene.rev, None);
            }
            (before, own) = (u.before, u.own);
        }
        if let Some(old) = old.and_then(|o| self.tries.all.get(o - 1)).filter(|_| !own.is_empty()) {
            let short = |l: &[String]| {
                let t = l.join("; ").split_whitespace().collect::<Vec<_>>().join(" ");
                if t.chars().count() > 160 { t.chars().take(160).chain("..".chars()).collect() } else { t }
            };
            let left;
            (own, left) = crate::tries::fitting(pr, &old.lines, &v.lines, own);
            if !own.is_empty() {
                say += &format!(", your later edits kept ({})", short(&own));
            }
            if !left.is_empty() {
                say += &format!(", left out as they do not fit it ({})", short(&left));
            }
        }
        own.extend(Some(rest).filter(|r| !r.is_empty()));
        let src = crate::tries::joined(&v.lines, &own);
        own.iter_mut().for_each(|e| *e = crate::tries::lasting(e));
        Ok((src, format!("version {n}{name}{say}: "), crate::tries::Used { n, before, own }))
    }

    /// `edit check=blender [frames=..]`: the edited scene rendered through the warm Blender at
    /// 50% (engine of the last blender render, else the scene's `render engine=`, EEVEE by
    /// default), one frame or a contact sheet, returned
    /// inline, so a look edit needs no separate render call. Falls back to the fast check.
    /// `\nsubject ...` (+ `!` warnings) for frame `f`, empty without a project or camera.
    fn subject_txt(&mut self, f: i32) -> String {
        let Some(pr) = self.proj.as_mut() else {
            return String::new();
        };
        let scene = pr.scene.clone();
        let geo = pr.geo(&scene, f);
        pr.camera(&scene, &geo, f)
            .and_then(|c| oracle::subject(&geo, &c))
            .map(|s| {
                format!(
                    "\n{}",
                    oracle::subject_lines(&s).lines().next().unwrap_or_default()
                )
            })
            .unwrap_or_default()
    }

    fn blender_check(&mut self, fr: Option<String>) -> String {
        if self.blender.is_err() {
            let cf = self.check_frame(fr.as_deref());
            return format!(
                "check=blender: no Blender here; {}",
                self.fast_check_at(&[], true, cf)
            );
        }
        let Some(pr) = self.proj.as_ref() else {
            return String::new();
        };
        let fr = fr.unwrap_or_else(|| pr.scene.timeline.start.to_string());
        let eng = match self.last_engine.unwrap_or(pr.scene.render.engine) {
            kiln_ir::Engine::Cycles => "cycles",
            _ => "eevee",
        };
        let a = serde_json::json!({
            "mode": "blender", "engine": eng, "frames": fr, "res": "50%", "inline": true,
            "wait": true, "out": format!("renders/check_r{}.png", pr.scene.rev),
        });
        let f0 = fr
            .split([',', '.'])
            .next()
            .and_then(|x| x.trim().parse::<i32>().ok())
            .unwrap_or(pr.scene.timeline.start);
        let subj = self.subject_txt(f0);
        match self.t_render(&a) {
            Ok(t) => format!("check {t}{subj}"),
            Err(es) => {
                let e: Vec<String> = es.iter().map(|e| format!("{} {}", e.code, e.msg)).collect();
                format!("check failed: {}", e.join("; "))
            }
        }
    }

    /// `inspect what=comp`: the graph, one line per node, with review items measured on a fast
    /// frame (with and without its bloom).
    fn comp_check(&mut self) -> R {
        let pr = self.proj.as_ref().ok_or_else(no_project)?;
        let scene = pr.scene.clone();
        let dir = pr.dir.clone();
        let mut m = None;
        if (scene.render.bloom.is_some() || !scene.render.comp.is_empty())
            && self.render_name != "none"
        {
            let (w, h) = thumb(&scene);
            let f0 = scene.timeline.start;
            let mut shot = |s: Scene| {
                let req = FrameReq::new(NativeMode::Fast, [w, h], 1, Default::default());
                native_inline(&mut self.render, &Arc::new(s), &dir, vec![f0], req, None)
                    .ok()
                    .and_then(|d| d.image)
                    .map(|i| oracle::exposure(&i, None))
            };
            if let Some(with) = shot(scene.clone()) {
                let without_bloom = crate::comp::without_bloom(&scene).and_then(&mut shot);
                m = Some(crate::comp::Measured {
                    with,
                    without_bloom,
                });
            }
        }
        Ok(crate::comp::inspect(&scene, m.as_ref()))
    }

    /// Frame of an `edit check=fast`: the middle of `frames` when given, else the middle of the
    /// timeline when the scene is animated, else `None` (the first frame).
    fn check_frame(&self, frames_arg: Option<&str>) -> Option<i32> {
        if let Some(f) = frames_arg.and_then(|f| frames(f).ok()) {
            return f.get(f.len() / 2).copied();
        }
        let sc = &self.proj.as_ref()?.scene;
        (!sc.clips.is_empty() && sc.timeline.end > sc.timeline.start)
            .then_some((sc.timeline.start + sc.timeline.end) / 2)
    }

    /// Fast frame (exposure) + framing/support lines of `ids` (all visible meshes when empty,
    /// at most 8) at `frame` (default the first).
    fn fast_check_at(&mut self, ids: &[Id], jpeg: bool, frame: Option<i32>) -> String {
        let Some(pr) = self.proj.as_mut() else {
            return String::new();
        };
        let scene = Arc::new(pr.scene.clone());
        let f0 = frame.unwrap_or(scene.timeline.start);
        let (w, h) = thumb(&scene);
        let png = pr
            .dir
            .join(".kiln")
            .join(format!("check_r{}.png", scene.rev));
        let dir = pr.dir.clone();
        let mut lines = vec![];
        let mut dark = false;
        let img = match native_inline(
            &mut self.render,
            &scene,
            &dir,
            vec![f0],
            FrameReq::new(NativeMode::Fast, [w, h], 1, Default::default()),
            Some(png),
        ) {
            Ok(d) => {
                let e = d.image.as_ref().map(|i| oracle::exposure(i, None));
                self.real.seen = e.map(|e| (scene.rev, e));
                let mut l = format!(
                    "fast f{f0} {w}x{h} {} ({}) {}ms {} {}",
                    d.engine,
                    d.backend,
                    report::num(d.ms, 0),
                    e.map(|e| report::exposure(&e)).unwrap_or_default(),
                    files_txt(&dir, &d.files).replacen("-> ", "png=", 1)
                );
                if let (true, Some(i)) = (jpeg, &d.image) {
                    if let Ok(j) = crate::preview::jpeg(i) {
                        l += &format!(" +jpeg {}KB", j.len().div_ceil(1024));
                        self.images.push(j);
                    }
                }
                lines.push(l);
                if let Some(w) = e.as_ref().and_then(oracle::frame_warning) {
                    dark = w.contains("dark") || w.contains("black");
                    lines.push(format!("! {w}"));
                }
                d.image
            }
            Err(e) => {
                lines.push(format!("fast f{f0}: {}", ToolError::from(e)));
                None
            }
        };
        let geo = pr.geo(&scene, f0);
        let cam = pr.camera(&scene, &geo, f0);
        // a dark frame: where each light lands and what shades it (P2 room r1 hid walls one by
        // one for 10 calls to find the closed ceiling shading its sun; this line had the answer)
        if let (true, Some(c)) = (dark, &cam) {
            let lights = scene
                .objects
                .iter()
                .filter(|o| matches!(o.kind, ObjKind::Light(_)) && o.visible);
            for o in lights.take(4) {
                if let Some(r) = oracle::lands(&scene, &geo, c, o.id, 32) {
                    let t = oracle::lands_text(&r, &|i| geo.insts[i].name.clone());
                    lines.push(format!("light {} {t}", o.name));
                }
            }
        }
        // framing `!` lines: no agent acted on them in 8 v7 runs; inspect what=frame keeps them
        if let Some(sj) = cam.as_ref().and_then(|c| oracle::subject(&geo, c)) {
            let t = oracle::subject_lines(&sj);
            lines.push(t.lines().next().unwrap_or_default().to_string());
        }
        let list: Vec<usize> = if ids.is_empty() {
            (0..geo.insts.len()).filter(|i| !geo.insts[*i].unseen).collect()
        } else {
            ids.iter().filter_map(|id| geo.inst(*id)).collect()
        };
        for &i in list.iter().take(8) {
            let mut l = geo.insts[i].name.clone();
            if let Some(c) = &cam {
                let f = oracle::framing(&geo, c, i);
                l += " ";
                l += &report::framing(&geo, &f);
                if let (Some(img), false) = (&img, f.samples.is_empty()) {
                    let e = oracle::exposure(img, Some(&f.samples));
                    l += &format!(
                        " luma={} clip={}%",
                        report::num(e.mean, 2),
                        report::num(e.clip, 1)
                    );
                }
            }
            l += " ";
            l += &crate::view::stands(&scene, &geo, i, oracle::support(&geo, i));
            lines.push(l);
        }
        if list.len() > 8 {
            lines.push(format!(
                "+{} more objects (inspect for all)",
                list.len() - 8
            ));
        }
        lines.join("\n")
    }

    fn t_inspect(&mut self, a: &Value) -> R {
        let m = args(a, &["sel", "what", "frame", "frames", "image", "cursor"])?;
        let poses = match s(m, "frames")? {
            Some(f) => Some(frames(&f).map_err(|e| vec![e])?),
            None => None,
        };
        let what = s(m, "what")?.unwrap_or_else(|| {
            if poses.is_some() {
                "anim"
            } else {
                "bbox,contacts,frame"
            }
            .into()
        });
        let mut want = [false; 6]; // bbox contacts frame exposure anim color
        let mut lights = false;
        // reads with their own reply (mat, tex, keys, rot, joints, mesh, lineart, ...)
        let mut early: Vec<String> = vec![];
        for w in what
            .split([',', ' '])
            .map(str::trim)
            .filter(|w| !w.is_empty())
        {
            match w {
                "bbox" | "size" => want[0] = true,
                "contacts" | "contact" | "support" => want[1] = true,
                "frame" | "framing" | "occlusion" | "subject" => want[2] = true,
                "exposure" => want[3] = true,
                "anim" | "animation" | "motion" => want[4] = true,
                "color" | "colour" | "colors" => want[5] = true,
                // all = the cheap checks; color renders a frame in the final renderer
                "all" => want[..5].fill(true),
                "help" => return Ok(help(s(m, "sel")?.as_deref())),
                // the video edit: strips per channel, sounds, mix peak, items with fixes
                "seq" | "edit" | "video" | "strips" | "strip" | "sound" | "sounds" | "timeline" => {
                    let pr = self.proj.as_mut().ok_or_else(no_project)?;
                    if pr.seq.strips.is_empty() && pr.seq.sounds.is_empty() {
                        return Ok(format!("no video edit yet.\n{}", crate::seqcheck::SEQ_HELP));
                    }
                    let items = pr.seq_items(false);
                    #[cfg(feature = "render")]
                    let (items, audio) = {
                        let mut items = items;
                        let a = if pr.seq.sounds.is_empty() || items.iter().any(|i| i.hard) {
                            None
                        } else {
                            match pr.audio.analyse(&pr.scene, &pr.seq, &pr.dir) {
                                Ok(a) => {
                                    items.extend(crate::seqcheck::audio_items(
                                        &pr.seq,
                                        crate::seqcheck::fps(&pr.scene, &pr.seq),
                                        &a,
                                    ));
                                    Some(a)
                                }
                                Err(i) => {
                                    items.push(i);
                                    None
                                }
                            }
                        };
                        (items, a)
                    };
                    #[cfg(not(feature = "render"))]
                    let audio = None;
                    let mut items = items;
                    crate::seqcheck::merge_fixes(&mut items);
                    return Ok(out::clip(
                        &crate::seqcheck::summary(&pr.scene, &pr.seq, &pr.dir, &items, audio.as_ref()),
                        CAP,
                    ));
                }
                // the sun line says `inspect what=light`; v7 product r1/r2 got E_ARG for it
                "light" | "lights" | "lamp" | "lamps" => lights = true,
                // toon r1/r2 read Blender node trees with bpy (5 runs) for this
                "mat" | "mats" | "material" | "materials" | "shader" => {
                    let pr = self.proj.as_ref().ok_or_else(no_project)?;
                    let q = s(m, "sel")?;
                    early.push(crate::look::mat_info(&pr.scene, q.as_deref()));
                }
                // v8 motion read and redrew card images with numpy (4 runs)
                "tex" | "texture" | "textures" | "image" | "images" => {
                    let pr = self.proj.as_ref().ok_or_else(no_project)?;
                    let q = s(m, "sel")?;
                    early.push(crate::texinfo::info(&pr.scene, &pr.dir, q.as_deref()));
                }
                "pano" | "360" => {
                    let pr = self.proj.as_ref().ok_or_else(no_project)?;
                    match crate::place::told(&pr.scene, &pr.dir) {
                        Some(t) => early.push(std::iter::once(t).chain(crate::place::wrong(&pr.scene, &pr.dir)).collect::<Vec<_>>().join("\n")),
                        None => early.push(help(Some("pano"))),
                    }
                }
                "render" | "settings" | "view" | "samples" => {
                    let pr = self.proj.as_ref().ok_or_else(no_project)?;
                    early.push(format!(
                        "{}\nfinal in one call: render mode=pt frames={}..{} out=out.mp4 stills=<hero frame> (the video plus that frame as a {}-sample PNG in frames/)",
                        crate::look::render_info(&pr.scene),
                        pr.scene.timeline.start,
                        pr.scene.timeline.end,
                        crate::jobs::STILL_SPP
                    ));
                }
                "assets" | "asset" | "polyhaven" | "library" => {
                    let q = s(m, "sel")?.unwrap_or_default();
                    // one's own things first; `sel=lib` asks for these only
                    let own = crate::library::search(&q);
                    if q.split(|c: char| !c.is_alphanumeric()).any(|w| w == "lib") {
                        let none = "nothing in your library fits; inspect what=help sel=lib says how things get there";
                        early.push(if own.is_empty() { none.into() } else { out::clip(&own, CAP) });
                    } else {
                        let blank = q.trim().is_empty();
                        let own = if own.is_empty() || blank { String::new() } else { own + "\n" };
                        match crate::presets::list(&q) {
                            // the word for all of them needs no catalog; snow and leaves are textures and models too
                            Some(l) if crate::presets::all(&q) => early.push(format!("{own}{l}")),
                            Some(l) => early.push(out::clip(
                                &format!("{own}{l}\n{}", self.assets.search(&q)),
                                CAP,
                            )),
                            None => early.push(out::clip(
                                &format!("{own}{}", self.assets.search(&q)),
                                CAP,
                            )),
                        }
                        if blank {
                            early.push("particle effects (rain, snow, sparks, ..): sel=particles".into());
                        }
                    }
                }
                "realism" | "real" | "fake" => {
                    let f = int(m, "frame")?.map(|f| f as i32);
                    let pr = self.proj.as_mut().ok_or_else(no_project)?;
                    early.push(self.real.inspect(pr, f));
                }
                "ref" | "refs" | "reference" => {
                    let q = s(m, "sel")?.unwrap_or_default();
                    // its picture is the sheet of the real film, not one of the scene
                    let image = boolean(m, "image")?;
                    let t = self.reference(&q, image)?;
                    if image {
                        return Ok(t);
                    }
                    early.push(t);
                }
                "looks" | "look" if s(m, "sel")?.is_some_and(|q| crate::likeness::is_file(&q)) => {
                    let q = s(m, "sel")?.unwrap_or_default();
                    let words: Vec<String> = crate::text::tokens(&q).into_iter().map(|t| t.text).collect();
                    let pr = self.proj.as_ref().ok_or_else(no_project)?;
                    let t = crate::likeness::Ask::parse(&words).and_then(|a| {
                        let t = crate::likeness::run(&a, &pr.dir, Some(&pr.scene))?;
                        Ok(a.more(false).into_iter().fold(t, |t, m| format!("{t}\n{m}")))
                    });
                    early.push(t.map_err(|e| e1("E_LOOK", e, "sel=\"real.jpg vs=renders/mine.png\", a film: at=<second>"))?);
                }
                "looks" | "look" | "style" | "styles" => {
                    early.push(crate::realism::looks_text(&s(m, "sel")?.unwrap_or_default()))
                }
                "parts" | "part" | "catalog" => {
                    let q = s(m, "sel")?.unwrap_or_default();
                    early.push(out::clip(&crate::parts::lookup(&q), CAP));
                }
                // v8: 11 of 13 bpy `run` calls were reads inspect had no answer for (crate::probe)
                "keys" | "key" | "keyframes" | "clips" | "clip" | "actions" | "action" | "fcurves" => {
                    early.push(self.read("keys", m, poses.as_deref())?)
                }
                "rot" | "rotation" | "rotations" | "quat" | "quaternion" | "rotation_mode" => {
                    early.push(self.read("rot", m, poses.as_deref())?)
                }
                "joints" | "joint" | "bones" | "bone" | "pose" | "rig" | "skin" | "armature" => {
                    early.push(self.read("joints", m, poses.as_deref())?)
                }
                "mesh" | "meshes" | "verts" | "vertices" | "faces" | "geometry" => {
                    early.push(self.read("mesh", m, None)?)
                }
                "planes" | "extents" => early.push(self.read("planes", m, None)?),
                "comp" | "compositor" | "glare" | "bloom" | "post" => early.push(self.comp_check()?),
                "lineart" | "line_art" | "lines" | "outline" | "outlines" | "ink" | "modifiers"
                | "modifier" | "mods" => early.push(self.read("lineart", m, None)?),
                "tune" | "tuning" => {
                    let pr = self.proj.as_ref().ok_or_else(no_project)?;
                    let edit = !pr.seq.strips.is_empty() || !pr.seq.sounds.is_empty();
                    early.push(if edit { seqrender::seq_told(pr)? } else { crate::tune::told(&pr.scene, &pr.dir, &pr.path, None) });
                }
                // a word the help lists: what it says
                x if !help(Some(x)).starts_with("no help topic") => early.push(help(Some(x))),
                x => return Err(e1(
                    "E_ARG",
                    format!("unknown check '{x}'"),
                    "what: bbox, contacts, frame, exposure, anim, color, light, mat, tex, render, keys, rot, joints, mesh, planes, lineart, seq (the video edit), comp, realism, looks, ref (a real film to follow), tune (of a film), all, parts, help",
                )),
            }
        }
        let early = early.join("\n");
        if !early.is_empty() && !want.iter().any(|x| *x) && !lights && !boolean(m, "image")? {
            return Ok(out::clip(&early, SCENE_CAP));
        }
        let image = boolean(m, "image")?;
        let cursor = int(m, "cursor")?.unwrap_or(0).max(0) as usize;
        let sel = s(m, "sel")?;
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        // geo lines evaluated: their instances are objects `<host>.<k>` tagged `geo`
        let scene = Arc::new(crate::geolower::lowered(&pr.scene, &pr.dir).0.into_owned());
        let frame = int(m, "frame")?
            .map(|f| f as i32)
            .or(poses.as_ref().and_then(|p| p.first().copied()))
            .unwrap_or(scene.timeline.start);
        let mut geo = pr.geo(&scene, frame);
        let mut cam = pr.camera(&scene, &geo, frame);
        let anim = pr.anim(&scene);
        let dir = pr.dir.clone();
        // particle systems have no mesh of their own
        let systems = scene.objects.iter().filter_map(|o| {
            let p = o.phys.as_ref()?;
            p.particles.as_ref().map(|_| o.id)
        });
        let ids: Vec<Id> = match &sel {
            Some(sel) => kiln_ir::select(&scene, sel)
                .map_err(|i| e1("E_SEL", i.msg, i.hint))?
                .into_iter()
                .filter(|id| scene.object(*id).is_some())
                .collect(),
            // evaluated poses: cameras too
            None if poses.is_some() => scene
                .objects
                .iter()
                .filter(|o| matches!(o.kind, ObjKind::Camera(_)))
                .map(|o| o.id)
                .chain(geo.insts.iter().map(|i| i.id))
                .chain(systems)
                .collect(),
            None if lights && !want.iter().any(|x| *x) => scene
                .objects
                .iter()
                .filter(|o| matches!(o.kind, ObjKind::Light(_)))
                .map(|o| o.id)
                .collect(),
            // generated instances only when `sel` names them (`sel=Trees.*`)
            None => geo
                .insts
                .iter()
                .map(|i| i.id)
                .filter(|id| {
                    scene
                        .object(*id)
                        .is_none_or(|o| !o.tags.iter().any(|t| t == "geo"))
                })
                .collect(),
        };
        // lamps, measured at the other things named, else at what the camera shows
        let lamp = |id: &Id| scene.object(*id).is_some_and(|o| matches!(o.kind, ObjKind::Light(_)));
        let (mut lamps, things): (Vec<Id>, Vec<Id>) = ids.iter().partition(|id| lamp(id));
        if lights && lamps.is_empty() && !things.is_empty() {
            lamps = scene.objects.iter().map(|o| o.id).filter(lamp).collect();
        }
        let ids = match (lights, want.iter().any(|x| *x)) {
            (true, false) => lamps.clone(),
            // asked for more than the lamps: the things keep their own lines
            (true, true) => things.iter().chain(&lamps).copied().collect(),
            _ => ids,
        };
        // `frame=` too: a simulated thing is not where the file has it
        let later = int(m, "frame")?.is_some() && !crate::baked::reached(&scene).is_empty();
        let frames_at: Vec<i32> = match &poses {
            Some(p) => p.clone(),
            None if later => vec![frame],
            None => vec![],
        };
        // simulated scenes: where the bake put things at these frames
        let mut sim_lines = std::collections::HashMap::new();
        // support and framing at every asked frame
        let mut views: Vec<View> = vec![];
        let see = !frames_at.is_empty() && (want[..4].iter().any(|x| *x) || lights);
        let mut sim_note = String::new();
        // asked for, and only a simulation that is not there could say where
        let mut unknown = std::collections::HashSet::new();
        let mut bake = None;
        if !frames_at.is_empty() {
            let moved = crate::baked::reached(&scene);
            let asked = ids.iter().any(|i| moved.contains(i));
            if !moved.is_empty() && (see || asked) {
                match pr.baked(&scene, self.sim_wait) {
                    Ok(b) => bake = Some(b),
                    Err(e) if !ids.is_empty() && ids.iter().all(|i| moved.contains(i)) => {
                        return Err(vec![e])
                    }
                    Err(e) => {
                        let (what, why) = match see {
                            true => ("; simulated things count here as they stand before it", e),
                            false => ("", e),
                        };
                        sim_note = format!("\nnot simulated: {}; {}{what}", why.msg, why.hint);
                        unknown = moved;
                    }
                }
            }
        }
        let pose_at: Vec<(i32, std::collections::HashMap<Id, kiln_ir::math::Mat4>)> =
            if let Some((b, new)) = bake {
                if new && b.secs > 1.0 {
                    sim_note = format!(
                        "\nsimulated in {} s; kept until something it depends on changes",
                        report::num(b.secs, 1)
                    );
                }
                for id in &ids {
                    if let Some(l) = scene.object(*id).and_then(|o| b.line(o, &frames_at)) {
                        sim_lines.insert(*id, l);
                    }
                }
                if see {
                    views = frames_at.iter().map(|f| b.view(*f)).collect();
                }
                frames_at.iter().map(|f| (*f, b.pose(*f))).collect()
            } else {
                if see {
                    let view = |f: &i32| {
                        let geo = pr.geo(&scene, *f);
                        let cam = pr.camera(&scene, &geo, *f);
                        View {
                            frame: *f,
                            geo,
                            cam,
                        }
                    };
                    views = frames_at.iter().map(view).collect();
                }
                frames_at
                    .iter()
                    .map(|f| (*f, anim.pose(&scene, *f as f32)))
                    .collect()
            };
        // the head and all single values: the first asked frame, after its simulation
        if let Some(v) = views.iter().find(|v| v.frame == frame) {
            geo = v.geo.clone();
            cam = v.cam.clone();
        }
        let meter = (!lamps.is_empty())
            .then(|| {
                let named = if lights && sel.is_some() { crate::meter::Target::new(&scene, &geo, &things) } else { None };
                let t = named.or_else(|| crate::meter::shown(&scene, &geo, cam.as_ref().map(|c| c.id), &mut pr.cache_mut().assets))?;
                let v = crate::meter::read(&crate::pattern::Now { low: &scene, anim: &anim, geo: &geo, cam: cam.as_ref() }, &t);
                Some((t, v))
            })
            .flatten();
        let mut head = format!(
            "@rev {} f{frame} {}",
            scene.rev,
            cam.as_ref()
                .map(report::camera)
                .unwrap_or_else(|| "no camera".into())
        );
        // what=anim: the motion review (ranges against natural ones, amp lines), after the head
        let mot = if want[4] {
            let dir = pr.dir.clone();
            crate::review::clip_lines(&scene, &anim, Some(&geo), &[])
                + &crate::swing::hidden_lines(&scene, &anim, pr.cache_mut(), &dir, &[])
        } else {
            String::new()
        };
        if let Some(c) = &cam {
            let r = kiln_oracle::geo::xdir(&c.m, [1.0, 0.0, 0.0]);
            let f = kiln_oracle::geo::xdir(&c.m, [0.0, 0.0, -1.0]);
            let n = |v: [f32; 3]| {
                let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-9);
                [v[0] / l, v[1] / l, v[2] / l]
            };
            let (r, f) = (n(r), n(f));
            head += &format!(
                " right={},{},{} fwd={},{},{}",
                report::num(r[0] as f64, 2),
                report::num(r[1] as f64, 2),
                report::num(r[2] as f64, 2),
                report::num(f[0] as f64, 2),
                report::num(f[1] as f64, 2),
                report::num(f[2] as f64, 2)
            );
            head += &std::mem::take(&mut sim_note);
            if want[2] {
                // `sel=` names the subject; else the in-frame objects minus the set
                let sj = match &sel {
                    _ if views.len() > 1 => {
                        let own = sel.is_some().then_some(&ids[..]);
                        head += &pr.over_time(&scene, &views, own);
                        None
                    }
                    Some(_) => {
                        let ix: Vec<usize> = ids.iter().filter_map(|id| geo.inst(*id)).collect();
                        oracle::subject_of(&geo, c, &ix)
                    }
                    None => oracle::subject(&geo, c),
                };
                if let Some(sj) = sj {
                    head += "\n";
                    head += &oracle::subject_lines(&sj);
                }
                if sel.is_none() {
                    for o in scene
                        .objects
                        .iter()
                        .filter(|o| matches!(o.kind, ObjKind::Light(_)))
                        .take(4)
                    {
                        if let Some(r) = oracle::lands(&scene, &geo, c, o.id, 48) {
                            let t = oracle::lands_text(&r, &|i| geo.insts[i].name.clone());
                            head += &format!("\nlight {} {t}", crate::text::quote(&o.name));
                        }
                    }
                }
            }
        }
        head += &sim_note;
        let mut img = None;
        if want[3] || image {
            let (w, h) = thumb(&scene);
            let png = image.then(|| {
                dir.join(".kiln")
                    .join(format!("inspect_r{}_f{frame}.png", scene.rev))
            });
            match native_inline(
                &mut self.render,
                &scene,
                &dir,
                vec![frame],
                FrameReq::new(NativeMode::Fast, [w, h], 1, Default::default()),
                png,
            ) {
                Ok(d) => {
                    head += &format!("\nfast {w}x{h} {} ({})", d.engine, d.backend);
                    if let (true, Some(i)) = (want[3], &d.image) {
                        head += " ";
                        head += &report::exposure(&oracle::exposure(i, None));
                    }
                    if image {
                        head += " ";
                        head += &files_txt(&dir, &d.files).replacen("-> ", "png=", 1);
                        if let Some(j) = d.image.as_ref().and_then(|i| crate::preview::jpeg(i).ok())
                        {
                            head += &format!(" +jpeg {}KB", j.len().div_ceil(1024));
                            self.images.push(j);
                        }
                    }
                    img = d.image;
                }
                Err(e) => head += &format!("\nfast: {}", ToolError::from(e)),
            }
        }
        let mut col_img = None;
        if want[5] {
            match color_image(
                &mut self.render,
                &mut self.bridge,
                self.blender.is_ok(),
                self.render_name != "none",
                &scene,
                &dir,
                frame,
            ) {
                Ok((i, label)) => {
                    head += &format!("\ncolor: {label}");
                    col_img = Some(i);
                }
                Err(e) => head += &format!("\ncolor: {}", ToolError::from(e)),
            }
        }
        let mut lines = vec![];
        // the open count and fix block go last, so the block ends the reply
        let mot = self.digest.apply(&mot, &mut |e| pr.dry_edit(e));
        let (mot, tail) = match mot.find("\nopen: ") {
            Some(i) => (mot[..i].to_string(), mot[i..].to_string()),
            None => (mot, String::new()),
        };
        head += &mot;
        let mut used = head.len();
        let mut i = cursor.min(ids.len());
        while i < ids.len() {
            let id = ids[i];
            let Some(o) = scene.object(id) else {
                i += 1;
                continue;
            };
            if unknown.contains(&id) {
                lines.push(format!("{} not simulated", crate::text::quote(&o.name)));
                i += 1;
                continue;
            }
            // a sea has no mesh, and no place but its level
            if let Some(w) = o.phys.as_ref().and_then(|p| p.water.as_ref()) {
                let on: Vec<&str> = w.floats.iter().filter_map(|f| scene.object(f.obj)).map(|o| o.name.as_str()).collect();
                let on = if on.is_empty() { String::new() } else { format!(", carries {}", on.join(", ")) };
                lines.push(format!("{} a sea to the horizon, level={}{on}", crate::text::quote(&o.name), report::num(f64::from(w.level), 2)));
                i += 1;
                continue;
            }
            let inst = geo.inst(id);
            let mut parts: Vec<String> = vec![];
            let wpos = geo
                .world
                .get(&id)
                .map(|m| [m[0][3] as f32, m[1][3] as f32, m[2][3] as f32]);
            if want[0] {
                let one = match inst {
                    Some(k) => report::bbox(&geo.insts[k].bb),
                    None => format!("pos={}", wpos.map(report::v3).unwrap_or_default()),
                };
                let at = |v: &View| (v.frame, v.geo.inst(id).map_or(one.clone(), |k| report::bbox(&v.geo.insts[k].bb)));
                let each: Vec<_> = views.iter().map(at).collect();
                parts.push(if each.len() > 1 { crate::view::over_time(&each) } else { one });
            }
            if want[1] {
                if let Some(k) = inst.filter(|k| sel.is_some() || !geo.insts[*k].unseen) {
                    let s = oracle::support(&geo, k);
                    let sunk_in = match &s {
                        oracle::Support::Sunk(j, _) => Some(*j),
                        _ => None,
                    };
                    let mut hits = oracle::intersections(&geo, k);
                    hits.retain(|(j, _)| Some(*j) != sunk_in);
                    let mut c = crate::view::stands(&scene, &geo, k, s);
                    let h = report::hits(&geo, &hits);
                    if !h.is_empty() {
                        c += " ";
                        c += &h;
                    }
                    // frames=: support at each (v7 character: 6 bpy runs measured the lowest
                    // vertex per frame after a hip-bob change)
                    if !views.is_empty() {
                        let each: Vec<(i32, String)> = views
                            .iter()
                            .map(|v| {
                                let g = &v.geo;
                                let t = g
                                    .inst(id)
                                    .map(|k| crate::view::stands(&scene, g, k, oracle::support(g, k)));
                                (v.frame, t.unwrap_or_default())
                            })
                            .collect();
                        // the same at every frame: the one value, with what it hits
                        if each.iter().any(|x| x.1 != each[0].1) {
                            c = crate::view::over_time(&each);
                        }
                    }
                    // what is there to stand on needs nothing below
                    if c == "nothing below" && crate::view::ground(o, &geo, k) {
                        c.clear();
                    }
                    parts.push(c);
                }
            }
            if want[2] || want[3] || want[5] {
                match (&cam, inst) {
                    (Some(c), Some(k)) => {
                        let f = oracle::framing(&geo, c, k);
                        if let Some(ci) = &col_img {
                            parts.push(crate::look::color_part(
                                crate::look::base_color(&scene, id),
                                crate::look::mean_rgb(ci, &f.samples),
                            ));
                        }
                        let mut t = if want[2] && views.len() > 1 {
                            parts.push(crate::view::framing(&views, id));
                            String::new()
                        } else if want[2] {
                            report::framing(&geo, &f)
                        } else {
                            String::new()
                        };
                        if let (true, Some(im)) = (want[3], &img) {
                            if f.samples.is_empty() {
                                if !want[2] {
                                    t = "not visible".into();
                                }
                            } else {
                                let e = oracle::exposure(im, Some(&f.samples));
                                t += &format!(
                                    " luma={} clip={}% crush={}%",
                                    report::num(e.mean, 2),
                                    report::num(e.clip, 1),
                                    report::num(e.crush, 1)
                                );
                            }
                        }
                        let t = t.trim();
                        if !t.is_empty() {
                            parts.push(t.to_string());
                        }
                    }
                    (Some(c), None) if want[2] && !matches!(o.kind, ObjKind::Camera(_)) => parts
                        .push(match views.len() {
                            0 | 1 => crate::view::point(c, wpos),
                            _ => crate::view::framing(&views, id),
                        }),
                    _ => {}
                }
            }
            if want[4] {
                let sim = sim_lines.remove(&id);
                let whole = o
                    .phys
                    .as_ref()
                    .is_some_and(|p| p.bends() || p.particles.is_some());
                match if poses.is_some() { pose_at.as_slice() } else { &[] } {
                    [] if crate::baked::simulated(o) => {
                        parts.push("simulated: frames=0,30,59 reads where it is".into())
                    }
                    _ if whole && sim.is_some() => {}
                    [] => parts.push(report::motion(&oracle::motion(&scene, &anim, id))),
                    ps => {
                        let each: Vec<String> = ps
                            .iter()
                            .map(|(_, p)| p.get(&id).map(crate::look::pose).unwrap_or_default())
                            .collect();
                        if each.iter().all(|x| *x == each[0]) {
                            parts.push(format!("static {}", each[0]));
                        } else {
                            parts.push(
                                ps.iter()
                                    .zip(crate::look::pose_deltas(&each))
                                    .map(|((f, _), x)| format!("f{f} {x}"))
                                    .collect::<Vec<_>>()
                                    .join(" | "),
                            );
                        }
                    }
                }
                parts.extend(sim);
            }
            // lights: where they point (agent test v3 product: 8 calls of bpy probing for this)
            if let (ObjKind::Light(l), Some(m)) = (&o.kind, geo.world.get(&id)) {
                if l.kind != kiln_ir::LightKind::Point {
                    let d = [-m[0][2] as f32, -m[1][2] as f32, -m[2][2] as f32];
                    let mut t = report::aim(d);
                    if l.kind == kiln_ir::LightKind::Sun {
                        t += &format!(" | {}", crate::sun::stands(d));
                    }
                    if let (false, Some(p)) = (l.kind == kiln_ir::LightKind::Sun, wpos) {
                        let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-9);
                        let d = [d[0] / n, d[1] / n, d[2] / n];
                        t += &match geo.ray(p, d, 1e4, oracle::RayOpts::SEEN) {
                            Some((k, dist)) => {
                                format!(
                                    " -> {} {}m",
                                    geo.insts[k].name,
                                    report::num(dist as f64, 2)
                                )
                            }
                            None => " -> nothing".into(),
                        };
                    }
                    parts.push(t);
                }
                // where it lands in view (agent test v4 product: bpy ray casts toward the sun)
                if let Some(r) = cam
                    .as_ref()
                    .and_then(|c| oracle::lands(&scene, &geo, c, id, 48))
                {
                    parts.push(oracle::lands_text(&r, &|i| geo.insts[i].name.clone()));
                    parts.extend(crate::sun::clouded(&scene, &geo, id, &r).filter(|_| l.kind == kiln_ir::LightKind::Sun));
                }
                // power, and what it gives the thing against the main lamp
                let real = kiln_io::daylight::shines(&scene, l, m);
                let c: Vec<String> = real.as_ref().unwrap_or(l).rgb().iter().map(|x| report::num(f64::from(*x), 2)).collect();
                let of = real.as_ref().map_or(String::new(), |r| format!(" sky=true, gives {} W/m2", report::num(kiln_io::sun_w_m2(r.power), 2)));
                parts.push(format!("{}{of} color={}", crate::look::power_kv(&scene, &o.name, l.power), c.join(",")));
                if let Some((t, v)) = &meter {
                    if let Some(i) = v.iter().position(|r| r.id == id) {
                        parts.push(crate::meter::line(&geo, t, v, i));
                    }
                }
            }
            let kind = match &o.kind {
                ObjKind::Light(_) => " (light)",
                ObjKind::Camera(_) => " (cam)",
                ObjKind::Empty => " (empty)",
                ObjKind::Mesh(_) if inst.is_none() => " (hidden)",
                _ => "",
            };
            let line = format!(
                "{}{kind} {}",
                crate::text::quote(&o.name),
                parts
                    .into_iter()
                    .filter(|p| !p.is_empty())
                    .collect::<Vec<_>>()
                    .join(" | ")
            )
            .trim_end()
            .to_string();
            // per-frame poses are the one table agents read whole: a scene-sized page
            let cap = if poses.is_none() { CAP } else { SCENE_CAP };
            if !lines.is_empty() && used + line.len() + 1 > cap {
                break;
            }
            used += line.len() + 1;
            lines.push(line);
            i += 1;
        }
        if ids.is_empty() {
            // `code` and `geo` lines are things by now: `scene` is what they made
            let things = |o: &kiln_ir::Object| !matches!(o.kind, ObjKind::Camera(_) | ObjKind::Light(_));
            lines.push(if scene.objects.iter().any(things) {
                "no objects selected".into()
            } else {
                "the scene has nothing to show yet: add part=sphere name=Ball at=0,0,0.5, or a mesh line and an obj line".into()
            });
        }
        if i < ids.len() {
            lines.push(format!("more: cursor={i} (+{} objects)", ids.len() - i));
        }
        let early = if early.is_empty() {
            early
        } else {
            early + "\n"
        };
        Ok(format!("{early}{head}\n{}{tail}", lines.join("\n")))
    }

    /// A render call for separate pictures at half the scene's size or less, with no samples
    /// asked for: a look at work in progress, not a final.
    fn small_still(&self, m: &Map<String, Value>) -> Result<bool, Vec<ToolError>> {
        let (Some(pr), Some(res)) = (self.proj.as_ref(), s(m, "res")?) else {
            return Ok(false);
        };
        let clip = match s(m, "frames")? {
            Some(f) => {
                let f = frames(&f).map_err(|e| vec![e])?;
                f.len() > 1 && f.windows(2).all(|w| w[1] == w[0] + 1)
            }
            None => false,
        };
        let [w, _] = resolution(&pr.scene, Some(&res)).map_err(|e| vec![e])?;
        let [full, _] = resolution(&pr.scene, None).map_err(|e| vec![e])?;
        Ok(!clip && !m.contains_key("spp") && w * 2 <= full)
    }

    /// The line that says how long a film of `n` frames takes, before the time is spent (measured on its first frames;
    /// `again` = how to get it fast), and the job's line instead of the usual answer: `wait=true` would wait too long for
    /// it, or it has failed already.
    fn film_time(
        &mut self,
        id: u32,
        n: usize,
        timed: bool,
        block: bool,
        again: &str,
    ) -> (String, Option<String>) {
        let first = if timed {
            self.jobs.first_frames(id, FIRST_FRAMES)
        } else {
            // a short one is not waited for, but it may have failed already
            self.jobs.get(&[id]).pop().filter(|j| j.finished())
        };
        let Some(j) = first else {
            return Default::default();
        };
        if j.finished() {
            // `wait=true` tells it anyway
            let failed = !block && matches!(j.state, JobState::Failed(_));
            if failed {
                self.told.insert(id);
            }
            return (String::new(), failed.then(|| j.line()));
        }
        let again = match again {
            "" => String::new(),
            a => format!(". Too long for the user? {a}"),
        };
        let mode = j.film.as_ref().map_or("pt", |f| f.mode());
        let kept = j.film.as_ref().map_or(0, |f| f.kept);
        let on = match kept {
            0 => String::new(),
            k => format!("\ngoes on after {k} of {n} frames, kept from an earlier render"),
        };
        let n = n - kept.min(n);
        let tuning = j.film.as_ref().is_some_and(|f| f.frame.is_none() && f.tuning.is_some());
        let est = match j.film.as_ref().and_then(|f| f.line(n)) {
            Some(l) => format!("{on}\n{l}{again}"),
            None if tuning => format!("{on}\ntuning first: `wait jobs={id} timeout=60` tells how far the tests are, and the time once frames are drawn{again}"),
            None => format!("\n{mode}, {n} frames, {}{again}: `wait jobs={id} timeout=60` tells how long",
                crate::jobs::preparing().map_or("not started yet".into(), |p| p.1)),
        };
        // a film longer than `wait=true` waits, or one whose tests come first: say so now instead of in 10 minutes
        let secs = j.film.as_ref().and_then(|f| f.secs(n)).unwrap_or(0.0);
        let long = block && (tuning || secs > BLOCK_S as f64);
        let line = long.then(|| {
            self.jobs
                .get(&[id])
                .first()
                .map(|j| j.line())
                .unwrap_or_default()
        });
        (est, line)
    }

    /// `render` with no mode: the scene's own native mode, else native (fast for an EEVEE scene, pt for a Cycles one) when that keeps
    /// the whole scene (`look::drops` empty) or there is no Blender, else Blender with the scene's
    /// engine. `route` gets the reply line that says which and why.
    fn auto_mode(
        &self,
        engine: Option<kiln_ir::Engine>,
        small: bool,
        route: &mut String,
    ) -> (String, Option<kiln_ir::Engine>) {
        let blender = self.blender.is_ok();
        let native = self.render_name != "none";
        let Some(pr) = self.proj.as_ref() else {
            let m = if blender || !native { "blender" } else { "pt" };
            return (m.into(), engine);
        };
        // the scene's native mode wins over the engine guess (P2 room: both agents set `render
        // mode=pt` on an eevee scene and a no-mode render went fast). New scenes say fast
        // themselves; in a pt scene what pt has no use for (toon, ink, flat) and small looks at work in
        // progress stay quick; `mode=pt` on the call forces it
        let own = crate::route::own_mode(&pr.scene, small).filter(|_| native && engine.is_none());
        if let Some((m, why)) = own {
            let t = m.as_str();
            let why = why.unwrap_or_else(|| format!("scene render mode={t}"));
            *route = format!("\nroute: native {t} ({why})");
            return (t.into(), None);
        }
        let eng = engine.unwrap_or(pr.scene.render.engine);
        let target = match eng {
            kiln_ir::Engine::Eevee => Some("fast"),
            kiln_ir::Engine::Cycles => Some("pt"),
            _ => None,
        };
        let drops = target
            .map(|t| crate::look::drops(&pr.scene, &pr.dir, t))
            .unwrap_or_default();
        let e = format!("{eng:?}").to_lowercase();
        match target {
            Some(t) if native && (drops.is_empty() || !blender) => {
                *route = format!(
                    "\nroute: native {t} ({e} scene{})",
                    if drops.is_empty() {
                        ", nothing dropped"
                    } else {
                        ", no Blender here"
                    }
                );
                (t.into(), Some(eng))
            }
            _ if blender => {
                let why = match target {
                    Some(t) if native => format!("{t} drops: {}", drops.join("; ")),
                    Some(_) => "no native renderer in this build".into(),
                    None => format!("{e} is Blender-only"),
                };
                *route = format!("\nroute: blender {e} ({why})");
                ("blender".into(), Some(eng))
            }
            _ => ("pt".into(), Some(eng)),
        }
    }

    /// The exposure the camera measures for the open scene, for a film that other machines render
    /// (`kiln render --hosts`): the value, if any, and the reply line about it. `cam`: the film is seen through this camera.
    pub fn film_exposure(&mut self, cam: Option<&str>) -> (Option<f32>, String) {
        let Some(pr) = self.proj.as_mut().filter(|_| self.render_name != "none") else {
            return (None, String::new());
        };
        let mut scene = pr.scene.clone();
        if let Some(c) = cam {
            scene.look_through(c);
        }
        let mut scene = Arc::new(scene);
        let Some(p) = self.real.probe(pr, &scene, cam) else {
            return (None, String::new());
        };
        let (tx, rx) = channel();
        self.render.send(measure(&scene, &pr.dir, p.clone(), tx));
        let _ = inline_reply(&rx);
        let said = p.apply(&mut scene);
        let ev = match p.known() {
            Some(crate::expose::Auto::Ev(ev)) => Some(ev),
            _ => None,
        };
        (ev, said)
    }

    /// The mode a film of the open scene renders in when none is asked for (`kiln render --hosts`).
    pub fn film_mode(&self) -> String {
        self.auto_mode(None, false, &mut String::new()).0
    }

    fn t_render(&mut self, a: &Value) -> R {
        let m = args(
            a,
            &[
                "mode", "engine", "frames", "res", "out", "inline", "stills", "wait", "spp",
                "denoise", "finish", "cam", "layers", "layers_as", "tune",
            ],
        )?;
        let layers = crate::layerfile::Ask::parse(s(m, "layers")?.as_deref(), s(m, "layers_as")?.as_deref(), s(m, "out")?.as_deref())
            .map_err(|e| vec![e])?;
        // spp (kiln render --spp): samples of this render, every mode; fast finals default to
        // FAST_FINAL_SPP, pt / blender to the scene's render spp
        let spp = match m.get("spp") {
            None => None,
            Some(v) => Some(
                v.as_u64()
                    .filter(|n| (1..=1 << 16).contains(n))
                    .ok_or_else(|| e1("E_ARG", format!("spp={v}"), "spp: a whole number >= 1"))?
                    as u32,
            ),
        };
        let inline = boolean(m, "inline")?;
        let block = boolean(m, "wait")?;
        // kiln-cycles (standalone Cycles, not Blender) only when asked for by name; not in the
        // tool schema, which has no room left under its token cap
        let standalone = s(m, "engine")?.as_deref() == Some("kiln-cycles");
        let engine = match s(m, "engine")?.as_deref() {
            None => None,
            Some("cycles" | "kiln-cycles") => Some(kiln_ir::Engine::Cycles),
            Some("eevee") => Some(kiln_ir::Engine::Eevee),
            Some(x) => {
                return Err(e1(
                    "E_ARG",
                    format!("engine={x}"),
                    "engine: cycles or eevee (Blender's), or kiln-cycles (standalone Cycles)",
                ))
            }
        };
        let denoise = match s(m, "denoise")?.as_deref() {
            None => None,
            Some(x) => Some(kiln_ir::Denoise::parse(x).ok_or_else(|| {
                e1(
                    "E_ARG",
                    format!("denoise={x}"),
                    "denoise: oidn, kiln or off",
                )
            })?),
        };
        // tests alone, for `kiln tune`; as kiln-cycles not in the schema
        let tests = match s(m, "tune")?.as_deref() {
            None => None,
            Some(x @ ("only" | "again")) => Some(x == "again"),
            Some(x) => return Err(e1("E_ARG", format!("tune={x}"), "tune: only (tests, no film) or again; films are tuned without it, but not with `render tune=off` in the scene")),
        };
        if tests.is_some() {
            if let Some(k) = ["out", "stills", "layers", "finish"].iter().find(|k| m.contains_key(**k)) {
                return Err(e1("E_ARG", format!("tests draw nothing: no {k}="), ""));
            }
            if s(m, "mode")?.is_some_and(|x| x != "pt") {
                return Err(e1("E_ARG", "only films with mode=pt are tested", ""));
            }
        }
        let mut route = String::new();
        let small = self.small_still(m)?;
        // no mode = a final on the route auto_mode picks: it carries the review either way
        let auto = s(m, "mode")?.is_none();
        let (mode, engine) = match s(m, "mode")? {
            Some(x) if standalone && x != "blender" => {
                return Err(e1(
                    "E_ARG",
                    format!("engine=kiln-cycles with mode={x}"),
                    "kiln-cycles is a blender-mode engine: leave mode out",
                ))
            }
            None if standalone => ("blender".to_string(), engine),
            None if tests.is_some() => ("pt".to_string(), engine),
            Some(x) => (x, engine),
            None => self.auto_mode(engine, small, &mut route),
        };
        if !["fast", "pt", "blender"].contains(&mode.as_str()) {
            return Err(e1(
                "E_ARG",
                format!("mode={mode}"),
                "mode: fast, pt or blender",
            ));
        }
        // no Blender (built without `bridge`, or none installed): the final is Kiln pt with the
        // same review a Blender render carries
        let native_final = self.blender.is_err() && self.render_name != "none";
        let mode = if mode == "blender" && native_final && !standalone {
            route = "\nno Blender here: rendered with Kiln pt instead, same review".into();
            "pt".to_string()
        } else {
            mode
        };
        // a project with a video edit renders the edit (kiln-seq, native)
        if self
            .proj
            .as_ref()
            .is_some_and(|p| !p.seq.strips.is_empty() || !p.seq.sounds.is_empty())
        {
            if layers.is_some() {
                return Err(e1("E_LAYERS", "a video edit has no picture layers", "render one of its scenes with layers="));
            }
            // no mode on a video edit = its final MP4, every shot rendered as its scene says; only
            // an explicit mode=fast is the quick contact sheet
            let ask = crate::route::Ask {
                mode: match s(m, "mode")?.as_deref() {
                    Some("fast") => Some(NativeMode::Fast),
                    Some("pt") => Some(NativeMode::Pt),
                    _ => None,
                },
                spp,
                denoise,
                draft: false,
            };
            return self.render_seq(m, ask, tests, inline, block);
        }
        let cam = s(m, "cam")?;
        if m.contains_key("finish") {
            return Err(e1(
                "E_ARG",
                "finish= is for a video edit",
                "a scene runs its own comp lines; for finished frames: edit `strip f images=frames frames=1..N`, then render finish=shot.kiln",
            ));
        }
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        let see = |s: &Scene| {
            let mut sc = s.clone();
            if let Some(n) = spp {
                sc.render.spp = n;
                sc.render.spp_set = true;
            }
            // cam=Name: through this camera, whatever the `shot` lines say
            let there = cam.as_ref().is_none_or(|c| sc.look_through(c));
            (Arc::new(sc), there)
        };
        let (scene, there) = see(&pr.scene);
        if !there {
            let cams = scene.objects.iter().filter(|o| matches!(o.kind, ObjKind::Camera(_)));
            let all: Vec<&str> = cams.map(|o| o.name.as_str()).collect();
            let c = cam.unwrap_or_default();
            return Err(e1("E_ARG", format!("cam={c}: no such camera"), format!("cam: {}", all.join(", "))));
        }
        let engine = engine.unwrap_or_else(|| crate::look::default_engine(&scene));
        let fr = match s(m, "frames")? {
            Some(f) => frames(&f).map_err(|e| vec![e])?,
            // a film is the whole scene
            None if s(m, "out")?.is_some_and(|o| o.to_lowercase().ends_with(".mp4")) => (scene.timeline.start..=scene.timeline.end).collect(),
            None => vec![scene.timeline.start],
        };
        let res = resolution(&scene, s(m, "res")?.as_deref()).map_err(|e| vec![e])?;
        if let Some(again) = tests {
            let t = &scene.timeline;
            let all = if m.contains_key("frames") { fr } else { (t.start..=t.end).collect() };
            let call = crate::tune::Call { file: pr.path.clone(), spp: spp.is_some(), cam: cam.unwrap_or_default(), only: true, again, ..Default::default() };
            let ask = crate::route::Ask { mode: Some(NativeMode::Pt), spp, denoise, draft: false };
            let req = crate::route::native(&scene, &ask, res);
            return self.tests(scene, all, req, call, block);
        }
        let out_arg = s(m, "out")?;
        // frames that are not one contiguous run (0,30,59) are looks, not a clip: PNGs
        let gappy = fr.windows(2).any(|w| w[1] != w[0] + 1);
        let want_mp4 = out_arg
            .as_deref()
            .is_some_and(|o| o.to_lowercase().ends_with(".mp4"));
        if layers.is_some() && want_mp4 {
            return Err(e1("E_LAYERS", "an MP4 has no picture layers", "out=<name>.png: a picture and an EXR for every frame"));
        }
        if gappy && want_mp4 {
            return Err(e1(
                "E_ARG",
                "an MP4 needs one contiguous frame range",
                "frames=0..59 for the video, or out=<name>.png for separate frames",
            ));
        }
        if fr.len() == 1 && want_mp4 {
            let t = &scene.timeline;
            let all = if t.end > t.start { format!("frames={}..{} for all of the scene", t.start, t.end) } else { "frames=0..59 for a clip".into() };
            return Err(e1("E_ARG", "an MP4 needs more than one frame", format!("{all}, or out=<name>.png for one picture")));
        }
        let still = fr.len() == 1
            || gappy
            || layers.is_some()
            || out_arg
                .as_deref()
                .is_some_and(|o| o.to_lowercase().ends_with(".png"));
        if let (Some(a), "blender") = (&layers, mode.as_str()) {
            if a.png || standalone {
                return Err(e1("E_LAYERS", "Blender's layers come as EXR", "mode=blender without layers_as=png and engine=kiln-cycles"));
            }
        }
        let tag = match (fr.first(), fr.last()) {
            (Some(a), Some(b)) if fr.len() > 1 => format!("f{a}-{b}"),
            (Some(a), _) => format!("f{a}"),
            _ => "f".into(),
        };
        let eng_tag = if mode == "blender" {
            format!(
                "_{}",
                if standalone {
                    "kiln-cycles".into()
                } else {
                    format!("{engine:?}").to_lowercase()
                }
            )
        } else {
            String::new()
        };
        let stills: Vec<(i32, PathBuf)> = match s(m, "stills")? {
            None => vec![],
            Some(st) => {
                let sf = frames(&st).map_err(|e| vec![e])?;
                if still {
                    return Err(e1(
                        "E_ARG",
                        "stills needs a video (several frames, out .mp4)",
                        "frames=0..59 stills=0,30,59",
                    ));
                }
                if let Some(x) = sf.iter().find(|f| !fr.contains(f)) {
                    return Err(e1(
                        "E_ARG",
                        format!("still {x} is not among the rendered frames"),
                        "stills must be a subset of frames",
                    ));
                }
                sf.into_iter()
                    .map(|f| (f, pr.dir.join("frames").join(format!("frame_{f:04}.png"))))
                    .collect()
            }
        };
        self.seen_in = match mode.as_str() {
            "fast" => kiln_ir::Mode::Fast,
            "pt" => kiln_ir::Mode::Pt,
            _ => kiln_ir::Mode::Blender,
        };
        // a scene that sets no exposure and whose light does not fit: the camera measures it before the first frame
        let probe = match self.render_name.as_str() {
            "none" => None,
            _ => self.real.probe(pr, &scene, cam.as_deref()),
        };
        let named = out_arg.is_some();
        let out = match out_arg {
            // out=t1 is t1.png
            Some(o) if Path::new(&o).extension().is_none() && !pr.dir.join(&o).is_dir() => pr.dir.join(o).with_extension(if still { "png" } else { "mp4" }),
            Some(o) => pr.dir.join(o),
            None => pr.free(pr.dir.join("renders").join(format!(
                "r{}_{mode}{eng_tag}_{tag}.{}",
                scene.rev,
                if still { "png" } else { "mp4" }
            ))),
        };
        if named {
            crate::backend::may_write(&out, !still).map_err(|e| vec![e.into()])?;
        }
        let many = still && fr.len() > 1;
        for p in fr.iter().filter(|_| many).map(|f| crate::backend::frame_path(&out, *f, true)).chain(stills.iter().map(|s| s.1.clone())) {
            crate::backend::may_write(&p, false).map_err(|e| vec![e.into()])?;
        }
        let dir = pr.dir.clone();
        let n = fr.len();
        let size = format!("{}x{}", res[0], res[1]);
        // a pt film says how long it takes, and a fast render of the same frames replaces it
        let film = (
            pr.path.clone(),
            fr.first().copied().unwrap_or(0),
            fr.last().copied().unwrap_or(0),
        );
        let mut stopped = String::new();
        if mode == "fast" && !still {
            for id in self.jobs.replace(&film) {
                stopped += &format!("\nstopped job {id}, the pt film of these frames");
            }
        }
        let drop_mode = match (mode.as_str(), engine) {
            ("blender", kiln_ir::Engine::Eevee) => "eevee",
            ("blender", _) => "cycles",
            (m, _) => m,
        };
        let dl = crate::look::drops_line(&scene, &dir, drop_mode, self.blender.is_ok())
            .into_iter()
            .chain(crate::look::slow_line(&scene, drop_mode))
            .chain(crate::look::studio_line(&scene))
            .map(|l| format!("\n{l}"))
            .collect::<String>()
            + &route;
        // a film goes out: its pictures need a licence
        let dl = match self.proj.as_ref().filter(|_| !still) {
            Some(pr) => {
                let free = crate::web::unknown(&crate::web::credits(&dir, &pr.text()));
                free.into_iter().chain(self.real.slow()).fold(dl, |t, l| t + "\n" + &l)
            }
            None => dl,
        };
        // the review (colours as rendered, motion, look) on the middle still or frame: every
        // Blender render, and pt/fast when they are the final route
        let rf = if still {
            fr.get(fr.len() / 2).copied()
        } else {
            stills.get(stills.len() / 2).map(|s| s.0)
        };
        let review = match (&mut self.proj, rf) {
            (Some(pr), Some(f)) if mode == "blender" || native_final || auto => {
                let st: Vec<i32> = stills.iter().map(|s| s.0).collect();
                Some(crate::review::build(pr, &scene, f, !still, &st))
            }
            _ => None,
        };
        let frs = fr.clone();
        self.first = match mode.as_str() {
            "fast" => Some(NativeMode::Fast),
            "pt" => Some(NativeMode::Pt),
            _ => None,
        }
        .filter(|m| self.render_name == "kiln-render" && crate::first::is_new(*m));
        // a small still is a look at work in progress, not a finished picture
        let look = small && layers.is_none();
        let native = |mode| {
            let ask = crate::route::Ask {
                mode: Some(mode),
                spp: spp.or((look && mode == NativeMode::Fast).then_some(QUICK_SPP)),
                denoise,
                draft: false,
            };
            crate::route::native(&scene, &ask, res)
        };
        match mode.as_str() {
            "fast" => {
                let req = native(NativeMode::Fast);
                let fast_spp = req.spp;
                let d = native_job_or_inline(
                    &mut self.render,
                    &scene,
                    &dir,
                    fr,
                    req,
                    out,
                    !still,
                    None,
                    inline,
                    stills.clone(),
                    None,
                    probe,
                    layers.clone(),
                    None,
                )
                .map_err(|e| vec![ToolError::from(e)])?
                .expect("inline");
                let note = match &d.jpeg {
                    Some(j) => {
                        self.images.push(j.clone());
                        format!(" +jpeg {}KB", j.len().div_ceil(1024))
                    }
                    None => String::new(),
                };
                let tail = review
                    .as_ref()
                    .map(|rv| crate::jobs::review_tail(&scene, &d.files, &frs, !still, &stills, rv))
                    .unwrap_or_default();
                let real = self.render_name == "kiln-render";
                let takes = |size, spp| match real {
                    true => crate::first::pt_takes(size, spp),
                    false => "slower".into(),
                };
                let best = match (&mut self.proj, small) {
                    (Some(pr), false) => pr.best(takes).map(|l| format!("\n{l}")),
                    _ if look => Some(format!("\na quick look ({fast_spp} samples), not the finished picture: that is without res=")),
                    _ => None,
                }
                .unwrap_or_default();
                Ok(format!(
                    "done fast {} ({}) {n}f {size} {fast_spp}spp {}ms {}{note}{}{}{stopped}{tail}{dl}{best}",
                    d.engine,
                    d.backend,
                    report::num(d.ms, 0),
                    done_txt(&dir, &d.files, &stills) + &crate::layerfile::txt(&dir, &d.layers),
                    d.denoised,
                    d.said
                ))
            }
            "pt" => {
                if self.render_name == "none" {
                    return Err(e1(
                        "E_NO_RENDER",
                        "native renderer not built into this kiln-mcp",
                        "use mode=blender",
                    ));
                }
                let req = native(NativeMode::Pt);
                let by = crate::tune::samples(&scene, spp.is_some(), &fr, &req, !still, layers.is_some());
                let what = format!("pt {} ({}) {n}f {size} {by}", self.render_engine, self.render_name);
                let id = self.jobs.add(what.clone(), n);
                let call = crate::tune::Call { file: film.0.clone(), spp: spp.is_some(), cam: cam.unwrap_or_default(), ..Default::default() };
                let timed = !still && n >= crate::jobs::FILM_MIN;
                if timed {
                    self.jobs.film(id, film);
                }
                let one = format!("{}spp", req.spp);
                let spp = if by == one { format!(" spp={}", req.spp) } else { String::new() };
                native_job_or_inline(
                    &mut self.render,
                    &scene,
                    &dir,
                    fr,
                    req,
                    out.clone(),
                    !still,
                    Some(id),
                    inline,
                    stills,
                    review,
                    probe,
                    layers,
                    Some(call),
                )
                .map_err(|e| vec![ToolError::from(e)])?;
                let again = "the same frames with mode=fast stop this film";
                let (est, long) = self.film_time(id, n, timed, block, again);
                if let Some(l) = long {
                    return Ok(l + &est + &dl);
                }
                if block {
                    return Ok(self.block_on(id, &dl));
                }
                let dl = est + &dl;
                Ok(format!(
                    "job {id} {what}{spp} -> {}; wait jobs={id}{dl}",
                    rel(&dir, &out)
                ))
            }
            _ => {
                let built = self.bridge_name != "none";
                if let (Err(why), false) = (&self.blender, standalone && built) {
                    return Err(e1(
                        "E_NO_BLENDER",
                        format!("no Blender here ({why})"),
                        "use mode=pt for a path-traced final or mode=fast for a preview",
                    ));
                }
                self.last_engine = Some(engine);
                let what = if standalone {
                    format!("kiln-cycles (standalone Cycles, not Blender) {n}f {size}")
                } else {
                    let eng = format!("{engine:?}").to_lowercase();
                    format!("blender {eng} ({}) {n}f {size}", self.bridge_name)
                };
                let id = self.jobs.add(what.clone(), n);
                // every Blender render is reviewed; the final video keeps the ! lines (agent
                // test v6: review came only with the final)
                let probe = probe.map(|p| {
                    let (tx, rx) = channel();
                    let work = measure(&scene, &dir, p.clone(), tx);
                    // nothing to wait for when it is known
                    if p.known().is_none() {
                        self.render.send(work);
                    }
                    (p, rx)
                });
                self.bridge.send(BridgeWork::Render {
                    probe,
                    review: review.unwrap_or_default(),
                    scene: scene.clone(),
                    dir: dir.clone(),
                    req: BlenderReq {
                        engine,
                        standalone,
                        frames: fr,
                        res,
                        spp: scene.render.spp,
                        out: out.clone(),
                        video: !still,
                        inline,
                        stills,
                        layers: layers.map(|a| a.names).unwrap_or_default(),
                    },
                    job: id,
                });
                if block {
                    return Ok(self.block_on(id, &dl));
                }
                Ok(format!(
                    "job {id} {what} -> {}; wait jobs={id}{dl}",
                    rel(&dir, &out)
                ))
            }
        }
    }

    /// `kiln tune`: a job that finds out what a pt film of these frames can be drawn with, and draws none.
    fn tests(&mut self, scene: Arc<Scene>, mut frames: Vec<i32>, req: FrameReq, call: crate::tune::Call, block: bool) -> R {
        if self.render_name == "none" {
            return Err(e1("E_NO_RENDER", "native renderer not built into this kiln-mcp", "rebuild with --features render"));
        }
        frames.sort_unstable();
        frames.dedup();
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        let probe = self.real.probe(pr, &scene, Some(call.cam.as_str()).filter(|c| !c.is_empty()));
        let what = format!("tests of pt {}f {}x{}", frames.len(), req.w, req.h);
        let id = self.jobs.add(what.clone(), frames.len());
        let end = |f: Option<&i32>| f.copied().unwrap_or(0);
        self.jobs.film(id, (pr.path.clone(), end(frames.first()), end(frames.last())));
        self.render.send(NativeWork {
            dir: pr.dir.clone(),
            frames,
            fps: scene.timeline.fps,
            scene,
            req,
            out: None,
            video: true,
            keep_image: false,
            inline: false,
            stills: vec![],
            layers: None,
            job: Some(id),
            reply: None,
            review: None,
            probe,
            tune: Some(call),
        });
        if block {
            return Ok(self.block_on(id, ""));
        }
        Ok(format!("job {id} {what}; wait jobs={id}"))
    }

    /// `render wait=true`: wait (up to 600 s) for job `id`, then answer like `wait jobs=id`, with `tail` after it.
    fn block_on(&mut self, id: u32, tail: &str) -> String {
        self.wait_on(vec![id], Duration::from_secs(BLOCK_S), tail, false)
    }

    /// Wait for the jobs, here or (deferred) in the transport.
    fn wait_on(&mut self, ids: Vec<u32>, timeout: Duration, tail: &str, stop: bool) -> String {
        if self.defer
            && !self
                .jobs
                .wait(&ids, Duration::ZERO)
                .iter()
                .all(|j| j.finished())
        {
            self.pending = Some(Pending {
                ids,
                timeout,
                tail: tail.into(),
                stop,
                first: None,
            });
            return String::new();
        }
        self.job_reply(&ids, timeout, stop) + tail
    }

    /// `what=ref sel="real.mp4 [vs=mine.mp4]"`: a real film taken apart, or a render held against it. A long film goes on as a job.
    fn reference(&mut self, q: &str, image: bool) -> R {
        // two at a time would need the memory twice, and the second one finds what the first one kept
        static ONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let words: Vec<String> = crate::text::tokens(q).into_iter().map(|t| t.text).collect();
        if words.is_empty() {
            return Ok(help(Some("ref")));
        }
        let bad = |e: String| e1("E_REF", e, "sel=\"real.mp4\", later sel=\"real.mp4 vs=renders/mine.mp4\"; all of it: what=help sel=ref");
        let a = kiln_ref::Ask::parse(&words).map_err(bad)?;
        let what = format!("ref {}", q.trim());
        // the same question while it is worked on: the same work
        let on = self.jobs.get(&[]).into_iter().find(|j| j.what == what && !j.finished()).map(|j| j.id);
        let id = on.unwrap_or_else(|| {
            let id = self.jobs.add(what, 1);
            let dir = self.proj.as_ref().map_or_else(|| self.cwd.clone(), |p| p.dir.clone());
            let jobs = self.jobs.clone();
            std::thread::spawn(move || {
                let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
                jobs.start(id);
                let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| kiln_ref::run(&a, &dir, &|t| jobs.note(id, t))));
                let done = done.unwrap_or_else(|_| Err("it broke off; depth=off does it without the networks".into()));
                jobs.finish(id, done.map(|d| {
                    if image {
                        jobs.set_image(id, d.sheet);
                    }
                    format!("\n{}", d.text)
                }).map_err(|e| ToolError::new("E_REF", e, "")));
            });
            id
        });
        // some clients give a call a minute; a program of one call ends with it
        let wait = if self.shell { 3600 } else { 45 };
        let t = self.job_reply(&[id], Duration::from_secs(wait), false);
        match self.jobs.get(&[id]).first().map(|j| &j.state) {
            Some(crate::jobs::JobState::Failed(e)) => Err(vec![e.clone()]),
            Some(crate::jobs::JobState::Done(_)) => Ok(t),
            _ => Ok(format!("{t}\nit goes on: wait jobs={id} has the answer")),
        }
    }

    /// One line per job, after waiting for them; the pictures of the finished ones go into the reply ([`PICTURES`]).
    fn job_reply(&mut self, ids: &[u32], timeout: Duration, stop: bool) -> String {
        let js = self.jobs.wait(ids, timeout);
        let (mut images, mut more) = (vec![], vec![]);
        for j in js.iter().rev().filter(|j| j.finished()) {
            self.told.insert(j.id);
            for p in self.jobs.take_images(&[j.id]) {
                if images.len() < PICTURES {
                    images.push(p);
                } else {
                    self.jobs.set_image(j.id, p);
                    more.push(j.id.to_string());
                }
            }
        }
        images.reverse();
        more.reverse();
        self.images = images;
        if let Some(pr) = &self.proj {
            let _ = pr.touch_state(&self.job_lines());
        }
        let late = |j: &crate::jobs::Job| match j.what.split(' ').next() {
            _ if !stop || j.finished() => "",
            Some("blender" | "kiln-cycles") => {
                "; Blender can't stop between frames: this one ends on its own"
            }
            _ => "; stops after this frame",
        };
        let mut lines: Vec<String> = js.iter().map(|j| j.line() + late(j)).collect();
        // a cut in the middle would lose whole jobs: the older ones keep their first line, the newest one what there is room for
        let long = |lines: &[String]| lines.iter().map(|l| l.len() + 1).sum::<usize>();
        // a real film shot by shot is a page of its own
        let cap = if js.last().is_some_and(|j| j.what.starts_with("ref ")) { SCENE_CAP } else { CAP };
        for k in 0..lines.len().saturating_sub(1) {
            if long(&lines) <= cap {
                break;
            }
            if let Some(end) = lines[k].find('\n') {
                lines[k].truncate(end);
                lines[k] += &format!("; more: wait jobs={}", js[k].id);
            }
        }
        if let Some(newest) = lines.pop() {
            let room = cap.saturating_sub(long(&lines)).max(cap / 2);
            lines.push(out::clip(&newest, room));
        }
        let mut t = lines.join("\n");
        if !more.is_empty() {
            let ids = more.join(",");
            t += &format!("\npictures not shown: jobs {ids}; open their files, or wait jobs={ids}");
        }
        t
    }

    fn t_wait(&mut self, a: &Value) -> R {
        let m = args(a, &["jobs", "timeout", "stop"])?;
        let stop = boolean(m, "stop")?;
        let timeout = int(m, "timeout")?
            .unwrap_or(if stop { STOP_S } else { 600 })
            .clamp(0, 3600) as u64;
        let all = self.jobs.get(&[]);
        let asked = s(m, "jobs")?.filter(|j| j.contains(|c: char| c != ',' && c != ' '));
        let any = asked.is_none();
        let mut ids: Vec<u32> = match asked {
            Some(j) => j
                .split([',', ' '])
                .filter(|x| !x.trim().is_empty())
                .map(|x| {
                    x.trim()
                        .trim_start_matches("job")
                        .trim()
                        .parse::<u32>()
                        .map_err(|_| e1("E_ARG", format!("bad job id '{x}'"), "jobs=2,3"))
                })
                .collect::<Result<_, _>>()?,
            // and those that ended before anybody waited
            None => all.iter().filter(|j| !(j.finished() && self.told.contains(&j.id))).map(|j| j.id).collect(),
        };
        if any && all.iter().all(|j| j.finished()) {
            let mut t = "no unfinished jobs".to_string();
            if ids.is_empty() {
                // nothing new: the last ones again
                ids = all.iter().rev().take(3).map(|j| j.id).collect();
            }
            if !ids.is_empty() {
                t += "\n";
                t += &self.job_reply(&ids, Duration::ZERO, false);
            }
            return Ok(t);
        }
        let known: Vec<u32> = all.iter().map(|j| j.id).collect();
        if let Some(bad) = ids.iter().find(|i| !known.contains(i)) {
            return Err(e1(
                "E_ARG",
                format!("no job {bad}"),
                format!("jobs: {known:?}"),
            ));
        }
        if stop {
            self.jobs.stop(&ids);
        }
        Ok(self.wait_on(ids, Duration::from_secs(timeout), "", stop))
    }

    fn t_run(&mut self, a: &Value) -> R {
        let m = args(a, &["code", "check"])?;
        let code = s(m, "code")?.ok_or_else(|| {
            e1(
                "E_ARG",
                "code is required",
                "code=\"print(len(bpy.data.objects))\" or code=\"plugin:<name> {...}\"",
            )
        })?;
        let check = check_arg(m)?;
        if let Some(call) = crate::plugins::parse_call(&code) {
            let (target, pargs) = call.map_err(|e| vec![e])?;
            return self.run_plugin(&target, &pargs, check);
        }
        // check= on a bpy snippet: run it anyway and say why there is no check (v7 toon r2 got
        // E_ARG here and sent the same snippet again)
        let note = if check.0 {
            "\n(check= ignored: bpy changes are not kept, so there is nothing new to check; keep a change with edit)"
        } else {
            ""
        };
        if let Err(why) = &self.blender {
            return Err(e1(
                "E_NO_BLENDER",
                format!("no Blender here ({why})"),
                "use edit for scene changes and inspect for checks (what=anim frames=... for evaluated transforms)",
            ));
        }
        let pr = self.proj.as_ref().ok_or_else(no_project)?;
        let (tx, rx) = channel();
        self.bridge.send(BridgeWork::Run {
            scene: Arc::new(pr.scene.clone()),
            dir: pr.dir.clone(),
            code,
            reply: tx,
        });
        let r = rx
            .recv_timeout(Duration::from_secs(600))
            .map_err(|_| e1("E_BRIDGE", "bridge did not answer in 600 s", ""))?
            .map_err(|e| {
                let mut e = ToolError::from(e);
                if let Some(h) = self.proj.as_ref().and_then(|p| bone_hint(&p.scene, &e.msg)) {
                    e.hint = format!("{h}; {}", e.hint);
                }
                vec![e]
            })?;
        Ok(format!(
            "bpy ({}):\n{}{note}",
            self.bridge_name,
            out::clip(&r, CAP)
        ))
    }

    /// `run code=plugin:<target> {args}`: the plugin's proposal committed like an edit.
    fn run_plugin(&mut self, target: &str, pargs: &Value, (check, jpeg): (bool, bool)) -> R {
        let jobs = self.job_lines();
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        let pl = self
            .plugins
            .get_or_insert_with(|| crate::plugins::Plugins::discover(&pr.dir));
        if target.is_empty() {
            return Ok(out::clip(&pl.describe(), CAP));
        }
        let ap = pl.apply(&pr.scene, target, pargs)?;
        let log = if ap.log.is_empty() {
            String::new()
        } else {
            format!(" ({})", ap.log)
        };
        let held = pr.hold().map_err(|e| vec![e]);
        let committed = held.as_ref().map_err(Clone::clone).map(|_| ());
        let committed = committed.and_then(|_| pr.commit_scene(ap.scene));
        let committed = committed.and_then(|c| match &c {
            Some(_) => pr.save(&jobs).map(|_| c).map_err(|e| vec![e]),
            None => Ok(c),
        });
        #[cfg(feature = "plugins")]
        if committed.is_err() {
            ap.written.undo();
        }
        let (mut text, touched) = match committed? {
            None => (format!("unchanged @rev {}{log}", pr.scene.rev), vec![]),
            Some(c) => {
                let mut t = format!("ok rev {}: {}{log}", c.rev, c.summary);
                for f in &c.findings {
                    t += "\n";
                    t += f;
                }
                (t, c.touched)
            }
        };
        if !ap.files.is_empty() {
            text += &format!("\nwrote {}", out::clip(&ap.files.join(" "), 300));
        }
        if !ap.render.is_empty() {
            let req = serde_json::to_string(&ap.render).unwrap_or_default();
            text += &format!("\nplugin render request: {}", out::clip(&req, 300));
        }
        if check {
            text += "\n";
            let cf = self.check_frame(None);
            text += &self.fast_check_at(&touched, jpeg, cf);
        }
        Ok(text)
    }
}

/// Does this call look at the open scene?
fn reads_scene(tool: &str, a: &Value) -> bool {
    let word = |k: &str| a.get(k).and_then(Value::as_str).unwrap_or("").trim();
    match tool {
        "edit" | "render" | "run" => true,
        // `open=` of the same file asks for itself
        "scene" => word("open").is_empty(),
        "inspect" => {
            let fixed = [
                "help",
                "parts",
                "part",
                "catalog",
                "assets",
                "asset",
                "polyhaven",
                "library",
            ];
            let mut w = word("what").split([',', ' ']).filter(|w| !w.is_empty());
            word("what").is_empty() || w.any(|w| !fixed.contains(&w.to_lowercase().as_str()))
        }
        _ => false,
    }
}

/// `check`: none, fast, or image (fast + JPEG).
fn check_arg(m: &Map<String, Value>) -> Result<(bool, bool), Vec<ToolError>> {
    match s(m, "check")?.as_deref() {
        None | Some("") | Some("none") => Ok((false, false)),
        Some("fast") => Ok((true, false)),
        Some("image") => Ok((true, true)),
        Some(x) => Err(e1("E_ARG", format!("check={x}"), "check=fast or image")),
    }
}

fn rel(dir: &Path, p: &Path) -> String {
    p.strip_prefix(dir)
        .unwrap_or(p)
        .to_string_lossy()
        .to_string()
}

/// Run native work inline (`job` None, waits) or queue it as a job (`job` Some, returns None).
#[allow(clippy::too_many_arguments)]
fn native_job_or_inline(
    render: &mut Lazy<NativeWork>,
    scene: &Arc<Scene>,
    dir: &Path,
    frames: Vec<i32>,
    req: FrameReq,
    out: PathBuf,
    video: bool,
    job: Option<u32>,
    jpeg: bool,
    stills: Vec<(i32, PathBuf)>,
    review: Option<crate::review::Review>,
    probe: Option<crate::expose::Probe>,
    layers: Option<crate::layerfile::Ask>,
    tune: Option<crate::tune::Call>,
) -> Result<Option<NativeDone>, BackendError> {
    let (tx, rx) = channel();
    let inline = job.is_none();
    render.send(NativeWork {
        scene: scene.clone(),
        dir: dir.to_path_buf(),
        fps: scene.timeline.fps,
        frames,
        req,
        out: Some(out),
        video,
        keep_image: false,
        inline: jpeg,
        stills,
        layers,
        job,
        reply: inline.then_some(tx),
        review,
        probe,
        tune,
    });
    if !inline {
        return Ok(None);
    }
    inline_reply(&rx).map(Some)
}

/// The `inspect what=color` frame at thumbnail size: the final renderer (Blender, the scene's
/// engine, 16 spp) when available, else Kiln pt (16 spp), else fast. Returns it and a label.
fn color_image(
    render: &mut Lazy<NativeWork>,
    bridge: &mut Lazy<BridgeWork>,
    blender: bool,
    native: bool,
    scene: &Arc<Scene>,
    dir: &Path,
    frame: i32,
) -> Result<(Image, String), BackendError> {
    let (w, h) = thumb(scene);
    let spp = 16;
    if blender {
        let engine = match scene.render.engine {
            kiln_ir::Engine::Eevee => kiln_ir::Engine::Eevee,
            _ => kiln_ir::Engine::Cycles,
        };
        let mut s = (**scene).clone();
        s.render.spp = spp;
        let (tx, rx) = channel();
        bridge.send(BridgeWork::Frame {
            scene: Arc::new(s),
            dir: dir.to_path_buf(),
            req: BlenderReq {
                engine,
                standalone: false,
                frames: vec![frame],
                res: [w, h],
                spp,
                out: dir
                    .join(".kiln")
                    .join(format!("color_r{}_f{frame}.png", scene.rev)),
                video: false,
                inline: false,
                stills: vec![],
                layers: vec![],
            },
            reply: tx,
        });
        let (img, note) = rx
            .recv_timeout(Duration::from_secs(600))
            .map_err(|_| BackendError::new("E_BRIDGE", "bridge did not answer in 600 s", ""))??;
        let eng = format!("{engine:?}").to_lowercase();
        let note = note.split(';').next().unwrap_or("").trim().to_string();
        let label = format!("blender {eng} {w}x{h} {spp}spp {note}");
        return Ok((img, label.trim_end().to_string()));
    }
    let (mode, spp) = if native {
        (NativeMode::Pt, spp)
    } else {
        (NativeMode::Fast, 1)
    };
    let d = native_inline(
        render,
        scene,
        dir,
        vec![frame],
        FrameReq::new(mode, [w, h], spp, scene.render.denoise),
        None,
    )?;
    let img = d
        .image
        .ok_or_else(|| BackendError::new("E_RENDER", "no image", ""))?;
    Ok((
        img,
        format!("{} {w}x{h} {spp}spp {}", mode.as_str(), d.engine),
    ))
}

/// How long an inline call of a server waits for the simulation of a liquid.
const SIMULATES: Duration = Duration::from_secs(20);

thread_local! {
    /// This thread answers for a server that lives on: a simulation can outlast a call. In a terminal the call waits.
    pub(crate) static SERVES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The reply of a server instead of a picture whose liquid is simulated for long already.
fn too_long(now: Option<(Duration, String)>) -> Option<BackendError> {
    let (_, w) = now.filter(|n| SERVES.get() && n.0 > SIMULATES)?;
    Some(BackendError::new("E_BUSY", w, "scene saved; the simulation goes on and is kept: ask again in a while"))
}

/// How long an inline call of a server waits for its picture. None in a terminal: it waits as long as its own render takes, and a busy
/// GPU has an end of its own ([`crate::jobs::GpuLocks::wait_from_env`]).
fn patience() -> Option<Duration> {
    SERVES.get().then(|| crate::jobs::GpuLocks::wait_from_env() + Duration::from_secs(600))
}

/// The render thread's answer to an inline call: bounded in a server, so a render queued ahead that waits on
/// a busy GPU can't hang the tool call (`E_BUSY`).
fn inline_reply<T>(
    rx: &std::sync::mpsc::Receiver<Result<T, BackendError>>,
) -> Result<T, BackendError> {
    use std::sync::mpsc::RecvTimeoutError;
    const STEP: Duration = Duration::from_secs(1);
    let end = patience().map(|p| Instant::now() + p);
    // a long simulation goes on without holding the server
    let got = loop {
        let left = end.map_or(STEP, |e| e.saturating_duration_since(Instant::now()));
        match rx.recv_timeout(left.min(STEP)) {
            Err(RecvTimeoutError::Timeout) if !left.is_zero() => {}
            r => break r,
        }
        if let Some(e) = too_long(kiln_io::liquid::simulating()) {
            return Err(e);
        }
        if crate::client::gone() {
            return Err(BackendError::new("E_BUSY", "the client is gone", ""));
        }
    };
    match got {
        Ok(r) => r,
        Err(RecvTimeoutError::Timeout) => Err(BackendError::new(
            "E_BUSY",
            "render queue busy: a queued render still waits for the GPU",
            "scene saved; wait for the queued job, then retry",
        )),
        Err(RecvTimeoutError::Disconnected) => {
            Err(BackendError::new("E_RENDER", "render thread stopped", ""))
        }
    }
}

/// One fast frame kept in memory (and saved to `png` if given), waited for.
/// `90 s`, `5 min`, `3 h`, `2 d`.
fn age(s: u64) -> String {
    match s {
        0..=119 => format!("{s} s"),
        120..=7199 => format!("{} min", s / 60),
        7200..=172_799 => format!("{} h", s / 3600),
        _ => format!("{} d", s / 86400),
    }
}

/// The scene as the lines of an edit make it.
fn made(pr: &mut Project, lines: &[crate::text::Stmt]) -> Result<Scene, Vec<ToolError>> {
    match pr.tried(lines) {
        Some(s) => Ok(s),
        None => match pr.mistakes(lines.to_vec()) {
            e if e.is_empty() => Ok(pr.scene.clone()),
            e => Err(e),
        },
    }
}

/// A scene without an exposure gets one from the camera: `s` with that one, which is told.
fn exposed(real: &mut crate::realism::State, render: &mut Lazy<NativeWork>, pr: &mut Project, s: &mut Arc<Scene>) -> Option<f32> {
    let auto = real.probe(pr, s, None);
    if let Some(p) = &auto {
        let (tx, rx) = channel();
        render.send(measure(s, &pr.dir, p.clone(), tx));
        let _ = inline_reply(&rx);
    }
    let Some(crate::expose::Auto::Ev(ev)) = auto.and_then(|p| p.known()) else { return None };
    Arc::make_mut(s).render.exposure = ev;
    Some(ev)
}

/// A drawn picture as the measurements take it.
fn shown(i: kiln_oracle::Image) -> kiln_io::seen::Shown {
    kiln_io::seen::Shown { w: i.w as usize, h: i.h as usize, px: i.rgba.as_chunks::<4>().0.iter().map(|c| [c[0], c[1], c[2]]).collect() }
}

/// The lines of an edit (`rest`, without its `cam .. like=`) with those that bring each of these cameras to where the real one stood
/// in the scene as they make it, and what to say.
fn cam_like(
    real: &mut crate::realism::State,
    render: &mut Lazy<NativeWork>,
    pr: &mut Project,
    likes: &[crate::samecam::Like],
    rest: Vec<crate::text::Stmt>,
) -> Result<(Vec<crate::text::Stmt>, String), Vec<ToolError>> {
    let (mut lines, mut said) = (rest, String::new());
    for l in likes {
        let mut s = Arc::new(made(pr, &lines)?);
        exposed(real, render, pr, &mut s);
        let dir = pr.dir.clone();
        let mut draw = |s: &Arc<Scene>, f: i32, size: [u32; 2]| {
            let d = native_inline(render, s, &dir, vec![f], FrameReq::new(NativeMode::Fast, size, 8, s.render.denoise), None).map_err(|e| e.msg)?;
            d.image.map(shown).ok_or_else(|| "nothing was drawn".into())
        };
        let found = crate::samecam::find(l, pr, &s, &mut draw, &|_| {});
        pr.forget_trial();
        let (new, t) = found.map_err(|e| vec![e])?;
        lines.extend(new);
        said += &t;
    }
    Ok((lines, said))
}

/// The lines of an edit (`rest`, without its `comp .. grade like=`) with the grade that fits the scene as they make it, and what to
/// say. Measured on small pictures in the scene's own mode, up to three of a film; one set of numbers for all of it.
fn grade_like(
    real: &mut crate::realism::State,
    render: &mut Lazy<NativeWork>,
    pr: &mut Project,
    like: &crate::likeness::Like,
    rest: Vec<crate::text::Stmt>,
) -> Result<(Vec<crate::text::Stmt>, String), Vec<ToolError>> {
    let bad = |m: String| vec![ToolError::new("E_LIKE", m, "comp Match grade like=<picture or film>").at(like.no, 1)];
    let mut was = made(pr, &rest)?;
    was.rev = pr.scene.rev + u64::from(!rest.is_empty());
    let mut lines = rest;
    let mut s = Arc::new(crate::likeness::without(&was, &like.name));
    let dir = pr.dir.clone();
    // the exposure is kept, or the graded picture would get another
    if let Some(ev) = exposed(real, render, pr, &mut s) {
        lines.push((like.no, format!("render exposure={ev}")));
    }
    let mut at = if like.frames.is_empty() { crate::expose::moments(&s, !s.clips.is_empty()) } else { like.frames.clone() };
    while at.len() > 3 {
        // the start, the middle and the end
        at.remove(if at.len() % 2 == 0 { 1 } else { at.len() - 2 });
    }
    let [w, h] = s.render.res;
    let small = |n: u32| ((n * 480).div_ceil(w.max(h).max(1)).max(16) + 1) & !1;
    // Blender's own modes run the same `comp` lines; pt is nearest to what they show
    let (mode, spp) = if s.render.mode == kiln_ir::Mode::Fast { (NativeMode::Fast, 24) } else { (NativeMode::Pt, 48) };
    let mut mine = vec![];
    for f in at {
        let req = FrameReq::new(mode, [small(w), small(h)], spp, s.render.denoise);
        let d = native_inline(render, &s, &dir, vec![f], req, None).map_err(|e| bad(format!("no picture of the scene to measure: {}", e.msg)))?;
        mine.extend(d.image.map(shown));
    }
    if mine.is_empty() {
        return Err(bad("no picture of the scene to measure".into()));
    }
    let (new, said) = crate::likeness::grade(like, &dir, &was, &mine, s.render.exposure).map_err(bad)?;
    lines.extend(new);
    Ok((lines, said))
}

fn native_inline(
    render: &mut Lazy<NativeWork>,
    scene: &Arc<Scene>,
    dir: &Path,
    frames: Vec<i32>,
    req: FrameReq,
    png: Option<PathBuf>,
) -> Result<NativeDone, BackendError> {
    let (tx, rx) = channel();
    render.send(NativeWork {
        scene: scene.clone(),
        dir: dir.to_path_buf(),
        fps: scene.timeline.fps,
        frames,
        req,
        out: png,
        video: false,
        keep_image: true,
        inline: false,
        stills: vec![],
        layers: None,
        job: None,
        reply: Some(tx),
        review: None,
        probe: None,
        tune: None,
    });
    inline_reply(&rx)
}

/// Work that only measures the exposure ([`crate::expose::Probe`]).
fn measure(
    scene: &Arc<Scene>,
    dir: &Path,
    probe: crate::expose::Probe,
    reply: std::sync::mpsc::Sender<Result<NativeDone, BackendError>>,
) -> NativeWork {
    NativeWork {
        scene: scene.clone(),
        dir: dir.to_path_buf(),
        fps: scene.timeline.fps,
        frames: vec![],
        req: probe.req,
        out: None,
        video: false,
        keep_image: false,
        inline: false,
        stills: vec![],
        layers: None,
        job: None,
        reply: Some(reply),
        review: None,
        probe: Some(probe),
        tune: None,
    }
}

/// The scene lines a selector asks for.
#[derive(Default)]
struct SelLines {
    keys: std::collections::HashSet<crate::text::Key>,
    /// Names of the selected objects: lines like `body Box ..` are about them.
    objs: Vec<String>,
}

impl SelLines {
    /// Statements that are about the object they name first, next to its own line.
    const ABOUT: [&'static str; 13] = [
        "water",
        "wave",
        "float",
        "particles",
        "smoke",
        "liquid",
        "force",
        "rule",
        "body",
        "cloth",
        "joint",
        "geo",
        "con",
    ];

    fn has(&self, line: &str) -> bool {
        let t = crate::text::tokens(line);
        if crate::text::key(&t).is_some_and(|k| self.keys.contains(&k)) {
            return true;
        }
        let about =
            |w: &crate::text::Tok| Self::ABOUT.contains(&crate::text::keyword(&w.text).as_str());
        t.first().is_some_and(about)
            && t.get(1).is_some_and(|n| {
                let n = crate::text::unquote(&n.text);
                self.objs.contains(&n)
            })
    }
}

/// The `code` block that `n` names, or that makes something called `n`.
fn code_named<'a>(s: &'a Scene, n: &str) -> Option<&'a kiln_ir::Code> {
    s.code.iter().find(|c| c.name == n).or_else(|| {
        if kiln_ir::select(s, n).is_ok_and(|v| !v.is_empty()) {
            return None; // an entity of its own
        }
        s.code.iter().find(|c| c.makes(n))
    })
}

/// Lines for a selector: the selected entities, what they use (mesh, materials, ramps, skin), their tracks, their
/// physics, particle and geo lines, and the `code` blocks that bend, make or are called what it names.
fn sel_keys(s: &Scene, sel: &str) -> Result<SelLines, Vec<ToolError>> {
    use crate::text::Key;
    // `render`, `world`, `type=render,world`: the one-per-scene lines
    let singles: Vec<String> = sel
        .split(',')
        .map(|p| p.trim().trim_start_matches("type=").to_lowercase())
        .collect();
    if singles
        .iter()
        .all(|p| kiln_lang::keys::shape(p) == Some(kiln_lang::keys::Shape::One))
    {
        return Ok(SelLines {
            keys: singles.into_iter().map(Key::Single).collect(),
            objs: vec![],
        });
    }
    let mut keys = std::collections::HashSet::new();
    let mut objs = vec![];
    // names of `code` blocks and of what they make are not entities of the scene
    let mut rest = vec![];
    for p in sel.split(',') {
        let c = code_named(s, p.trim());
        if let Some(c) = c {
            keys.insert(Key::Ent("code", c.name.clone()));
        }
        if c.is_none() || kiln_ir::select(s, p.trim()).is_ok_and(|v| !v.is_empty()) {
            rest.push(p);
        }
    }
    let ids = if rest.is_empty() {
        vec![]
    } else {
        kiln_ir::select(s, &rest.join(",")).map_err(|i| e1("E_SEL", i.msg, i.hint))?
    };
    for c in s.code.iter().filter(|c| !c.on.is_empty()) {
        let on =
            |p: &String| kiln_ir::select(s, p).is_ok_and(|v| v.iter().any(|i| ids.contains(i)));
        if c.on.iter().any(on) {
            keys.insert(Key::Ent("code", c.name.clone()));
        }
    }
    let add_mat = |keys: &mut std::collections::HashSet<Key>, id: Id| {
        if let Some(m) = s.material(id) {
            keys.insert(Key::Ent("mat", m.name.clone()));
            if let Some(r) = m.toon.and_then(|r| s.name_of(r)) {
                keys.insert(Key::Ent("ramp", r.1.to_string()));
            }
        }
    };
    for id in ids {
        let Some((k, name)) = s.name_of(id) else {
            continue;
        };
        let ns = crate::text::namespace(k.keyword()).unwrap_or("obj");
        keys.insert(Key::Ent(ns, name.to_string()));
        match k {
            Kind::Object => {
                objs.push(name.to_string());
                if let Some(ObjKind::Mesh(mi)) = s.object(id).map(|o| &o.kind) {
                    if let Some(me) = s.mesh(mi.mesh) {
                        keys.insert(Key::Ent("mesh", me.name.clone()));
                    }
                    for m in s.obj_mats(s.object(id).unwrap()) {
                        add_mat(&mut keys, m);
                    }
                    if let Some(sk) = mi.skin.and_then(|k| s.name_of(k)) {
                        keys.insert(Key::Ent("skin", sk.1.to_string()));
                    }
                }
            }
            Kind::Mesh => {
                if let Some(me) = s.mesh(id) {
                    for m in &me.mats {
                        add_mat(&mut keys, *m);
                    }
                }
            }
            Kind::Material => add_mat(&mut keys, id),
            _ => {}
        }
    }
    for c in &s.clips {
        for t in &c.tracks {
            if let Some((_, n)) = s.name_of(t.target) {
                if objs.iter().any(|o| o == n) {
                    keys.insert(Key::Track(c.name.clone(), format!("{n}.{}", t.prop.key())));
                }
            }
        }
    }
    Ok(SelLines { keys, objs })
}

#[cfg(test)]
mod tests {
    /// A job that is done before anybody waits for it: `wait` brings its picture all the same, once.
    #[test]
    fn a_picture_that_was_quicker_than_wait_is_handed_over() {
        let mut s = crate::Server::new(crate::Config::stub(".".into(), 0));
        let id = s.jobs.add("blender".into(), 1);
        s.jobs.set_image(id, vec![7]);
        s.jobs.finish(id, Ok("-> a.png".into()));
        for left in [vec![vec![7u8]], vec![]] {
            let (t, e) = s.call("wait", &serde_json::json!({}));
            assert!(!e && t.starts_with("no unfinished jobs\njob 1 done"), "{t}");
            assert_eq!(s.take_images(), left);
        }
    }

    /// Every job that ended since the last answer is told once, also while another one still runs, with three pictures at most.
    #[test]
    fn wait_tells_of_every_job_that_ended_once() {
        let mut s = crate::Server::new(crate::Config::stub(".".into(), 0));
        let now = serde_json::json!({"timeout": 0});
        for n in 1..=5u8 {
            let id = s.jobs.add("pt".into(), 1);
            s.jobs.set_image(id, vec![n]);
            s.jobs.finish(id, Ok(format!("-> {n}.png")));
        }
        let runs = s.jobs.add("pt".into(), 1);
        s.jobs.start(runs);
        let (t, e) = s.call("wait", &now);
        assert!(!e && (1..=5).all(|n| t.contains(&format!("-> {n}.png"))) && t.contains("\njob 6 running "), "{t}");
        assert!(t.ends_with("\npictures not shown: jobs 1,2; open their files, or wait jobs=1,2"), "{t}");
        assert_eq!(s.take_images(), [[3u8], [4], [5]]);
        let (t, _) = s.call("wait", &now);
        assert!(t.starts_with("job 6 running ") && !t.contains(" done ") && s.take_images().is_empty(), "{t}");
        s.call("wait", &serde_json::json!({"jobs": "1,2"}));
        assert_eq!(s.take_images(), [[1u8], [2]]);

        // long answers: no job is lost, and the newest one keeps what it says
        s.jobs.finish(runs, Ok(format!("-> 6.png\n{}", "older ".repeat(100))));
        let long = s.jobs.add("blender".into(), 1);
        s.jobs.finish(long, Ok(format!("-> 7.png\n{}", "newer ".repeat(400))));
        let (t, _) = s.call("wait", &now);
        assert!(t.starts_with("no unfinished jobs\njob 6 done ") && t.contains("-> 6.png; more: wait jobs=6\njob 7 done "), "{t}");
        assert!(t.contains("-> 7.png\nnewer newer") && t.contains(" bytes cut]") && !t.contains("older"), "{t}");
        assert!(s.call("wait", &serde_json::json!({"jobs": "6"})).0.contains("older older"));
        // no number at all is the same as none named
        assert!(s.call("wait", &serde_json::json!({"jobs": ","})).0.starts_with("no unfinished jobs\njob "));
    }

    /// A server does not wait for a long simulation or a long render, a terminal does.
    #[test]
    fn a_long_simulation_holds_no_server() {
        let now = |s: u64| Some((std::time::Duration::from_secs(s), "simulating liquid W, frame 3 of 9".to_string()));
        assert!(super::too_long(now(500)).is_none() && super::patience().is_none());
        super::SERVES.set(true);
        assert!(super::too_long(now(5)).is_none() && super::too_long(None).is_none());
        let e = super::too_long(now(500)).unwrap();
        let waits = super::patience();
        super::SERVES.set(false);
        assert!(waits.is_some_and(|w| w.as_secs() >= 600));
        assert!(e.code == "E_BUSY" && e.msg.contains("frame 3 of 9"), "{e:?}");
    }
}

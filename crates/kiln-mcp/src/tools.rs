//! The six tools, in frozen order with frozen descriptions (prompt-cache friendly), and the
//! server state they act on.
use crate::backend::*;
use crate::jobs::*;
use crate::out::{self, ToolError, CAP, SCENE_CAP};
use crate::project::{self, Project};
use kiln_ir::{Id, Kind, ObjKind, Scene};
use kiln_oracle::Image;
use kiln_oracle::{self as oracle, report};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;
use std::sync::Arc;
use std::time::Duration;

mod reads;
mod seqrender;
pub use seqrender::{seq_res, FINAL_SPP};

/// Tool names, in `tools/list` order.
pub const NAMES: [&str; 6] = ["scene", "edit", "inspect", "render", "wait", "run"];

/// The `tools/list` result, byte for byte (never edit in place: append-only changes keep the
/// prompt cache).
pub const TOOLS_JSON: &str = concat!(
    r#"{"tools":["#,
    r#"{"name":"scene","description":"Read the scene as .kiln text, one entity per line, stamped @rev N. open=<file.kiln|.glb|.blend> opens a project first (a new .kiln name starts a scene). since=N: only lines changed after rev N. sel: names, globs, type=/tag=/mat=.","inputSchema":{"type":"object","properties":{"open":{"type":"string"},"sel":{"type":"string"},"since":{"type":"integer"},"cursor":{"type":"integer"}}}},"#,
    r#"{"name":"edit","description":"Apply .kiln lines (newline or ; separated) as one transaction. A line naming an existing entity changes only the keys given (`obj Bottle pos=0,0,1 shadow=off`); a new name adds one. `pos+=dx,dy,dz` (also rot in degrees, scale). `rm Name`; `import \"file.glb\" at=x,y,z`; `add part=<name> k=v at=x,y,z` (inspect what=parts); `add asset=polyhaven:<id> at=x,y`, `mat M tex=polyhaven:<id>`, `world hdri=polyhaven:<id>`: CC0 models, textures, skies (inspect what=assets); `undo [N]` alone; `key Obj frame=N pos= rot= scale= vis=off interp=cubic` sets keyframes (also lens, power, color). Replies `ok rev N: changes` and `!` lines for new problems. check=fast: preview exposure, framing, support (frames=: which); image: plus its JPEG; blender: Blender render at 50% (frames=0,30,59: one sheet).","inputSchema":{"type":"object","properties":{"kiln":{"type":"string"},"check":{"type":"string","enum":["fast","image","blender"]},"frames":{"type":"string"}},"required":["kiln"]}},"#,
    r#"{"name":"inspect","description":"One line per object. what, comma-separated: bbox, contacts (support, gaps, hits), frame (framing, cut edges, occluder), exposure (luma, clip/crush), anim, color (rendered vs material colour), render (engine, samples, view), all, parts, assets (catalogs; sel=words), help. Default bbox,contacts,frame for visible meshes. frames=0,30,59: world pos/rot per frame. sel: selector. frame: timeline frame. image=true adds a small JPEG.","inputSchema":{"type":"object","properties":{"sel":{"type":"string"},"what":{"type":"string"},"frame":{"type":"integer"},"frames":{"type":"string"},"image":{"type":"boolean"},"cursor":{"type":"integer"}}}},"#,
    r#"{"name":"render","description":"Render into renders/. mode: fast (EEVEE-like), pt (Cycles-like), blender. Default: scene mode, else fast/pt if they keep all, or blender. frames: `12`, `0..59` or `0,30` (default first). A range gives MP4, else PNGs. res: WxH or N%. pt/blender: a job id for wait (wait=true: the result). inline=true adds one JPEG. stills=0,30: PNGs beside an MP4 (pt: 256+ spp). finish=a.kiln: its comp lines on an edit.","inputSchema":{"type":"object","properties":{"mode":{"enum":["fast","pt","blender"]},"engine":{"enum":["cycles","eevee"]},"denoise":{"enum":["oidn","kiln","off"]},"frames":{"type":"string"},"res":{"type":"string"},"out":{"type":"string"},"inline":{"type":"boolean"},"stills":{"type":"string"},"finish":{"type":"string"},"wait":{"type":"boolean"}}}},"#,
    r#"{"name":"wait","description":"Block until jobs finish or timeout s pass (default 600), then one line per job. jobs: ids like `2,3` (default all unfinished).","inputSchema":{"type":"object","properties":{"jobs":{"type":"string"},"timeout":{"type":"integer"}}}},"#,
    r#"{"name":"run","description":"code: a bpy snippet run in warm headless Blender with the scene loaded, print() what you need (2 KB cap); changes last until the next render (keep them: edit). Or code=`plugin:<name>[.<op>] {json args}`: a plugin from scene open's list (args.sel = selector), one transaction, replied like edit.","inputSchema":{"type":"object","properties":{"code":{"type":"string"},"check":{"type":"string","enum":["fast","image"]}},"required":["code"]}}"#,
    r#"]}"#
);

/// Server instructions (sent once at `initialize`).
pub const INSTRUCTIONS: &str = "Kiln builds 3D scenes and videos as text. Loop: scene open=<file> (read once) -> edit .kiln lines (check=blender to see the look) -> inspect for numbers -> render for finals (no mode = the scene's) -> wait. New scenes render pt (best quality): ask the user once at the start whether best or fast (10-40x quicker) is needed; nobody to ask: go on with best; already said: do that. Z up, metres, degrees. Colour numbers are linear, #rrggbb is sRGB; view AgX (default) turns bright saturated colour pastel, render view=Standard keeps it vivid. After context compaction read PROJECT.kiln.md next to the scene, then scene since=<rev>. Video edits (shots, titles, images, music): strip/sound lines, inspect what=seq.";

/// Samples per pixel of a `render mode=fast` final (`RenderRequest::fast_final`). The render worker
/// measured fast vs EEVEE at 32: toon .985, motion .993, character .988 (1 sample: .954-.989).
pub const FAST_FINAL_SPP: u32 = 32;

/// How long the first reply of a pt film waits for the frames its time is measured on.
const FIRST_FRAMES: Duration = Duration::from_secs(90);

/// Seconds `render wait=true` blocks.
const BLOCK_S: u64 = 600;

/// `inspect what=help`: a short index plus the keys of the common statements (P2 room rm6
/// read 9.7 KB of help at call 1, carried every turn after, and still probed `X foo=1` three
/// times for key lists); `sel=<topic>[,..]` gives the full text of those topics.
///
/// ```
/// let t = kiln_mcp::tools::help(None);
/// assert!(t.len() < 3500 && t.contains("\nmat: ") && t.contains("\nlight: "), "{t}");
/// assert!(kiln_mcp::tools::help(Some("bbox,seq")).starts_with("bbox: "));
/// assert!(kiln_mcp::tools::help(Some("all")).len() > 5000);
/// ```
pub fn help(sel: Option<&str>) -> String {
    let blocks = [
        ("seq", crate::seqcheck::SEQ_HELP.to_string()),
        ("geo", kiln_lang::geo::help()),
        ("comp", kiln_lang::comp::help()),
        ("code", kiln_code::CARD.trim_end().to_string()),
    ];
    let topic = |l: &str| l.split([':', ' ', '(']).next().unwrap_or("").to_string();
    match sel.map(str::trim).filter(|s| !s.is_empty()) {
        Some("all" | "full" | "*") => format!(
            "{INSPECT_HELP}\n{}",
            blocks
                .iter()
                .map(|b| b.1.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        ),
        Some(q) => {
            let mut out = vec![];
            for w in q.split(',').map(str::trim) {
                if let Some(b) = blocks.iter().find(|b| b.0 == w) {
                    out.push(b.1.clone());
                } else if let Some(k) = statement_keys(w) {
                    out.push(format!("{w}: {k}"));
                } else {
                    out.extend(
                        INSPECT_HELP
                            .lines()
                            .filter(|l| topic(l) == w)
                            .map(str::to_string),
                    );
                }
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
                "{}\nwhat= topics: {} seq geo comp code (inspect what=help sel=<topic>,.. for each one's fields; sel=all: everything)\nKeys per statement (edit lines; unknown keys are errors):",
                INSPECT_HELP.lines().next().unwrap_or(""),
                names.join(" ")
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

/// The valid keys of a statement (`mat`, `light`, ...), as kiln-lang lists them in errors.
pub fn statement_keys(kw: &str) -> Option<String> {
    let probe = match kw {
        "world" | "render" | "timeline" | "scene" => format!("{kw} zz_probe=1"),
        "light" => "light K point zz_probe=1".to_string(),
        _ => format!("{kw} K zz_probe=1"),
    };
    let es = kiln_lang::seq::parse_doc(&probe).err()?;
    let e = es.iter().find(|e| e.msg.contains("zz_probe"))?;
    let h = e.hint.split("valid: ").nth(1)?;
    // keys the renderer worker is still adding (not offered to agents yet)
    let soon = |k: &&str| !(*k == "bevel" || *k == "fog" || k.starts_with("fog_"));
    let h = h.split("; x=").next().unwrap_or(h).trim();
    Some(h.split(' ').filter(soon).collect::<Vec<_>>().join(" "))
}

/// The full `inspect what=help sel=all` text: what each check reports (kept out of `tools/list`).
pub const INSPECT_HELP: &str = "inspect: one line per object; metres, % of frame.
bbox: bb=min..max size=x,y,z (world).
contacts: on X (support), hangs on X (+y) (touching a wall/ceiling, nothing below), floats G above X / sunk D into X, nothing below; hits = intersecting objects.
frame: % of frame, centre c=x,y in % from top-left, visible %, occluder, cut edges, camera distance.
subject (frame, checks): the in-frame objects minus the set (floors, walls, table tops) or sel=: centre, offset from frame centre, fill %, cut edges, camera pitch, horizon % from top (negative: no sky).
light lands (frame, sel=<light>): % of the view the light reaches, the most lit objects (% of each lit, centre in frame %, world point), what shades the rest (casters, own far side, outside a spot/area beam).
exposure: fast render luma mean and p5/p50/p95, clip/crush % (frame, then per object).
anim: keys and motion (path, span) or static; frames=0,30,59 gives evaluated world pos/rot per frame, cameras too.
keys: each clip (source, objects, range) and per object the clip moving it and every track: keys, range, interpolation, values at up to 5 keys (rotations as XYZ Euler °), how a rotation spins or swings. Many objects: counts only; sel= gives values.
rot (frames=, default 5 across the timeline): per object the rotation mode (euler / quaternion keys), parent, local rot ° and quaternion w,x,y,z, world rot °; skin joints also pose (rotation from rest, Blender pose bone).
joints (frames=, sel= joints or the rig/mesh): each skin joint's world head and tail (child joint head) and length per frame, Blender matrix_world @ pose_bone.head/tail.
mesh: verts, distinct points, tris, dims (Blender dimensions), world bounds, materials (sel=); planes (or mesh with sel= of up to 4): the distinct world x/y/z of the vertices (wall openings, steps) and a small mesh's points.
lineart: lineart lines with every setting (radius, crease °, edges, material, source; Blender Line Art, mode=blender only) and outline= objects grouped by thickness and ink.
color: rendered vs material base colour per object, final renderer at thumbnail size; ! washed out / dark / blown.
light: the lights (or sel=): aim, where each lands, power, colour and level at the subject as % of the key.
mat: .kiln line of each material (sel= material or object names); toon ones also their ramp, Blender graph and band coverage.
tex: each material image (sel= materials): size, opaque %, the shape its alpha draws (disc, ring, N-point star, N-gon, rect), top/bottom colour. `tex <name> star points=5 inner=0.4 fill=#ff4fa0 fill2=#9e2f5f` writes tex/<name>.png (shapes rect w,h,round / disc r / ring r,inner / star r,inner,points / poly r,sides; fill2: top-to-bottom gradient; bg default transparent); `mat X base_tex=<name>` uses it. Flat meshes: `mesh M star|poly|rrect` (r inner points / r sides / w h round).
all: bbox,contacts,frame,exposure,anim (color renders a frame, so ask for it by name).
parts: the parts catalog for edit `add part=`; sel=<part> gives its slots and params.
render: engine, resolution, samples per engine (cycles uses 128 while samples is unset), view/look, bloom, world.
toon: `mat X toon=3` (2..8 bands) makes ramp toon3 with band edges fitted to the scene's lights; rim=0.3 adds a lit silhouette band. Edits report each toon ramp's band coverage. Light temp=3200 (kelvin) tints its colour.
dof: cam X focus=<object> fstop=2.8 focuses on the object (distance set from the view; focus=<metres> goes back to a distance).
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
    /// The CC0 asset library (`crate::assets`): cache and fetcher.
    pub assets: crate::assets::Lib,
}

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
    render: Lazy<NativeWork>,
    bridge: Lazy<BridgeWork>,
    render_name: String,
    render_engine: String,
    bridge_name: String,
    blender: Result<(), String>,
    cwd: PathBuf,
    looks: bool,
    assets: Arc<crate::assets::Lib>,
    /// Inline JPEGs for the current tool result (`render inline=true`), taken by the transport.
    images: Vec<Vec<u8>>,
    /// Plugins of the open project (`run code=plugin:...`).
    plugins: Option<crate::plugins::Plugins>,
    /// Engine of the last `render mode=blender` (the engine `edit check=blender` previews with).
    last_engine: Option<kiln_ir::Engine>,
    /// What replies already said, and the last fix block ([`crate::digest`]).
    digest: crate::digest::Digest,
}

type R = Result<String, Vec<ToolError>>;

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

impl Server {
    /// New server.
    pub fn new(c: Config) -> Server {
        let jobs = Arc::new(Jobs::default());
        Server {
            proj: None,
            render: render_worker(c.render, jobs.clone()),
            bridge: bridge_worker(c.bridge, jobs.clone()),
            jobs,
            render_name: c.render_name,
            render_engine: c.render_engine,
            bridge_name: c.bridge_name,
            blender: c.blender,
            cwd: c.cwd,
            looks: c.looks,
            assets: Arc::new(c.assets),
            images: vec![],
            plugins: None,
            last_engine: None,
            digest: Default::default(),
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

    /// Call a tool: `(text, is_error)`.
    pub fn call(&mut self, tool: &str, a: &Value) -> (String, bool) {
        self.images.clear();
        let r = match tool {
            "scene" => self.t_scene(a),
            "edit" => self.t_edit(a),
            "inspect" => self.t_inspect(a),
            "render" => self.t_render(a),
            "wait" => self.t_wait(a),
            "run" => self.t_run(a),
            _ => Err(e1(
                "E_ARG",
                format!("unknown tool '{tool}'"),
                NAMES.join(", "),
            )),
        };
        match r {
            // inspect answers what was asked; only its motion block is digested (t_inspect)
            Ok(t) if matches!(tool, "edit" | "render" | "wait") => {
                let mut dg = std::mem::take(&mut self.digest);
                let proj = &mut self.proj;
                let t = dg.apply(&t, &mut |e| proj.as_mut().is_some_and(|p| p.dry_edit(e)));
                self.digest = dg;
                (t, false)
            }
            Ok(t) => (t, false),
            Err(e) => (out::errors(&e), true),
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
            Some("glb") | Some("gltf") => p.with_extension("kiln"),
            _ => p.clone(),
        };
        if let Some(pr) = &self.proj {
            let same = std::fs::canonicalize(&pr.path).ok() == std::fs::canonicalize(&kiln).ok();
            if same && kiln.exists() {
                return Ok(String::new());
            }
        }
        let (mut pr, mut note) = Project::open(&p).map_err(|e| vec![e])?;
        pr.looks = self.looks;
        pr.assets = self.assets.clone();
        self.digest.reset();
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
        {
            note += "\n";
            note += &l;
        }
        note += &crate::look::glow_note(&pr.scene);
        note += &crate::texinfo::shape_lines(&pr.scene, &pr.dir);
        if self.looks {
            note += "\n";
            note += &crate::look::look_hint(&pr.scene);
        }
        if let Err(why) = &self.blender {
            note += &format!(
                "\n! no Blender ({why}): mode=blender and bpy run are off; finals use mode=pt"
            );
        }
        let pl = crate::plugins::Plugins::discover(&pr.dir);
        let line = pl.line();
        if !line.is_empty() {
            note += "\n";
            note += &line;
        }
        self.plugins = Some(pl);
        self.proj = Some(pr);
        Ok(note)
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
        self.jobs.get(&[]).iter().map(|j| j.line()).collect()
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
        let jobs = self.job_lines();
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        let (mut text, touched) = match pr.edit(&src)? {
            None => (format!("unchanged @rev {}", pr.scene.rev), vec![]),
            Some(c) => {
                pr.save(&jobs).map_err(|e| vec![e])?;
                let mut t = format!("ok rev {}: {}", c.rev, c.summary);
                // the preset this edit switched to
                if pr.looks
                    && src.contains("look=")
                    && crate::look::preset_stmts(&crate::text::statements(&src), &pr.scene)
                        .1
                        .is_some()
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
                    t += &crate::geolower::stat_lines(&st);
                }
                for n in &c.notes {
                    t += "\n";
                    t += n;
                }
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
        Ok(text)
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
                let req = FrameReq {
                    mode: NativeMode::Fast,
                    w,
                    h,
                    spp: 1,
                    denoise: Default::default(),
                };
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
            .then(|| (sc.timeline.start + sc.timeline.end) / 2)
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
            FrameReq {
                mode: NativeMode::Fast,
                w,
                h,
                spp: 1,
                denoise: Default::default(),
            },
            Some(png),
        ) {
            Ok(d) => {
                let e = d.image.as_ref().map(|i| oracle::exposure(i, None));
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
            (0..geo.insts.len()).collect()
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
            l += &report::support(&geo, oracle::support(&geo, i));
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
                "frame" | "framing" | "occlusion" => want[2] = true,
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
                    early.push(out::clip(&self.assets.search(&q), CAP));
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
                x => return Err(e1(
                    "E_ARG",
                    format!("unknown check '{x}'"),
                    "what: bbox, contacts, frame, exposure, anim, color, light, mat, tex, render, keys, rot, joints, mesh, planes, lineart, seq (the video edit), comp, all, parts, help",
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
            .unwrap_or(scene.timeline.start);
        let geo = pr.geo(&scene, frame);
        let cam = pr.camera(&scene, &geo, frame);
        let anim = pr.anim(&scene);
        let dir = pr.dir.clone();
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
                .collect(),
            None if lights => scene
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
        let ids: Vec<Id> = if lights {
            ids.into_iter()
                .filter(|id| {
                    scene
                        .object(*id)
                        .is_some_and(|o| matches!(o.kind, ObjKind::Light(_)))
                })
                .collect()
        } else {
            ids
        };
        let pose_at: Vec<(i32, std::collections::HashMap<Id, kiln_ir::math::Mat4>)> = poses
            .iter()
            .flatten()
            .map(|f| (*f, anim.pose(&scene, *f as f32)))
            .collect();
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
            if want[2] {
                // `sel=` names the subject; else the in-frame objects minus the set
                let sj = match &sel {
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
                FrameReq {
                    mode: NativeMode::Fast,
                    w,
                    h,
                    spp: 1,
                    denoise: Default::default(),
                },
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
            let inst = geo.inst(id);
            let mut parts: Vec<String> = vec![];
            let wpos = geo
                .world
                .get(&id)
                .map(|m| [m[0][3] as f32, m[1][3] as f32, m[2][3] as f32]);
            if want[0] {
                parts.push(match inst {
                    Some(k) => report::bbox(&geo.insts[k].bb),
                    None => format!("pos={}", wpos.map(report::v3).unwrap_or_default()),
                });
            }
            if want[1] {
                if let Some(k) = inst {
                    let s = oracle::support(&geo, k);
                    let sunk_in = match &s {
                        oracle::Support::Sunk(j, _) => Some(*j),
                        _ => None,
                    };
                    let mut hits = oracle::intersections(&geo, k);
                    hits.retain(|(j, _)| Some(*j) != sunk_in);
                    let mut c = report::support(&geo, s);
                    let h = report::hits(&geo, &hits);
                    if !h.is_empty() {
                        c += " ";
                        c += &h;
                    }
                    // frames=: support at each (v7 character: 6 bpy runs measured the lowest
                    // vertex per frame after a hip-bob change)
                    if !pose_at.is_empty() {
                        let each: Vec<String> = pose_at
                            .iter()
                            .map(|(f, _)| {
                                let g = pr.geo(&scene, *f);
                                let t = g
                                    .inst(id)
                                    .map(|k| report::support(&g, oracle::support(&g, k)))
                                    .unwrap_or_else(|| "-".into());
                                format!("f{f} {t}")
                            })
                            .collect();
                        // the same at every frame: the one value is enough
                        if each.iter().any(|x| {
                            x.split_once(' ').map(|p| p.1) != each[0].split_once(' ').map(|p| p.1)
                        }) {
                            c = each.join(" | ");
                        }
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
                        let mut t = if want[2] {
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
                        .push(match wpos.and_then(|p| c.project(p)) {
                            Some((u, v, d))
                                if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) =>
                            {
                                format!(
                                    "c={},{} dist={}",
                                    report::num(u * 100.0, 0),
                                    report::num(v * 100.0, 0),
                                    report::num(d, 2)
                                )
                            }
                            Some(_) => "out of frame".into(),
                            None => "behind cam".into(),
                        }),
                    _ => {}
                }
            }
            if want[4] {
                match pose_at.as_slice() {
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
            }
            // lights: where they point (agent test v3 product: 8 calls of bpy probing for this)
            if let (ObjKind::Light(l), Some(m)) = (&o.kind, geo.world.get(&id)) {
                if l.kind != kiln_ir::LightKind::Point {
                    let d = [-m[0][2] as f32, -m[1][2] as f32, -m[2][2] as f32];
                    let mut t = report::aim(d);
                    if let (false, Some(p)) = (l.kind == kiln_ir::LightKind::Sun, wpos) {
                        let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt().max(1e-9);
                        let d = [d[0] / n, d[1] / n, d[2] / n];
                        t += &match geo.ray(p, d, 1e4, oracle::RayOpts::default()) {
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
                }
                // power and level against the key (what a fill or rim adds)
                if let Some(t) = crate::look::light_level(&scene, &o.name) {
                    parts.push(t);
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
            let cap = if pose_at.is_empty() { CAP } else { SCENE_CAP };
            if !lines.is_empty() && used + line.len() + 1 > cap {
                break;
            }
            used += line.len() + 1;
            lines.push(line);
            i += 1;
        }
        if ids.is_empty() {
            lines.push("no objects selected".into());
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
        let png = s(m, "out")?.is_some_and(|o| o.to_lowercase().ends_with(".png"));
        let [w, _] = resolution(&pr.scene, Some(&res)).map_err(|e| vec![e])?;
        let [full, _] = resolution(&pr.scene, None).map_err(|e| vec![e])?;
        Ok((!clip || png) && !m.contains_key("spp") && w * 2 <= full)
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
        // mode=pt` on an eevee scene and a no-mode render went fast). New scenes say pt
        // themselves, so what pt has no use for (toon, ink, flat) and small looks at work in
        // progress stay quick; `mode=pt` on the call forces it
        let t = match pr.scene.render.mode {
            kiln_ir::Mode::Fast => "fast",
            kiln_ir::Mode::Pt => "pt",
            kiln_ir::Mode::Blender => "",
        };
        if native && t == "pt" && engine.is_none() {
            let why = crate::look::fast_look(&pr.scene)
                .map(|w| format!("{w}; mode=pt forces pt"))
                .or(small.then(|| "small still; full size renders pt".to_string()));
            if let Some(why) = why {
                *route = format!("\nroute: native fast ({why})");
                return ("fast".into(), None);
            }
        }
        if native && !t.is_empty() && engine.is_none() {
            *route = format!("\nroute: native {t} (scene render mode={t})");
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

    fn t_render(&mut self, a: &Value) -> R {
        let m = args(
            a,
            &[
                "mode", "engine", "frames", "res", "out", "inline", "stills", "wait", "spp",
                "denoise", "finish",
            ],
        )?;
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
        let mut route = String::new();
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
            Some(x) => (x, engine),
            None => {
                let small = self.small_still(m)?;
                self.auto_mode(engine, small, &mut route)
            }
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
            // no mode on a video edit = its final MP4 (kiln-seq renders the shots natively either
            // way); only an explicit mode=fast is the quick contact sheet
            let mode = if auto { "pt" } else { mode.as_str() };
            return self.render_seq(m, mode, inline, block);
        }
        if m.contains_key("finish") {
            return Err(e1(
                "E_ARG",
                "finish= is for a video edit",
                "a scene runs its own comp lines; for finished frames: edit `strip f images=frames frames=1..N`, then render finish=shot.kiln",
            ));
        }
        let pr = self.proj.as_mut().ok_or_else(no_project)?;
        let mut sc = pr.scene.clone();
        if let Some(n) = spp {
            sc.render.spp = n;
            sc.render.spp_set = true;
        }
        let scene = Arc::new(sc);
        let fast_spp = spp.unwrap_or(FAST_FINAL_SPP);
        let engine = engine.unwrap_or_else(|| crate::look::default_engine(&scene));
        let fr = match s(m, "frames")? {
            Some(f) => frames(&f).map_err(|e| vec![e])?,
            None => vec![scene.timeline.start],
        };
        let res = resolution(&scene, s(m, "res")?.as_deref()).map_err(|e| vec![e])?;
        let out_arg = s(m, "out")?;
        // frames that are not one contiguous run (0,30,59) are looks, not a clip: PNGs
        let gappy = fr.windows(2).any(|w| w[1] != w[0] + 1);
        let want_mp4 = out_arg
            .as_deref()
            .is_some_and(|o| o.to_lowercase().ends_with(".mp4"));
        if gappy && want_mp4 {
            return Err(e1(
                "E_ARG",
                "an MP4 needs one contiguous frame range",
                "frames=0..59 for the video, or out=<name>.png for separate frames",
            ));
        }
        let still = fr.len() == 1
            || gappy
            || out_arg
                .as_deref()
                .is_some_and(|o| o.to_lowercase().ends_with(".png"));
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
        let out = match out_arg {
            Some(o) => pr.dir.join(o),
            None => pr.dir.join("renders").join(format!(
                "r{}_{mode}{eng_tag}_{tag}.{}",
                scene.rev,
                if still { "png" } else { "mp4" }
            )),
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
            .map(|l| format!("\n{l}"))
            .unwrap_or_default()
            + &route;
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
        match mode.as_str() {
            "fast" => {
                let d = native_job_or_inline(
                    &mut self.render,
                    &scene,
                    &dir,
                    fr,
                    FrameReq {
                        mode: NativeMode::Fast,
                        w: res[0],
                        h: res[1],
                        spp: fast_spp,
                        denoise: Default::default(),
                    },
                    out,
                    !still,
                    None,
                    inline,
                    stills.clone(),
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
                Ok(format!(
                    "done fast {} ({}) {n}f {size} {fast_spp}spp {}ms {}{note}{stopped}{tail}{dl}",
                    d.engine,
                    d.backend,
                    report::num(d.ms, 0),
                    done_txt(&dir, &d.files, &stills)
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
                let what = format!(
                    "pt {} ({}) {n}f {size}",
                    self.render_engine, self.render_name
                );
                let id = self.jobs.add(what.clone(), n);
                let timed = !still && n >= crate::jobs::FILM_MIN;
                if timed {
                    self.jobs.film(id, film);
                }
                let spp = scene.render.spp.max(1);
                let denoise = denoise.unwrap_or(scene.render.denoise);
                native_job_or_inline(
                    &mut self.render,
                    &scene,
                    &dir,
                    fr,
                    FrameReq {
                        mode: NativeMode::Pt,
                        w: res[0],
                        h: res[1],
                        spp,
                        denoise,
                    },
                    out.clone(),
                    !still,
                    Some(id),
                    inline,
                    stills,
                    review,
                )
                .map_err(|e| vec![ToolError::from(e)])?;
                // the time a film takes, before it is spent: measured on its first frames
                let first = timed
                    .then(|| self.jobs.first_frames(id, FIRST_FRAMES))
                    .flatten()
                    .filter(|j| !j.finished());
                let est = first.as_ref().map(|j| {
                    match j.film.as_ref().and_then(|f| f.line(n)) {
                        Some(l) => format!("\n{l}. Too long for the user? the same frames with mode=fast stop this film"),
                        None => format!("\npt, {n} frames, not started yet: `wait jobs={id} timeout=60` tells how long"),
                    }
                });
                // a film longer than `wait=true` waits: say so now instead of in 10 minutes
                let long = first
                    .as_ref()
                    .and_then(|j| j.film.as_ref()?.frame)
                    .is_some_and(|(s, _)| s * n as f64 > BLOCK_S as f64);
                if let (true, true, Some(est)) = (block, long, &est) {
                    let j = self.jobs.get(&[id]).first().map(|j| j.line());
                    return Ok(j.unwrap_or_default() + est + &dl);
                }
                if block {
                    return Ok(self.block_on(id) + &dl);
                }
                let dl = est.unwrap_or_default() + &dl;
                Ok(format!(
                    "job {id} {what} spp={spp} -> {}; wait jobs={id}{dl}",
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
                self.bridge.send(BridgeWork::Render {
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
                    },
                    job: id,
                });
                if block {
                    return Ok(self.block_on(id) + &dl);
                }
                Ok(format!(
                    "job {id} {what} -> {}; wait jobs={id}{dl}",
                    rel(&dir, &out)
                ))
            }
        }
    }

    /// `render wait=true`: wait (up to 600 s) for job `id`, then answer like `wait jobs=id`.
    fn block_on(&mut self, id: u32) -> String {
        let js = self.jobs.wait(&[id], Duration::from_secs(BLOCK_S));
        let done: Vec<u32> = js.iter().filter(|j| j.finished()).map(|j| j.id).collect();
        self.images = self.jobs.take_images(&done);
        if let Some(pr) = &self.proj {
            let _ = pr.touch_state(&self.job_lines());
        }
        let lines: Vec<String> = js.iter().map(|j| j.line()).collect();
        out::clip(&lines.join("\n"), CAP)
    }

    fn t_wait(&mut self, a: &Value) -> R {
        let m = args(a, &["jobs", "timeout"])?;
        let timeout = int(m, "timeout")?.unwrap_or(600).clamp(0, 3600) as u64;
        let ids: Vec<u32> = match s(m, "jobs")? {
            Some(j) if !j.trim().is_empty() => j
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
            _ => self.jobs.open(),
        };
        if ids.is_empty() {
            let all = self.jobs.get(&[]);
            let mut t = "no unfinished jobs".to_string();
            for j in all.iter().rev().take(3).rev() {
                t += "\n";
                t += &j.line();
            }
            return Ok(t);
        }
        let known: Vec<u32> = self.jobs.get(&[]).iter().map(|j| j.id).collect();
        if let Some(bad) = ids.iter().find(|i| !known.contains(i)) {
            return Err(e1(
                "E_ARG",
                format!("no job {bad}"),
                format!("jobs: {known:?}"),
            ));
        }
        let js = self.jobs.wait(&ids, Duration::from_secs(timeout));
        let done: Vec<u32> = js.iter().filter(|j| j.finished()).map(|j| j.id).collect();
        self.images = self.jobs.take_images(&done);
        let lines: Vec<String> = js.iter().map(|j| j.line()).collect();
        if let Some(pr) = &self.proj {
            let _ = pr.touch_state(&self.job_lines());
        }
        Ok(out::clip(&lines.join("\n"), CAP))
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
        let committed = pr.commit_scene(ap.scene);
        #[cfg(feature = "plugins")]
        if committed.is_err() {
            ap.written.undo();
        }
        let (mut text, touched) = match committed? {
            None => (format!("unchanged @rev {}{log}", pr.scene.rev), vec![]),
            Some(c) => {
                pr.save(&jobs).map_err(|e| vec![e])?;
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
        job,
        reply: inline.then_some(tx),
        review,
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
        FrameReq {
            mode,
            w,
            h,
            spp,
            denoise: scene.render.denoise,
        },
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

/// The render thread's answer to an inline call: bounded, so a render queued ahead that waits on
/// a busy GPU can't hang the tool call (`E_BUSY`).
fn inline_reply<T>(
    rx: &std::sync::mpsc::Receiver<Result<T, BackendError>>,
) -> Result<T, BackendError> {
    use std::sync::mpsc::RecvTimeoutError;
    let wait = crate::jobs::GpuLocks::wait_from_env();
    match rx.recv_timeout(wait + Duration::from_secs(600)) {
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
        job: None,
        reply: Some(tx),
        review: None,
    });
    inline_reply(&rx)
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
    const ABOUT: [&'static str; 8] = [
        "particles",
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
        .all(|p| crate::text::SINGLES.contains(&p.as_str()))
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

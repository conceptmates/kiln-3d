//! `inspect what=help sel=<word>`: what each kind of line is for, with an example that runs as it is in a new scene.
//! An agent only uses what the help names: physics and particles were in the language for a day and no agent could find
//! them. So every word a line can start with has a topic here, and a test walks the grammar to keep it so.
use crate::tools::statement_keys;

/// One topic: at most about 120 tokens of `about` and `example` together.
pub struct Topic {
    /// The word, then other words an agent may ask with.
    pub names: &'static [&'static str],
    pub about: &'static str,
    /// Lines for a new scene (it has `Cam` and the light `Key`); empty when there is nothing to show.
    pub example: &'static str,
}

const fn t(names: &'static [&'static str], about: &'static str, example: &'static str) -> Topic {
    Topic {
        names,
        about,
        example,
    }
}

/// The index: words by what an agent wants to do.
pub const INDEX: &[(&str, &str)] = &[
    (
        "things",
        "obj mesh mat shader graph paint strands tex ramp geo code import add presets",
    ),
    (
        "light, air, picture",
        "light world pano fog bloom comp effects finish lineart render layers",
    ),
    ("camera", "cam move shot"),
    ("motion", "clip track key skin bone pose ik con"),
    (
        "simulated",
        "physics body cloth joint wind particles force rule smoke liquid water wave float",
    ),
    ("film", "timeline seq strip sound time tune"),
    ("a real film, photo or anime to follow", "ref"),
    ("file", "scene extra rm undo try use save game"),
];

pub const TOPICS: &[Topic] = &[
    t(
        &["scene"],
        "the scene's name. `scene open=<file>` starts or opens one; every edit is a revision (@rev N).",
        "",
    ),
    t(
        &["extra"],
        "keeps JSON of your own in the file: a name and a value.",
        "extra note {\"by\":\"me\"}",
    ),
    t(
        &["rm", "remove", "delete"],
        "takes things out: `rm Ball`, `rm mat Gold`, `rm bloom`, `rm comp grain`.",
        "",
    ),
    t(
        &["undo", "redo"],
        "`undo` alone in an edit takes your last edit back, `undo 3` the last three; what others changed in the file stays. \
         `undo to=5`: all as in rev 5.",
        "",
    ),
    t(
        &["import", "glb", "gltf", "fbx", "bvh", "stl", "ply", "blend"],
        "`import \"model.glb\" at=1,0,0` brings a glb gltf fbx obj stl ply or bvh file in; scale= and up=y|z when its size or \
         stand is wrong. `import \"walk.bvh\" onto=Hero` moves a character of the scene. `scene open=` also reads .blend.",
        "",
    ),
    t(
        &["metahuman", "dna", "expression"],
        "`import \"Ada.dna\" face=smile,0.6` brings a MetaHuman's meshes with that expression, face=\"0:rest 12:smile 40:rest\" \
         moves it (frame:pose). rest smile laugh sad angry surprised blink, or controls of its rig: smile+jawOpen,0.3. \
         People made by Kiln have face= too: `add part=person name=Mia face=smile`.",
        "",
    ),
    t(
        &["try", "use", "versions", "variants"],
        "versions side by side, the scene stays: each `try <name>:` starts one, its lines follow. `use 2` takes one, \
         `use 1` later swaps it. `try cams of=<obj>`: its usual shots. Last line `use all out=box_*.glb game`: as files.",
        "mesh box cube size=1\nobj Box mesh=box\nlight Sun sun strength=3 rot=40,0,30\ntry noon: light Sun strength=6\n\
         try dusk: light Sun strength=1 temp=2500 rot=80,0,40",
    ),
    t(
        &["game", "export", "engine", "unreal", "unity", "godot", "threejs", "lod", "draw_calls", "lag", "small_file"],
        "the scene as one light .glb for an engine: `use scene out=car.glb game base`. Then, as the reply says: many draw \
         calls: one. Wide place: cell=32 lod=3. Too many triangles: tris=5000. Too many MB: tex=1024 small. Web page \
         (three.js): for=three. To bump into: solid=box. Dark corners: bake=shade, all light: bake=light. A door that opens: keep=door:Door*.",
        "",
    ),
    t(
        &["add", "part", "asset", "assets", "furniture"],
        "brings something ready-made in: part= (what=parts; part=person: people), asset=polyhaven:<id> (what=assets), \
         preset=<particle effect> (sel=presets), lib=<own thing> (sel=save). cover=Ground spreads many parts over it.",
        "add part=mug at=0,0,0\nadd preset=embers",
    ),
    t(
        &["timeline", "frames", "fps"],
        "the frames of the scene and how many a second; bakes and films cover them.",
        "timeline fps=24 frames=1..96",
    ),
    t(
        &["render", "quality", "exposure", "shutter", "blur", "motion_blur"],
        "how the picture is made. mode=fast: quick, set in new scenes; pt: best, light bounces, slower; blender. shutter=0.5: motion blur of half a frame. \
         far=auto: what is far once, as a picture. \
         exposure in stops; not set, or auto: the camera measures it when the lamps do not fit.",
        "render mode=pt res=1280x720 exposure=0.3 shutter=0.5",
    ),
    t(
        &["bloom", "glow"],
        "light spreads round what is brighter than threshold.",
        "bloom threshold=1 strength=0.3 size=0.5",
    ),
    t(
        &["world", "sky", "background", "hdri", "environment", "sunset", "daylight"],
        "what surrounds the scene and lights it from all sides: a colour, or a sky picture (what=assets sel=hdri sunset, \
         then `world hdri=polyhaven:<id>`), or a photo: 360° pano=<link or file>, ordinary photo=<link or file> (sel=phone).",
        "world color=0.5,0.6,0.8 strength=0.6",
    ),
    t(
        &["pano", "360", "backplate"],
        "a place from one 360 picture: `world pano=` polyhaven:<id> (what=assets sel=hdri), a link, a file or a film (.mp4), with its light. \
         ground= is how high the camera stood: things at z=0 stand on it; without it all is far away. dome= metres to \
         where trees rise, pano_at=x,y the spot, rot=0,0,90 turns it. Your own: `cam pano=equirect`.",
        "world pano=\"field.exr\" ground=1.6",
    ),
    t(
        &["phone", "snapshot"],
        "a place from one ordinary photo, a phone's too: `world photo=beach.jpg horizon=0.45`, a link or a file, with its \
         light and a camera that fits it. horizon= eye level (0 top, 1 bottom), lens= its mm, ground= how high it was held \
         (1.6): things at z=0 stand on it; depth=<.npz of a depth program>: they go behind what stands in it. All round: pano=.",
        "",
    ),
    t(
        &["fog", "mist", "haze", "beam", "beams", "shaft", "shafts", "godrays", "volumetric", "atmosphere"],
        "world fog= per metre: 0.01 haze, 0.1 thick; fog_min= fog_max= box it. Pale far mountains: \
         fog=0.0002, light blue fog_color, no fog_height. Beams: spot or sun past what throws a \
         shadow. Mist bank: mat Mist volume=0.3 volume_soft=1 on a flat ball.",
        "world color=0,0,0.05 fog=0.05 fog_aniso=0.6\nlight Beam spot power=3000 pos=-3,1,4 rot=0,-40,0",
    ),
    t(
        &["light", "lamp", "sun", "spot", "area", "gobo", "blinds"],
        "point, sun, spot or area. power in W (sun: strength), temp= kelvin, bigger size/radius/angle = softer shadow; \
         A new one aims at the subject, or aim=<obj>; power=auto suits it. `light Key pattern=window aim=Bottle` (blinds, leaves, none) throws that shadow on it.",
        "light Sun sun strength=3 temp=5000 angle=2 rot=50,0,-30\nlight Fill area power=60 size=2 pos=3,-2,2 rot=60,0,50",
    ),
    t(
        &["lineart", "outline", "ink", "toon"],
        "drawn lines: outline= on an obj (metres, any mode), or `lineart` for inner edges (Blender's Line Art, mode=blender). \
         Flat colour bands: `mat X toon=3`.",
        "mesh ball sphere r=0.4\nmat Ink base=0,0,0 unlit=true\nmat Cel base=0.8,0.2,0.1 toon=3\n\
         obj Ball mesh=ball mat=Cel outline=0.005 ink=Ink",
    ),
    t(
        &["effects", "grade", "vignette", "grain", "flare", "halation", "lens_effects", "post", "match", "palette"],
        "`comp` lines work on the picture in order: exposure hsv color_balance curves blur vignette grain flare halation \
         glare. sel=comp: every one with its keys. `comp Match grade like=real.jpg` (a film: at=<second>) fits the tones of a \
         real picture; what=look sel=\"real.jpg vs=renders/mine.png\" measures it and says what yours does otherwise; sel=film.mp4: every shot.",
        "comp corners vignette amount=0.25\ncomp film grain amount=0.1",
    ),
    t(
        &["finish"],
        "the comp steps of a .kiln file on frames that exist already: edit `strip f images=frames frames=1..240`, then \
         render finish=shot.kiln. Finished frames have no light above 1: give halation, dirt and glare a threshold below 1.",
        "",
    ),
    t(
        &["mat", "material", "surface"],
        "a surface. rough 0 mirror..1 chalk, metal=1, transmission=1 glass, emit= glows, subsurface= skin or wax, bevel= \
         rounds edges in pt. Patterns: sel=shader. Photos: tex=polyhaven:<id> or tex=<link or file>, more: sel=scan.",
        "mat Gold base=1,0.77,0.34 metal=1 rough=0.25 bevel=0.004\nmesh box cube size=0.4\nobj Box mesh=box mat=Gold",
    ),
    t(
        &["openpbr", "sheen", "film", "velvet", "iridescence", "layers"],
        "layers on a mat: sheen=1 velvet; film=400 soap, oil (nanometres); clearcoat_color= coloured lacquer; clearcoat_dark=1 \
         wet; diffuse_rough=1 clay; dispersion=0.4 and glass_depth=0.05 for glass. In OpenPBR's names: `mat X openpbr \
         coat_weight=1`.",
        "mat Velvet base=0.2,0,0 rough=1 sheen=1 sheen_rough=0.3\nmesh ball sphere r=0.4\nobj Ball mesh=ball mat=Velvet",
    ),
    t(
        &["scan", "scans", "loose", "laid", "relief"],
        "photos on ground and walls: `mat Ground tex=polyhaven:<id> loose() dust()`, then uv=box,<metres of one picture> on \
         the obj. loose() for grass, gravel, leaves, laid() for bricks, planks, tiles: no repeats to see. dust() on every \
         material ties a place together. Near the camera the surface is really raised: relief=0 keeps it flat, relief=0.05 \
         is 5% of the picture's width. Which picture: sel=photo.",
        "",
    ),
    t(
        &["photo", "photos", "picture", "web"],
        "a real surface: a scan first (tex=polyhaven:<id>), then a photo, by hand last. Search the web yourself and look at \
         it: straight on, cloudy light, sharp, nothing in front, no writing; sun shadow in it: the next one. size= metres \
         across, bright=off even=off keep its light, px=4096 near the camera, by= licence=. A place: 3 reference photos first.",
        "",
    ),
    t(
        &["backdrop", "matte", "mountains", "coast", "skyline"],
        "what is far away as one real photo: `add photo=<link or file> name=Coast far=4000`. Search it yourself: taken from \
         afar, level, sharp, clear sky, lit from the side your sun is on. It has the size its lens saw, haze lies before \
         it, water shows it, its own sky stays (sky=cut: the scene's). horizon=0.6: where eye level is in it (0 top); also lens= \
         mirror=true by= licence=.",
        "",
    ),
    t(
        &["shader", "shaders"],
        "a look written once and used often: names and channels (base rough metal emit bump) from noise. Ready-made: \
         `mat Wall bricks()` (real size), also planks marble asphalt rust brushed weave bark moss feather lava hologram. \
         sel=graph: all functions.",
        "shader Tiles(size=0.3) {\n  b = brick(obj/size, scale=1)\n  base = mix(#d8d0c0, #554, b.fac)\n}\nmat Floor Tiles(size=0.2)\nmesh slab cube\nobj Slab mesh=slab mat=Floor",
    ),
    t(
        &["paint", "stroke", "splat", "dirt", "stamp", "rust", "graffiti", "stain", "stains", "grime", "poster", "sign", "sticker", "crack"],
        "colour on a thing, at points on it (metres, its own axes): stroke (a line of points), splat (one place, drip= runs \
         down), dirt (no place; low= more near the ground), stamp (a picture stuck on: tex= size= turn=). Later lines lie on top.",
        "mesh box cube size=1\nobj Crate mesh=box\npaint Stripe stroke on=Crate at=-0.5,-0.5,0.2,0.5,-0.5,0.2 r=0.06 color=#e8b010",
    ),
    t(
        &["mesh", "shape", "primitive"],
        "a shape: cube plane sphere ico cylinder cone torus star poly rrect, or `from \"file.glb#Name\"`. An obj puts it into \
         the scene. More shapes: what=parts, sel=code, sel=geo.",
        "mesh ball sphere r=0.4 seg=64 rings=32\nobj Ball mesh=ball pos=0,0,0.4",
    ),
    t(
        &["obj", "object"],
        "a thing in the scene: a mesh at pos (metres), rot (degrees), scale; parent=<obj> moves with it, hide=true, \
         shadow=off, camera=off; mat=none, parent=none take them off, pos= stays as it is written. Without mesh= an empty.",
        "mesh leg cube size=0.2\nobj Table pos=0,0,0\nobj Leg mesh=leg parent=Table pos=0.5,0,0.1",
    ),
    t(
        &["tex", "texture", "image"],
        "draws a picture into tex/<name>.png for base_tex=: rect disc ring star poly, transparent round it.",
        "tex Star star points=5 inner=0.4 fill=#ff4fa0\nmat Star base_tex=Star alpha=mask",
    ),
    t(
        &["ramp", "bands"],
        "colour steps for toon materials: place:colour, constant (hard) or linear.",
        "ramp Cel constant 0:0.4,0.35,0.6 0.5:1,1,1\nmat Skin base=0.9,0.6,0.5 toon=Cel",
    ),
    t(
        &["cam", "camera", "lens", "panorama", "stereo", "dof"],
        "lens= mm or ultrawide wide normal tele; sensor= super35 imax..; fstop= with focus_obj= blurs. \
         pano=equirect|fisheye, stereo=offaxis eyes=sbs, ortho=<metres>, ray=\"dir = ..\". `shot` cuts. \
         like=real.mp4: to where the real one stood.",
        "mesh ball sphere r=0.2\nobj Ball mesh=ball pos=0,0,1\ncam Close pos=0,-3,1 rot=90,0,0 lens=portrait fstop=2 focus_obj=Ball",
    ),
    t(
        &["move", "moves", "orbit", "dolly", "handheld", "shake"],
        "moves a camera or a thing without keys: walk run idle (figures), flap (wings), orbit dolly truck crane push pull pan tilt roll zoom dollyzoom focus whip look follow \
         chase pov path drone handheld shake spring bank. They add up; frames=a..b ease=smooth; sel=move has more.",
        "obj Mid pos=0,0,1\nmove Cam orbit of=Mid by=60 ease=smooth\nmove Cam handheld amount=0.4",
    ),
    t(
        &["shot", "cut", "cuts"],
        "which camera sees which frames. (A hole in a shape: help fuse.)",
        "timeline fps=24 frames=1..96\ncam B pos=2,-2,1 rot=85,0,45\nshot one frames=1..48 cam=Cam\nshot two frames=49..96 cam=B",
    ),
    t(
        &["tune", "tuning"],
        "a pt film of 12 frames or more gets for each stretch the fewest samples people hardly tell from 64. inspect \
         what=tune shows them; seen: the difference, up to 1 is allowed. What you name wins: `render spp=24`, for a \
         stretch it found `tune B spp=24` (poses=1.5: finer blur). spp=auto, `rm tune B` take it back; `render tune=off` \
         ends it all. Single pictures ignore tune lines.",
        "render mode=pt\ntune A frames=1..48 spp=24",
    ),
    t(
        &["fuse", "common", "boolean", "hole"],
        "in a code block, on shapes it made: cut(A, B) takes B out of A, fuse(A, B) joins them to one skin, common(A, B) \
         is what both share. Round or hollow it: help bevel.",
        "code Post { a = cylinder(Post, r=0.2, h=1, pos=[0, 0, 0.5]); fuse(a, box(size=[0.8, 0.2, 0.2], pos=[0, 0, 0.8])) }",
    ),
    t(
        &["bevel", "shell", "inset", "remesh"],
        "in a code block, on a shape it made: bevel(A, 0.03, seg=3) rounds edges, shell(A, 0.01, open=true) makes it \
         hollow, inset(A, 0.08, depth=-0.04, side=top) a border on a face, remesh(A, 0.02) even faces.",
        "code Tray { a = box(size=[0.4, 0.3, 0.05]); shell(a, 0.01, open=true); bevel(a, 0.002) }",
    ),
    t(
        &["wrap", "hull", "label", "engrave"],
        "in a code block: wrap(Label, Jar, 0.002) lays Label on Jar, 2 mm off, around=z without stretching. Engraved: -0.002, \
         then cut(Jar, Label). hull(A, B) is one skin around both.",
        "code Jar { v = cylinder(Jar, r=1, h=3); l = box(Label, size=[1, 0.1, 1], pos=[0, -2, 0]); wrap(l, v, around=z) }",
    ),
    t(
        &["gear", "cog"],
        "mesh=gear(teeth, r=, h=, hole=) in a code block, r= to the middle of the teeth. Two fit when r / teeth is the same, \
         an even one turned by 180 / teeth. helix=20 leans them, cone=45 bevel gear, ring=0.05 teeth inside.",
        "code Two { obj(A, mesh=gear(20, r=2, h=1)); obj(B, mesh=gear(9, r=0.9, h=1), pos=[2.9, 0, 0]) }",
    ),
    t(
        &["clip", "animation"],
        "a group of tracks, or the animation of a file (`clip Walk from \"man.glb#Walk\"`). `key` makes one by itself.",
        "obj Door\nclip Open\ntrack Open Door.rot linear 1:0,0,0 24:0,0,90",
    ),
    t(
        &["track", "curve"],
        "`track <clip> <obj>.<what> step|linear|cubic frame:value ..`: pos rot scale vis, light power color, cam lens focus. \
         Shorter: sel=key.",
        "clip Pulse\ntrack Pulse Key.power linear 1:100 12:400 24:100",
    ),
    t(
        &["key", "keyframe", "animate"],
        "one key of a thing at a frame. interp=cubic|linear|step. Things that fall, swing or collide: sel=physics.",
        "obj Door\nkey Door frame=1 rot=0,0,0\nkey Door frame=24 rot=0,0,90",
    ),
    t(
        &["skin", "skinning", "fit", "bind", "metarig"],
        "binds a mesh to joints; imported characters bring theirs. Your own: `add part=biped_rig name=Rig` \
         (also quadruped_rig, arm_rig), move its landmarks onto the mesh, `fit Rig`, `bind Body rig=Rig`.",
        "",
    ),
    t(
        &["bone", "rig", "armature", "skeleton"],
        "a bone of an armature (an empty obj), head and tail in its space. Ready-made: sel=skin.",
        "obj Rig\nbone Rig.upper head=0,0,1 tail=0,0,0.6\nbone Rig.lower head=0,0,0.6 tail=0,0,0.2 parent=upper connect\n\
         key Rig.lower frame=1 rot=0,0,0\nkey Rig.lower frame=24 rot=60,0,0",
    ),
    t(
        &["pose"],
        "where a bone stands: loc rot scale, with frame= a key.",
        "obj Rig\nbone Rig.arm head=0,0,1 tail=0,0,0.6\npose Rig.arm rot=30,0,0",
    ),
    t(
        &["ik"],
        "a chain of bones reaches for a target; pole= turns the elbow, chain= how many bones.",
        "obj Rig\nobj Hand pos=0.3,0,0.6\nbone Rig.a head=0,0,1 tail=0,0.05,0.6\nbone Rig.b head=0,0.05,0.6 tail=0,0,0.2 \
         parent=a connect\nik Rig.b target=Hand chain=2",
    ),
    t(
        &["con", "constraint", "track_to"],
        "keeps a thing or bone turned to a target: track_to or damped_track. A camera: `move Cam look of=<obj>`; a lamp: track=-z up=y.",
        "obj Mark pos=1,0,1\nobj Eye pos=0,0,1\ncon Eye track_to target=Mark",
    ),
    t(
        &["physics", "simulation", "simulate", "gravity", "collision", "sim"],
        "the world of the simulation; optional: earth gravity, the timeline's frames. Things move by sel=body, cloth, joint, \
         particles. Baked before every render; see it: inspect frames=1,12,24 gives baked positions.",
        "timeline fps=24 frames=1..48\nphysics gravity=0,0,-9.81 substeps=10",
    ),
    t(
        &["body", "rigid", "rigidbody", "fall"],
        "makes an obj solid: active (falls, bounces), passive (stands still, others land on it), animated (follows its keys and \
         pushes), soft (jelly, cushion). mass= kg, bounce=, friction=, vel= m/s, start= the frame it is let go.",
        "mesh ball sphere r=0.1\nmesh floor plane size=4\nobj Ball mesh=ball pos=0,0,1.5\nobj Floor mesh=floor\n\
         body Ball active mass=0.5 bounce=0.6\nbody Floor passive",
    ),
    t(
        &["cloth", "fabric", "drape", "flag", "curtain"],
        "makes a flat mesh fall, drape and blow: cotton silk linen leather. pin= holds it: top, corners, top/8, @Obj. detail= \
         largest edge, m. It lands on passive bodies.",
        "mesh sheet plane size=1\nobj Flag mesh=sheet pos=0,0,1.5 rot=90,0,0\ncloth Flag silk pin=left detail=0.05\nphysics wind=3,0,0 gust=0.5",
    ),
    t(
        &["joint", "hinge", "spring", "rope", "chain"],
        "ties a body to another (to=) or to the world: fixed hinge ball slider spring. at= axis= in world space, where \
         the body starts; limits= degrees or metres.",
        "mesh door cube size=0.4\nobj Door mesh=door pos=0,0,1\nbody Door active\njoint Door hinge at=0,0,1.2 axis=1,0,0 limits=-90..90",
    ),
    t(
        &["wind", "gust"],
        "`physics wind=x,y,z` in m/s blows on cloth, and on particles with drag= (1/s; without it they do not feel wind); \
         gust=0..1 makes it uneven; wind= on a particles line is its share.",
        "physics wind=2,0,0 gust=0.4",
    ),
    t(
        &["particles", "particle", "emitter", "vfx"],
        "from=point|box|sphere|disc|mesh:Obj|hit:System, rate= a second or burst=frame:count, life= s, \
         vel=, drag= (for wind), draw=dot|card|streak|trail|inst|fog (mat= volume=), hit=bounce|stick|die on bodies. Ready: sel=presets. Also force, rule.",
        "particles Spray pos=0,0,0.2 rate=300 life=1.5 vel=0,0,4 spread=12 size=0.01 glow=2",
    ),
    t(
        &["force", "turbulence", "vortex", "flock", "swarm"],
        "bends the way of a particle system: turbulence vortex attract orbit path flock.",
        "particles Dust from=box area=2,2,1 rate=200 life=4 gravity=0 pos=0,0,1\nforce Dust turbulence strength=1 scale=0.6\n\
         force Dust vortex at=0,0,1 strength=2",
    ),
    t(
        &["rule", "rules"],
        "a formula for every particle: vel, size, color, glow, opacity from age (0..1), id, rand, time, noise().",
        "particles Bits from=point rate=100 life=2 speed=1 pos=0,0,1\nrule Bits size = size*(1-age); glow = 5*(1-age)",
    ),
    t(
        &["presets", "preset", "rain", "snow", "sparks", "embers", "dust", "leaves", "confetti", "fireworks", "smoke", "magic", "fireflies"],
        "`add preset=<name> at=x,y,z` brings a particle effect in: rain snow sparks embers dust leaves confetti fireworks smoke \
         magic fireflies flock (what=assets sel=particles: a line on each). Change its lines after.",
        "add preset=rain",
    ),
    t(
        &["fire", "flame", "flames", "campfire", "explosion", "vdb"],
        "flames and smoke, simulated, with their own flickering light: a `smoke` line with fire=1 (sel=smoke: every key). \
         `add preset=campfire at=x,y`: logs, stones, fire, sparks. From a file: `smoke X file=x.vdb`. No explosions.",
        "smoke Fire pos=0,0,0 radius=0.2 fire=1 soot=0.3 size=1.2,1.2,2",
    ),
    t(
        &["liquid", "fluid", "pour", "pouring", "milk", "honey", "oil", "drink"],
        "water, milk, oil or honey that pours, fills a glass or bowl and comes to rest, simulated: a `liquid` line (sel=liquid: \
         every key). `pour=` litres come out at pos=, or `in=Jug` starts in a vessel that a track tilts. A cup or a bath; \
         the sea: `water`.",
        "liquid Water pos=0,0,0.22 pour=0.25 time=0,2",
    ),
    t(
        &["water", "sea", "ocean", "surf", "swell"],
        "a sea to the horizon that moves: wind= m/s makes its waves, dir= is where it blows to, color= tropical|ocean|green|muddy. \
         A big breaking wave: `wave`; what lies on it: `float`. The camera may go under. Water in a glass or that pours: `liquid`; \
         still: sel=lake.",
        "water Sea wind=8 dir=90 color=ocean\ncam Cam pos=0,0,3 rot=85,0,0 clip=0.05..60000",
    ),
    t(
        &["wave", "waves", "breaker", "barrel"],
        "a big breaking wave on a sea: height= m, peel= how fast the break runs along it (m/s, minus: the other way), tube= 0..1, \
         at=x,y where it breaks at time= s, foam= spray= 0..3. Several lines are several waves, by their order: `rm wave Sea 2`.",
        "water Sea wind=9\nwave Sea height=5 peel=-6 at=0,0",
    ),
    t(
        &["float", "boat", "ship", "buoy", "raft"],
        "lays an obj on a sea: it bobs, leans, goes by its own keys and leaves a wake. size= its length, m; lift= tilt= turn=. \
         On a big wave: ahead= metres before the break, up= 0..1 on its face; numbers or frame:value pairs (up=0:0.3,40:0.7). \
         Riders: parent= on it.",
        "mesh hull cube size=1\nobj Boat mesh=hull scale=1,3,0.5\nwater Sea wind=6\nfloat Boat on=Sea size=3",
    ),
    t(
        &["strands", "fur", "hair", "grass", "whiskers"],
        "fur, hair or grass on a mesh: count, length and width in metres (hair 0.0001), clump, droop, curl, root= tip= \
         brightness. near=x,y,z,r: round one place; another near= is another coat. It does not swing.",
        "mesh ball sphere r=0.3\nmat Fur base=0.4,0.25,0.12\nobj Pet mesh=ball\n\
         strands Pet count=20000 length=0.05 width=0.0004 mat=Fur clump=0.5",
    ),
    t(
        &["lake", "pool", "pond", "wet"],
        "still water: the material below on a plane. A sea with waves: `water`. Water that pours or lies in a cup: a `liquid` \
         line (sel=liquid). Rain: `add preset=rain`, sel=particles.",
        "mat Water base=0.8,0.9,0.95 rough=0.05 ior=1.333 transmission=0.98",
    ),
    t(
        &["strip", "video", "movie", "title", "titles", "transition"],
        "a piece of a video edit: a scene, movie, picture, text or colour on a channel. sel=seq: everything.",
        "strip shot1 color=#203040 frames=1..60 ch=1\nstrip title text=\"KILN\" size=120 frames=10..60 ch=2 fade=12",
    ),
    t(
        &["sound", "music", "audio", "sfx"],
        "a sound file in the video edit: vol, pan, fades, pitch, lowpass, with keys, or from the motion of a thing \
         (vol_from=\"Car.speed 0:0.1,20:1\"). sel=seq: everything.",
        "",
    ),
    t(
        &["time", "slow", "slowmotion", "slow_motion", "freeze", "reverse", "speed", "retime"],
        "time of a strip or sound: speed=0.5, or keys speed=30:1,45:0.2,95:1 (a ramp; 0 holds, below 0 runs back), time=12 \
         a freeze, reverse=1. A scene strip renders the moments in between.",
        "",
    ),
];

/// The topic for a word, asked for in any of its names.
///
/// ```
/// assert_eq!(kiln_mcp::topics::find("Flame").unwrap().names[0], "fire");
/// assert!(kiln_mcp::topics::find("blob").is_none());
/// assert_eq!(kiln_mcp::topics::find("sea").unwrap().names[0], "water");
/// ```
pub fn find(word: &str) -> Option<&'static Topic> {
    let w = word.trim().to_lowercase().replace([' ', '-'], "_");
    TOPICS
        .iter()
        .find(|t| t.names[0] == w)
        .or_else(|| TOPICS.iter().find(|t| t.names.contains(&w.as_str())))
}

/// The topic as text: what it is for, an example, and the keys it has not named yet.
///
/// ```
/// let t = kiln_mcp::topics::text(kiln_mcp::topics::find("body").unwrap());
/// assert!(t.starts_with("body: ") && t.contains("\nbody Ball active"), "{t}");
/// ```
pub fn text(t: &Topic) -> String {
    let kw = t.names[0];
    let mut out = format!("{kw}: {}", t.about);
    if let Some(a) = crate::guide::artist(kw) {
        out += &format!("\n{a}");
    }
    match kw {
        "light" => out += &format!("\n{}", crate::roles::HELP),
        "world" => out += &format!("\n{}", crate::sun::HELP),
        _ => {}
    }
    if !t.example.is_empty() {
        out += &format!("\nexample:\n{}", t.example);
    }
    let named = |k: &str| {
        let has = |s: &str| {
            s.split(|c: char| !(c.is_alphanumeric() || c == '_'))
                .any(|w| w == k)
        };
        has(t.about) || has(t.example)
    };
    if let Some(ks) = statement_keys(kw) {
        let more: Vec<&str> = ks.split(' ').filter(|k| !named(k)).collect();
        if !more.is_empty() {
            out += &format!("\nmore keys: {}", more.join(" "));
        }
    }
    out
}

/// The index lines of `inspect what=help`.
pub fn index() -> String {
    let mut t = String::from(
        "Lines by what you want (sel=<word>: what it does and an example that runs; unknown keys are errors):",
    );
    for (what, words) in INDEX {
        t += &format!("\n{what}: {words}");
    }
    t
}

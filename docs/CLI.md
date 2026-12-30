# The `kiln` command

One binary (`crates/kiln-cli`) for everything. Each subcommand is the library entry of its crate, so the
per-crate binaries (`kiln-mcp`, `kiln-view`, `kiln-parts`, `kiln-plugin`, `kiln-blender`) still work and behave
the same. `kiln --help` prints the summary; `kiln <cmd> --help` the details where the crate has them.

| Command | Crate | What |
|---|---|---|
| `kiln import <file.glb\|gltf\|obj\|stl\|ply\|fbx\|bvh\|spz\|dna\|sequence.json> [--scale N] [--up y\|z] [--face smile] [--bones] [--extras x.json] [-o scene.kiln]` | kiln-io, kiln-files | a model, a motion or a shot sequence to `.kiln` ([below](#files-from-other-programs)); materials without any gloss in the file get a likely `rough=` / `metal=` by their name, and the reply says which |
| `kiln check <scene.kiln> [--deep]` | kiln-lang | errors as `file:line:col: msg (hint)`; exit 1 on error; `--deep` also opens every file the scene names (meshes, clips, textures, `strands map=` and `guides=`). What the renderer leaves out or takes differently comes as `note:` with its place (more than 8 bodies of fog, fog on other shapes than cube, sphere and cylinder, samples outside 1..1024, `light only=` on fog, `shadow=clear` without transmission, `--deep`: strands that grow nowhere), and what a near limit takes out of the picture: a written `clip=`, or Blender's own 0.1 m in `mode=blender` |
| `kiln print <scene.kiln> [--all] [-o out.kiln]` | kiln-lang | canonical text |
| `kiln info <scene.kiln>` | kiln-ir | counts, timeline, render settings |
| `kiln export <scene.kiln> -o <out.glb\|obj\|stl\|ply\|sequence.json>` | kiln-io, kiln-files | glTF + `extras.json`, or the meshes of the first frame |
| `kiln export <scene.kiln> -o <out.glb> --game [words]` | kiln-io | one light file for a game engine, its materials as plain pictures ([below](#a-file-for-a-game-engine)) |
| `kiln sel <scene.kiln> <selector>` | kiln-ir | what a selector picks |
| `kiln render <scene.kiln> [--mode fast\|pt\|blender] [--engine cycles\|eevee\|kiln-cycles] [--frames 0..59\|0,30] [--res WxH\|N%] [-o out.png\|out.mp4] [--stills 0,30] [--layers all\|depth,object,...] [--layers-as exr\|png\|exr,png] [--denoise oidn\|kiln\|off]` | kiln-mcp backends: kiln-render, kiln-bridge, kiln-cycles | one PNG per still, an MP4 for several frames; waits and prints the result line |
| `kiln render <film.kiln> --hosts local,mini [--mode fast\|pt] [--frames a..b] [--res ..] [--spp N] [--cam Name] [-o out.mp4]` | kiln-cli | one film on several machines ([below](#one-film-on-several-machines)) |
| `kiln tune <film.kiln> [--frames a..b] [--res WxH\|N%] [--cam Name] [--again]` | kiln-mcp | with how few samples a pt film still looks as it does with 64 ([below](#kiln-tune)) |
| `kiln render <scene.kiln> --keep ...`, `kiln keep [stop]` | kiln-cli | the scene stays loaded for the next render ([below](#keep-the-scene-loaded)); what is held, and let go of it |
| `kiln cam <scene.kiln> [Cam] [check\|places\|sheet\|use N]` | kiln-io | what a camera shows and one fix; problems over time; other places for a shot ([CAMERAS.md](CAMERAS.md)) |
| `kiln sim <scene.kiln> [--json] [--fresh] [--all]` | kiln-phys | bakes rigid bodies and cloth; contacts, rest, overlap, stretch, time ([PHYSICS.md](PHYSICS.md)) |
| `kiln track <clip.mp4> [-o clip.kiln] [--floor ..] [--size ..\|--height m] [--lens mm] [--frames a..b] [--look look.png]` | kiln-track | the camera and the lens of a real clip as a scene with keys, or `cannot solve, because ...` ([TRACK.md](TRACK.md)) |
| `kiln ref <real.mp4\|jpg\|png> [trace] [vs=mine.mp4] [at=s\|a..b\|s,s,s] [height=m] [lens=mm]` | kiln-ref | a real film to follow, shot by shot: depth map, camera, colour graph; `trace` makes a scene of a drawn one; with `vs=` every frame and pixel of yours against it ([REF.md](REF.md)) |
| `kiln look <real.jpg\|png\|webp\|mp4> [at=s\|a..b] [vs=render.png] [scene=shot.kiln] [depth=file]` | kiln-io, kiln-mcp | what a real picture or film shows, and what a render does otherwise ([below](#match-a-real-picture)) |
| `kiln seq render <edit.kiln\|frames/\|f_####.png> <out.mp4> [--fps N] [--finish shot.kiln] [--codec h264_nvenc\|hevc_nvenc\|h264_videotoolbox] [--audio aac\|opus] [--frames a..b] [--res WxH] [--mode fast\|pt] [--spp N] [--denoise oidn\|kiln\|off] [--comp graph.kiln]` | kiln-seq | the video sequencer: strips and sounds in the `.kiln` file to an MP4 (GPU composite + GPU encode); `--comp`: a kiln-comp graph (`comp` lines, `render` = the edit) run on every frame before encoding; `--finish`: the same in linear light, with the shot's scene for flares ([COMP.md](COMP.md#on-finished-frames)); `kiln seq check\|print <edit.kiln>` |
| `kiln view <scene.kiln> [...]` | kiln-viewer | live window, or headless `--once --out f.png` / `--script steps.txt --out DIR` ([VIEWER.md](VIEWER.md)) |
| `kiln parts list\|describe\|make\|add\|bench ...` | kiln-parts | the parts catalog ([PARTS.md](PARTS.md)) |
| `kiln plugin list\|install\|run\|run-script ...` | kiln-plugin | plugins and scripts ([PLUGINS.md](PLUGINS.md)) |
| `kiln blender render\|script\|bench\|check <scene.kiln> ...` | kiln-bridge | Blender-identical mode; one JSON object on stdout |
| `kiln blender geo-import <file.blend>` | kiln-bridge | its Geometry Nodes modifiers as `geo` lines (or what kiln-geo lacks); JSON ([GEO.md](GEO.md)) |
| `kiln blender import <file.blend> -o <scene.kiln> [--frame N]` | kiln-bridge + kiln-io | Blender exports the scene (glTF + extras; card materials get alpha, Backfacing→Transparent becomes back-face cull), kiln-io imports it; writes `scene.kiln`, `scene.glb`, `scene.extras.json`; JSON with every drop and why ([SHORTS.md](SHORTS.md)) |
| `kiln edit <scene.kiln> '<lines>' [check=fast\|blender] [frames=1,48]` | kiln-mcp | the MCP tool `edit` from a shell: same lines (`add`, `import`, `key`, `aim=`, `undo`, `try` / `use N`, [`use all out=`](CAMERAS.md#all-of-them-as-files) for files), same reply, same care for the file ([below](#edit-and-inspect-from-a-shell)) |
| `kiln inspect <scene.kiln> what=<topic>[,..] [sel=<names>] [frame=N]` | kiln-mcp | the MCP tool `inspect` from a shell; `what=help` lists the topics |
| `kiln guide [word]` | kiln-mcp | start here: one card with what you want and the line that does it, common mistakes, all words; `kiln guide cloth` explains one with lines that run. The same text as the MCP call `inspect what=help sel=<word>` |
| `kiln mcp [--project scene.kiln]` | kiln-mcp | stdio MCP server (setup in [START.md](START.md#4-let-an-agent-do-it)); ends when its client is gone, and what it was drawing ends with it (Linux and macOS) |
| `kiln warm [scene.kiln \| --graphs]` | kiln-render | compiles the GPU kernels ahead, first those that most scenes need (a scene = only what that one needs; `--graphs` = also material graphs on blended surfaces); they stay in `~/.cache/jolteon` (macOS `~/Library/Caches/jolteon`) or `JOLTEON_SHADER_CACHE_DIR`, some 40 MB per version and driver, safe to delete |
| `kiln doctor [--json]` | kiln-cli | what works on this machine, with fixes |
| `kiln --version` | kiln-cli | version and built-in features |

## Features

`render`, `oidn`, `bridge`, `viewer`, `plugins`, `seq`, all on by default. A command whose feature is off answers
`E_FEATURE: this kiln was built without the <f> feature` (exit 2). Without `render`, `kiln render --mode fast|pt`
answers `E_NO_RENDER`; without `bridge`, `--mode blender` answers `E_NO_BLENDER`. The kiln-mcp crate has a
`plugins` feature too (default on); a lean `kiln` leaves wasmtime out and plugin calls answer `E_NO_PLUGINS`.

## What is written into a scene file

Kiln changes only the lines an edit is about. Comments, spelling, order and line ends of every other line stay byte for
byte. This holds for MCP `edit`, `undo` and `use N`, `kiln edit`, `kiln parts add`, `kiln cam .. use N` and `kiln-plugin run`.
- An edit that cannot be written that way is refused with `E_KEEP`, which names the lines that would be lost. The line
  `rewrite` in the same MCP edit, or `--rewrite` on the command line, writes the whole file anew; the text before it goes
  to `.kiln/old/`.
- `E_CHANGED`: another program wrote the file in the same moment, or it looks cut off, as if a program stopped while it
  wrote. `E_BUSY`: another Kiln program holds it. `E_READONLY`: it is write protected. In all of them nothing was changed.
- What somebody writes into the file between two edits is taken in as a revision of its own.
- `undo` takes back the caller's own edits. What others wrote since stays; where both changed the same value it is refused
  and names it. `undo to=<rev>` goes back to that revision whoever changed the file since, and says so.
- A render never writes the scene file. The exposure it measures for a scene that sets none is in the picture and in the
  reply ([CHECK.md](CHECK.md#the-exposure-of-the-camera)).
- A render writes only `.png` and `.mp4` files (`out=`, `-o`), and never over a file that is neither picture nor film.
- `.kiln/` next to the scene holds the locks, old texts and other things Kiln can make again (except `old/`). It does not
  belong in version control.

## Edit and inspect from a shell

Agents without MCP, scripts and people reach the same two tools:

```sh
kiln edit a.kiln 'add part=table name=Desk at=2,2,0; light Key aim=Desk'   # a new name starts a scene
kiln edit a.kiln < lines.txt                 # or the lines from standard input
kiln inspect a.kiln what=frame,contacts sel=Desk frame=48
kiln edit a.kiln undo
```

The reply goes to stdout. An edit goes in whole or not at all: with a mistake in it nothing changes, stderr says why and
the exit code is 1; a wrong call ends with 2. A list of several lines is then held next to the scene (`.kiln/`):
`not in yet: 59 of 60 lines are good, held.`, then each wrong line with its number. Send only the corrected ones and the
whole list goes in, in its own order:

```sh
kiln edit a.kiln 'fix 12: obj Mug mesh=mug'  # line 12 of the list; several: one `fix N:` line each
kiln edit a.kiln 'fix 12: -'                 # without line 12
kiln edit a.kiln fix                         # without all wrong lines and what hangs on them; the reply names them
```

N is the line of the list, or the number of the statement when `;` puts several on one line. One number is one statement:
`fix 12: mesh mug cylinder; obj Mug mesh=mug` puts both in that place, the second as 12.1, and the reply names the new
numbers. Only wrong lines and those that hang on them can be put right. A line in the reply was tried together with the rest of the
list, and says what was sent about the same thing; where Kiln is not certain of that it answers in words.

Until the list is in, every edit and picture says that it still waits. `undo` drops it. The same list sent again takes its
place. Another list goes in when it is right, and the first one waits on; with a mistake it is refused and not held.
Every call is a process of its own, so what the next one needs is kept in `.kiln/`: the last 20 revisions for `undo` (at most
2 MB) and the versions of the last `try`. All calls from a shell count as one caller: `undo` takes back the last edit made
there and leaves what an MCP session or a person wrote. A new MCP session can go back to earlier revisions with
`undo to=<rev>`. A simulation that `inspect` needs is waited for, up to ten minutes. Pictures are drawn in a file; for one
in full size use `kiln render`.

## `kiln render`

The same code as the MCP `render` tool: the scene is opened as a project (so `PROJECT.kiln.md` and `.kiln/` next
to it hold the render log), the render runs on the resident backend, and the command waits for it (`wait` calls
until the job is done). `-o` is relative to the current folder; without it, files go to `renders/` next to the
scene as `r<rev>_<mode>_<frames>.png|mp4`. Without `--frames` a picture is the first frame and `-o film.mp4` the whole scene. Without `--mode` a render uses the scene's `render mode=fast|pt`. Scenes
started with MCP `scene open=<new name>` say `mode=fast`; `mode=pt` is best quality. In a pt scene toon, ink and flat looks and
stills at half size or less still render `fast`; `--mode pt` forces pt. A scene with neither goes native when that keeps the whole scene: `fast` for an EEVEE scene, `pt` for a
Cycles one, and `blender` when the native renderer would drop something (the reply's `route:` line says which and
why; as in the MCP tool). Native finals render `fast` at 32 samples; a still at half size or less takes 8 and says that it is a quick look (`--spp` sets another number).
In blender mode `--engine cycles` (and a Cycles scene without `--engine`) is Blender's Cycles, also when `KILN_CYCLES`
is set; `--engine kiln-cycles` is the standalone Cycles build in `KILN_CYCLES` (Cycles XML, not Blender) and fails when
the job could not run on it. The command prints `engine: Blender Cycles` (or the other name) on stderr.
`kiln blender render` uses the same names.
The first render of a new `kiln` waits while the graphics driver compiles the renderer; a line says so while it does,
and the reply how long it took. `$KILN_HOME/renderer` remembers that this build has rendered here.

**Long films stop and go on.** A `pt` film of 12 frames or more, and every video edit with scene strips, keeps its finished
frames in `.<name>.mp4.parts/` beside the output. Stop it with Ctrl-C, or lose the power: the same command goes on after
the frames that are there (at most the last minute, or 12 frames when they take longer, is drawn again). When the scene, a
file it uses, the settings or Kiln itself changed, it starts at the first frame. The output file appears when the film is
complete, an older one stays until then, and the parts are removed. Films in Blender mode run in one go.
Over MCP: `wait jobs=2 timeout=0` says how far a job is and what is left, `wait jobs=2 stop=true` ends it after the frame it
is at, the same `render` goes on, and `scene open` names unfinished films in `renders/`. `wait` without a number also tells,
once, of every job that ended before it was asked, with the three newest pictures. A `wait` holds up no other call, and
a client that sends a `progressToken` gets `notifications/progress`.
`KILN_MCP_BACKEND=stub` swaps in the test backends. Exit 0 on success, 1 when the render fails, 2 on bad
arguments or a scene that does not parse.

`--denoise` picks the `pt` denoiser for this render (else the scene's `render denoise=` line, default `oidn`):
`oidn` = Intel Open Image Denoise, found by itself on a Mac with Blender or Homebrew's `open-image-denoise`, else where `KILN_OIDN` points (Kiln's own denoiser without the library, and the reply says so and how to get it;
out of GPU memory it tries again with less scratch memory, then the render fails), `kiln` =
Kiln's own, `off` = none. The result line names the one that ran (`jolteon-vulkan+oidn-cuda`, `+kiln`, `+off`).

### Keep the scene loaded

Every `kiln render` is a program of its own and loads the scene again. With `--keep` (or `--keep=10m`, or `KILN_KEEP=5m` in the
environment for all of them) a program stays behind that holds the scene, on macOS and Linux. The next `kiln render --keep` of
the same file hands its job to it, and only what changed in the file since is loaded, whoever changed it. Picture, reply and
exit code are those of a render without it. Ctrl-C stops the render, not the program behind it.

On a Mac several path-traced pictures of a large scene (`--frames 1,2,3 -o p.png`) are drawn one by one, and the scene is loaded
again for each: when the scene and the picture cleaner together would take more than a third of the computer's memory. The
render says so. `KILN_ONE_BY_ONE=0` keeps the scene, `=1` always draws them this way; the pictures are the same.
Of hair, fur and grass that none of the asked frames shows, `kiln render` keeps one strand in eight, eight times as wide, for
its shadow and for what shines; a mirror in the picture keeps all (a lens with alpha under 0.1 is none). `KILN_HAIR=all` keeps all of it everywhere.

- `kiln keep` says what is held: the scene, the memory on the card and beside it, idle since when. `kiln keep stop` ends it.
- It ends by itself after 5 minutes without a render, when `kiln` was updated, when less than 512 MB of the card are free, and
  when macOS says that memory runs short.
- It gives way: any other Kiln program that opens the card (a render without `--keep`, `kiln view`, an MCP server) lets it end
  first. So does `--keep` with another scene or other settings (`KILN_...` and the like). It holds one scene, and there is one
  for each `KILN_HOME`.
- Renders of the same scene that come at once wait for each other; one of another scene meanwhile is drawn without it. If it
  ends in the middle, the command renders by itself.
- It listens on `$KILN_HOME/keep.sock` (else `~/.kiln/`), a file only you can open; nothing goes over the network.
- Blender mode does not use it. A render that loaded for more than 3 seconds without `--keep` says once for each scene that it
  could be kept.

### Large pictures

A path-traced picture needs memory for every pixel, most of it for the picture cleaner. `--parts 2` draws it in 2 x 2 parts:

```text
kiln render shot.kiln --mode pt --res 3840x2160 --parts 2 -o big.png
```

The scene is loaded once, the rays are those of the whole picture, and with `--denoise off` it is the same picture, byte for
byte. Open Image Denoise cleans it in pieces that overlap, with one brightness for all, so there is no seam to see. `--parts 3` helps a
card of 4 GB. `KILN_PARTS=2` asks for it in every render, over MCP too. Kiln's own cleaner (`--denoise kiln`, or when the library
of Open Image Denoise is missing) needs the whole picture at once: with it `--parts` saves little.

On Linux, a render for which the card has no room ends with exit code 1 and says how much of the card is free and, when it was a
picture or a part of the scene that did not fit, how much that wanted. A Mac has one memory for everything and swaps instead, which
is slow.

### Files from other programs

`kiln import chair.fbx -o chair.kiln`, `scene open=chair.fbx`, or in an edit `import "chair.fbx" at=1,0,0`.

| Format | In | Out | Units and up |
|---|---|---|---|
| glTF, GLB | everything | yes | metres, Y up |
| FBX | meshes, materials, textures (also packed ones), bones, skin, shape keys, clips; read by [ufbx](https://github.com/ufbx/ufbx) | no | the file says both |
| OBJ + MTL | groups, normals, UVs, vertex colours, materials and textures | yes | metres, Y up |
| STL | both kinds | binary | mm when longer than 10 units, else metres; Z up |
| PLY | both kinds, colours, UVs | binary | metres, Z up |
| BVH | the skeleton and its motion | no | cm when taller than 5 units, else metres; Y up |
| DNA (MetaHuman, 2.1 and later) | the meshes of the finest level, at rest or with an expression (below); with `bones=true` bones, skin and shape keys; the file has no colours or textures | no | the file says both |

`--scale` (metres per unit) and `--up y|z` say it when a file means something else; in an edit they are `scale=` and `up=`.
What was guessed or left out is in the reply. Everything but glTF is turned into a `.glb` in `assets/import/` next to the
scene, and the scene names that one. A broken file is an error; files over 2 GiB or 40 million triangles are refused.

**Photo scans:** a `.ply` with Gaussian splats, or a `.spz`, becomes an object like any other: move, turn, scale, hide and
parent it. Its mesh is the box around the scan. How it looks is in [LOOKS.md](LOOKS.md).

**Motion onto a character:** `import "walk.bvh" onto=Hero` takes only the first motion of the file (BVH, FBX or glTF) and
moves a character that is in the scene. Bones are matched by their names (`Hips`, `LeftArm`, `upper_arm.L`,
`Bip01 L Thigh`, `mixamorig:LeftForeArm`), so sizes, facings and rest poses may differ. A character from a file gets a
`clip` line, a rig of `bone` lines gets as few `pose` keys as keep the motion within half a degree, and its `ik` lines on
those bones go to `influence=0`.

**Expressions of a MetaHuman:** a head has some 870 bones and 700 shape keys, far more than anybody wants in a scene. So
`import "Nora.dna"` brings its meshes alone, and `face=` is what they show:

```
import "Nora.dna" face=smile,0.6+browRaiseIn,0.3
import "Nora.dna" face="0:rest 12:smile 40:smile 52:blink 58:rest"
```

The first is one expression. The second moves: each pose stands after its frame, and the face goes from one to the next as
the rig would, with all bones and corrections of the file. Words are `rest smile laugh sad angry surprised blink`; any
control of the rig works as well, `eyeBlink` for both sides or `eyeBlinkL` for one, with a strength from 0 to 1. The
names of the controls are in Epic's [documentation](https://dev.epicgames.com/documentation/metahuman/mh-standards-docs/mha_index).
On the command line it is `kiln import Nora.dna --face smile,0.6`. A movement is a clip in the `.glb`, with a shape key for
each pose and a few between them where the jaw turns; how it is worked out was read in Epic's
[OpenRigLogic](https://github.com/EpicGames/OpenRigLogic).

### A file for a game engine

`kiln export X.kiln -o X.glb --game [words]` (for an agent with the tools `use scene out=X.glb game [words]`, the last line of
an `edit`) writes one light `.glb`: plain glTF 2.0 without errors in the official checker,
the format that Unreal, Unity, Godot, Bevy and three.js read (tried so far: Godot 4.8, three.js r180 and Babylon.js 9.40). What stands still together becomes
one node with one mesh: one draw call per material. What one sees through (glass, `alpha=blend`) stays a node of its own,
because engines sort it by node. Many copies of something big share one mesh, also when each of them came out of a library
with lines of its own. Nothing unused goes along, no triangle that would move a picture by less than a quarter of a
pixel, no picture sharper than the screen, no photo at a quality for printing (JPEG 92, normals 96). Things with physics lie
where they come to rest, and characters with a rig of `bone` lines stand as at that frame.

Materials made of nodes ([MATERIALS.md](MATERIALS.md)) become what every engine knows: numbers where a thing is one colour, a
small picture that repeats where the pattern follows the UVs, and pictures on a layout of their own for the rest: colour,
roughness and metal, bumps, light. The reply says what is in the file, what each picture is for and what was left out. When
the file is heavy (over 500 KB) or takes many draw calls, it names what weighs most and the words below that make it lighter.

A body from a file with a skeleton or shapes can still move: bones, shapes and clips keep their names, and a clip its length.
Its clips may as well lie in other files, as studios keep them; `frame=N` makes a still of it. A triangle goes only if nobody
would miss it in any pose of the clips, nor with every joint turned by up to 30 degrees, a key only if those beside it say the
same, and a bone that stands still in every clip has no keys at all. `tris=` counts bodies too; `lod=` and `solid=` are for what
stands, and `base` leaves a body its own origin.

```
kiln export chair.kiln -o chair.glb --game base tris=3000 solid=box
kiln export fridge.kiln -o fridge.glb --game base keep=door:Door* without=x_*
kiln export city.kiln -o city.glb --game cell=32 lod=3 solid=box
kiln export city.kiln -o city.glb --game for=three cell=32 one
```

| Word | What it does |
|---|---|
| `base` | the middle under the thing is its origin, the ground is zero: for things the game puts somewhere |
| `keep=[NAME:]SELECTOR` | these stay a node of their own (all of them as one, `NAME`): a door, a lid, a wheel |
| `without=SELECTOR` | these stay out |
| `each` | every object without a parent is a node of its own |
| `tris=N` | at most so many triangles, round surfaces lose theirs first; the reply says by how many pixels that shows from near. Without it as many as the size of the thing needs |
| `lod=N` | so many lighter meshes for far away, each with half the triangles of the one before or less (`MSFT_lod`, nodes `_LOD1`..; `extras.lod_metres` says from where on). three.js needs [a few lines of your page](THREEJS.md#a-game-file-in-a-page) for them |
| `card` | far away a thing is a few flat pictures of itself, colour with holes and normals, so the lamps of the game light it: a table four sides and a top (10 triangles), a house walls and slopes (12 to 16), a tree two planes that cross (8), what is low and wide one that lies as well (10). It is the last level, after those of `lod=` or alone, from where a texel of it is a pixel. All pictures lie on one sheet. None for what has fewer than 24 triangles, moves, is a square of `cell=`, is wider than 32 m (a place, not a thing) or can be seen through |
| `cell=METRES` | a wide place in squares of this size, a node each: a game draws only those in view, and with `lod=` far ones get light. 32 is good for a long street or a town; where most of a place stands in one square the reply says that it does not help |
| `solid=box`, `solid=hull` | shapes to bump into, a box round every part or convex pieces: numbers in `extras.colliders` (`at`, `size`, `turn`, or points; metres, y up). Where a node stands at many places (`for=three`), `extras.places` has them |
| `for=godot`, `for=unreal` | the same shapes as meshes with the names these two look for (`-convcolonly`; `UBX_`, `UCX_`) |
| `for=three` | for a web page with three.js or Babylon.js, which read more than plain glTF: a smaller file. Points and directions are whole numbers (no point moves by more than a quarter of a millimetre), copies of one thing are one node with a list of places, so one draw call, PNG pictures are WebP without loss, and photos one step lighter (JPEG 88, normals 92). Both read it by themselves, without a decoder; other engines may refuse it |
| `one` | all solid materials on one set of pictures: one draw call |
| `bake=shade` | contact shade painted ahead of time: where things touch and in deep corners less light comes from all around. One picture for all that stands still (`occlusionTexture` on UVs of its own, at most `tex=` wide and 40 texels a metre; the reply says how many it got), with `one` in the pictures that are there anyway. It dims only light from all around, never a lamp. What stands at many places, and what `keep=` names, has only the shade it throws on itself; what clips move, glass and glowing things throw none |
| `bake=light` | all light of the scene painted on ahead of time: lamps, sky, shadows and light that comes back from walls, as `mode=pt` has it, at the exposure and view of the `render` line. What stands still becomes a picture that needs no lamp (`KHR_materials_unlit`), one for each mesh, all its solid materials together. Needs the graphics card, and about a minute. The light is at most `tex=` wide for all things together and 40 texels a metre; the reply says how many it got, and what still needs a lamp in the game: glass and what clips move. Leaves, grass and nets, cut out of a picture or `translucency=`, have their light in their corners (`COLOR_0`), that of both sides together. Nothing shines any more: metal and gloss look matt, bumps are gone. With `card` the flat pictures have the painted light or shade too, once; a thing whose light is painted on a part only (a shelf behind glass) gets none |
| `tex=PIXELS`, `dense=N` | widest picture (2048), texels a metre (by the size of the thing); a picture it makes or shrinks has sides that are powers of two |
| `small` | UVs, weights and turns in half the bytes (two for a number, plain glTF) |
| `frame=N`, `lights` | the scene as at this frame, without clips; its lamps too |

The same words may go to a hundred scenes: a name that one of them does not have is said in the reply and is no error.

### One film on several machines

`kiln render film.kiln --hosts local,mini -o film.mp4` renders a scene, or a video edit with its sound, on this machine
(`local`) and on `mini`, over plain `ssh` and `rsync`. It needs a key login (`ssh mini` without a password question) and
the same Kiln on every machine: a `kiln` built from other sources is refused, because its frames would not match.

- **Ranges, not turns:** every machine gets whole stretches of frames, because two GPUs differ in the last digits of a
  colour. A stretch ends where the film cuts when there is a cut in reach. When a machine has to go on inside a shot of
  another one, the command names the frame at the end.
- **Others at the card:** where `KILN_MCP_LOCKS` names a lock, a piece lets go of it for a moment after every 24
  pictures. If somebody waits, the piece gives its scene back, waits for its turn and loads it again.
- **How much each one gets:** `--hosts local,mini=2` says `mini` is twice as fast. Without a number all start with the same
  share. The time of the finished ranges then decides how much a machine that is done takes over from the slowest one.
- **What is copied:** the scene and the files it names (glTF buffers and textures, image sequences, scenes in the edit,
  sounds, `plugins/` when a line uses one), nothing else. All machines render that copy, so edits you make in the meantime
  wait for the next render. On the other machine it is removed after the film.
- **Stop and go on:** finished frames are PNGs in `film.frames-<key>/` next to the film. The same command renders only the
  frames that are missing. The key changes with the scene, its files, the settings and the renderer, so old and new frames
  never mix. The folder stays after the film; delete it when you no longer need it.
- **`render still=auto` and `far=`:** `still=auto` works within every stretch, whose first frame is always traced whole.
  `far=` is off, because its picture needs the whole shot; the answer says so.
- **Samples:** `tune` lines of the scenes count on every machine; `--spp` wins over them. How few samples a pt film needs
  ([`kiln tune`](#kiln-tune)) is tested once, before the first frame, on the fastest machine (without numbers the first one), and all
  of them draw with what it found. The result stands beside your scene, so the next film begins with it.
- **A machine that fails** twice in a row is out and the others get its frames. When nobody is left the command says why,
  machine by machine, and exits with 1.

Hosts are ssh names, or lines in `$KILN_HOME/hosts` (default `~/.kiln/hosts`), every key optional:

```text
# name  keys
mini    ssh=me@mini.local kiln=tools/kiln dir=farm speed=2 env="KILN_OIDN=/opt/oidn"
local   speed=1
```

`ssh=` where to connect (default: the name), `kiln=` the program there (default `kiln` on its PATH; a path without a leading
`/` starts at the home folder), `dir=` the work folder (default `.cache/kiln-farm`), `speed=` the same as `mini=2` (the number in the command wins),
`env=` a variable to set (repeat it for more), `wrap=` a command in front of kiln, for a machine with a queue. With `pt`
every machine needs Open Image Denoise, or say `--denoise kiln`.

## `kiln tune`

A `pt` film of 12 frames or more is drawn with as few samples as people hardly tell from 64. Kiln tests that by itself, before the
first frame and before some stretches of the film. A number you name wins (`--spp`, or `spp=` in the `render` line), and
`render tune=off` in the scene switches it off.

`kiln tune film.kiln` makes these tests alone and draws no film. The next film begins with the result.

- **What is compared:** parts of a few frames, drawn with 8 to 48 samples and with 64, by a measure that was fitted to what
  people see. `seen 0.8` is the result: up to 1 is allowed, which most people do not tell from 64. A film of fewer than 240 frames
  is too short for a search: it starts with 24 samples and gets more when a comparison fails.
- **Which film:** `--frames a..b` (default: the whole timeline), `--res WxH|N%` and `--cam Name`, as the film will be drawn. Every size
  and camera has a result of its own, and so have an edit that plays the scene faster or slower and a film whose light Kiln
  measured; a part of the film uses that of the whole. `--again` tests anew.
- **Where it stands:** in `film.tune` beside the scene, one line for each stretch of frames, named A, B and so on. The next film
  takes what stands there and compares only what was not compared yet on its kind of card. When the scene was changed, it compares
  a frame of every stretch and goes on from there, or tests anew if there are more than ten stretches or one of them had needed all
  64 samples. A new Kiln with other limits tests anew too. `kiln inspect film.kiln what=tune` shows the result at any time.
- **Your word counts:** a `tune` line in the scene wins over the result. `kiln edit film.kiln 'tune B spp=24'` writes it, with the
  frames that `film.tune` has for B; in the file it is the whole line, `tune B frames=413..790 spp=24` (1 to 1024 samples).
  `render spp=32` is for all other frames and `--spp` for every frame; nothing is tested then. What was changed by hand in
  `film.tune` itself is not read.
- **A video edit:** `kiln tune edit.kiln` tests every pt scene in it: the frames the edit shows, through the camera its strips name.
  The result stands beside each scene. A scene that the edit shows larger or brighter (`scale=` or the `gain=` of an `adjust` strip
  above 1.2, `finish=`) keeps its samples: that brings out noise which tests of the scene do not see.
- **Not tested:** films of fewer than 12 frames, single pictures, numbered PNGs (they use a result that is there), `denoise=` other
  than `oidn` or a machine without it, `transparent=true`, stereo cameras, `--layers` and scenes whose `comp` lines use depth or
  other layers, and sizes whose shorter side is under 96 pixels or under about a fifth of the longer one. They have the samples of
  the `render` line. `kiln tune` says which it was, and so does a film of 12 frames or more.

## `kiln seq`

The video editor. Sequencer lines live in the `.kiln` file next to the scene, one line per strip:

```text
seq fps=30 res=1920x1080                         # optional: fps, res, frames=a..b, bg=#000000
strip s1 scene=main cam=Cam frames=1..60 ch=1    # a shot of this file's scene (or scene=other.kiln)
strip i1 image=logo.png frames=20..90 ch=2 offset=500,-200 scale=0.5 in=wipe:12
strip t1 text="KILN" size=120 color=#ffcc00 pos=0.5,0.8 frames=10..50 ch=3 fade=6
strip g1 adjust sat=0 frames=60..90 ch=4         # grades everything below
sound m1 file=music.wav frames=1..120 vol=0.8 fade_out=24
sound v1 file=vo.flac frames=20..80 vol=20:0,30:1 pan=-0.3
```

- **Strips:** `scene=` `image=` `images=` (`f_####.png` or a folder) `movie=` `color=` `text=` (`font= size= color= pos=`) or
  `adjust` (`gain= lift= sat=`). Every strip takes `frames=a..b` (inclusive), `ch=` (higher draws on top), `trim=`
  (source frames skipped), `speed=`, `opacity=` (`0.8` or keys `1:0,30:1`), `blend=over|add|mul`, `offset=x,y` (pixels),
  `scale=`.
- **Time of a clip** (strips and sounds; key frames are timeline frames):
  - `speed=0.5`, or keys: `speed=30:1,45:0.2,80:0.2,95:1` is a speed ramp. 0 holds, below 0 runs back.
  - `time=1:0,40:39,80:39` names the source frame itself (0 = the source's first) instead of `trim=` and `speed=`;
    `time=12` is a freeze frame. Straight lines between keys: for a soft change use `speed=`.
  - `reverse=1` plays the same part backwards.
  - A scene strip renders the moments in between, it does not blend frames. Its shutter opens for the strip's own speed:
    at a quarter of the speed the blur is a quarter as long, and a held frame is sharp. Movies and images show their nearest
    earlier frame.
  - `sound a1 file=run.mp4 follow=c1` runs on the time of strip `c1` (frames too, unless given). The pitch follows
    the speed like a tape; `keep_pitch=1` keeps it. A held clip is silent.

  ```
  strip c1 movie=run.mp4 frames=1..120 ch=1 speed=30:1,45:0.2,80:0.2,95:1
  sound a1 file=run.mp4 follow=c1 keep_pitch=1
  strip c2 scene=shot.kiln frames=121..200 ch=1 time=121:0,150:29,170:29,200:59
  strip c3 movie=run.mp4 frames=201..260 ch=1 trim=40 reverse=1
  ```
- **Transitions:** cut (default); `fade=N` / `fade_in=N` / `fade_out=N` crossfade with what is below (overlap two strips
  on different channels for a crossfade); `in=`/`out=` `wipe|wipe_left|wipe_up|wipe_down|black:N` for wipes and fades
  to/from black.
- **Sounds:** any file ffmpeg reads (wav, flac, mp3, ogg), mixed to 48 kHz stereo: `vol=` (constant or keys), `pan=` -1..1,
  `fade=` / `fade_in=` / `fade_out=`, `trim=`, `speed=` and the other time keys. Muxed as AAC (`--audio opus` for Opus).
- **Sound from motion:** `vol_from=`, `pitch_from=` and `lowpass_from=` read an object of the scene strip on screen:
  `"Car.speed 0:0.1,20:1"` is 0.1 standing and 1 from 20 m/s on, straight in between. `speed` is m/s as seen (slow motion
  slows it, a hold is 0), `height` is m above the ground plane, `dist` is m from the camera (it jumps with a cut). A camera
  has a speed and a height too. They multiply `vol=` and `pitch=`; of two low-passes the lower one holds.
  - `pitch=1.5` (or keys) plays higher and that much faster, like a tape; with `keep_pitch=1` only higher.
    `lowpass=800` cuts above 800 Hz, 12 dB per octave. `loop=1` repeats the file without a click.

  ```
  strip s1 scene=chase.kiln cam=Side frames=1..240 ch=1
  sound engine file=engine.wav frames=1..240 loop=1 vol_from="Car.speed 0:0.2,30:1" pitch_from="Car.speed 0:0.7,30:1.6" lowpass_from="Car.dist 3:16000,60:700"
  ```
- **Sound from a place:** `at=Car` (an object or camera of the scene strip on screen) or `at=3,0,1` (metres) puts a sound
  into the scene. The camera on screen hears it: it pans to the side it is on, has its full level within `near=2` m and half
  of it at twice that distance (-6 dB), and jumps with a cut. A stereo file becomes one source. For the pan alone, or your
  own curve, `"Car.side -1:.."` and `"Car.dist .."` are readings for the `_from=` keys above.

  ```
  sound engine file=engine.wav frames=1..240 loop=1 at=Car near=3
  sound stream file=water.wav frames=1..240 loop=1 at=-4,6,0 vol=0.6
  ```
- **Sound of hits:** `sound knocks hits=Ball,Box* frames=1..240` plays once for every hit of those physics bodies (`body`
  lines; `*` = all), at its moment (slow motion and reverse too) and place, as loud as it is fast (full from 5 m/s, nothing
  under 0.2 m/s). Without `file=` Kiln builds the sound: the kind from the words in the material's or object's name (oak,
  steel, glass, rock ..), else from its look, or `kind=wood|metal|glass|stone|plastic|rubber|soft`; big things sound deeper,
  hard hits brighter. `file=knock.wav` plays that file, a little higher or lower each time. `near=` as above.

  ```
  strip s1 scene=tower.kiln frames=1..240 ch=1
  sound knocks hits=Box* frames=1..240 near=5
  sound ball hits=Ball file=thud.wav frames=1..240 vol=0.8
  ```
- **Loudness:** `seq loudness=-14 peak=-1` brings the whole mix to -14 LUFS (EBU R128) with a limiter that keeps the true
  peak under -1 dBTP; `peak=` alone only limits. -14 suits the web, -23 TV. The limit holds for
  the finished file: what AAC or Opus put on top is measured and taken off. The render prints the loudness it reached.
- **GPU only:** frames are composited with wgpu and encoded with NVENC (Linux) or VideoToolbox (macOS); `--codec libx264`
  answers `E_CODEC`.
- **Quality of scene strips:** a strip shows the picture its scene shows when you render it alone: `render mode=pt` or `fast`, its
  `spp=` and `denoise=`, motion blur, rigs, physics, `code` and `comp` lines. Shots of one edit can differ. `--mode`,
  `--spp` and `--denoise` win over all scenes. Slow motion is rendered at the moments in between, in pt too. A pt edit prints how
  long it takes after its second picture, and so does a fast one of more than a minute. Fast renders 32 samples a picture;
  `--spp 8` is about four times quicker. A pt scene that names no `spp=` is tested before the edit shows its first picture: the
  frames the edit shows, through its camera. The result stands beside the scene ([`kiln tune`](#kiln-tune)).

  ```sh
  kiln seq render edit.kiln film.mp4                      # every shot as its scene says
  kiln seq render edit.kiln draft.mp4 --mode fast --spp 1 # a quick look
  kiln seq render edit.kiln best.mp4 --mode pt --spp 256
  ```

  Over MCP, `render` of an edit does the same: no `mode` = as each scene says, and `mode=` wins. An edit is a job whose first
  reply says how long it takes and what would be quicker; `mode=fast out=film.mp4` renders the same frames fast and stops it. Contact sheets (listed
  frames, or `mode=fast` without `out`) stay fast with one sample.
- **Where to put it:** `kiln check`, `kiln render` and the MCP tools read the scene lines only and reject `strip`/`sound`/`seq`
  lines, so keep the edit in its own file next to the scene (`edit.kiln` with `strip s1 scene=main.kiln ...`); both
  files stay editable by every tool.
- Colours in sequencer lines are display sRGB. Paths are relative to the `.kiln` file. `kiln seq print` shows the
  canonical lines (they round-trip exactly).

## `kiln doctor`

```text
ok   kiln     kiln 0.1.1 (linux-x86_64), features: render oidn bridge viewer plugins seq
ok   gpu      vulkan NVIDIA GeForce RTX 3050 Laptop GPU (jolteon-vulkan)
ok   oidn     Open Image Denoise cuda 2.5.1 /home/u/oidn-2.5.1.x86_64.linux/lib/libOpenImageDenoise.so.2
ok   blender  Blender 5.3.1 /home/u/sdk/blender-5.3.1-linux-x64/blender
warn cycles   standalone Cycles not at ...; fix: set KILN_CYCLES=/path/to/cycles; only --engine kiln-cycles needs it (cycles is Blender Cycles)
ok   ffmpeg   ffmpeg 6.1.1: h264_nvenc,hevc_nvenc; h264_nvenc encodes
ok   python   Python 3.12.3 (python3)
ok   ref      depth and camera networks in /home/u/.cache/kiln/nets
ok   home     /home/u/.kiln (created on first use)
warn display  no DISPLAY or WAYLAND_DISPLAY: kiln view runs headless only; fix: ...
```

| Check | ok when | otherwise |
|---|---|---|
| `kiln` | all default features are built in | warn, with the install command |
| `gpu` | kiln-render opens a session (Vulkan ray queries on Linux, Metal on macOS); prints backend and device | fail (needs the `render` feature for the check itself) |
| `oidn` | Open Image Denoise loads (`KILN_OIDN`, or a usual place on a Mac) and opens a device; prints device, version and library | warn: `pt` uses Kiln's own denoiser |
| `blender` | Blender found (`KILN_BLENDER`, `~/sdk/blender-5.3.1-linux-x64/blender`, `PATH`) and `--version` says 5.3 | warn if missing or another version; fail if it does not run |
| `cycles` | the standalone Cycles binary (`KILN_CYCLES`) and an OCIO config (`KILN_OCIO`) exist | warn: no `--engine kiln-cycles` (`--engine cycles` is Blender Cycles either way) |
| `ffmpeg` | ffmpeg runs (from `PATH`, else `/opt/homebrew/bin` or `/usr/local/bin`: programs started from the Dock have a short `PATH`), lists the OS's hardware encoder (`h264_nvenc` on Linux, `h264_videotoolbox` on macOS) and a 0.2 s test encode with it works | fail: no MP4 output |
| `python` | `KILN_PYTHON` (default `python3`) runs | warn: Python plugins off, WASM plugins work |
| `ref` | the networks of [`kiln ref`](REF.md) are there, or can be fetched on first use | warn, with the reason: no depth and no cameras from a real film |
| `home` | `KILN_HOME` (default `~/.kiln`) is writable, or can be created | fail |
| `display` | macOS, or `DISPLAY` / `WAYLAND_DISPLAY` is set | warn: `kiln view` headless only |

`--json` prints `{"ok": bool, "checks": [{"name", "status", "detail", "hint"}]}`. Exit 1 when any check fails.
The doctor writes nothing except a probe file in an existing `KILN_HOME`, which it removes at once.

## Smaller builds

Without Blender, viewer and plugins:

```sh
cargo install --path crates/kiln-cli --no-default-features --features render
```

## Blender (optional)

Kiln does not need Blender. Install Blender 5.3 only for:

- `--mode blender` (and MCP `render mode=blender`): the same scene rendered by Blender's EEVEE or Cycles through a
  warm bridge process (`kiln-bridge`), for Blender-identical finals and parity checks;
- `kiln blender import file.blend`: Blender exports a `.blend` and Kiln imports it.

For Cycles jobs, a **standalone Cycles build** (the "Cycles pack", Apache-2.0) can render instead of
Blender: build Cycles, point `KILN_CYCLES` at its `install/cycles` binary and `KILN_OCIO` at Blender's
`config.ocio`, then ask for it by name: `--engine kiln-cycles`, or `engine=kiln-cycles` in the MCP `render` tool. It
fails with the reason when the build is missing or a scene needs something it lacks. `engine=cycles` is always
Blender's Cycles, whether `KILN_CYCLES` is set or not.

## Environment

| Variable | Default | What |
|---|---|---|
| `KILN_BLENDER` | `~/sdk/blender-5.3.1-linux-x64/blender`, then `blender` on `PATH` | Blender for `--mode blender` |
| `KILN_CYCLES` | none | standalone Cycles binary, used only by `engine=kiln-cycles` |
| `KILN_OCIO` | Blender's `config.ocio` under `~/sdk/blender-5.3.1-linux-x64` | colour config for standalone Cycles |
| `KILN_OIDN` | the loader's path, next to `kiln`, on a Mac also Homebrew and Blender.app (none there: `pt` uses Kiln's own denoiser) | Open Image Denoise 2.x folder (the unpacked release; or its `lib` dir or library file); `off` disables it |
| `KILN_OIDN_DEVICE` | `auto` (a GPU when the library has one, else CPU) | `cuda`, `metal`, `hip`, `sycl` or `cpu` |
| `KILN_OIDN_MAX_MB` | `1024` | most graphics memory Open Image Denoise may take per step; use `256` on a 4 GB card |
| `KILN_PARTS` | `1` | `2` or more: a `pt` picture in so many parts along each side, as `--parts` does |
| `KILN_ASSETS_DIR` | `~/.cache/kiln/assets` | where Poly Haven downloads are kept; `KILN_ASSETS_NET=off` stops downloads, those of the networks too |
| `KILN_NETS_DIR` | `~/.cache/kiln/nets` | where the networks of [`kiln ref`](REF.md#the-networks) are kept, 550 MB; copy the folder to a machine without internet |
| `KILN_ORT` | the one that the first `kiln ref` fetches | your own ONNX Runtime 1.x library, for a machine that none is built for |
| `KILN_HOME` | `~/.kiln` | user plugins (`plugins/`), WASM cache |
| `KILN_PYTHON` | `python3` | interpreter for Python plugins and scripts |
| `KILN_MCP_LOCKS` | none | `a.lock:b.lock` held around each GPU job (shared GPU boxes) |
| `KILN_MCP_LOCK_WAIT` | `120` | seconds an inline check waits for those locks before `E_BUSY` |

Test-only variables are in [DEV.md](DEV.md).

## Match a real picture

To build a real film again, begin with [`kiln ref`](REF.md): depth map, camera and colour graph of every shot. `kiln look` is the quick one:
it measures a picture or a film, so that a scene is matched to it by numbers. No network runs, all of it is arithmetic on the processor.

```text
kiln look real.mp4                                      the whole film, a line for every shot
kiln look real.mp4 at=15
kiln look real.mp4 at=15 vs=mine.png scene=shot.kiln
kiln look real.mp4 at=14..16.2                          a whole shot: colours of all of it, the rest from its middle
kiln edit shot.kiln 'comp Match grade like=real.mp4 at=15 frame=40'
```

| It says | How |
|---|---|
| brightness at 1, 10, 50, 90 and 99 % of the picture, tint of the dark, middle and light parts, colour strength | CIE Lab |
| up to eight main colours with their share | clusters in Lab, near ones joined |
| what is sharp, in 3 x 4 fields | fine detail against broad detail; `?` where there is none to tell by |
| light spots | bright round islands of one size; with `focus=<metres>` (and `lens=`) the f-stop that makes them |
| blur along a line, its length and direction | the edges that come back one smear further on (Yitzhaky and Kopeika 1997) |

What cannot be measured clearly is left out. A film without `at=` is measured on 24 pictures spread over it, colours only.
`vs=` prints only what the render does otherwise and the setting that moves it. Both are measured at the same width, 960 pixels or the
smaller of the two.

**A whole film.** Without `at=` a film becomes one page of at most 1,200 tokens: a line for each shot with its seconds, light, tints,
main colours, sharp fields and movement. A shot begins where the look changes: at a cut, a quick turn, a fade or after black. A blink is
listed as a dark moment and begins none, and a long shot is parted where it changes most ("goes on"). The movement is that of the
picture; `forward` or `to the left` is said when most of the shot agrees.

**The grade.** `comp <name> grade like=<file>` in an edit takes up to three small pictures of the scene in its own mode and becomes a
`color_balance` line (and an `hsv` line for the colour strength) that brings the dark, middle and light parts to those of the real
picture: the brightness of all of it, the tint of its greyest tenth, since a green hill does not mean that greys are green. `frame=<n>` or
`a..b` says which frames of the scene are measured. The scene keeps only the numbers, the same ones for every frame. The grade may go only so far, so that skin, sky and white do
not break; the reply says how near it comes, and what is left is a matter of light. It is fitted through AgX with its looks and
through Standard, not under a `lut=`.

**The camera.** `cam <name> like=<file>` in an edit puts a camera where the one of the real picture or film stood, with its lens and its way ([REF.md](REF.md#your-camera-where-the-real-one-stood)).

**Depth.** [`kiln ref`](REF.md) writes the depth of a picture as `shot_01.npz`. `depth=` takes that or the file of another program: `.npz` or `.npy` (arrays `depth` and, in
degrees, `fovx`), a `Depth` layer in an `.exr`, or a grey PNG of 16 bits with `near=` and `far=`, the metres of black and white
(`inverse=true` if it holds one divided by the distance). Such depth has the right proportions and often the wrong size, so the reply
speaks in multiples of the nearest thing until `size=x0,y0,x1,y1,<metres>` names one thing you know. With `vs=` the render's own depth is
compared after the one factor that fits best (`kiln render --layers depth`, over MCP `render layers=depth`, writes it beside the picture): how much of the picture is within 25 %,
and which fields are too near or too far.

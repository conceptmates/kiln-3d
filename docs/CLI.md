# The `kiln` command

One binary (`crates/kiln-cli`) for everything. Each subcommand is the library entry of its crate, so the
per-crate binaries (`kiln-mcp`, `kiln-view`, `kiln-parts`, `kiln-plugin`, `kiln-blender`) still work and behave
the same. `kiln --help` prints the summary; `kiln <cmd> --help` the details where the crate has them.

| Command | Crate | What |
|---|---|---|
| `kiln import <scene.glb\|sequence.json> [--extras x.json] [-o scene.kiln]` | kiln-io | glTF (+ Kiln extras) or a shot sequence to `.kiln` |
| `kiln check <scene.kiln> [--deep]` | kiln-lang | errors as `file:line:col: msg (hint)`; exit 1 on error |
| `kiln print <scene.kiln> [--all] [-o out.kiln]` | kiln-lang | canonical text |
| `kiln info <scene.kiln>` | kiln-ir | counts, timeline, render settings |
| `kiln export <scene.kiln> -o <out.glb\|sequence.json>` | kiln-io | glTF + `extras.json` |
| `kiln sel <scene.kiln> <selector>` | kiln-ir | what a selector picks |
| `kiln render <scene.kiln> [--mode fast\|pt\|blender] [--engine cycles\|eevee\|kiln-cycles] [--frames 0..59\|0,30] [--res WxH\|N%] [-o out.png\|out.mp4] [--stills 0,30] [--denoise oidn\|kiln\|off]` | kiln-mcp backends: kiln-render, kiln-bridge, kiln-cycles | one PNG per still, an MP4 for several frames; waits and prints the result line |
| `kiln sim <scene.kiln> [--json] [--fresh] [--all]` | kiln-phys | bakes rigid bodies and cloth; contacts, rest, overlap, stretch, time ([PHYSICS.md](PHYSICS.md)) |
| `kiln seq render <edit.kiln\|frames/\|f_####.png> <out.mp4> [--fps N] [--finish shot.kiln] [--codec h264_nvenc\|hevc_nvenc\|h264_videotoolbox] [--audio aac\|opus] [--frames a..b] [--res WxH] [--spp N] [--comp graph.kiln]` | kiln-seq | the video sequencer: strips and sounds in the `.kiln` file to an MP4 (GPU composite + GPU encode); `--comp`: a kiln-comp graph (`comp` lines, `render` = the edit) run on every frame before encoding; `--finish`: the same in linear light, with the shot's scene for flares ([COMP.md](COMP.md#on-finished-frames)); `kiln seq check\|print <edit.kiln>` |
| `kiln view <scene.kiln> [...]` | kiln-viewer | live window, or headless `--once --out f.png` / `--script steps.txt --out DIR` ([VIEWER.md](VIEWER.md)) |
| `kiln parts list\|describe\|make\|add\|bench ...` | kiln-parts | the parts catalog ([PARTS.md](PARTS.md)) |
| `kiln plugin list\|install\|run\|run-script ...` | kiln-plugin | plugins and scripts ([PLUGINS.md](PLUGINS.md)) |
| `kiln blender render\|script\|bench\|check <scene.kiln> ...` | kiln-bridge | Blender-identical mode; one JSON object on stdout |
| `kiln blender geo-import <file.blend>` | kiln-bridge | its Geometry Nodes modifiers as `geo` lines (or what kiln-geo lacks); JSON ([GEO.md](GEO.md)) |
| `kiln blender import <file.blend> -o <scene.kiln> [--frame N]` | kiln-bridge + kiln-io | Blender exports the scene (glTF + extras; card materials get alpha, Backfacing→Transparent becomes back-face cull), kiln-io imports it; writes `scene.kiln`, `scene.glb`, `scene.extras.json`; JSON with every drop and why ([SHORTS.md](SHORTS.md)) |
| `kiln mcp [--project scene.kiln]` | kiln-mcp | stdio MCP server (setup in [START.md](START.md#4-let-an-agent-do-it)) |
| `kiln doctor [--json]` | kiln-cli | what works on this machine, with fixes |
| `kiln --version` | kiln-cli | version and built-in features |

## Features

`render`, `oidn`, `bridge`, `viewer`, `plugins`, `seq`, all on by default. A command whose feature is off answers
`E_FEATURE: this kiln was built without the <f> feature` (exit 2). Without `render`, `kiln render --mode fast|pt`
answers `E_NO_RENDER`; without `bridge`, `--mode blender` answers `E_NO_BLENDER`. The kiln-mcp crate has a
`plugins` feature too (default on); a lean `kiln` leaves wasmtime out and plugin calls answer `E_NO_PLUGINS`.

## `kiln render`

The same code as the MCP `render` tool: the scene is opened as a project (so `PROJECT.kiln.md` and `.kiln/` next
to it hold the render log), the render runs on the resident backend, and the command waits for it (`wait` calls
until the job is done). `-o` is relative to the current folder; without it, files go to `renders/` next to the
scene as `r<rev>_<mode>_<frames>.png|mp4`. Without `--mode` a render uses the scene's `render mode=fast|pt`. Scenes
started with MCP `scene open=<new name>` say `mode=pt` (best quality). In a pt scene toon, ink and flat looks and
stills at half size or less still render `fast`; `--mode pt` forces pt. A scene with neither goes native when that keeps the whole scene: `fast` for an EEVEE scene, `pt` for a
Cycles one, and `blender` when the native renderer would drop something (the reply's `route:` line says which and
why; as in the MCP tool). Native finals render `fast` at 32 samples.
In blender mode `--engine cycles` (and a Cycles scene without `--engine`) is Blender's Cycles, also when `KILN_CYCLES`
is set; `--engine kiln-cycles` is the standalone Cycles build in `KILN_CYCLES` (Cycles XML, not Blender) and fails when
the job could not run on it. The command prints `engine: Blender Cycles` (or the other name) on stderr.
`kiln blender render` uses the same names.
`KILN_MCP_BACKEND=stub` swaps in the test backends. Exit 0 on success, 1 when the render fails, 2 on bad
arguments or a scene that does not parse.

`--denoise` picks the `pt` denoiser for this render (else the scene's `render denoise=` line, default `oidn`):
`oidn` = Intel Open Image Denoise when `KILN_OIDN` points at the library (Kiln's own denoiser otherwise, and a line on stderr says so), `kiln` =
Kiln's own, `off` = none. The result line names the one that ran (`jolteon-vulkan+oidn-cuda`, `+kiln`, `+off`).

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
- **Loudness:** `seq loudness=-14 peak=-1` brings the whole mix to -14 LUFS (EBU R128) with a limiter that keeps the true
  peak under -1 dBTP; `peak=` alone only limits. -14 suits the web, -23 TV. The limit holds for
  the finished file: what AAC or Opus put on top is measured and taken off. The render prints the loudness it reached.
- **GPU only:** frames are composited with wgpu and encoded with NVENC (Linux) or VideoToolbox (macOS); `--codec libx264`
  answers `E_CODEC`. Scene strips render with the Kiln renderer (fast mode; `--spp N` for final quality).
- **Where to put it:** `kiln check`, `kiln render` and the MCP tools read the scene lines only and reject `strip`/`sound`/`seq`
  lines, so keep the edit in its own file next to the scene (`edit.kiln` with `strip s1 scene=main.kiln ...`); both
  files stay editable by every tool.
- Colours in sequencer lines are display sRGB. Paths are relative to the `.kiln` file. `kiln seq print` shows the
  canonical lines (they round-trip exactly).

## `kiln doctor`

```text
ok   kiln     kiln 0.0.1 (linux-x86_64), features: render oidn bridge viewer plugins seq
ok   gpu      vulkan NVIDIA GeForce RTX 3050 Laptop GPU (jolteon-vulkan)
ok   oidn     Open Image Denoise cuda 2.5.1 /home/u/oidn-2.5.1.x86_64.linux/lib/libOpenImageDenoise.so.2
ok   blender  Blender 5.3.1 /home/u/sdk/blender-5.3.1-linux-x64/blender
warn cycles   standalone Cycles not at ...; fix: set KILN_CYCLES=/path/to/cycles; only --engine kiln-cycles needs it (cycles is Blender Cycles)
ok   ffmpeg   ffmpeg 6.1.1: h264_nvenc,hevc_nvenc; h264_nvenc encodes
ok   python   Python 3.12.3 (python3)
ok   home     /home/u/.kiln (created on first use)
warn display  no DISPLAY or WAYLAND_DISPLAY: kiln view runs headless only; fix: ...
```

| Check | ok when | otherwise |
|---|---|---|
| `kiln` | all default features are built in | warn, with the install command |
| `gpu` | kiln-render opens a session (Vulkan ray queries on Linux, Metal on macOS); prints backend and device | fail (needs the `render` feature for the check itself) |
| `oidn` | Open Image Denoise loads (`KILN_OIDN`) and opens a device; prints device, version and library | warn: `pt` uses Kiln's own denoiser |
| `blender` | Blender found (`KILN_BLENDER`, `~/sdk/blender-5.3.1-linux-x64/blender`, `PATH`) and `--version` says 5.3 | warn if missing or another version; fail if it does not run |
| `cycles` | the standalone Cycles binary (`KILN_CYCLES`) and an OCIO config (`KILN_OCIO`) exist | warn: no `--engine kiln-cycles` (`--engine cycles` is Blender Cycles either way) |
| `ffmpeg` | ffmpeg runs, lists the OS's hardware encoder (`h264_nvenc` on Linux, `h264_videotoolbox` on macOS) and a 0.2 s test encode with it works | fail: no MP4 output |
| `python` | `KILN_PYTHON` (default `python3`) runs | warn: Python plugins off, WASM plugins work |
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
| `KILN_OIDN` | none (`pt` uses Kiln's own denoiser) | Open Image Denoise 2.x folder (the unpacked release; or its `lib` dir or library file); `off` disables it |
| `KILN_OIDN_DEVICE` | `auto` (a GPU when the library has one, else CPU) | `cuda`, `metal`, `hip`, `sycl` or `cpu` |
| `KILN_OIDN_MAX_MB` | `1024` | most graphics memory Open Image Denoise may take per step; use `256` on a 4 GB card |
| `KILN_ASSETS_DIR` | `~/.cache/kiln/assets` | where Poly Haven downloads are kept; `KILN_ASSETS_NET=off` stops downloads |
| `KILN_HOME` | `~/.kiln` | user plugins (`plugins/`), WASM cache |
| `KILN_PYTHON` | `python3` | interpreter for Python plugins and scripts |
| `KILN_MCP_LOCKS` | none | `a.lock:b.lock` held around each GPU job (shared GPU boxes) |
| `KILN_MCP_LOCK_WAIT` | `120` | seconds an inline check waits for those locks before `E_BUSY` |

Test-only variables are in [DEV.md](DEV.md).

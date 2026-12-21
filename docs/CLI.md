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
| `kiln render <scene.kiln> [--mode fast\|pt\|blender] [--engine cycles\|eevee] [--frames 0..59\|0,30] [--res WxH\|N%] [-o out.png\|out.mp4] [--stills 0,30]` | kiln-mcp backends: kiln-render, kiln-bridge, kiln-cycles | one PNG per still, an MP4 for several frames; waits and prints the result line |
| `kiln seq render <edit.kiln> <out.mp4> [--codec h264_nvenc\|hevc_nvenc\|h264_videotoolbox] [--audio aac\|opus] [--frames a..b] [--res WxH] [--spp N] [--comp graph.kiln]` | kiln-seq | the video sequencer: strips and sounds in the `.kiln` file to an MP4 (GPU composite + GPU encode); `--comp`: a kiln-comp graph (`comp` lines, `render` = the edit) run on every frame before encoding; `kiln seq check\|print <edit.kiln>` |
| `kiln view <scene.kiln> [...]` | kiln-viewer | live window, or headless `--once --out f.png` / `--script steps.txt --out DIR` ([VIEWER.md](VIEWER.md)) |
| `kiln parts list\|describe\|make\|add\|bench ...` | kiln-parts | the parts catalog ([PARTS.md](PARTS.md)) |
| `kiln plugin list\|install\|run\|run-script ...` | kiln-plugin | plugins and scripts ([PLUGINS.md](PLUGINS.md)) |
| `kiln blender render\|script\|bench\|check <scene.kiln> ...` | kiln-bridge | Blender-identical mode; one JSON object on stdout |
| `kiln blender geo-import <file.blend>` | kiln-bridge | its Geometry Nodes modifiers as `geo` lines (or what kiln-geo lacks); JSON ([GEO.md](GEO.md)) |
| `kiln blender import <file.blend> -o <scene.kiln> [--frame N]` | kiln-bridge + kiln-io | Blender exports the scene (glTF + extras; card materials get alpha, Backfacing→Transparent becomes back-face cull), kiln-io imports it; writes `scene.kiln`, `scene.glb`, `scene.extras.json`; JSON with every drop and why ([SHORTS.md](SHORTS.md)) |
| `kiln mcp [--project scene.kiln]` | kiln-mcp | stdio MCP server (setup in the [README](../README.md#5-connect-claude-code-mcp)) |
| `kiln doctor [--json]` | kiln-cli | what works on this machine, with fixes |
| `kiln --version` | kiln-cli | version and built-in features |

## Features

`render`, `bridge`, `viewer`, `plugins`, `seq`, all on by default. A command whose feature is off answers
`E_FEATURE: this kiln was built without the <f> feature` (exit 2). Without `render`, `kiln render --mode fast|pt`
answers `E_NO_RENDER`; without `bridge`, `--mode blender` answers `E_NO_BLENDER`. The kiln-mcp crate has a
`plugins` feature too (default on); a lean `kiln` leaves wasmtime out and plugin calls answer `E_NO_PLUGINS`.

## `kiln render`

The same code as the MCP `render` tool: the scene is opened as a project (so `PROJECT.kiln.md` and `.kiln/` next
to it hold the render log), the render runs on the resident backend, and the command waits for it (`wait` calls
until the job is done). `-o` is relative to the current folder; without it, files go to `renders/` next to the
scene as `r<rev>_<mode>_<frames>.png|mp4`. Without `--mode` a render goes native when that keeps the whole scene: `fast` for an EEVEE scene, `pt` for a
Cycles one, and `blender` when the native renderer would drop something (the reply's `route:` line says which and
why; as in the MCP tool). Native finals render `fast` at 32 samples.
`KILN_MCP_BACKEND=stub` swaps in the test backends. Exit 0 on success, 1 when the render fails, 2 on bad
arguments or a scene that does not parse.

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
- **Transitions:** cut (default); `fade=N` / `fade_in=N` / `fade_out=N` crossfade with what is below (overlap two strips
  on different channels for a crossfade); `in=`/`out=` `wipe|wipe_left|wipe_up|wipe_down|black:N` for wipes and fades
  to/from black.
- **Sounds:** any file ffmpeg reads (wav, flac, mp3, ogg), mixed to 48 kHz stereo: `vol=` (constant or keys), `pan=` -1..1,
  `fade=` / `fade_in=` / `fade_out=`, `trim=`, `speed=`. Muxed as AAC (`--audio opus` for Opus).
- **GPU only:** frames are composited with wgpu and encoded with NVENC (Linux) or VideoToolbox (macOS); `--codec libx264`
  answers `E_CODEC`. Scene strips render with the Kiln renderer (fast mode; `--spp N` for final quality).
- **Where to put it:** `kiln check`, `kiln render` and the MCP tools read the scene lines only and reject `strip`/`sound`/`seq`
  lines, so keep the edit in its own file next to the scene (`edit.kiln` with `strip s1 scene=main.kiln ...`); both
  files stay editable by every tool.
- Colours in sequencer lines are display sRGB. Paths are relative to the `.kiln` file. `kiln seq print` shows the
  canonical lines (they round-trip exactly).

## `kiln doctor`

```text
ok   kiln     kiln 0.0.1 (linux-x86_64), features: render bridge viewer plugins
ok   gpu      vulkan NVIDIA GeForce RTX 3050 Laptop GPU (jolteon-vulkan)
ok   blender  Blender 5.3.1 /home/u/sdk/blender-5.3.1-linux-x64/blender
warn cycles   standalone Cycles not at ...; fix: set KILN_CYCLES=/path/to/cycles; until then Cycles renders go through Blender
ok   ffmpeg   ffmpeg 6.1.1: h264_nvenc,hevc_nvenc; h264_nvenc encodes
ok   python   Python 3.12.3 (python3)
ok   home     /home/u/.kiln (created on first use)
warn display  no DISPLAY or WAYLAND_DISPLAY: kiln view runs headless only; fix: ...
```

| Check | ok when | otherwise |
|---|---|---|
| `kiln` | all four features are built in | warn, with the install command |
| `gpu` | kiln-render opens a session (Vulkan ray queries on Linux, Metal on macOS); prints backend and device | fail (needs the `render` feature for the check itself) |
| `blender` | Blender found (`KILN_BLENDER`, `~/sdk/blender-5.3.1-linux-x64/blender`, `PATH`) and `--version` says 5.3 | warn if missing or another version; fail if it does not run |
| `cycles` | the standalone Cycles binary (`KILN_CYCLES`) and an OCIO config (`KILN_OCIO`) exist | warn: Cycles finals go through Blender |
| `ffmpeg` | ffmpeg runs, lists the OS's hardware encoder (`h264_nvenc` on Linux, `h264_videotoolbox` on macOS) and a 0.2 s test encode with it works | fail: no MP4 output |
| `python` | `KILN_PYTHON` (default `python3`) runs | warn: Python plugins off, WASM plugins work |
| `home` | `KILN_HOME` (default `~/.kiln`) is writable, or can be created | fail |
| `display` | macOS, or `DISPLAY` / `WAYLAND_DISPLAY` is set | warn: `kiln view` headless only |

`--json` prints `{"ok": bool, "checks": [{"name", "status", "detail", "hint"}]}`. Exit 1 when any check fails.
The doctor writes nothing except a probe file in an existing `KILN_HOME`, which it removes at once.

# Quick start

## 1. Install

You need Rust 1.99 or newer and `ffmpeg`; on a Mac also the Xcode command-line tools. This builds the `kiln` command:

```sh
cargo install --locked --git https://github.com/conceptmates/kiln-3d kiln-cli
```

To have the examples and docs next to it, clone instead:

```sh
git clone https://github.com/conceptmates/kiln-3d kiln && cd kiln
cargo install --locked --path crates/kiln-cli
```

For clean `pt` pictures Kiln uses Open Image Denoise. On a Mac it finds the copy in Blender.app or Homebrew's (`brew install open-image-denoise`)
by itself. Elsewhere, unpack [Open Image Denoise 2.x](https://github.com/RenderKit/oidn/releases) and add its folder to your shell profile:

```sh
export KILN_OIDN=/path/to/oidn-2.5.1.x86_64.linux
kiln doctor
```

### Windows

Kiln opens the NVIDIA card itself through Vulkan, which comes with the normal driver; there is no WSL in between. Install Rust with the installer
from [rustup.rs](https://rustup.rs) (it offers Visual Studio's C++ build tools when they are missing: Kiln needs them). Then in PowerShell:

```powershell
winget install Gyan.FFmpeg
cargo install --locked --git https://github.com/conceptmates/kiln-3d kiln-cli
setx KILN_OIDN "C:\path\to\oidn-2.5.1.x64.windows"
kiln doctor                                    # in a new window, which knows the paths
```

The commands on this page are for a Unix shell; Git Bash runs them on Windows. Missing there: `kiln keep` with
`kiln render --keep` ([the scene stays loaded](CLI.md#keep-the-scene-loaded)), depth and cameras in [`kiln ref`](REF.md#the-networks), and
other computers in `--hosts` ([it needs `rsync`](CLI.md#one-film-on-several-machines)). Blender mode is written for Windows, but nobody has run
it there yet.

## 2. Make a scene

```sh
cat > demo.kiln <<'EOF'
kiln 1
scene demo
timeline fps=24 frames=0..47
render mode=pt res=1280x720
world color=0.6,0.7,0.85 strength=0.5
mat Warm base=#c9b49a rough=0.8
mesh Plane plane size=12
obj Floor mesh=Plane mat=Warm
light Sun sun strength=3 temp=5000 angle=2 rot=-50,0,30
cam Cam pos=0,-3.4,1.5 rot=77,0,0 lens=40
EOF
kiln parts add demo.kiln table --name Table
kiln parts add demo.kiln bottle --name Bottle --at 0,0,0.75
kiln parts add demo.kiln mug --name Mug --at 0.3,0,0.75
echo 'move Cam orbit of=Table by=40' >> demo.kiln
kiln check demo.kiln
```

`kiln import model.glb` turns a glTF, FBX, OBJ, STL, PLY, SPZ or BVH file into a `.kiln` scene instead.

## 3. Render it

The very first render takes some minutes and prints nothing until it is done: the graphics driver compiles the renderer once
and keeps the result.

Best quality (the scene says `mode=pt`), quick look, short film, live window that reloads when you save:

```sh
kiln render demo.kiln -o demo.png
kiln render demo.kiln --mode fast -o quick.png
kiln render demo.kiln --mode fast --frames 0..47 -o demo.mp4
kiln view demo.kiln
```

## 4. Let an agent do it

Claude Code gets the six tools and both skills in one line (version 2.1.275 or newer):

```sh
claude plugin install kiln --marketplace https://kilnfilm.pages.dev/marketplace.json
```

Only the tools: `claude mcp add -s user kiln -- kiln mcp`. In Codex: `codex mcp add kiln -- kiln mcp`.

Then ask: "Open demo.kiln, put a plant next to the table, check that it stands on the floor, and render it."

The `.kiln` file stays yours while an agent works on it. An edit changes the lines of the statements it changes and
leaves all others, comments included, as they are. What you or a second server write to the file comes in before the
agent's next call, and its reply says so. A file that does not parse is refused with its line and never overwritten,
and a write-protected one is never written.

For other agents, add `{"mcpServers": {"kiln": {"command": "kiln", "args": ["mcp"]}}}` to their MCP settings.
`npx skills add conceptmates/kiln-3d` gives any agent the two skills: [kiln](../skills/kiln/SKILL.md) for the tool and
[kiln-video](../skills/kiln-video/SKILL.md) for the whole way from an idea to a finished film. They work with a shell alone, too.
[The same way for people](https://kilnfilm.pages.dev/make-a-video-with-ai/), with every command.

More: [every command](CLI.md), [settings and optional tools](CLI.md#environment), [all docs](INDEX.md).

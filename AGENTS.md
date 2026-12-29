# Notes for coding agents

Kiln is a free, open-source 3D program that agents drive through text: `.kiln` scene files, an MCP server, a command line and a GPU
renderer. Rust, GPL-3.0-or-later, alpha.

**You want to make a picture or a film, not change Kiln?** Then you don't need this source code. Read
[skills/kiln-video/SKILL.md](skills/kiln-video/SKILL.md) for the whole way from an idea to a finished MP4, or
[skills/kiln/SKILL.md](skills/kiln/SKILL.md) for the tool itself. Install, limits and measured numbers on one page: [llms.txt](llms.txt).

## Build and test

```sh
cargo build --release -p kiln-cli                        # writes target/release/kiln
cargo test -p kiln-lang                                  # the crate you changed; the whole workspace before a pull request
cargo clippy --workspace --all-targets -- -D warnings
```

A test that needs a GPU, Blender or test scenes skips when they are missing, prints a line that starts with `SKIPPED` and still counts
as passed. [docs/DEV.md](docs/DEV.md) has the variables that turn these tests on. After a change to the renderer, render a picture and look at it.

## Where things are

| What | Where |
|---|---|
| the program `kiln` and its commands | `crates/kiln-cli` |
| the `.kiln` language | `crates/kiln-lang` reads and prints it, `crates/kiln-ir` holds the scene and its edits, `crates/kiln-code` runs `code` blocks |
| the six MCP tools, also `kiln edit` and `kiln inspect` | `crates/kiln-mcp`; measuring in `crates/kiln-oracle`, "what looks fake" in `crates/kiln-check` |
| rendering | `crates/kiln-render` on our fork of Jolteon in `vendor/jolteon`; materials in `crates/kiln-mat` |
| ready parts and looks | `crates/kiln-parts` on our fork of Sculta in `vendor/sculta`; `looks/`, `presets/` |
| physics, liquid and smoke, the sea, bones | `crates/kiln-phys`, `crates/kiln-fluid`, `crates/kiln-water`, `crates/kiln-rig` |
| cutting a film, titles, sound, effects | `crates/kiln-seq`, `crates/kiln-comp` |
| following a real clip | `crates/kiln-ref`, `crates/kiln-track`, `crates/kiln-depth` |
| the website, the skill `kiln-video`, `llms.txt`, the plugin for Claude Code | [site/](site/README.md) |
| documentation | [docs/INDEX.md](docs/INDEX.md) |

## Rules

- `scene`, `edit`, `inspect`, `render`, `wait` and `run` are the whole MCP interface. New abilities become lines in the language or plugins, not new tools.
- Don't write a number that nobody measured, neither in the docs nor on the site. [docs/RESULTS.md](docs/RESULTS.md) shows how we measure.
- A change in `vendor/` gets a line in that folder's `KILN_PATCHES.md`.
- Add pictures, models or sounds from others only if their licence allows it, and credit them in [docs/CREDITS.md](docs/CREDITS.md).
- `llms.txt`, `skills/kiln-video/SKILL.md` and `.claude-plugin/marketplace.json` are written by `node site/build.js`. Change them in `site/src/`.
- One topic per pull request, with how you checked it. More in [CONTRIBUTING.md](CONTRIBUTING.md).

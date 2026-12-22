# Contributing to Kiln

Kiln is alpha: the `.kiln` format, the CLI and the MCP replies can still change. Issues, render-difference reports
and small focused pull requests are all welcome.

## Build, test, lint

Rust 1.99 or newer. Everything Kiln needs is in the repository or on crates.io (`vendor/` holds the Jolteon and
Sculta forks).

```sh
cargo build --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

A fresh checkout needs no environment variables: tests that need test scenes, Blender, a tokenizer or a GPU skip
and print why. [docs/DEV.md](docs/DEV.md) lists the variables that turn them on and how to run the GPU suites.

To try a change end to end:

```sh
cargo build --release -p kiln-cli
target/release/kiln doctor
target/release/kiln render my_scene.kiln --mode fast -o preview.png
```

## Pull requests

- One topic per pull request; say what changed and how you checked it (tests, a render, a measurement).
- Keep `cargo test` and `cargo clippy -- -D warnings` clean, and run `rustfmt` on the files you touch.
- Renderer or parity changes: include before/after numbers (ms per frame, SSIM against Blender) with the method,
  the same way [docs/RESULTS.md](docs/RESULTS.md) does. Don't quote a number you didn't measure.
- Changes to vendored code (`vendor/jolteon`, `vendor/sculta`) are listed in that folder's `KILN_PATCHES.md`.
- Don't add third-party assets unless their licence allows redistribution (CC0 is easiest); credit them in [docs/CREDITS.md](docs/CREDITS.md).
- By contributing you agree that your contribution is licensed under GPL-3.0-or-later, like the rest of Kiln
  (vendored code keeps its own licence).

## Reporting a bug

Use the **Bug report** issue template. Please include:

- `kiln doctor` output (it has the OS, GPU backend and driver checks; remove anything you consider private);
- the exact command or MCP call, what you expected and what happened (the full error line, with its code);
- the smallest `.kiln` file that shows it, if a scene is involved.

## Reporting a render difference

Kiln aims to look like Blender for the same scene. If a Kiln render differs from Blender (EEVEE or Cycles), or `fast`
differs from `pt` more than it should, use the **Render difference** template and attach:

1. **A scene file** that shows it: a `.kiln` file, or a `.glb` plus its `extras.json`, or a small `.blend`. Use only
   assets you may share (your own, or CC0); smaller is better.
2. **The command** for each side, e.g. `kiln render scene.kiln --mode fast --frames 30 -o kiln.png` and
   `kiln render scene.kiln --mode blender --engine eevee --frames 30 -o blender.png`.
3. **Both images** at the same frame and resolution, and the SSIM if you measured it (we use scikit-image
   `structural_similarity` on 8-bit RGB, `channel_axis=-1`, `data_range=255`).
4. Versions: the Kiln commit (`git rev-parse --short HEAD`), Blender version, GPU and driver, OS.

A crop that points at the difference (a shadow, a reflection, a missing texture) helps more than a full frame.

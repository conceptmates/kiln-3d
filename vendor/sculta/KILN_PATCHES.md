# vendor/sculta: Kiln-owned Sculta copy (geometry kernel for `crates/kiln-parts`)

Source copy of upstream Sculta **v0.6.0** (`b7079ac7`, 2026-12-28). MIT, as upstream is since that version;
`LICENSE` kept unchanged. (Before: `bdf8553` of 2026-12-15, GPL-3.0-or-later.)

    git -C sculta archive v0.6.0 \
        LICENSE README.md Cargo.toml Cargo.lock clippy.toml crates/sculta-core docs/reference/cli.md

Copied: `sculta-core` only (the polyhedral kernel: primitives, strict-manifold CSG, bevel, shell, subsurf, loft,
sweep, thread, text3d, gears, hull, surface mapping, patterns, invariants, GLB export). `docs/reference/cli.md` is only
there because the upstream test `tests/lint_codes_doc.rs` `include_str!`s it.

Left out (not needed by Kiln): `sculta-lang`, `sculta-cli`, `sculta-mcp`, `sculta-server`, `sculta-wasm`,
`sculta-print`, `sculta-cad`, `sculta-sheet`, `sculta-fem`, `assets/`, `bench/`, `wasm/`, `sandbox/`, `lib/`,
`notebooks/`, `research/`, `examples/`, `Dockerfile`, npm files, and `crates/sculta-core/vendor/fastlibjpeg`: C code that
only the feature `jpeg` builds, which Kiln leaves off.

## Workspace

`vendor/sculta` is its own nested Cargo workspace (like `vendor/jolteon`). The Kiln root workspace lists it under
`exclude`; `crates/kiln-parts` depends on `sculta-core` by path, so it builds with Kiln's target dir and
lockfile. Upstream tests still run from here (617 pass): `cd vendor/sculta && CARGO_TARGET_DIR=<tmp> cargo test
--release -p sculta-core`; that run prunes the upstream `Cargo.lock` to the one member, so `git checkout` it after.

## Patches, in apply order

Patches are kept minimal; each is also stored as a diff in `patches/`.

| patch | files | purpose |
|---|---|---|
| k01 | `Cargo.toml` (`patches/k01-workspace-members.patch`) | workspace `members` / `default-members` trimmed to `crates/sculta-core`, the only crate copied (upstream lists 10, which would not load) |
| k02 | `crates/sculta-core/src/export.rs` (`patches/k02-glb-sources.patch`) | `glb_sources(mesh)`: the mesh vertex behind each written vertex, so `kiln-parts` can add its own vertex attributes (`_PIVOT`, `_SWAY`) |
| k03 | `crates/sculta-core/src/ops.rs` (`patches/k03-bevel-outline.patch`), test `tests/k03_outline.rs` | a bevel is no longer shrunk for the whole solid because one helper triangle of a flat face would turn over: the outline of the face decides. The warning says the width the edges got, not that of the narrowest corner |

No other source file of `sculta-core` is changed.

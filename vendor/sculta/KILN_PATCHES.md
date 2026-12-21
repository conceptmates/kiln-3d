# vendor/sculta: Kiln-owned Sculta copy (geometry kernel for `crates/kiln-parts`)

Source copy of upstream Sculta at **bdf85539a2b4** (`bdf8553`, 2026-12-15; the commit Phase 0 verified in
`kiln-phase0/geometry/REPORT.md`: 556 tests pass). GPL-3.0-or-later like Kiln; `LICENSE` kept unchanged.

    git -C kiln-phase0/geometry/src/sculta archive bdf8553 \
        LICENSE README.md Cargo.toml Cargo.lock clippy.toml crates/sculta-core docs/reference/cli.md

Copied: `sculta-core` only (the polyhedral kernel: primitives, strict-manifold CSG, bevel, shell, subsurf, loft,
sweep, thread, text3d, gear, patterns, invariants, GLB export). `docs/reference/cli.md` is only there because
the upstream test `tests/lint_codes_doc.rs` `include_str!`s it.

Left out (not needed by Kiln): `sculta-lang`, `sculta-cli`, `sculta-mcp`, `sculta-server`, `sculta-wasm`,
`sculta-print`, `sculta-cad`, `assets/`, `bench/`, `wasm/`, `sandbox/`, `lib/`, `notebooks/`, `research/`,
`examples/`, `Dockerfile`, npm files.

## Workspace

`vendor/sculta` is its own nested Cargo workspace (like `vendor/jolteon`). The Kiln root workspace lists it under
`exclude`; `crates/kiln-parts` depends on `sculta-core` by path, so it builds with Kiln's target dir and
lockfile. Upstream tests still run from here (288 pass): `cd vendor/sculta && CARGO_TARGET_DIR=<tmp> cargo test
--release -p sculta-core`; that run prunes the upstream `Cargo.lock` to the one member, so `git checkout` it after.

## Patches, in apply order

Patches are kept minimal; each is also stored as a diff in `patches/`.

| patch | files | purpose |
|---|---|---|
| k01 | `Cargo.toml` (`patches/k01-workspace-members.patch`) | workspace `members` / `default-members` trimmed to `crates/sculta-core`, the only crate copied (upstream lists 8, which would not load) |

No source file of `sculta-core` is changed.

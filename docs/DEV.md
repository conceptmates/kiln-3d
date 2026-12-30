# Developing Kiln

```sh
cargo build --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

A fresh checkout needs no environment variables: tests that need test scenes, Blender, a tokenizer or a GPU
skip and print why (`skipped: ... (set KILN_TEST_SCENES)`). The variables below turn them on. Third-party models
used in some tests (Sketchfab scenes and a skin fixture taken from one) are not in this repository; when they are
absent those cases skip too.

## Test data and tools

The test scenes are `<name>/scene.glb` + `extras.json`, exported from Blender 5.3.1 (`product_pbr`,
`character_anim`, `motion_graphics`, `toon_npr`, `sequence`). They are not in the repository yet.

| Variable | Points to | Used by |
|---|---|---|
| `KILN_SCENES` | a root holding `baseline/scenes/<name>/` (and, optionally, third-party `sketchfab/scenes/<name>/`) | kiln-io `real_scenes_roundtrip`; kiln-mcp `product_pbr_goldens` and bridge tests |
| `KILN_TEST_SCENES` | the `baseline/scenes` dir itself | kiln-render `gpu_session` |
| `KILN_TEST_ENV` | a dir with the converted `world_interior.exr` (Blender's interior studio light) | kiln-render `pt_toggles_world_sun` |
| `KILN_SMOKE_DIR` | a dir with `product_pbr.kiln` + `scene.glb` | kiln-plugin `product_pbr_end_to_end` |
| `KILN_TIKTOKEN_PY` | a Python with `tiktoken` installed | kiln-mcp `token_budget` |
| `TIKTOKEN_CACHE_DIR` | tiktoken's cache (optional; else tiktoken's default) | kiln-mcp `token_budget` |
| `KILN_AGX_SAMPLES` | a text file of PyOpenColorIO AgX / Standard samples | kiln-cycles `agx_matches_ocio` |
| `KILN_CYCLES` | a standalone Cycles build's `install/cycles` | standalone Cycles (runtime, `kiln doctor`, bridge tests) |
| `KILN_OIDN` | an Open Image Denoise 2.x release folder (see [START.md](START.md#1-install)) | kiln-render `pt_denoise_modes` and jolteon-gpu `oidn_smooths_a_noisy_flat_image_when_available` run OIDN (else they check the fallback) |
| `KILN_REQUIRE_GPU` | `1` on a GPU machine | GPU suites fail instead of skipping when the GPU or scenes are missing |
| `KILN_TEST_MODE` | `fast` leaves the path tracer out (its graph kernels take minutes to compile on a new NVIDIA driver) | kiln-render `mat_graph` |
| `KILN_OUT` | optional, default `target/kiln-scenes` | kiln-io `real_scenes_roundtrip` output |
| `KILN_BLESS` | set to rewrite goldens | kiln-mcp golden tests |

Scripts (manual tools, not run by `cargo test`):

| Variable | Default | Used by |
|---|---|---|
| `KC` | `target/release/examples/comp` of this checkout | `crates/kiln-comp/parity/kiln_side.sh` |
| `KP` | `target/release/kiln-parts` of this checkout | `crates/kiln-parts/examples/product_scene.sh` |
| `KILN_PARTS_E2E` | none (or pass the output dir as `$1`; it is wiped) | `crates/kiln-parts/examples/product_scene.sh` |

Runtime variables (`KILN_BLENDER`, `KILN_OCIO`, `KILN_HOME`, `KILN_PYTHON`, `KILN_MCP_LOCKS`, ...) are in the
[CLI.md](CLI.md#environment).

## Skipped tests

A test that can't run here (no GPU, no scenes, no Blender) returns early, and `cargo test` calls that `ok`. Each one
also prints a line past the runner's capture, so count them before you trust a green run:

```sh
cargo test --workspace > test.log 2>&1; grep "^SKIPPED " test.log
# SKIPPED bloom_spreads_a_hot_pixel_symmetrically: set KILN_REQUIRE_GPU=1 to run GPU tests
```

In a new test call `kiln_skip::skip("reason")` before the early return. A line that starts with "only" means that part
of a test did not run. Tests marked `#[ignore]` show up in the runner's own `ignored` count instead.

## GPU suites

The `bridge` suite needs Blender 5.3. Run them on an otherwise idle GPU, with `KILN_REQUIRE_GPU=1` and the scene variables set, for example:

```sh
KILN_REQUIRE_GPU=1 cargo test --release -p kiln-render --features oidn --test gpu_session --test oidn_off
cargo test -p kiln-mcp --features bridge --test bridge -- --ignored
(cd vendor/jolteon && JOLTEON_REQUIRE_GPU=1 cargo test --release -p jolteon-gpu)
```


`oidn` is a kiln-render feature (on in `kiln`'s defaults). The library is never linked at build time: jolteon-gpu
opens it with `dlopen` (`LoadLibraryExW` on Windows) from `KILN_OIDN` (or the loader path, on a Mac also Homebrew and Blender.app) and declares the few C functions it calls, so a
build without the library still runs and `pt` falls back to Kiln's own denoiser. Measurement knobs (not for
users): `KILN_OIDN_DEVICE=cpu` forces OIDN's CPU device, `KILN_OIDN_AUX=prefilter|raw|clean` picks how the albedo /
normal reach OIDN (default `prefilter`, OIDN's own recipe), `KILN_OIDN_MAX_MB` caps each filter's
scratch memory (default 1024; after an out-of-memory error 512, 256, 128), `KILN_OIDN_FIT=1` starts lower when the card has less free (off: not proven to give the same picture), `KILN_OIDN_FAIL_MB=<n>` makes every cap above `n` MB run out of memory (tests), `KILN_OIDN_ANE=1` lets macOS put parts of the clean-up on the Neural Engine again (k230: slower, and the same scene could come out with other pixels while another program used it), `JOLTEON_PROFILE=1` prints the denoise time and why OIDN is off. Path tracer experiments, all off until the slow test round has measured them: `KILN_PT_QMC=1` (k97), `KILN_PT_AUX=avg` (k98), `KILN_BLAS_REBUILD=<n>` (k99). Ray trees of a loaded scene on Vulkan (k187): `KILN_TREE_TURN_MB=<n>` is the scratch that the trees of one turn share (256), `KILN_TREE_FAIL=<n>` refuses the n-th memory they ask for (tests).
`kiln-render-bench --mode pt --denoise oidn|kiln|off --seed N --seeds N` renders the denoiser comparisons in
[RESULTS.md](RESULTS.md).

### Where the seconds of a render go

`KILN_TIMES=1` prints one line per loading step to stderr: milliseconds, the memory of the process, the step's name.
An inner step is printed before, and further to the right than, the step that holds it.

### A reference picture for `fast`

Never build one as the mean of many frames with few samples. Part of the noise of a low-sample `fast` frame is the
same in every frame, so that mean settles on a wrong picture. Use many samples **per frame** (64 or more) instead.
Measured on a bending fur plate against a mean of many sharp frames (error left of the still picture's):

| samples per reference frame | 32 blur samples | 128 blur samples |
|---|---|---|
| 4 | 25.9 % | 20.3 % |
| 16 | 23.1 % | 14.1 % |
| 64 | 22.3 % | 10.8 % |

If more samples in the tested picture do not lower the error, suspect the reference first. Pick the pixels to compare
on one reference and measure on a second one, or the worst noise picks itself. `kiln-render/tests/motion_blur.rs` does
both. `pt` needs a new seed for every reference frame (`set_pt_seed`); with one seed it has the same fault.

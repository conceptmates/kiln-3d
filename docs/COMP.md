# kiln-comp: the native GPU compositor

`kiln-comp` runs Blender compositor node graphs on the GPU (wgpu compute: Vulkan, Metal, DX12) with no
Blender process. It works on scene-linear HDR RGBA f32 frames before the view transform, as Blender's
compositor does, and its node formulas are ported from Blender 5.3's CPU compositor. On a fixed HDR input,
every node matches headless Blender at SSIM ≥ 0.99999 (table below). CPU rasterizers (llvmpipe, lavapipe,
SwiftShader, WARP) are refused.

## `comp` lines

**Where a grade lands.** `comp` nodes work on the linear image, before exposure and the view transform (AgX): light
adds up as in the scene, and values above 1 are bright light, not clipped white. So a last node
`exposure ev=1` equals `render exposure=1`, a lift or a curve point is a linear value (mid grey is 0.18, not 0.5), and AgX
still rolls off the highlights after the grade. Judge a grade on the rendered picture.

There is one `.kiln` line per node. Nodes run in order and the last one is the output:

```text
comp <name> <op> [key=value ...]
```

Image inputs (`in=`, `b=`, `c=`, `scale=`, `fac=`, `bg=`, `fg=`, `mask=`, `value=`) take one of these sources:

- `render`: the frame;
- an earlier node's name;
- a picture layer: `depth`, `normal`, `color`, `glow`, `sky`, `shadow`, `mask:<object>` or `mat:<material>`
  ([LAYERS.md](LAYERS.md)); a node of that name comes first;
- a number (a constant value);
- `r,g,b[,a]` (a constant colour).

`in=` defaults to the previous node, or `render` for the first. Keys and defaults are Blender's node inputs.
Angles are in degrees, and colour inputs are clamped at 0, as Blender's colour sockets are.

Each node output has Blender's socket type, and inputs convert it as Blender does:

- `math`, `map_range type=float`, the masks, and `vector_math` dot/distance/length output a float, stored as (v,v,v,1);
- `vector_math` and `map_range type=vector` output a vector, stored as (x,y,z,1);
- every other node outputs a colour.

A float input (`fac`, `value`, `mask`, math `in`/`b`/`c`, `scale`) reads a colour's Rec.709 luminance, a vector's
average and a float as is. A vector input reads x, y, z (a colour's r, g, b).

| op | keys (defaults) |
|---|---|
| `glare` | `type=bloom\|streaks\|ghosts\|simple_star` (streaks), `quality=high\|medium\|low` (medium), `threshold` (1), `smooth` (0.1), `clamp` (false), `max` (10), `strength` (1), `sat` (1), `tint` (1,1,1), `size` (0.5), `streaks` (4), `angle` (0), `iterations` (3), `fade` (0.9), `colmod` (0.25), `diagonal` (true) |
| `blur` | `size=x[,y]` px (0), `type=gauss\|box\|tent\|quad\|cubic\|catrom\|mitch` (gauss), `extend` (false) |
| `filter` | `type=soften\|sharpen\|sharpen_diamond\|laplace\|sobel\|prewitt\|kirsch\|shadow` (soften), `fac` (1) |
| `mix` | `b` (0), `fac` (1), `blend=mix\|add\|multiply\|screen\|overlay\|subtract\|divide\|difference\|exclusion\|darken\|lighten\|dodge\|burn\|hue\|saturation\|value\|color\|soft_light\|linear_light` (mix), `clamp_fac` (true), `clamp` (false) |
| `exposure` | `ev` (0) |
| `bright_contrast` | `bright` (0), `contrast` (0) |
| `hsv` | `hue` (0.5), `sat` (1), `val` (1), `fac` (1) |
| `color_balance` | `mode=lgg`: `lift` (0), `gamma` (1), `gain` (1), `lift_color`/`gamma_color`/`gain_color` (1,1,1); `mode=cdl`: `offset` (0), `power` (1), `slope` (1), `offset_color` (0,0,0), `power_color`/`slope_color` (1,1,1); `mode=whitepoint`: `in_temp`/`out_temp` (6500), `in_tint`/`out_tint` (10); `fac` (1) |
| `curves` | `c`, `r`, `g`, `b` as `x:y,x:y,...` (0:0,1:1), `black` (0,0,0), `white` (1,1,1), `film_like` (false), `extrapolate` (true), `interp` (`blender`; `natural` = ffmpeg `curves`: natural cubic spline, flat outside the points, clipped), `fac` (1) |
| `lens` | `type=radial\|horizontal` (radial), `distort` (0), `dispersion` (0), `fit` (false) |
| `ellipse_mask`, `box_mask` | `mask` (0), `value` (1), `op=add\|subtract\|multiply\|not` (add), `pos` (0.5,0.5), `size` (0.2,0.1), `rot` (0) |
| `alpha_over` | `bg` (in), `fg` (1,1,1,1), `fac` (1), `mode=over\|disjoint\|conjoint` (over), `straight` (false) |
| `math` | `in` (a), `b` (0.5), `c` (0.5), `op=` one of the 41 Blender operations (add): `add subtract multiply divide multiply_add power logarithm sqrt inverse_sqrt absolute exponent minimum maximum less_than greater_than sign compare smooth_min smooth_max round floor ceil truncate fraction modulo floored_modulo wrap snap pingpong sine cosine tangent arcsine arccosine arctangent arctan2 sinh cosh tanh radians degrees`; `clamp` (false) |
| `vector_math` | `in` (a), `b` (0), `c` (0), `scale` (1, for `scale` and `refract`), `op=` one of the 30 operations (add): `add subtract multiply divide multiply_add cross project reflect refract faceforward dot distance length scale normalize absolute power sign minimum maximum floor ceil fraction modulo wrap snap round sine cosine tangent` |
| `map_range` | `type=float\|vector` (float), `interp=linear\|stepped\|smoothstep\|smootherstep` (linear), `from_min` (0), `from_max` (1), `to_min` (0), `to_max` (1), `steps` (4); each is one number or x,y,z for `type=vector`; `clamp` (true, linear and stepped only) |

Toon outline on the colour image (the scene graph runs the same chain on the Normal pass, which kiln-render
doesn't output yet):

```text
comp f filter type=sobel
comp l vector_math op=length
comp r map_range in=l from_min=0.3 from_max=1.2
comp m mix in=render b=0.02,0.02,0.03,1 fac=r
```

Example (exposure, bloom, grade, tone curve, chromatic aberration):

```text
comp e exposure ev=0.3
comp g glare type=bloom quality=high threshold=1 strength=0.8 size=0.6
comp c color_balance mode=lgg lift=0.02 gain=1.05 gain_color=1.03,1,0.95
comp k curves c=0:0,0.25:0.2,0.75:0.8,1:1
comp l lens dispersion=0.03
```

To match a real picture, `comp Match grade like=real.jpg` in an edit fits these numbers for you ([CLI.md](CLI.md#match-a-real-picture)).

## The lens look

Six one-line effects for what a real lens and film add. None is on unless its line is in the scene. They are relative to
the frame, so a look is the same at every resolution (glare `streaks` lengths are in pixels, as Blender's).

| op | what it does | keys (defaults) |
|---|---|---|
| `vignette` | darkens towards the corners, following the frame's shape | `amount` (0.35, light lost at the end), `size` (0.3, where it starts: 0 centre, 1 corner), `soft` (0.9, width of the falloff) |
| `grain` | film grain in stops; a new pattern every frame, the same one whenever that frame is rendered | `amount` (0.2), `size` (1.6 px of a 1920 px wide frame), `color` (0.3; 0 grey, 1 every channel its own), `seed` (0) |
| `flare` | a glow at a light and ghosts across the frame. The light's place comes from the scene, and what stands in front of it hides the flare | `light=<name>` (the first sun), `at=x,y` (a fixed place instead, 0..1, y up), `strength` (0.3), `size` (1), `tint` (1,1,1) |
| `dirt` | smudges and specks on the glass that light up in the bloom of bright things | `threshold` (1), `strength` (0.6), `size` (0.9, bloom size), `scale` (1, size of the marks), `seed` (0) |
| `halation` | the red-orange edge film has around bright lights | Glare Bloom with `strength=0.5 size=0.35 tint=1,0.22,0.06`; every `glare` key works |
| `anamorphic` | long level blue streaks | Glare Streaks with `streaks=2 threshold=2 strength=0.4 tint=0.35,0.6,1`; every `glare` key works |

`halation` and `anamorphic` are shorthands: the scene keeps them as the `glare` line they stand for. Colour fringes and
barrel distortion are the `lens` node: `comp edge lens dispersion=0.02`, `comp wide lens distort=0.05 fit=true`.

```text
comp glow halation strength=0.4
comp sun flare light=Sun strength=0.5
comp edge lens dispersion=0.01
comp corners vignette amount=0.3
comp film grain amount=0.15
```

Put them in this order: light effects, then the lens, then the film. `render mode=blender` builds each one from Blender's
own nodes (Image Coordinates, Noise Texture, Map Range, Glare, Mix) and keys a flare's light on every frame.

### On finished frames

One command puts the look on frames that are already rendered, by Kiln or anything else:

```text
kiln seq render frames/ out.mp4 --fps 24 --finish shot.kiln
```

`frames/` is a folder of PNG or JPEG images, or a pattern such as `"frames/f_####.png"`; an edit (`edit.kiln`) works too.
`--finish` takes the `comp` lines of a `.kiln` and runs them on every frame, in linear light. Pass the shot's own `.kiln`:
a `flare` finds its light there, and the scene's geometry hides it. The first image is the scene's first frame. Without a
scene, give the flare a place: `at=0.7,0.8`.

```text
comp glow halation threshold=0.7 strength=0.4
comp sun flare light=Sun strength=0.4
comp corners vignette amount=0.2
comp film grain amount=0.1
```

Over MCP: open an edit with `strip f images=frames frames=1..240`, then `render finish=shot.kiln` (paths from the project's
folder; `frames=0,30` gives a quick sheet with the look on).

Finished frames have no light above 1, so `halation`, `dirt`, `anamorphic` and bloom need a `threshold` below 1 there
(`kiln seq render` warns). In a render from the scene keep 1 or more. The scene's `bloom` line is not run by `--finish`.
Encoders smooth fine grain away, so a graph with `grain` is encoded at `--cq 90` on a Mac and `--cq 10` on
NVIDIA (about 16 Mbit/s at 1080p) unless you set `--cq`. Encode once, after the grain.

## In a scene

`comp` lines are scene lines: kiln-lang parses and prints them (`crates/kiln-lang/src/comp.rs`, which calls
kiln-comp's parser and prints each node with only the keys that differ from its defaults), and they are kept
in `Render.comp`.

- The `bloom` line is node `bloom` (Glare Bloom, High), ahead of the `comp` lines. The two spellings are one
  node: `edit comp bloom glare size=0.7` updates the bloom line, `edit bloom strength=0.3` updates a `comp bloom`
  line, and `rm comp bloom` removes either. A `comp bloom` that the bloom line can't hold (another quality,
  another input) stays a `comp` line.
- `edit` adds a node, merges keys into a node of the same name and op, or replaces it when the op changes.
  `rm comp <name>` removes it.
- Errors carry kiln-comp's code (`E_COMP`, `E_COMP_REF`, `E_COMP_UNSUPPORTED`) and a hint. Fog Glow fails
  with `E_COMP_UNSUPPORTED`, and its hint is the same line with `type=bloom`.
- `inspect what=comp` prints one line per node, where the graph runs, and review items:
  - bloom that clips large areas (measured on a fast frame with and without the bloom);
  - exposure that blows out or crushes the frame;
  - lens dispersion above 0.03 (text and thin lines stop reading).

  Each item ends with a `fix:` edit line. `inspect what=help` lists the ops and keys.

Where the graph runs:

| path | what runs |
|---|---|
| `render mode=blender` (kiln-bridge) | the whole graph, as Blender compositor nodes (`kiln_rt.comp_graph`; mapping in `crates/kiln-bridge/src/comp.rs`). `crates/kiln-bridge/tests/comp_tree.py` builds all 154 parity cases both ways and finds every socket and property equal. |
| kiln-render (`Session::load` + `render`, fast and pt) | the whole graph, once per output frame, on the scene-linear image: after sample accumulation and depth of field, before exposure and the view transform. A `bloom` line is the graph's first node then, so bloom runs once. A graph that fails, fails the render. In pt the graph sees alpha 1. Fast mode keeps the frame on the card (`kiln_comp::CardComp`, feature `jolteon`): kiln-comp works on the renderer's own buffer, and all sessions of a process share one compositor. A GPU with one compute queue copies frames through host memory, and says so on stderr. |
| `render mode=fast\|pt` (kiln-mcp, `kiln render`) | the whole graph, through kiln-render. A graph of only a first Glare Bloom (High) and exposure nodes at the end runs as the renderer's own bloom and exposure: the same images as before. |
| sequencer scene strips | the whole graph, through kiln-render, in the scene's own mode (fast or pt) unless the film is rendered with `--mode`. |

Example: a graded shot in an edit. `shot.kiln` ends with these lines, and the strip plays it with the grade:

```text
bloom threshold=1 strength=0.5
comp grade color_balance mode=lgg gain_color=1.05,1,0.92
comp edge lens dispersion=0.02
```

```text
strip s1 scene=shot.kiln cam=Cam frames=0..59 ch=1
```

## API

```rust
let g = kiln_comp::Graph::parse(text)?;            // comp lines (other lines are ignored)
let mut comp = kiln_comp::Comp::new()?;            // or Comp::from_device(device, queue)
let out = comp.run(&g, &rgba, w, h)?;              // top-down RGBA f32 in, out
comp.glare_rgba(&mut rgba, w, h, &kiln_comp::Glare::bloom(1.0, 0.1, 0.8, 0.6))?; // one Glare, in place
comp.glare_rgb(&mut rgb, w, h, &glare)?;           // [f32; 3] buffers (Jolteon's beauty)
```

`Comp::from_device` plus `upload` / `run_image` / `download` keep frames on a wgpu device that is shared
with the renderer.

## Parity with Blender

The harness is in `crates/kiln-comp/parity` (`bref.py`, `cases.py` and `kiln_side.sh`). For each case, headless
Blender 5.3.1 (CPU compositor) and kiln-comp process the same 960×540 HDR frame:

- source: a Cycles render;
- HDR highlights up to 44;
- a hue ramp;
- an alpha gradient.

SSIM is measured on the Standard view (clamp, then sRGB), using the minimum over the R, G and B channels with a
7×7 window.

| node | cases | min SSIM | max abs error (linear) |
|---|---|---|---|
| Glare Bloom (High, Medium, Low + clamp, tint/saturation) | 4 | 1.00000 | 1.5e-3 |
| Glare Streaks / Ghosts / Simple Star (diagonal, axis) | 5 | 1.00000 | 2.4e-3 |
| Filter (all 8 types) | 8 | 1.00000 | 3.1e-5 |
| Mix (all 19 blend modes, image B + clamp) | 20 | 1.00000 | 1.2e-4 |
| Exposure, Brightness/Contrast, HSV | 4 | 1.00000 | 1.3e-5 |
| Colour Balance (LGG, CDL, White Point) | 3 | 1.00000 | 5.3e-5 |
| RGB Curves (C, R/G/B + levels + factor, film-like) | 3 | 1.00000 | 2.6e-5 |
| Blur (Gaussian, Box, Mitchell, Tent) | 4 | 1.00000 | 1.3e-5 |
| Lens Distortion (radial, radial fit, horizontal) | 3 | 1.00000 | 5.6e-2 (a few pixels at step-count boundaries) |
| Ellipse / Box Mask | 2 | 1.00000 | 0 |
| Alpha Over (over, disjoint, conjoint) | 3 | 1.00000 | 1.9e-6 |
| 5-node graph (exposure, bloom, LGG, curves, lens) | 1 | 1.00000 | 5.1e-2 |
| Math (all 41 operations, clamp) | 42 | 1.00000 | 4.8e-7 (inverse_sqrt: see below) |
| Vector Math (all 30 operations) | 30 | 1.00000 | 0 |
| Map Range (float: linear ± clamp, stepped, smooth step, smoother step; vector: linear, stepped, smooth step) | 8 | 1.00000 | 6.0e-7 |
| Vector → float conversion; toon chain (Sobel → Length → Map Range → Mix factor) | 2 | 1.00000 | 0 |

Math and Vector Math inputs run through a Math Multiply Add (or Vector Math Multiply Add) first, so negative and
> 1 values both occur. Blender's Inverse Sqrt returns NaN for inputs ≤ 0, and kiln-comp returns 0 there. All
finite pixels are identical.

## Speed

These are medians at 1920×1080 on the RTX 3050 Laptop GPU (Vulkan), measured on an otherwise idle GPU with
`examples/comp.rs bench`. A per-node time includes about 1 ms of submit-and-wait.

| node | ms | node | ms |
|---|---|---|---|
| Glare Bloom High / Medium | 3.6 / 2.1 | Blur Gaussian r=8 / r=32 | 2.0 / 3.1 |
| Glare Streaks High / Medium | 12.2 / 5.0 | Lens (radial + dispersion) | 2.0 |
| Glare Ghosts Medium | 3.7 | Filter, Mix, colour nodes, masks, Alpha Over | 1.0 to 1.5 |
| Glare Simple Star High | 12.0 | 5-node graph (one submit) | 5.4 |

For comparison:

- Blender's CPU compositor needs about 1.5 s for the same 1080p bloom (headless, 12 cores).
- `glare_rgb` (CPU RGB buffer, upload, bloom, readback) takes 38.9 ms, against about 135 ms for Jolteon's CPU
  glare. Transfers dominate that time: on a shared device (`from_device` + `run_image`), the bloom costs
  3.6 ms.

## Not done yet

- Glare Fog Glow, Sun Beams and Kernel are not implemented. Fog Glow needs a GPU FFT convolution, and a `comp`
  line using it fails with `E_COMP_UNSUPPORTED`.
- Blur gaps:
  - Fast Gaussian;
  - non-separable blur (`Separable` off for the non-Gaussian kernels);
  - variable-size blur.

  `extend=true` gives zero borders, but the image keeps its size (Blender's padded output is larger).
- Lens Distortion `Jitter` is not implemented.
- Not ported: Separate/Combine, Denoise and Defocus nodes.
- Render passes other than the combined image (Normal, Depth) are not available yet. They need
  kiln-render support.
- Map Range bounds and steps are constants, not linkable inputs.
- All image inputs of a node must have the frame's size.
- In pt the graph sees alpha 1 (the renderer's hook hands out RGB).

## On a whole edit

`kiln seq render edit.kiln out.mp4 --comp graph.kiln` runs a graph on every composited frame of the
sequencer, on its GPU device, before the encode; `render` is the frame (display-referred sRGB values,
as the encoder gets them). The shorts' face glow is the worked example in [SHORTS.md](SHORTS.md).

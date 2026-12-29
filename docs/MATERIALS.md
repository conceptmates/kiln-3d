# Materials you write yourself

A `mat` line can hold a material graph: short statements that say what the surface looks like at every point. Kiln's fast
mode, Kiln's path tracer and Blender (Cycles and EEVEE) all draw it. The nodes are Blender's; `tools/mat_parity.py` compares
83 cases with Cycles value by value (largest difference .0004). Not among them: `image`, `normalmap`, `fresnel`, `facing`, `box`.

```
mat Rusty {
  n = noise(obj, 3, detail=8)
  m = smoothstep(0.5, 0.56, n)
  base = mix(#1f5e78, ramp(noise(obj, 30), #2a0f06, #b8622a), m)
  rough = mix(0.3, 0.9, m); bump = m*0.004
} metal=0
mat Trunk bark(light=#8a6a4a)
```

- A statement is `name = expression`, split by `;` or new lines. A name from the channel list sets the surface, any other
  name is a value for later lines. `+= -= *= /=` change a value.
- Keys after the block (`metal=0`) are the plain values; the graph wins where it sets the same channel. It can read five of
  them, `base metal rough alpha emit`, as the line gives them, with their textures and the mesh's colours: `base = base*noise(obj)`.
- `shader name(size=1, tint=#c84) { ... }` defines a material with parameters, before the lines that use it.
  `mat X name(size=2)` uses it, `mat X a() b()` one after the other, and inside a graph `name(size=2)` applies its channels.

**Channels:** `base metal rough normal bump emit emit_strength alpha clearcoat clearcoat_rough transmission ior specular
specular_color aniso aniso_rot relief`. `bump` is a height in metres. `alpha` blends; with `alpha=mask` (and `cutoff=0.5`) on the line it cuts holes,
in shadows too; `alpha=opaque` on the line ignores the graph's alpha.
A `toon=` material takes `base` alone, an `unlit=true` one `base` and `alpha`; the reply names channels that stay unused.

**Inputs:** `uv tex_uv gen obj pos nrm face_nrm obj_nrm tangent view rand obj_loc backface time frame`. `obj` is the object's own space in metres
(the usual choice for a solid texture): it moves and turns with the thing, but `scale=` on the thing or its parents does not stretch it,
so bricks on a cube with `scale=4,0.2,2.5` stay bricks. `gen` does stretch. `pos` is the world, `rand` differs per object, `time` is seconds.

## Loops, conditions, functions
```
mat Julia {
  fn sq(z) { return vec(z.x*z.x - z.y*z.y, 2*z.x*z.y, 0) }
  z = vec(obj.x, obj.z, 0)*3; n = 0
  for i in 0..40 {
    z = sq(z) + (-0.79, 0.15, 0)
    if dot(z, z) > 16 { break }
    n += 1
  }
  base = ramp(n/40, #05061a, #1c4fa0, #f0b040, #000)
}
```
A loop's length is known up front (`for i in 0..40`); there is no `while` and no recursion. `if c { } else { }`, `c ? a : b`, `&& || !` and
`< > <= >= == !=` work on numbers. `%` and `mod` floor (a pattern repeats through 0), `fmod` truncates. Loops are written out and both sides of an `if` are computed, so a material is always a
bounded list of at most 4,096 operations: it cannot hang a GPU, and Blender gets ordinary nodes. Over a limit you get an error
that names it.

## Functions
```
pow(a b)  log(x base=2.7182817)  sqrt(x)  invsqrt(x)  exp(x)  abs(x)  min(a b)  max(a b)  sign(x)
compare(a b eps=0.5)  smin(a b d=0.1)  smax(a b d=0.1)  round(x)  floor(x)  ceil(x)  trunc(x)  fract(x)
mod(a b)  fmod(a b)  wrap(x max=1 min=0)  snap(x step)  pingpong(x scale=0.5)  sin(x)  cos(x)  tan(x)
asin(x)  acos(x)  atan(x)  atan2(a b)  sinh(x)  cosh(x)  tanh(x)  clamp(x min=0 max=1)  vec(x y z)
dot(a b)  cross(a b)  length(v)  distance(a b)  normalize(v)  reflect(a b)  refract(a b ior=1)
faceforward(a b c)  project(a b)  gamma(c gamma=1)  invert(c fac=1)  to_hsv(c)  from_hsv(c)  bw(c)
curve(x)  normalmap(c strength=1)  fresnel(ior=1.5)  facing(blend=0.5)  step(edge x)  smoothstep(lo hi x)
select(cond a b)  vec3(x y z)  hsv(h s v)
map(x a=0 b=1 c=0 d=1 type=linear|stepped|smooth|smoother steps=4 clamp=1)
mapping(p loc=(0,0,0) rot=(0,0,0) scale=(1,1,1))
rotate(p axis=(0,0,1) angle=0)
mix(a b t=0.5 mode=mix|add|multiply|subtract|screen|divide|difference|darken|lighten|overlay|dodge|burn|soft|linear|exclusion|hue|saturation|value|color)
hsv(c hue=0.5 sat=1 val=1 fac=1)
bricon(c bright=0 contrast=0)
ramp(t interp=linear|constant|ease|cardinal|bspline)
noise(p=gen scale=5 detail=2 rough=0.5 lac=2 distort=0 w=0 offset=0 gain=1 type=fbm|multi|hybrid|ridged|hetero norm=1 dim=3) -> .fac .color
voronoi(p=gen scale=5 detail=0 rough=0.5 lac=2 smooth=1 exp=0.5 rand=1 w=0 feature=f1|f2|smooth|edge|radius metric=euclid|manhattan|chebychev|minkowski norm=0 dim=3) -> .dist .color .pos
wave(p=gen scale=5 distort=0 detail=2 dscale=1 drough=0.5 phase=0 type=bands|rings dir=x|y|z|diagonal|spherical profile=sin|saw|tri)
magic(p=gen scale=5 distort=1 depth=2) -> .color .fac
gradient(p=gen type=linear|quadratic|easing|diagonal|radial|quadratic_sphere|spherical)
checker(p=gen a=(0.8,0.8,0.8) b=(0.2,0.2,0.2) scale=5) -> .color .fac
brick(p=gen a=(0.8,0.8,0.8) b=(0.2,0.2,0.2) mortar=(0,0,0) scale=5 size=0.02 smooth=0.1 bias=0 width=0.5 height=0.25 offset=0.5 freq=2 squash=1 sfreq=2) -> .color .fac
white(p=gen w=0 dim=3) -> .value .color
image(file p=uv wrap=repeat|clamp filter=linear|nearest space=srgb|data) -> .color .alpha
```
`vec(x)` fills all three with x; `vec(u, v)` has z = 0. `sin`, `cos`, `tan` and their inverses work in radians; the angle of
`rotate`, the `rot` of `mapping` and `aniso_rot` are degrees, as everywhere on a line.

Defaults follow Blender's nodes. Word arguments are written bare: `voronoi(obj, 5, feature=edge)`. An extra output is a part:
`noise(obj).color`, `voronoi(obj).pos`, `brick(uv).fac`. `ramp(x, 0:#000, 0.4:#a52, 1:#fff)` and `curve(x, 0:0, 1:1)` take stops.

A flat pattern (`brick`, `wave`, `image`) on a round thing: `box(blend=0.2)` gives the weight of the x, y and z faces. Lay the
pattern three times and add up, so no seam shows (`bricks` and `planks` in the library do this):
```
w = box(0.3); h = 0
for i in 0..3 {
  q = i == 0 ? vec(obj.y, obj.z) : i == 1 ? vec(obj.x, obj.z) : obj
  h += brick(q, scale=1).fac * (i == 0 ? w.x : i == 1 ? w.y : w.z)
}
```

Far away: in `fast`, `noise` and `wave` finer than a pixel fade to their mean, so a distant floor flickers less while you
look around; the more samples a picture gets, the less they fade, and from 16 samples on only noise that goes straight into colour
or glow still does. `pt` and Blender average many samples instead. It works when
the place comes from `uv`, `gen`, `obj` or `pos` (moved, turned, scaled by numbers, pushed by another noise) and the noise is
used softly. A pattern with hard edges (`noise(obj) > 0.5`, a narrow `ramp`) stays as it is.

## Pictures without the repeat: `loose()`, `laid()`
From about ten copies on, everybody sees the pattern in a picture that repeats. One word after the picture hides it:
`mat Lawn tex=polyhaven:leafy_grass loose()`, `mat Wall tex=polyhaven:brick_wall_001 laid()`.
- `loose()` is for what lies as it fell: grass, leaves, soil, gravel, sand, moss. Every place shows three copies on hexagons, each
  turned and moved its own way, the strongest wins. Never for bricks, planks, tiles or cobbles: they melt together.
- `laid()` is for those. The picture stays as it is and gets soft patches of colour and a second layer of dirt, both in
  metres of the world, so no copy looks like the one beside it.
- `patches=0.2` is the strength of the colour patches in both, `dirt=0.3` and `soil=#4a4033` the dirt of `laid`.
- Colour, roughness, metal, normal and real relief (`height_tex=`) all follow.

**One dust for all.** Pictures by five photographers have five colours of light. `dust()` lays one weak layer over any
material, in metres of the world, more on what looks up and at the foot of walls (`amount=0.15 tint=#9a8b75`). Give it to every
material of the place, after the other word: `mat Wall tex=polyhaven:brick_wall_001 laid() dust()`. It stays where it is while
things move through it: leave it off what moves.

**A low sun and rough things.** Soil, leaves, bark and brick are full of hollows that swallow their shine. With the default
`specular=1` a low sun lays a pale sheen over them and the colour of the picture is gone. A scan (or a photo of a known
material) that is rough and no metal comes with `specular=0.25`; what you write yourself on the line stays.

They are ordinary shaders of the starter library. In a graph of your own, `image(base_tex, p)` is the picture on the material's
line, also `mr_tex normal_tex emit_tex height_tex`, times the line's number for it (`base=`, `rough=`, ..); `mr_tex` has roughness in
`.color.y` and metal in `.color.z`. `tex_uv` is where the line would read it, `tex_repeat=` included. Such a picture is on the
card once. A graph that sets `normal` and wants real relief says how high the surface is with `relief = ` (0 to 1).

## Starter library
`mat Wall bricks()` is a wall of real bricks: `scale=1` is the size of the real thing, `scale=2` half of it. And `loose laid dust`, above.

| Word | Real size at `scale=1` |
|---|---|
| `bricks` | brick with its joint 22 x 7.5 cm, joint 1 cm |
| `planks` | board 1.6 m x 16 cm, gap 4 mm |
| `bark` | ridges 2 to 3 cm wide, up to 30 cm long, 2 cm deep |
| `moss` | patches of colour 40 cm, cushions 12 cm, tips 1 cm |
| `asphalt` | stones 1 cm, puddles about 1 m (`wet=0` to `1`) |
| `marble` | veins 25 to 70 cm apart |
| `rust` | patches about 45 cm, flakes 3 cm |
| `brushed` | lines 1.5 mm and finer |
| `lava` | plates 40 cm |
| `hologram` | lines 7 cm apart, in the world |
| `weave`, `feather` | not metres: 60 threads, or one feather, over 0 to 1 of the UV; `uv=box,0.06` on the thing gives 1 mm threads |

Their other parameters are in `crates/kiln-mat/src/library.kiln`, which is also a set of examples.

## Layers: sheen, coloured coat, thin film
Keys on the `mat` line, drawn by fast and pt as Cycles draws them; Blender gets its own sockets of the same name.

| Key | What it is |
|---|---|
| `sheen=1 sheen_rough=0.5 sheen_color=1,1,1` | the soft light edge of velvet, felt, dust, peach skin |
| `clearcoat_color=1,0.5,0.2 clearcoat_ior=1.5` | coloured lacquer: light takes the colour on its way in and out, more at a flat angle |
| `clearcoat_dark=1` | what lies under the coat looks darker and rougher, as wet or varnished wood does (OpenPBR; Blender has no such switch) |
| `film=400 film_ior=1.33 film_weight=1` | a film this many nanometres thick: soap, oil on water, tempered steel. Blender always has all of the film |
| `diffuse_rough=1` | clay, plaster, moon dust: flatter than plain matt (Oren-Nayar) |
| `dispersion=0.4` | glass that splits light into colours, 20 / Abbe number (pt) |
| `glass_depth=0.05` | thick glass is darker: light has the colour of `base=` after so many metres inside. Without it every face tints the light. Not in Blender |

glTF files carry sheen, film, dispersion and the glass (`KHR_materials_sheen`, `_iridescence`, `_dispersion`, `_volume`), both ways.
Their pictures are left out, and the reply says so.

**OpenPBR.** `mat X openpbr ...` takes the names, units and defaults of [OpenPBR 1.1](https://academysoftwarefoundation.github.io/OpenPBR/):

```
mat Car openpbr base_color=0.5,0.02,0.02 base_metalness=0.6 specular_roughness=0.4 coat_weight=1 coat_color=1,0.8,0.7
mat Soap openpbr transmission_weight=1 specular_ior=1.33 thin_film_weight=1 thin_film_thickness=0.4
```

Lengths are centimetres, the film is in micrometres, `emission_luminance` in nits (683 are strength 1). Kiln's own keys and graphs work on
the same line and go first. The line is kept in Kiln's keys. Not the same as in the specification: Kiln has one colour for the matt,
the glass and the scattering part and mixes the three by their weights; a coat does not colour light that the surface gives off itself; a film does not
colour light that goes through glass. Kiln has no `transmission_scatter`, no thin walls and no brushed coat, and says so. MaterialX files (`.mtlx`) are not read.

## On particles
`particles ... mat=X` cards and copied objects take graphs too: the particle's colour, opacity and glow go on top of what the
graph says. `rand` is the copied object's, the same for all its copies; in Blender every copy has its own.

## First use
Kernels compile once per machine and driver, then stay on disk (`~/.cache/jolteon`; macOS: `~/Library/Caches/jolteon`; or
`JOLTEON_SHADER_CACHE_DIR`). `kiln warm` does it ahead, graphs included. Only graphs on blended surfaces (`alpha=blend`) are not
in it: `kiln warm --graphs` compiles those too, minutes of CPU time on NVIDIA. On Apple silicon it is a matter of seconds.

## Limits
- Fog and light rays in fast mode: a cut-out by graph (`alpha=mask`) casts its shadow through at most 128 light samples per
  pixel; samples beyond that, and fog, use the material's plain alpha.
- Cut-outs by graph in the path tracer: light and every bounce go through the holes, but the light on a toon material and the
  soft edge of particles take the surface as solid.
- Glass by graph: where `transmission` varies over the surface, light treats all of it as solid, so its shadow is a full
  one; a plain number (`transmission = 1`) casts the light shadow of glass. Blender's shadows of glass are full ones too.
  Fast mode shows what stands behind such a glass if the graph makes all of it glass (seen through another glass it looks
  solid). If a part of it is solid, such as a label painted on a bottle, or if the graph reads a value that has a picture on the
  line, you see one of two, by the shape and the angle: through a ball, a bottle at the height of the camera or a pane seen nearly
  head-on what stands behind, but not what is painted on the far wall; from elsewhere mostly the object's own far wall. The path
  tracer shows both.
- Fast mode: on skin (`subsurface=`) and on what is seen through glass, a cut-out by graph casts the shadow of a solid
  surface; with motion blur the holes move like the card they are in.
- `image()` takes a picture file, not a picture inside a GLB (that one goes on the line as `base_tex=`).
- Not in the language: vertex colours on their own (`base` has them), Gabor noise, translucency. Real relief from `bump` is on the
  object: `disp=bump` ([GEO.md](GEO.md)).
- glTF has no node graphs: an export writes the plain values and says which graphs it left out. For a game engine
  `kiln export --game` draws them into pictures ([CLI.md](CLI.md#a-file-for-a-game-engine)).
- Standalone Cycles (`KILN_CYCLES`) has no nodes for graphs; Blender mode with `--engine cycles` does.

# Particles

One line makes a particle system: something that emits, how the particles move, and how they look. They are simulated
by kiln-phys on the CPU, baked next to the scene and drawn by `fast`, `pt` and the Blender engines.

```text
particles Rain pos=0,0,5 from=box area=8,7,0.2 rate=1400 warm=1.2 life=2 vel=0,0,-8 draw=streak size=0.005 hit=die
particles Splash from=hit:Rain count=3..6 life=0.16..0.34 vel=0,0,1.3 spread=50 size=0.006..0.014
force Rain turbulence strength=0.5 scale=2
rule Rain opacity = 0.4*(1-age)
```

Ready-made ones: [presets/particles](../presets/particles) (rain, snow, sparks, embers, dust, leaves, confetti,
fireworks, smoke, magic, fireflies, flock). They are built into the MCP server: `add preset=rain at=x,y,z [name=N]` in an
edit writes the lines of the effect into the scene and makes what it falls on solid (`body X passive`);
`inspect what=assets sel=particles` lists them. The effects are Kiln's own, no credit is owed. Real flames, and smoke that
flows around things: [SMOKE.md](SMOKE.md).

`inspect frames=1,12,24` reads the baked simulation: where bodies are, the centre and size of cloths, the point a joint
holds, how many particles are alive and where.

The name is an object. `obj Rain ...` can be declared (and animated, parented) as usual; otherwise the line makes an
empty one, placed with `pos=`, `rot=` and `parent=`. `a..b` gives every particle its own value in that range.

## Where they come from
| key | meaning |
|---|---|
| `from=` | `point`, `line`, `box`, `sphere`, `disc` (sized by `area=x,y,z`), `mesh:Obj`, `volume:Obj`, `group:Obj/name` (a vertex group), or another system: `each:Sys` (from every living particle), `birth:Sys`, `death:Sys`, `hit:Sys` |
| `rate=` | births per second (`each:` = per parent particle) |
| `burst=0:500,30:200` | births at once, frame:count |
| `count=` | births per event of `birth:`, `death:`, `hit:` |
| `frames=a..b` | when it emits; `warm=` seconds are simulated before the first frame |
| `life=`, `max=`, `seed=` | seconds each one lives, most alive at once, another roll of the dice |

## How they move
`vel=x,y,z` in the object's own axes, `spread=` half angle of the cone in degrees, `speed=` outwards, `inherit=` share
of the emitter's velocity, `gravity=`, `drag=` (1/s), `wind=` share of the world's wind (`physics wind=`), `max_speed=`,
`spin=` degrees/s, `steps=` per frame. `hit=none|bounce|slide|stick|die` with `bounce=` and `friction=`: what happens on
the scene's `body` objects, moving ones too. Contacts are swept, so a fast particle never passes through a thin wall.
A `draw=inst align=tumble` copy touches with its own shape: once it no longer bounces it topples onto its nearest low
side within 0.3 s and lies there. Cards, dots and streaks touch with their centre.

`force <name> <kind>`: `turbulence` (`strength scale speed`), `vortex` and `attract` (`to=Obj` or `at=x,y,z`, `radius`,
`axis`, `along=` a curve), `orbit` (`speed radius`), `path` (`along= speed`), `flock` (`speed radius strength`).

## Rules
`rule <name> <statements>` runs an expression for every particle. State (`pos vel spin life`) takes `=` or `+=` (that much
per second); looks (`size color glow opacity cell`) are worked out from the birth value every frame.
It reads `age` (0..1), `t`, `id`, `rand`, `time`, `frame`, `speed`, `birth` (place), and everything it can set.
Functions are GLSL's (`sin mix clamp smoothstep length normalize ...`) plus `hsv noise fbm curl white`; `cond ? a : b`,
`#ff8800` colours and local names (`k = 1-age; size = size*k`) work. No loops; at most 256 operations.

## How they look
| `draw=` | |
|---|---|
| `dot` | round, soft-edged point |
| `card` | camera-facing square, with `mat=` a textured one; `flip=4x4@12` plays a flipbook (0 fps = once over the life) |
| `streak` | drawn along the velocity, `stretch=` seconds long |
| `trail` | a ribbon through the last `trail=` seconds |
| `inst` | copies of the objects in `inst=A,B` (picked at random; objects without `strands`), `align=auto|vel|tumble|up`; full meshes with their materials, normals and shadows |
| `fog` | every particle is a soft ball of real fog of that `size=`; together they are one body of smoke, dust or steam that catches light, darkens the ground and itself, and lets sun shafts through |

`draw=fog` takes its density and colour from a `mat volume=` (see [LOOKS.md](LOOKS.md)), as in
`mat Smoke volume=6 volume_color=0.9,0.9,0.92` with `particles Plume ... draw=fog mat=Smoke size=0.3 fade=0.05,0.6`.
`opacity=` and `fade=` thin a particle out; a system has one colour, the mean of its particles. The fog lives in a grid of
at most 64 cells a side, so a plume of 6 m shows details of about 20 cm: use cards for wisps, fog for mass. A scene has
room for 8 bodies of fog. Fog does not blur with `shutter=`, and gives off no light of its own (`glow=` does nothing).

`size=` (m; scale for `inst`), `color=#a,#b` (one each), `glow=` (W/m², seen by bloom), `opacity=`, `fade=in,out` (shares
of the life), `soft=true` (light passes through: smoke, dust).

Bright systems light the scene: a few point lights follow the brightest clusters of particles, with their power and
colour. `lights=0..16` sets how many (0 = none; without it 3, when the peak is above 1 W). In `fast` they share one
shadow ray, so together they cost about as much as one light with shadows.

A `card` without `mat=` is a built-in puff of smoke, one of 16 shapes; give it `spin=` for a slow roll. In `fast` and `pt`
cards fade out where they meet a surface or the camera. The Blender engines do not have that fade: a card shows a line
where it cuts the floor.

With `render shutter=` particles blur in `fast` and `pt` from their own motion and turning as well as from the camera's: 6 m/s at
30 fps with `shutter=0.5` is a streak of 10 cm. One that is born or dies while the shutter is open is drawn for all of it; between
two frames (a render with another frame rate) new ones appear on whole frames.

Copies far away use coarser versions of their mesh, chosen so the outline moves by less than 0.75 pixel.

## Your own particle code
`code=<plugin>[.<op>] args={...}` hands the system's arrays to a [plugin](PLUGINS.md) once per step. Examples:
[logo](../plugins/examples/logo) (particles assemble a word and burst) and [swirl](../plugins/examples/swirl)
(a galaxy carried by a real 2D fluid).

```text
particles Title code=logo args={"text":"KILN","gather":2} draw=dot
particles Galaxy code=swirl args={"arms":3} draw=dot
```

The code runs before Kiln's own forces, motion and contact, which still apply (set `gravity=0` if you do not want it).
It owns the arrays below, laid out one after the other in 32-bit floats: component `c` of particle `i` is number
`c*cap + i` (`kiln_phys::arrays`).

| c | array | |
|---|---|---|
| 0-2 | pos | m, world |
| 3-5 | vel | m/s |
| 6, 7 | age, life | s; `life = 0` removes the particle |
| 8, 9 | spin, turn | rad/s, rad |
| 10 | size | m, or scale |
| 11-13 | color | linear RGB |
| 14, 15 | glow, opacity | |
| 16-19 | user | four numbers of your own, 0 at birth |
| 20 | id | birth number as a `u32`, read only |

To add particles, write them after the last one and return the new count. Values that are not finite are ignored.

**WASM** exports `kiln_particles_init(len) -> i64` (JSON in, JSON out: `objects` whose matrices it wants, `distance` to look
for bodies, `most` particles it will hold), `kiln_particles_block(bytes) -> ptr` and
`kiln_particles_step(n, cap, time, dt) -> n`. Copy the 100 lines of glue from an example.
`time` counts seconds from the first frame, so it is below 0 while `warm=` runs; the first call has `dt` 0 and only places particles.
**Python**: `def op(p, args)` with `p.pos[i]`, `p.vel[i]`, ..., `p.kill(i)`, `p.emit(...)`; easier, and about a hundred times
slower.

It is sandboxed and limited like every plugin (time per step, memory, no files unless granted), must give the same
result for the same input, and is baked like the rest: the bake is redone when the plugin's file or `args` change.

## Baking and limits
The bake is `.kiln-cache/phys/<key>-<n>.prt` beside the scene, read one frame at a time. `kiln sim scene.kiln` makes it and
prints what happened. Results are the same bits on any number of threads.
A frame draws at most as many particles as fit the card; blended ones (`dot`, `card`, `streak`, `trail`) are sorted by depth, up
to 96 layers per pixel. glTF has no particles, so `export` leaves them out and says so.

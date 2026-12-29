# Liquid

One line pours water, milk, oil or honey: it runs out of a point or a tilted vessel, fills what stands in its way,
splashes a little and comes to rest. It is made of drops on the CPU, with one smooth closed surface per frame. `fast` and
`pt` draw that surface with an ordinary material.

```text
liquid Water pos=0,0,0.22 pour=0.25 time=0,2
liquid Milk pos=0.3,0,0.3 what=milk pour=0.4 radius=0.008 time=0.5,4 around=Bowl,Table
liquid Wine in=Carafe fill=0.8 mat=RedWine
```

The name is an object. `obj Water ...` can be declared, moved and parented as usual; otherwise the line makes one at `pos=`.
It is where the liquid starts. What is seen of the liquid follows it: `hide=`, `vis` keys, `shadow=`, `camera=`, `holdout=`,
`shadow_catcher=` and a light's `only=` are written for `Water`. A camera that should film the liquid is pointed at the vessel
or at the table.

## Where it comes from
| key | default | meaning |
|---|---|---|
| `pour=` | 0.2 | litres that come out of a round opening at the object's origin. With `in=` nothing more comes unless you say so |
| `time=` | 0,2 | from and to, seconds after the first frame. Litres, opening and time make the speed: 0.2 l in 2 s through 6 mm is 0.9 m/s |
| `radius=` | 0.006 | of the opening, m |
| `dir=` | 0,0,-1 | the way it leaves, in the object's own space |
| `in=` | | the open vessel it lies in at the first frame. Turn the vessel with a track, a move or a body, and it pours |
| `fill=` | 0.7 | share of what the vessel holds as it stands |

## What it is
| key | default | meaning |
|---|---|---|
| `what=` | `water` | `water`, `milk`, `oil`, `honey`: look and thickness |
| `mat=` | | another material, for example `mat Wine base=0.35,0.02,0.05 transmission=1 rough=0 ior=1.34` |
| `thick=` | of `what=` | kinematic viscosity, m²/s: water 1e-6, oil 8e-5, honey 3.5e-3 |

## What it meets
`around=A,B` names the things; without it every visible mesh in the box counts. Walls may be thick or a single sheet, and
they may move, also with a bone or a constraint. Copies that particles make, smoke and fog do not count, and neither does a
figure's skin (`skin=` or `armature=`) unless you name it. A room, a sky or a shelf around a glass does not fill it. A vessel needs an inside: walls and a bottom, for example a `geo ... lathe` whose line runs up the outside
and down the inside. A plain cylinder is solid. `size=` (1.5,1.5,1.5 m) is the box around where the liquid starts. What
leaves it is gone, and the reply says how much that was, every time. A vessel must fit into the box; with `in=` and `pour=`
together the box lies around the opening, and a refusal names a size that is enough.

## How fine and how long
`drops=12000` is about how many drops there are: 1000 for a first look, 30000 for a close view. The size of a drop follows
from the litres, and nothing thinner than one drop can be shown. The reply says how long it took, how far the surface was
from the volume of its drops in the worst frame, and the size on the disk:

```text
liquid Water: simulated in 63.6 s (54.9 s drops, 8.7 s surface): 11895 drops of 3.9 mm, 120 frames, volume within 4.0 %, 21.1 MB kept until something it depends on changes
```

A film or another job says `simulating liquid Water, frame 37 of 120` while it waits for that, and `wait jobs=<id> stop=true`
ends it within a few seconds. Over MCP a single picture that is waited for says so after 20 s; the simulation goes on, and a later call finds it.

The result lies in `.kiln-cache/phys` and is used again until the line, its things, gravity or the frames change; a new
material or camera costs nothing (one exception: `disp=`, see below). All liquids of a project have 512 MB there, and what was not used for longest goes first. The scene's own always stay.
A film opens one frame at a time: a long one needs room on the disk, not more memory.

In a `pt` film with `render still=auto` a liquid counts as something that moves: where its surface changes, its place in the
picture and all of the glass it touches are traced again.

While the shutter is open (`render shutter=`) every point of the surface goes on with the speed of the drops around it, and
at a wall with the wall: a stream is drawn out by its fall, in `fast` and in `pt`.

## Limits
- `fast` sees through glass to the first thing that is not glass, so real glass would hide the water in it. Things of clear
  glass (`transmission=1`, smooth, no strong colour) that a liquid touches are therefore drawn there as thin films that
  only reflect. Their edges are fainter than in `pt`, and the water bends what is behind it by a rule of thumb. A liquid in
  coloured or frosted glass is still not seen from the side in `fast`, water or milk. `pt` shows the real glass, and so do
  the layers that measure or name things (depth, normal, object, material, masks).
- Water in a deep vessel sinks together under its own weight: about 4 % in 10 cm, about 11 % in 20 cm. For a bottle that
  must be full to a line, give a little more `fill=`.
- A stream gets no thinner than one drop. Slow, thick honey that falls far therefore breaks into lumps instead of drawing
  a thread: pour it from lower down, or through a smaller opening (`radius=`), which makes it faster.
- What is spilled lies as flat puddles with a round edge, on level things that stand still; elsewhere it stays as drops. It
  does not dry, soak in or darken what it lies on.
- An opening gives whole layers of drops. When `radius=` is so wide that this is more than 10 % off `pour=`, the reply says
  how much came: a smaller `radius=` or more `drops=`.
- The liquid changes once per frame of the timeline. In slow motion (`strip` with `speed=` below 1) a jug that turns between
  two frames moves on while its water waits.
- A thing that changes its size (`scale` keys) is met as large as on the first frame. The reply says so.
- A vessel of more than 50,000 triangles makes it slow; the reply says so. Name a simpler thing in `around=`.
- Very small drops cannot go faster than about 200 times their size in a frame. When that holds them back, the reply says
  so: take fewer `drops=`.
- A liquid meets the plain mesh of a thing whose surface a height picture raises near the camera (`height_tex` with
  `relief=`): it stands between the stones as if they were flat.
- `disp=` cuts a mesh as fine as the camera needs it, so with such a thing in the box a moved camera makes the liquid anew.
  Name a simpler thing in `around=`, or place the camera first.
- It does not push things: a cork does not float, a body feels nothing. Two liquids do not meet, nor a liquid and a sea.
- No foam, no bubbles. Things that change their shape (cloth, skin) count as they stand in their mesh.
- For a cup, a bowl or a bath; a sea is a `water` line ([WATER.md](WATER.md)).
- Blender engines and glTF get no liquid; the render says so.

The method: position based fluids in small steps (Macklin and Müller 2013), a surface from averaged drops (Zhu and
Bridson 2005) with surface nets. Code: `crates/kiln-fluid/src/{liquid,wall,surface}.rs`, `crates/kiln-io/src/liquid.rs`.

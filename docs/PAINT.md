# Paint on things

`paint` lines put strokes, splats and dirt on a mesh. You say where by points on the object, not by UV. Kiln writes them
into ordinary pictures; `fast`, `pt` and Blender's EEVEE show the same. Cycles: not checked yet.

```kiln
mat Steel base=0.35,0.38,0.4 metal=1 rough=0.3
mesh box cube size=1
obj Crate mesh=box mat=Steel pos=0,0,0.5
paint stripe stroke on=Crate at=-0.5,-0.5,0.2,0.5,-0.5,0.2 r=0.06 color=#e8b010
paint hit splat on=Crate at=0.1,-0.5,-0.05 r=0.12 drip=0.25 color=#b01818
paint grime dirt on=Crate amount=0.35 low=0.3
```

`paint <name> stroke|splat|dirt|stamp on=<obj> ...`. Each line has its own name, so an edit can change or remove it
(`rm paint hit`). Later lines lie on top.

**Points** (`at=x,y,z,x,y,z,...`) are in metres along the object's own axes, from its origin. Each point goes to the
nearest place on the surface, so about right is enough. The paint stays on the object when it moves or turns.

| Key | For | Meaning | Default |
|---|---|---|---|
| `at` | all | points; dirt without `at` goes everywhere | needed for all others |
| `r` | all | half the width of a stroke, the size of a blob, how far from `at` dirt reaches; metres | 0.05, splat 0.1 |
| `color` | all | `#rrggbb` or linear r,g,b | red, dirt brown |
| `alpha` | all | how much covers what is below | 1 |
| `rough`, `metal` | all | gloss of the paint itself | 0.45, dirt 0.95; 0 |
| `soft` | all | part of `r` over which the edge fades | 0.1, dirt 0.5 |
| `ragged` | stroke, splat | bristle marks and a brush that runs dry; lobes on a blob | 0.3, splat 0.4 |
| `drops` | splat | drops around each blob | 14 |
| `drip` | splat | how far paint runs down, metres | 0 |
| `amount` | dirt | share of the surface, 0 to 1 | 0.4 |
| `size` | dirt, stamp | size of the spots; width of the picture, metres | a tenth of the object; 0.5 |
| `tex`, `turn` | stamp | the picture; degrees | needed; 0 |
| `gaps` | dirt | more in corners and gaps, 0 to 1 | 0.6 |
| `low` | dirt | more up to this height above the lowest point, metres | 0 |
| `seed` | all | another pattern | 0 |

Paint hides what is under it: metal, glow, clear coat and glass stop where it is. `metal=1 rough=0.3 color=1,0.77,0.34`
is gold leaf.

**A picture stuck on**, for posters, signs, house numbers, cracks and leaks:

```kiln
paint poster stamp on=Wall at=0.6,-0.5,0.3 tex="poster.png" size=0.6 turn=-3
```

`size` is its width in metres, the height follows the picture. It stands upright (on a floor: +y is up), `turn` turns it in
degrees against the clock. Transparent parts stay bare, `soft` fades the border, `color` tints it. Several points = several
copies. It lies on relief as it is and stops at an edge. A stamp is as sharp as its picture up to 400 texels over its width.

## How it works

The painted parts get their own copy of the material, named `<mat>~<obj>`, and pictures in `tex/paint/` beside the
scene. They are made once and made again only when the lines, the mesh or the material change. The picture is as large
as the finest detail needs, 4096 at most.

If every place of the mesh has its own spot in the UVs, those are used. If not (a cube shows one square on all six
sides), the part gets a new layout, and its other pictures move to it. Copies made by `scatter`, `array` or `copies`
share the pictures of their original.

## Limits

- A picture that repeats many times over a painted part (bricks on a long wall) loses sharpness when it moves to the new
  layout; Kiln says so. Put the paint on a part of its own, or use a material graph in object space.
- A graph (`mat X { ... }`) that uses `uv` sees the new layout.
- Paint has no thickness.
- Keys on the colour or gloss of a material do not move its painted copy.
- A mesh of loose triangles by the thousand (leaves, fur cards) gets coarse paint.

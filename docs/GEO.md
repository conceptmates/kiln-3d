# Geometry Nodes (`geo` lines)

Kiln evaluates a subset of Blender's Geometry Nodes natively (crate `kiln-geo`, CPU, deterministic). The
formulas and hashes are ported from Blender 5.3.1 (GPL-2.0-or-later notices kept), so a graph gives the
same points, ids and instance transforms as Blender's own evaluation. The kiln-geo parity harness checks
29 cases against Blender 5.3.1.

## Writing them

A `geo` line attaches a graph to an object. The object is created as an Empty if the name is new. The result
replaces the object's own mesh. Instances become objects `<host>.<k>` that share the instanced mesh, so
renderers build one copy of it.

Four one-line recipes cover the usual asks:

```text
geo Trees scatter on=Ground inst=Pine density=4 seed=3 scale=0.8..1.2 rot_z=rand
geo Posts array inst=Post count=10 step=1,0,0 scale=0.9..1.1 seed=2
geo Tiles grid inst=Tile nx=5 ny=5 size=10,10 rot_z=rand
geo Ring tube path=circle r=2 res=64 thick=0.1 sides=8
```

- `scatter`: random points on `on`'s faces (points per m², Blender's Distribute Points on Faces). Set
  `align=normal` to stand the instances on the surface.
- `array`: `count` copies along `step`.
- `grid`: `nx` by `ny` copies over `size`.
- `tube`: sweeps a circle along a circle (`path=circle`) or along a line (`path=line from= to=`).
- Value forms: `scale=a..b` is a random uniform scale, `rot_z=rand` a random turn about z, `rot_z=30` a
  fixed one (degrees). `seed` changes the draw.

For any other graph, write one node per line, `name=kind input=value ...`, with the output node last. A value
is numbers, a name (object or enum) or a link `node` / `node.output`:

```text
geo Row g=line count=5 offset=2,0,0
geo Row t=object obj=Post
geo Row r=random min=0.5 max=1.5 seed=4
geo Row i=instance points=g inst=t scale=r rot=0,0,90
```

`inspect what=help` lists every node with its inputs, defaults and outputs. The `.kiln` printer writes a
graph back as its recipe line when it is one. An `edit` with the same recipe changes only the inputs it names
(`geo Trees scatter density=1`). `rm geo Trees` drops the graph.

After an edit, the reply says what each graph made, e.g. `geo Trees: 240 instances (0.4 ms)`. `inspect
sel=Trees.*` lists the instances with bbox and contacts.

## Solids from curves: `curve`, `lathe`, `loft`, `text`, `svg`
One line each (crate `kiln-curves`), no other object needed; the material goes on the object, `obj Vase mat=Clay`. They are kiln's own, not Blender nodes.
```
geo Cable  curve path="-1,0,2 0,0,1.6 1,0,2" shape=round:0.01
geo Road   curve path="-20,0,0 -5,4,0 8,-3,0.5 25,2,0" shape=ribbon:3
geo Horn   curve path="0,0,0 0.4,0,0.1 0.5,0,0.5" shape=round:0.08 size=1,0
geo Frame  curve path="0,0,0 2,0,0 2,0,1.5 0,0,1.5" as=poly closed=1 shape=box:0.08,0.04
geo Vase   lathe path="0,0 0.12,0 0.2,0.2 0.08,0.35 0.1,0.4 0.09,0.4 0.07,0.35" as=smooth
geo Hull   loft shapes="box:1,1 round:0.4 round:0.1" path="0,0,0 0,0,2"
geo Sign   text text="OPEN" size=0.4 depth=0.05 bevel=0.005
geo Arch   text text="GRAND HOTEL" size=0.3 path="-2,0,2 0,0,3 2,0,2"
geo Logo   svg file="logo.svg" size=1 depth=0.1 bevel=0.01
```
- **Paths** (`path=`) are points `x,y,z` with a space between two of them, names of objects (`path=PoleA,PoleB,PoleC`, where
  they stand at rest), or SVG path data (`M0,0 C1,0 1,1 2,1`, y up). `as=smooth` goes through the points, `poly` straight
  from one to the next, `bezier` takes point handle handle point .., `nurbs` control points with an optional weight
  (`x,y,z,w`). A point written twice is a corner. `closed=1` joins the end to the start, `res=` steps between two points (12).
- **`curve`** moves an outline along the path: `round:R`, `ribbon:WIDTH`, `box:W,H`, or your own (`"x,y x,y .."`, `"M..Z"`; x to
  the right of the path, y up). Ribbons, boxes and own outlines stay level; round ones never twist. Corners keep their
  width. `size=1,0.5,1` scales it along the way, `twist=` turns it, `caps=0` leaves the ends open.
- **`lathe`** turns `radius,height` points round z; `angle=` below 360 leaves it open.
- **`loft`** goes from one outline to the next; `at=0,0.2,1` says where they sit.
- **`text`** takes a `.ttf` or `.otf` file next to the scene or an installed font (a scene that travels should bring its font).
  It stands upright and looks to -y, centred on the object. With `path=` every letter stays whole and stands on the path,
  `offset=` moves them along. `\n` starts a line. No ligatures and no right-to-left scripts yet.
- **`svg`** reads fills, strokes, groups, `use`, transforms and simple `<style>` rules. What lies on top is let into what is
  below, so the front is one flat face; every colour is a material `<obj>.color<n>`. `mat=` on the object makes it all one.
  Text, pictures, masks and gradients are left out or simplified, and the reply says so.
- UVs are in metres (u round the outline, v along the path), edges sharper than 40 degrees stay sharp.

## Smooth shapes: `subsurf=`
`subsurf=2` on an object rounds its mesh off (Catmull-Clark, Blender's Subdivision Surface modifier): every face
is split in four, that many times, and the vertices move to the exact limit surface. It works on any mesh (primitive,
GLB, code mesh, the result of a `geo` graph) and in every engine; triangles that came from quads are paired up again.
```
obj Blob mesh=Cube subsurf=3                  # a soft blob
obj Crate mesh=Cube subsurf=3 crease=30,0.5   # a cube with rounded edges
obj Hull mesh=HullCage subsurf=2 crease=40    # smooth, but folds over 40 degrees stay sharp
```
- `subsurf=` 1 to 6 (0 = off). 2 is smooth at normal distance, 3 for close-ups. An object stops at 8 M quads.
- `crease=ANGLE` creases the edges folded more than ANGLE degrees, and holds outline corners that turn more.
  `crease=ANGLE,W` creases them by W (Blender's edge crease, 0 to 1): 1 is sharp, 0.5 a tight round edge.
- UVs are smooth inside and straight along seams; vertex colours, morph targets and skin weights follow. Several
  materials on one mesh stay one surface. Normals are those of the limit surface and split only at sharp creases.
- Vertices at the same place are one vertex, so a flat-shaded or split mesh still comes out closed.
- Order: a graph that instances an object gets its smooth mesh; on an object with a graph, the result is smoothed.

Against Blender 5.3.1 (`crates/kiln-geo/parity/subsurf.py`, `tests/subsurf.rs`): cubes, sheets, a hole, triangles, a
pentagon, creases of 0.2 to 1, mixed creases, primitives and Suzanne at levels 1 to 3 are within 2e-6 of the
modifier, UVs too. One difference is known: a vertex with only two edges, both creased less than 1 (one in Suzanne), is
up to 0.008 off. Past level 3 Blender looks no deeper into a crease than its Quality (3), kiln does.

Time for a cube, best of 5 on the 12-core box, both at load 34:

| quads | kiln (with triangles, normals, UVs) | Blender 5.3.1 (with normals) |
|---|---|---|
| 24,576 | 10 ms | 8 ms |
| 98,304 | 35 ms | 21 ms |
| 393,216 | 131 ms | 93 ms |
| 1,572,864 | 670 ms | 420 ms |

A result is kept in memory, so a scene pays once per mesh and setting.

## UVs: `uv=`
```
obj Rock mesh=Rock uv=box          # one picture per metre, each face seen along the axis it faces most
obj Wall mesh=Wall uv=box,2.5      # one picture per 2.5 metres; where an upright corner is rounded bricks run on, stretched by 8 % at most to fit
obj Mask mesh=Head uv=auto         # each face its own place in one picture: for painting, baking, decals
```
- After `geo` and `subsurf`, before `disp`. Metres are metres in the scene, whatever the object's scale.
- `auto` cuts the surface into nearly flat pieces and packs them; no face lies on another, lengths differ by 1.7 at most.
  All material slots share the picture. Up to 2 M triangles.
- Meshes that `geo` makes get `uv=box` by themselves when their material has pictures and nothing stored `uv`.
- The rule everywhere: a picture on a plane seen from above, +y up, reads upright; on the sides of a shape +z is up. In code
  and in material graphs 0,0 is the lower left corner of a picture, as in Blender; a GLB counts v from the top.

## Real relief: `disp=`
`disp=` moves the surface by a picture (grey, 8 or 16 bit PNG, or WebP), so outlines and shadows are real, unlike a
normal map. It runs after `subsurf`.
```
obj Wall mesh=Wall disp="brick_h.png" height=0.03,0.5     # white 1.5 cm out, black 1.5 cm in
obj Rock mesh=Ball subsurf=3 disp="rock_h.png" height=0.2
obj Path mesh=Path disp="stones.png" height=0.05,0.5 dice=2
```
- `disp=bump` takes the relief from the `bump` of the object's materials instead of a picture, so one `mat` graph gives
  colour, roughness and shape: `mat Rock { n = noise(obj, 2, detail=8); base = ramp(n, #333, #998); bump = n*0.3 }` and
  `obj Rock mesh=Ball subsurf=4 disp=bump`. Heights are in metres, `height=` is a factor (default 1). No UVs needed with
  `obj` or `gen`. Each material slot has its own; one without bump stays flat. The renderer then shades the real surface,
  not the bump again. A bump that changes over time is an error, `view` counts as straight above, and `rough`, `base` and the
  other values of the line are its numbers without its pictures.
- `height=H,MID`: metres from black to white; the grey MID stays in place (default 0: black).
- The mesh is cut finer where the camera needs it: `dice=` pixels per triangle edge (default 4, 1 to 3 for close-ups),
  from the nearest place the camera takes in the shot. It is chosen once per shot, so nothing pops. At most 6 M triangles.
- A picture needs UVs. Points at one place move together, so seams and hard edges do not crack. Normals are recomputed.
- Not on skinned or morphing meshes.

### From a scanned material: `height_tex=`, `relief=`
`mat Wall tex=polyhaven:<id>` brings the height picture of the scan too and writes it down:
```
mat Wall base_tex="…" mr_tex="…" normal_tex="…" height_tex="…" relief=0.0143
```
`relief=` is the depth from black to white as a share of the picture's width, so it stays right at any `tex_repeat=`; the
library does not give the number, it is fitted to the slopes of the normal picture. Where the two do not fit, the height
picture is left out. `relief=0` turns it off, `normal_scale=` makes both stronger or weaker.
- Nothing to switch on: before a picture is drawn, the surface is moved where its relief is at least 3 pixels deep from the
  nearest place the camera takes, 4 pixels per triangle, coarser outside the picture. Elsewhere the normal picture does it
  alone. The reply to an edit says which: `relief Wall: real, 28 mm deep, 5 pixels at 4.2 m from the camera`.
- It stays with the normal picture on what bends (`skin`, `morph`), is thinner than twice the relief, has no UVs, or has a
  `disp=` of its own. The deepest go first: 64 objects, 2 M triangles at most in all.
- The mesh keeps its smooth normals, the normal picture has all the slopes. A fifth of the relief is
  above the old surface, the rest below: a label or a path a few millimetres in front of it stays visible.
- It ends at the edges where something else stands or touches: pieces of a wall stay closed, and a post has the ground at its
  foot. Things that clips move do not count.
- Physics, checks and exports see the flat surface.
- Relief of more than 50,000 triangles is kept in `.kiln-cache/relief` (512 MB, those not used for the longest time go) and
  made again when the mesh, the picture, a number, the camera or what touches the surface is another one.

Level ground of a material with `loose()` also lies up to 4 cm higher at what stands in it (never more than its relief is deep):
earth at the foot of a wall, over the border of a path in places. Grass, leaves and other strewn things do not count.

## Detail levels: `render lod=1`
Lighter meshes for what is small on screen, in `fast` and `pt`; the number is the error allowed, in pixels. Off by
default (`lod=0`: every mesh as it is), because making the levels takes time before the first frame and the frames were
not clearly faster in the forest it was tried on. Worth a try where a scene does not fit on the card or a long shot of
very many plants is rendered.
- The level of each object comes from the nearest place the camera takes in the shot, so nothing pops. Copies with the
  same level share a mesh.
- A level is made by joining vertices while the surface moves, the picture on it slides, the shading turns or the colour
  shifts by less than the error. Outlines, UV seams and borders between materials hold.
- Crowds of small loose pieces (leaves, needles, blades) are thinned out once a piece is under 3 pixels: the rest grow to
  cover the same area.
- Skinned and morphing meshes and particle shapes stay as they are. Exported files keep every mesh.

## Land: `terrain`
Mountains, hills, an island or a valley, shaped the way land is: running water cuts the valleys, walls too steep for their
rock fall, and the stones lie below them at their natural angle.
```
obj Ridge
geo Ridge terrain size=4000 seed=7 snow=0.62
obj Wood
geo Wood place on=Ridge inst=Fir count=20000 mask=grass min=4 fade=300,3000
```
| key | says |
|---|---|
| `size`, `height` | metres along x and y (`4000` or `3000,2000`); highest point above the lowest (left out: from form and size) |
| `form` | `ridge` (default) `peaks` `hills` `valley` `island` `plain` |
| `from="map.png"` | your own height picture instead, seen from above, north up; `erode` then only adds fine gullies |
| `erode` | 0 (raw noise) to 2; default 1 |
| `rock` | `cliff` (default): hard and soft beds, slabs and cracks at three sizes, pushed out sideways on steep faces; `round`; `none` |
| `snow`, `grass` | how high up, as a share of the height, snow begins (default 1: none) and grass ends (0.6) |
| `sun`, `wind` | compass directions: sunny slopes lose snow, slopes behind the wind gather it. Default 180 (from the south, -y), 270 |
| `detail`, `cells` | pixels a triangle may be wrong by (0.7); finest grid along a side (2048, at most 4096) |
| `seed` | another land; the same line gives the same land on every machine |

- The mesh is cut for the camera of the shot: fine where it shows, coarse on flat ground and far away, without cracks.
  A 4 km ridge seen whole at 960x540 is 1.6 M triangles: 100,000 and 3.6 MB per km². Making it takes some seconds, once.
- Without a material it gets one that shows its own colours: rock beds, scree, grass, snow. A material of your own on the
  object (`mat=`) sees them with `vcol=true`; its UVs are metres seen from above.
- One set of masks says what lies where, from the slope at three sizes, height, hollows, sun and wind. `place on=Ridge
  mask=grass` (or `snow scree rock`) uses them.
- It stands on its object: `pos=` moves it. The rim of the square is low and flat.

## Things on a surface: `place`
`scatter` is Blender's node and matches it copy by copy. `place` is for how things really stand: apart from each other,
on the right slopes, in patches, clear of the road, fewer but larger far away.
```
geo Forest place on=Hill inst=Oak:3,Birch,Fir density=0.1 min=3 size=0.7..1.3 slope=0..32 fade=40,300 tint=0.4 tint_by=place
geo Stones place on=Hill inst=StoneA,StoneB density=2 slope=0..45 size=0.3..1.6 sink=0.05 align=0.6 patch=6,0.8
geo Grass place on=Lawn inst=TuftA,TuftB,TuftC density=60 mask="lawn.png" avoid=Path:0.1,House:0.3 fade=8,60
```
| key | says |
|---|---|
| `on`, `inst` | object to cover; what to place, with weights (`Oak:3,Birch`) |
| `density` or `count` | copies per m², or how many in all |
| `min` | least distance between two copies in metres, times their size |
| `size` | `a..b`: many small ones, few large |
| `tilt`, `align`, `sink` | random lean in degrees (3); 0 upright to 1 square to the ground; how deep the foot goes in |
| `slope`, `height` | degrees and world z where it grows, with a soft edge |
| `mask` | picture laid over the object from above, white = grows |
| `patch=SIZE,AMOUNT` | patches SIZE metres wide; AMOUNT 0 (even) to 1 (bare between them) |
| `avoid=Road:1.5` | metres to stay clear of an object, from above; the copies of another `place` line count by their foot, a path that a `curve` line builds is an object like any other (also for `near=` and `on=`) |
| `near=Trunk:0.8` | gather at an object or at the copies of another line: thick there, none beyond that many metres |
| `fade=NEAR,FAR` | past NEAR metres from the camera fewer copies, each larger, so the cover stays; none past FAR |
| `tint` | 0 to 1: each copy in one of 6 colours near the material's own |
| `tint_by` | who gets which colour: `chance` (default) or `place`, best for trees, bushes and grass: groves of about 40 m, in which most copies are alike, as in a real wood. `tint_by=place,8` makes them 8 m wide (grass). Lines with `place` share their groves |
| `seed` | another draw |

Copies share their mesh. Every turn about the vertical is random, on top of the `rot=` of what is placed (`rot=180,0,0` on a leaf
lays its copies face down); its `pos` and `scale` do not count. `fade` looks at the nearest place the camera takes in
the shot and decides once, so nothing pops. At most 200,000 copies. Good ground: cliffs begin near 55 degrees, trees stop
near 35, litter and snow lie below 30.

## Nodes

| kind | Blender node |
|---|---|
| `input`, `object` | Group Input, Object Info (`space=original\|relative`) |
| `grid`, `cube`, `sphere`, `cylinder`, `cone`, `circle`, `line` | Mesh primitives (`fill=none\|ngon\|tris`) |
| `curve_line`, `curve_circle`, `resample`, `curve_to_mesh` | Curve primitives, Resample (count), Curve to Mesh (`caps`) |
| `transform`, `join`, `realize`, `set_pos` | Transform Geometry, Join (≤ 4), Realize Instances, Set Position |
| `scatter`, `instance`, `mesh_to_points` | Distribute Points on Faces (random), Instance on Points, Mesh to Points |
| `random`, `math`, `vmath`, `combine`, `separate` | Random Value (float, vector, int, bool), Math (27 ops), Vector Math (15), Combine/Separate XYZ |
| `pos`, `normal`, `index`, `id` | Position, Normal, Index, ID fields |
| `map`, `mix`, `clamp`, `switch` | Map Range (float), Mix, Clamp, Switch (values or geometry) |
| `compare`, `bool` | Compare (float), Boolean Math: for `sel=` |
| `noise`, `voronoi`, `near`, `align` | Noise Texture (3D fBM), Voronoi Texture (3D: `feature=f1\|f2\|smooth\|edge`), Geometry Proximity (faces, points), Align Rotation to Vector |
| `raycast`, `sample_index`, `sample_nearest`, `sample_surface` | Raycast (interpolated), Sample Index, Sample Nearest, Sample Nearest Surface: values of another geometry |
| `store`, `attr` | Store Named Attribute, Named Attribute |
| `extrude`, `scale_faces`, `subdivide`, `shade`, `flip` | Extrude Mesh (faces), Scale Elements (faces), Subdivide Mesh, Set Shade Smooth, Flip Faces |
| `delete`, `split`, `weld`, `bounds` | Delete Geometry, Separate Geometry, Merge by Distance, Bounding Box |
| `move_inst`, `turn_inst`, `scale_inst` | Translate, Rotate, Scale Instances |
| `points`, `ico` | Points, Ico Sphere |
| `spiral`, `star`, `rect`, `arc`, `bezier` | Curve primitives |
| `trim`, `to_points`, `fill` | Trim Curve (share of length), Curve to Points (count), Fill Curve (a curve inside another is a hole) |
| `delaunay` | Delaunay Triangulation (Blender 5.4; `mode=full\|inside\|holes`, `rule=evenodd\|nonzero`) |

What they are good for:

```text
# a ball with spikes where the noise is high, coloured by it
geo Virus b=ico r=1 sub=4
geo Virus n=noise scale=2
geo Virus up=compare a=n b=0.55
geo Virus e=extrude mesh=b sel=up scale=0.25
geo Virus k=scale_faces geo=e sel=e.top scale=0.3
geo Virus red=mix a=0.1,0.3,0.6 b=0.9,0.2,0.1 t=n
geo Virus out=store geo=k name=color value=red
mat Skin vcol=true
obj Virus mat=Skin

# lamps along a spring, each upright on it
geo Lamps c=spiral turns=3 r1=2 r2=2 height=3
geo Lamps p=to_points curve=c count=24
geo Lamps l=object obj=Lamp
geo Lamps i=instance points=p inst=l rot=p.rot
```
- `delaunay geo=` joins points to even triangles at z = 0, seen from above. Edges, faces and curves in `geo` stay edges.
  `mode=full` goes out to the tightest outline, `inside` keeps what is closed in, `holes` leaves every second ring out
  (`rule=nonzero`: a hole runs the other way round). `d.crossing` picks the points that were made where edges cross. Values
  of the points come along. Good for a floor with even triangles from an outline and scattered points: `join` both first.
- `sel=` takes a `compare` or `bool` node, or `e.top` / `e.side` of an `extrude`. On `extrude`, `scale_faces`, `shade` and
  `domain=faces` it is asked once per face, else once per point.
- `shade angle=40` smooths round walls and keeps folds over 40 degrees sharp; big faces weigh more, so flat faces beside a
  bevel stay flat.
- `store name=color` shows on a material with `vcol=true`; `name=uv` gives the mesh UVs.
- A mesh from a file or a primitive line has its own vertices at every corner: put `weld` before `extrude each=0`.

## Importing from `.blend`

```sh
kiln blender geo-import file.blend
```

It prints JSON: each modifier as `.kiln` `geo` lines, or what is missing.

This runs headless Blender once to dump the node trees, then maps each one onto the catalog. Nodes,
settings (Poisson scatter, resample by length, ...) or linked inputs that kiln-geo lacks are listed under
`dropped`; they are never guessed. Blender's bundled "Smooth by Angle" is shading only, and the glTF export
already carries its normals. A tree built in Blender from any of the 29 parity cases imports back and
evaluates identically.

## Not yet

- Graphs are static: there is no time or frame input.
- `object` reads the rest transform, not an animated one.
- Meshes made by geo have UVs with `store name=uv`, with `uv=` on the object, or (one per metre) when their material reads them.
- Points and curves that are not turned into meshes or instances are not rendered.
- Instance shear is dropped when an instance becomes an object.
- Recipes imported from `.blend` print as node lines, not as the one-line recipe.
- Not supported: instances of instances, Blender's Poisson scatter (`place min=` spaces copies its own way), joins of more than 4 inputs.

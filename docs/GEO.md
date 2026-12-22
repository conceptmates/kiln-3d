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
- Meshes made by geo have no UVs.
- Points and curves that are not turned into meshes or instances are not rendered.
- Instance shear is dropped when an instance becomes an object.
- Recipes imported from `.blend` print as node lines, not as the one-line recipe.
- Not supported: instances of instances, Poisson scatter, joins of more than 4 inputs.

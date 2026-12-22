# Physics: rigid bodies and cloth

Kiln simulates rigid bodies and cloth itself (crate `kiln-phys`, CPU, no Blender). Four line types:

```
physics gravity=0,0,-9.81 substeps=10 frames=0..120 wind=1,0,0 gust=0.3 seed=1
body Ball active shape=sphere mass=0.6 friction=0.5 bounce=0.7 damping=0.04,0.1 vel=0,1,0 spin=0,0,90 start=12
body Floor passive
cloth Throw cotton pin=top/8 detail=0.02
joint Door hinge to=Frame at=0,0,1 axis=0,0,1 limits=-90..90
```

`physics` is optional (the values above are examples; the defaults are earth gravity, 10 substeps, the timeline's
frames, no wind). Every key after the type is optional. A scene without these lines parses, prints and renders as before.

## Lines

- `body <obj> active|passive|animated`. `active` is moved by the simulation, `passive` never moves, `animated`
  follows its own tracks and pushes the others. `mass` in kg, or `density` in kg/m³ (default 500) times the shape's volume.
  `vel` m/s, `spin` degrees/s, `start` = the frame it is released; before that it follows its tracks and keeps
  their speed. `damping=linear,angular`. A contact uses the geometric mean of the two frictions and the larger bounce.
- `shape=auto|box|sphere|capsule|cylinder|hull|mesh`. `auto` picks box, sphere or cylinder for primitives of that
  form, `hull` for other active bodies and `mesh` for passive ones. Scale (also non-uniform), an off-centre pivot,
  parents and shared meshes are taken into account: the shape is fitted to the object as it stands in the world.
- `cloth <obj> cotton|silk|linen|leather`. `pin=` takes `top bottom left right front back`, `top/8` (8 points along that
  side), `corners`, `@Obj` (vertices inside that object, and they follow it) or `group:<name>`. `detail` = the
  largest edge in metres (the mesh is subdivided to it). `density` kg/m², `stretch` `shear` `bend` stiffness, `thickness`
  metres, `friction`, `damping`, `substeps` (chosen from edge length and gravity when absent), `self=false` turns self-collision off.
- `joint <obj> fixed|hinge|ball|slider|spring to=<obj>`. `at` and `axis` in the object's own space; `limits` in degrees
  (hinge) or metres (slider); `spring` has `at2 length stiffness damping`; `collide=true` keeps contacts between the two.

## Where the bake happens

`kiln_io::phys::lowered` turns the lines into plain IR: `pos`/`quat` tracks for bodies, an inline mesh with one morph
target per frame for cloth. `kiln_io::export::export` calls it itself, and fast, pt, the viewer and glTF export all go
through that function, so none of them can show an unsimulated scene. kiln-bridge calls it before it compiles a
Blender scene, and its compiler refuses a scene that still has physics lines. Standalone Cycles lists unbaked physics
as unsupported, which sends the render to the bridge.

The bake is kept in `<scene dir>/.kiln-cache/phys/<key>.bin` (newest 12). The key is a hash of everything the simulation
reads (shapes, masses, placements, collider motion, settings) and the solver version, so moving a light does not simulate again and
moving a collider does. The same inputs give the same bytes, and frame N of a bake is the same whichever frame is shown first.

`kiln sim scene.kiln` bakes without rendering. Its first line is the summary: bodies at rest, contacts, worst overlap,
stretch and time. `--json` has everything, `--fresh` ignores an existing bake.

## Limits

- Rigid bodies push cloth; cloth does not push rigid bodies.
- Cloth self-collision tests vertices against triangles, not edges against edges: a few edges may cross in a tight fold
  (`kiln sim` counts them).
- A skinned or armature-driven object cannot be a body or cloth (error).
- One morph target per frame: a long, dense cloth makes a large glTF. `physics frames=a..b` limits the range.
- `render shutter=0.5` blurs baked bodies and cloth in every renderer; between two baked frames cloth moves in a straight line.
- Several stacked bodies that topple are chaotic: Kiln, Blender and another solver version end in different, equally valid poses.

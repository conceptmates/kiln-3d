# Physics: rigid bodies, soft bodies and cloth

Kiln simulates rigid bodies, soft bodies and cloth itself (crate `kiln-phys`, CPU, no Blender). Four line types:

```
physics gravity=0,0,-9.81 substeps=10 frames=0..120 wind=1,0,0 gust=0.3 seed=1
body Ball active shape=sphere mass=0.6 friction=0.5 bounce=0.7 damping=0.04,0.1 vel=0,1,0 spin=0,0,90 start=12
body Floor passive
body Cushion soft stiffness=20000 density=60
cloth Throw cotton pin=top/8 detail=0.02
joint Door hinge to=Frame at=0,0,1 axis=0,0,1 limits=-90..90
```

`physics` is optional (the values above are examples; the defaults are earth gravity, 10 substeps, the timeline's
frames, no wind). Every key after the type is optional. A scene without these lines parses, prints and renders as before.

## Lines

- `body <obj> active|passive|animated|soft`. `active` is moved by the simulation, `passive` never moves, `animated`
  follows its own tracks and pushes the others. `mass` in kg, or `density` in kg/m³ (default 500) times the shape's volume.
  `vel` m/s, `spin` degrees/s, `start` = the frame it is released; before that it follows its tracks and keeps
  their speed. `damping=linear,angular`. A contact uses the geometric mean of the two frictions and the larger bounce.
- `shape=auto|box|sphere|capsule|cylinder|hull|mesh`. `auto` picks box, sphere or cylinder for primitives of that
  form, `hull` for other active bodies (their own shape when less than half of the hull is there: a mug, a bowl, a ring)
  and `mesh` for passive ones. Scale (also non-uniform), an off-centre pivot,
  parents and shared meshes are taken into account: the shape is fitted to the object as it stands in the world.
- `body <obj> soft` gives way and comes back: jelly, a cushion, a tyre. `stiffness` in Pa (jelly 5000, foam 20000 (default),
  rubber 1e6), `density` or `mass`, `friction`, `vel`, `spin`, `start`; `damping=air,inner`: the second number is how soon it
  stops to wobble (0 rings on, 0.1 a few swings, 1 creeps back). It keeps its volume, so what is pressed in comes out at the sides.
  The mesh should be closed; it rides in a lattice of elastic boxes of `detail=` metres (ten along the longest side), two
  or more across the thinnest part that has to bend. Rigid bodies and soft ones push each other: a ball sinks into a cushion.
- `cloth <obj> cotton|silk|linen|leather`. `pin=` takes `top bottom left right front back`, `top/8` (8 points along that
  side), `corners`, `@Obj` (vertices inside that object, and they follow it) or `group:<name>`. `detail` = the
  largest edge in metres (the mesh is subdivided to it). `density` kg/m², `stretch` `shear` `bend` stiffness, `thickness`
  metres, `friction`, `damping`, `substeps` (chosen from edge length and gravity when absent), `self=false` turns self-collision off.
- `cloth` on an object with `armature=` is clothing: it moves on the skin of everything else on that armature, starts as it was
  modelled and never settles before the film. What lies on shoulders or hips carries it. It takes `density` `bend` `thickness` and
  `friction`, the other keys are for loose cloth. Which piece lies over which is seen from how they are modelled.
- `joint <obj> fixed|hinge|ball|slider|spring to=<obj>`. `at` and `axis` in world space, where the bodies stand at the first
  simulated frame (`at` absent: the object's origin); `limits` in degrees (hinge) or metres (slider); `spring` has `at2 length stiffness damping`; `collide=true` keeps contacts between the two.

Two things need no line. When something falls and no body lies under it, the largest flat thing below it is passive by itself.
A cloth with a pin (flag, curtain) settles for 1.5 s before the film, and so does every cloth of a single picture. In a film a
cloth without a pin and bodies without `start=` are let go at the first frame. `physics frames=-35..96` (all settles before) or
`frames=1..96` (nothing does) says otherwise. `kiln sim` tells what happened.

## Where the bake happens

`kiln_io::phys::lowered` turns the lines into plain IR: `pos`/`quat` tracks for bodies, an inline mesh with one morph
target per frame for cloth and soft bodies. `kiln_io::export::export` calls it itself, and fast, pt, the viewer and glTF export all go
through that function, so none of them can show an unsimulated scene. kiln-bridge calls it before it compiles a
Blender scene, and its compiler refuses a scene that still has physics lines. Standalone Cycles lists unbaked physics
as unsupported, which sends the render to the bridge.

The bake is kept in `<scene dir>/.kiln-cache/phys/<key>.bin` (newest 12). The key is a hash of everything the simulation
reads (shapes, masses, placements, collider motion, settings) and the solver version, so moving a light does not simulate again and
moving a collider does. The same inputs give the same bytes, and frame N of a bake is the same whichever frame is shown first.

`kiln sim scene.kiln` bakes without rendering. Its first line is the summary: bodies at rest, contacts, worst overlap,
stretch and time. `--json` has everything, `--fresh` ignores an existing bake.

## Limits

- Rigid bodies push cloth; cloth does not push rigid bodies. Soft bodies do not touch each other, cloth or themselves, and
  joints do not hold them. Contact is tested at the soft mesh's points: a thin edge can cut in between two of them.
- A finer `detail=` and a higher `stiffness=` of a soft body both need more steps per frame, so the time grows with each.
  A ball that lies off centre on a firm cushion can slowly roll off: nothing brakes the rolling itself.
- Cloth self-collision tests vertices against triangles, not edges against edges: a few edges may cross in a tight fold
  (`kiln sim` counts them).
- An object with bones cannot be a body (error). As cloth it is clothing, see above.
- Clothing on a body does not touch other bodies: someone who sits down needs a chair that the legs do not go into.
- The folds of clothing are in Kiln's own pictures and films. A glTF file has the clothes on their bones, without folds.
- One morph target per frame: a long, dense cloth makes a large glTF. `physics frames=a..b` limits the range.
- `render shutter=0.5` blurs baked bodies and cloth in every renderer; between two baked frames cloth moves in a straight line.
- Several stacked bodies that topple are chaotic: Kiln, Blender and another solver version end in different, equally valid poses.

# Kiln code

A `code` line in a `.kiln` file holds a small program. It can make anything a scene holds, move it every frame, and
bend meshes. The language is Kiln's own: typed, compiled to WebAssembly, and run in a sandbox with no files, network,
clock or processes.

```kiln
mat Concrete base=0.6,0.6,0.62 rough=0.8
code City seed=4 n=200 {
  for i in 0..n {
    h = rand(2, 12)
    box(pos=[rand(-20, 20), rand(-20, 20), h/2], size=[1, 1, h], mat=Concrete)
  }
}
```

The text between the braces is kept byte for byte. `key=value` on the line are variables of the code, so
`code City n=50` in an edit changes one number and keeps the program. `code City file=city.kc` reads the program from a
file next to the scene instead.

## Kinds

| Line | Runs | Does |
|---|---|---|
| `code A { }` | once | makes things |
| `code A frame { }` | every frame | sets values: `Ball.pos.z = ..`; with `on=` its own `pos rot scale visible` |
| `code A verts on=Sea { }` | every vertex, every frame | moves vertices: `pos normal uv color` |
| `code A sim { }` | every frame, in order | like `frame`, and `state x = 0` is remembered |

`on=` takes objects, `Leaf*`, or the name of a block that made objects. Then `i` is the number of the thing (or vertex)
and `n` how many there are. Every kind but the first reads `time` (seconds from the first frame), `frame` and `dt`.

Blocks run in the order build, frame and sim, verts; then physics. The result is ordinary scene data (objects, meshes,
keys, shape keys), so every renderer, Blender and the glTF export show the same.

## Making things

Every statement of the format is a call with the same keys: `obj mesh mat light cam world render timeline tex body
cloth joint geo ...`. A call gives the thing back. Without a name it gets one (`City.12`).

```kiln
code Set {
  gold = mat(Gold, base=#fc6, metal=1, rough=0.25)
  stand = cylinder(Stand, r=0.6, h=0.2, color=#222, rough=0.4)
  sphere(Ball, r=0.35, pos=[0, 0, 0.45], mat=gold)
  torus(r=0.5, minor=0.03, pos=[0, 0, 0.12], mat=gold, parent=stand)
  light(Key, area, power=150, size=[1, 1], pos=[2, -2, 3], rot=[45, 0, 45])
  light(sun, strength=1.5, rot=[30, 20, 0])
  cam(Eye, pos=[0, -4, 1.2], rot=[80, 0, 0], lens=50)
  world(color=[0.05, 0.05, 0.07])
}
```

Shapes: `box plane sphere ico cylinder cone torus star poly rrect`, centred on `pos`. Material keys on a shape
(`color rough metal emit ...`) make one material for all shapes with the same values. `kiln("...")` adds plain `.kiln`
lines, for anything not covered here.

`copies` puts many objects on one mesh:

```kiln
code Pebbles seed=2 {
  stone = ico(Stone, r=0.1, subdiv=2, color=#887, rough=0.9, hide=true)
  at = []; turn = []; size = []
  for i in 0..500 {
    at.push([rand(-4, 4), rand(-4, 4), 0])
    turn.push([rand(360), rand(360), rand(360)])
    size.push(rand(0.4, 1.6))
  }
  copies(stone, pos=at, rot=turn, scale=size)
}
```

`scale=` takes one number for all copies, a list with one number per point, or `[x, y, z]`: a size per axis for all of
them. With three points `[1, 0.5, 2]` is the size per axis; one number per point is then `scale=list(1, 0.5, 2)`.

## Changing shapes

These calls change a shape that is already there, in the order they are written. Sizes are metres in the world, whatever
the scale of the object.

```kiln
mat Brick base=0.5,0.2,0.12
mat Wood base=0.4,0.25,0.1
code House {
  wall = box(Wall, size=[4, 0.2, 3], pos=[0, 0, 1.5], mat=Brick)
  door = box(size=[1, 1, 2.1], pos=[-0.8, 0, 1.05], mat=Wood)
  cut(wall, door, cylinder(r=0.4, h=1, rot=[90, 0, 0], pos=[1, 0, 1.8]))
  bevel(box(Crate, pos=[0, -2, 0.5], mat=Wood), 0.06, seg=4)
  shell(cylinder(Cup, r=0.3, h=0.8, pos=[2, -2, 0.4]), 0.03, open=true)
}
```

| Call | What it does |
|---|---|
| `cut(A, B, ..)` | takes B and the others out of A |
| `fuse(A, B, ..)` | one skin around all of them |
| `common(A, B, ..)` | what all of them share |
| `bevel(A, 0.03, seg=3, angle=30)` | rounds edges sharper than `angle`; `seg=1` is a chamfer |
| `shell(A, 0.01, open=true)` | hollow, with a wall of that thickness inwards; `open` takes the flat top away |
| `inset(A, 0.08, depth=-0.04, side=top)` | a border on each face, the middle moved out or in; `side`: all top bottom front back left right sides |
| `remesh(A, 0.02)` | one closed skin of even faces of that size, at most 128 along a side |
| `hull(A, B, ..)` | one skin stretched around all of them, without a dent; of one shape it fills its hollows |
| `wrap(A, B, 0.002)` | lays A on the surface of B, 2 mm off it; B stays (`keep=false` uses it up) |

`wrap` drops A straight onto B, along `dir=` (from the surface to where you look from) or the way A is nearest. The side of
A that is nearest to B touches it, the rest keeps its height. `around=z` bends A around B instead, for a label on a bottle:
its width becomes the way around, so nothing is stretched. Where B is round, A gets the points it needs to stay on it. Engraving is `wrap(Name, Ring, -0.001)`, then `cut(Ring, Name)`.

Sculpting, at a place in the world with a radius; `at=` may be a list of points, one stroke along them:

| Call | What it does |
|---|---|
| `push(A, at=[0, 0, 1], r=0.3, by=0.1, dir=[0, 0, 1])` | pulls the surface out (`by` below 0: in); without `dir` along its normal |
| `inflate(A, at=, r=, by=)` | every point along its own normal |
| `smooth(A, at=, r=, by=1)` | evens bumps out; `by` from 0 to 1 |
| `flatten(A, at=, r=, by=1, dir=)` | towards the plane through the middle of the touched part |
| `crease(A, at=[p, q], r=, by=0.03)` | a narrow groove, its sides drawn together |

Triangles near the brush are split until their edges are shorter than an eighth of `r`; the rest stays as it is.

The whole shape, `axis=z` if nothing is said:

| Call | What it does |
|---|---|
| `bend(A, 90, axis=z)` | degrees over its length, towards x (axis z) or up (axis x, y); the middle stays |
| `twist(A, 180, axis=z)` | degrees from one end to the other |
| `taper(A, 0.5, axis=z)` | size of the far end |
| `lattice(A, offsets, n=[2, 2, 2])` | a cage of points around it, each moved by an [x, y, z]; x runs first, then y, then z |

`obj(Goo, mesh=blob(points, r=0.3), mat=Slime)` is a skin around balls that melt together; `r=` may be a list, `cell=` is
the size of its faces (a sixth of the smallest ball).

- B is used up; `keep=true` leaves it in the scene. An object with children can only be kept.
- Faces that stay keep their UVs, colours, normals and material. New faces take the material of B if it has one, else
  that of A, and UVs of one per metre.
- A and B must be closed (a `plane` is not). A block whose cut fails changes nothing and says why. A cut that touches
  nothing, or leaves a hole in the skin, says so in the reply.
- `subsurf=` and `disp=` of the object run after these calls; `copies` shows the shape as it is at that line.
- Results are kept while Kiln runs, so another edit does not cut again.

## Meshes

A mesh is a record of lists: `verts`, `faces` (three or more vertex numbers each, or one flat list of triangles), and if
wanted `uvs normals colors` per vertex and `slots` (material number) per face. `uvs`, and `uv` in `verts` code, are as in
Blender: 0,0 is the lower left corner of a picture. Normals are worked out when missing:
smooth, with a hard edge where faces meet at more than `smooth=40` degrees.

```kiln
mat Roof base=0.5,0.15,0.1
mat Wall base=0.8,0.8,0.75
code Tent {
  m = mesh(Tent, verts=[[0,0,0], [2,0,0], [2,2,0], [0,2,0], [1,1,1.5]],
           faces=[[0,3,2,1], [0,1,4], [1,2,4], [2,3,4], [3,0,4]],
           slots=[0,1,1,1,1], mat=[Wall, Roof])
  obj(mesh=m, pos=[0, 0, 0.1])
}
```

Library functions give such records: `lathe extrude sweep tube surface grid fill moved join`; `curve bezier circle
rounded` give points. `rounded(outline, 0.05, seg=6)` rounds the corners of an outline; a point `[x, y, 0.1]` has a radius of
its own, and two corners that do not fit on their side share it. `closed=false` keeps both ends.

`gear` and `hull` give a mesh: `obj(mesh=gear(24, r=0.24, h=0.06, hole=0.04), mat=Steel)`, `obj(mesh=hull(points))`.
A gear lies around z with a tooth at +x, and `r=` goes to the middle of its teeth. Two gears fit when `r / teeth` is the same
and their middles are `r + r` apart; the second is turned by `180 / teeth` degrees if its number of teeth is even.
`helix=20` leans the teeth (the partner takes -20), `cone=45` makes a bevel gear, `ring=0.05` a ring with its teeth inside.

```kiln
mat Steel base=0.6,0.6,0.62 metal=1 rough=0.3
code Drive {
  obj(Big, mesh=gear(24, r=0.24, h=0.06, hole=0.04), mat=Steel)
  obj(Small, mesh=gear(12, r=0.12, h=0.06, hole=0.02), pos=[0.36, 0, 0], rot=[0, 0, 15], mat=Steel)
  plate = rounded([[-0.3, -0.3], [0.55, -0.3], [0.55, 0.3, 0.2], [-0.3, 0.3]], 0.05)
  obj(Plate, mesh=extrude(plate, 0.02), pos=[0, 0, -0.06], mat=Steel)
  key(Big, 1, rot=[0, 0, 0]); key(Big, 49, rot=[0, 0, 90])
  key(Small, 1, rot=[0, 0, 15]); key(Small, 49, rot=[0, 0, -165])
}
```

```kiln
code Shapes {
  obj(Vase, mesh=lathe(curve([[0.05, 0], [0.4, 0.3], [0.15, 0.8], [0.25, 1]], 16), 96), pos=[-1.5, 0, 0])
  obj(Arrow, mesh=extrude([[0,0], [1,0], [1,-0.3], [1.6,0.2], [1,0.7], [1,0.4], [0,0.4]], 0.15))
  obj(Cable, mesh=tube(curve([[0,0,0], [1,0,1], [2,1,0.5], [3,0,0]], 24), r=0.04), pos=[0, 1, 0])
  fn wave(u, v) { return [u*4 - 2, v*4 - 2, 0.3*sin(u*12)*cos(v*9)] }
  obj(Sheet, mesh=surface(wave, 200, 200), pos=[0, 5, 0])
}
```

Pictures by formula: `image(Name, width, pixels)` takes a list of linear `[r, g, b]`, row by row from the top. The name
then works wherever a scene takes a picture: `base_tex=`, `rough_tex=`, `normal_tex=`, `emit_tex=` and the other `_tex`
keys of a material, and `world(hdri=)`, where values above 1 are bright light. `base_tex_filter=nearest` keeps pixels
sharp.

```kiln
code Pictures {
  px = []
  for y in 0..8 { for x in 0..8 { px.push((x + y) % 2 == 0 ? [0.8, 0.7, 0.5] : [0.1, 0.1, 0.12]) } }
  image(Check, 8, px)
  mat(Board, base_tex=Check, base_tex_filter=nearest, rough=0.4)
  plane(size=4, mat=Board)
  sky = []
  for y in 0..64 { for x in 0..128 { sky.push(mix([0.2, 0.4, 0.9], [1.5, 1, 0.6], (y/64)**3)) } }
  world(hdri=image(Dusk, 128, sky))
}
```

## Motion

Keys, for motion that is known when the scene is made (`ease=linear`, `smooth` or `step`):

```kiln
timeline fps=30 frames=0..90
code Hop {
  sphere(Ball, r=0.3, color=#e33)
  for i in 0..4 {
    key(Ball, i*30, pos=[i, 0, 0.3], ease=smooth)
    key(Ball, i*30 + 15, pos=[i + 0.5, 0, 1.5], ease=smooth)
  }
}
```

Code for every frame. A value starts at what the scene or its keys say, so `+=` adds to that:

```kiln
timeline fps=30 frames=0..90
code Row { for i in 0..20 { box(pos=[i*0.6, 0, 0], size=0.5, color=hsv(i/20, 0.7, 0.9)) } }
code Bounce frame on=Row speed=4 {
  pos.z += abs(sin(time*speed + i*0.4))
  rot.z = time*90 + i*10
}
light Lamp point power=100 pos=0,-3,3
code Flicker frame { Lamp.power = 100 + 40*noise([time*8, 0, 0]) }
```

Moving vertices, here a sea of 40,000. Normals follow by themselves:

```kiln
timeline fps=30 frames=0..60
code Sea { obj(Sea, mesh=grid(10, 200, 200)) }
code Waves verts on=Sea amp=0.2 {
  pos.z += amp*sin(pos.x*3 + time*2)*cos(pos.y*2 + time) + 0.05*fbm(pos*3 + [0, 0, time], 4)
}
```

Drawn lines in space. `stroke(points, width=0.03, wobble=0, taper=0.2, seed=0)` is a mesh like `tube`: round ends, thin
where the pen sets down and lifts, `wobble` metres off its way. `drawn` in a `verts` block lets it grow and shiver:
`part` is how much of the line is there (0 to 1), `boil` how far each new drawing moves it, `beat` the number of the
drawing. Twelve drawings a second is the look of a hand-drawn film. An `unlit` material gives flat ink.

```kiln
timeline fps=24 frames=0..72
mat Ink base=0.02,0.02,0.05 unlit=true
code Spiral {
  p = []
  for i in 0..=120 { a = i*0.16; p.push([a*0.08*cos(a), a*0.08*sin(a), i*0.012]) }
  obj(Spiral, mesh=stroke(p, width=0.05, wobble=0.02), mat=Ink)
  obj(Line, mesh=stroke(curve([[-2, 0, 0], [-1, 0.5, 1], [0, 0, 2]]), width=0.04, wobble=0.01, seed=2), mat=Ink)
}
code Draw verts on=Spiral { pos = drawn(pos, normal, uv, part=time/2, boil=0.006, beat=time*12) }
code Draw2 verts on=Line { pos = drawn(pos, normal, uv, part=time - 2, boil=0.006, beat=time*12) }
```

Simulation, which needs the frame before:

```kiln
timeline fps=60 frames=0..120
code Drop { sphere(Ball, r=0.3, pos=[0, 0, 3], color=#39f) }
code Fall sim on=Ball {
  state v = 0
  v -= 9.81*dt
  pos.z += v*dt
  if pos.z < 0.3 { pos.z = 0.3; v = -0.8*v }
}
```

## Language

```text
x = 1                          a name keeps its first type: number, vector, text, list, record or thing
v = [1, 2, 3]                  a vector: v.x, v.xy, v*2, v + w, length(v); [1, 2] is one with z = 0
xs = []  xs.push(v)  xs[0]     a list; xs[-1] is the last, xs.count how many; list(1, 2) for two or three numbers
r = {pos=v, n=3}  r.n += 1     a record: for a number beside a vector, because in [1, v] both are vectors
c = #f80                       a colour
"Leaf{i}"                      text with a value in it
if a > 1 && b { } else if c { } else { }          a ? b : c
for i in 0..10 { }             0 to 9; 0..=10 with the end; 0..1 step 0.1
for v in xs { }  for i, v in xs { }  while a < 3 { }  break  continue
fn f(a, b=2) { return a*b }    f(3), f(3, b=5); a function can be passed on: surface(f)
total += x                     inside a function changes the outer name; total = x makes a local one
# note   // note   /* note */
log("size", x)                 writes into the reply
```

Functions: `sin cos tan asin acos atan atan2 radians degrees abs sign floor ceil round fract sqrt exp log pow min max
clamp mix step smoothstep length dot distance normalize cross vec3 hsv noise fbm curl white rand pick seed count str`.
`sin` takes radians; `rot` and the angles of statements are degrees, as in the rest of the format. `rand()` gives the
same numbers on every run; `seed=` on the line picks others. Dividing by zero gives 0.

## Mistakes

Types are checked before anything runs. A mistake names the line and column in the `.kiln` file and how to fix it, and
nothing of the scene changes:

```text
E_CODE at 4:3: code City: unknown function 'bx'; hint: did you mean box(...)?
E_CODE at 2:20: code City: unknown material 'Rde'; hint: did you mean 'Red'?
E_CODE at 3:9: code City: no item 5: the list has 4; hint: valid: 0..4; the last one is xs[-1]
```

## Limits

One run may take 10 s, 1 GB of memory, 1,000,000 calls and 1 GB of values; one block may bake 400,000,000 numbers and
300 s. A run past a limit stops with an error that names the line. Compiled programs, results and bakes are kept and
used again while the text, its parameters and the scene values it reads are the same; bakes that took more than 0.1 s
also go to `.kiln-cache/code`.

## Speed

Measured on a 12 thread laptop with other jobs running (`cargo run --release -p kiln-code --example code_bench`);
the best and the middle of 200 runs where two numbers are given.

| What | Time |
|---|---|
| New or edited small block: type, compile, run | 4 to 6 ms, nearly all of it compiling |
| Edit of a block that makes 200 boxes, the other blocks kept | 6 to 7 ms |
| `box(...)` call to finished object | 2 to 3 µs |
| Surface of 1,000,000 triangles with normals | 0.5 to 0.8 s |
| `verts` arithmetic over 100,000 vertices, one frame, 1 thread | 2.0 / 2.3 ms |
| the same, 12 threads | 0.6 / 2.5 ms |
| the same as WebAssembly, 1 thread / 12 threads | 8.6 / 2.7 ms |

`verts` code that is only arithmetic (functions, `if` and loops of up to 64 known turns included) does not need the
sandbox: it is turned into a fixed list of operations that works on 64 vertices at a time, in `f32`. Code with
`rand`, `while`, growing lists or loops of unknown length runs as WebAssembly in `f64`. Which one is used depends only
on the text, so the same file gives the same result every time.

Colours per vertex show in every engine with `vcol=true` on the material (`mat Paint base=1,1,1 vcol=true`): the base
colour, or its texture, times the colour. Without `base=` that is a grey of 0.8, and all of them get a fifth darker.
They are linear, 0 to 1, 10 bits per channel in fast and pt.

`kiln render --frames 30..30` and the agent tools run `verts` code for the asked frames only. Code with memory (`sim`)
runs from the first frame, and a scene with physics is worked out for its whole timeline.

Not there yet: material values, vertex colours and UVs that change over time, objects made or removed over time, and
state per vertex.

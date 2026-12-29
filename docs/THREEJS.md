# three.js features in Kiln

What the three.js manual, docs index and official examples offer (release r188), and the Kiln text that does the same.
Every row marked *native* or *code* holds text that a test runs (`threejs_rows_run` in kiln-code), in a scene that has a
`Ball` (cube mesh), a material `Red`, a light `Key` and a camera `Cam`. File names in quotes stand for your files.

- **native**: a plain `.kiln` line.
- **code**: with a `code` block ([CODE.md](CODE.md)).
- **missing**: not there yet.
- **live web only**: needs a page that reacts to a person; Kiln renders images and films.

z is up in Kiln, y in three.js. Lengths are metres, angles degrees, light powers watts.

## Geometry

| three.js | Kiln | status |
|---|---|---|
| BoxGeometry | `mesh B cube size=1`<br>`obj Box mesh=B scale=1,2,3` | native |
| SphereGeometry, IcosahedronGeometry | `mesh S sphere r=1`<br>`mesh I ico r=1 subdiv=1`<br>`obj A mesh=S`<br>`obj B mesh=I pos=3,0,0` | native |
| PlaneGeometry | `mesh P plane size=10`<br>`obj Floor mesh=P` | native |
| PlaneGeometry with segments | `code A { obj(mesh=grid(10, 64, 64)) }` | code |
| CylinderGeometry, ConeGeometry | `mesh C cylinder r=1 depth=2`<br>`mesh K cone r1=1 r2=0 depth=2`<br>`obj A mesh=C`<br>`obj B mesh=K pos=3,0,0` | native |
| TorusGeometry | `mesh T torus r=1 minor=0.3`<br>`obj A mesh=T` | native |
| CircleGeometry, RingGeometry | `mesh D poly r=1 sides=64`<br>`obj Disc mesh=D`<br>`code A { obj(Ring, mesh=lathe([[0.5, 0], [1, 0]], 64)) }` | native, code |
| CapsuleGeometry | `code A { p = [[0, -1.5]]; for i in 1..16 { a = pi*i/16; p.push([0.5*sin(a), -0.5*cos(a) + (i < 8 ? -1 : 1)]) }; p.push([0, 1.5]); obj(mesh=lathe(p)) }` | code |
| TorusKnotGeometry | `code A { p = []; for i in 0..200 { a = tau*i/200; p.push([(2 + cos(3*a))*cos(2*a), (2 + cos(3*a))*sin(2*a), sin(3*a)]) }; obj(mesh=tube(p, r=0.3, closed=true)) }` | code |
| TubeGeometry | `code A { obj(mesh=tube(curve([[0, 0, 0], [1, 1, 0], [2, 0, 1]]), r=0.1)) }` | code |
| LatheGeometry | `code A { obj(mesh=lathe([[0.2, 0], [0.6, 0.5], [0.3, 1.2]])) }` | code |
| ExtrudeGeometry, bevel | `mat Edge base=1,0.5,0 bevel=0.02`<br>`code A { obj(mesh=extrude([[0, 0], [1, 0], [1, 0.3], [0.3, 0.3], [0.3, 1], [0, 1]], 0.2), mat=Edge) }` | code |
| ExtrudeGeometry along a path | `code A { obj(mesh=sweep([[0, 0], [0.2, 0], [0.1, 0.2]], curve([[0, 0, 0], [1, 1, 0], [2, 0, 1]]))) }` | code |
| ShapeGeometry (flat outline) | `code A { s = [[0, 0, 0], [2, 0, 0], [2, 1, 0], [1, 0.4, 0], [0, 1, 0]]; obj(mesh={verts=s, faces=fill(s)}) }` | code |
| Shape with holes | cut it with a boolean modifier in Blender | missing |
| ParametricGeometry, NURBS surface | `code A { fn f(u, v) { return [cos(tau*u)*(2 + v), sin(tau*u)*(2 + v), u*3] }; obj(mesh=surface(f, 128, 8)) }` | code |
| BufferGeometry from arrays | `code A { obj(mesh={verts=[[0, 0, 0], [1, 0, 0], [0, 1, 0]], faces=[[0, 1, 2]]}) }` | code |
| Polyhedron (tetra, octa, dodeca) | `code A { obj(mesh={verts=[[1, 1, 1], [-1, -1, 1], [-1, 1, -1], [1, -1, -1]], faces=[[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]], smooth=0}) }` | code |
| ConvexGeometry | none | missing |
| EdgesGeometry, WireframeGeometry | `lineart L source=Ball` | native |
| TextGeometry, FontLoader, troika text | titles in the video sequencer only, no text mesh | missing |
| Subdivision (LoopSubdivision) | none | missing |
| TessellateModifier, SimplifyModifier | none | missing |
| mergeGeometries | `code A { obj(mesh=join(grid(1), moved(grid(1), pos=[0, 0, 1]))) }` | code |
| Terrain from noise | `code A { fn f(u, v) { p = [u*20, v*20, 0]; return p + [0, 0, 3*fbm(p*0.2, 5)] }; obj(mesh=surface(f, 200, 200)) }` | code |
| Voxels (minecraft) | see `examples/three/geometry_minecraft.kiln` | code |
| MarchingCubes, metaballs | could be written in code; no helper | missing |
| CSG (union, subtract) | none | missing |
| DecalGeometry | none | missing |

## Curves

| three.js | Kiln | status |
|---|---|---|
| CatmullRomCurve3, SplineCurve | `code A { p = curve([[0, 0, 0], [1, 1, 0], [2, 0, 0]], 12); log(p.count, p[6]) }` | code |
| CubicBezierCurve, QuadraticBezierCurve | `code A { p = bezier([0, 0, 0], [0, 1, 0], [1, 1, 0], [1, 0, 0]); log(p.count, p[6]) }` | code |
| EllipseCurve, ArcCurve | `code A { p = []; for i in 0..=20 { a = pi*i/20; p.push([2*cos(a), sin(a), 0]) }; obj(mesh=tube(p, r=0.02)) }` | code |
| LineCurve, Path, CurvePath | `code A { obj(mesh=tube([[0, 0, 0], [1, 0, 0], [1, 1, 0]], r=0.02)) }` | code |
| An object that follows a path | `code M frame { a = time*2; Ball.pos = [2*cos(a), 2*sin(a), 0]; Ball.rot.z = degrees(a) + 90 }` | code |

## Objects

| three.js | Kiln | status |
|---|---|---|
| Mesh, Group, parent and child | `obj Kid mesh=Cube parent=Ball pos=0,0,2` | native |
| InstancedMesh | `code A { for i in 0..1000 { box(pos=rand([-9, -9, 0], [9, 9, 5]), size=0.2) } }` | code |
| BatchedMesh | `code A { for i in 0..300 { if i % 2 == 0 { sphere(r=0.2, pos=[i, 0, 0]) } else { box(size=0.3, pos=[i, 0, 0]) } } }` | code |
| Instances on a surface | `mesh G plane size=10`<br>`obj Ground mesh=G`<br>`geo Trees scatter on=Ground inst=Ball density=0.5 seed=3` | native |
| LOD | none, every mesh is drawn in full | missing |
| Sprite, SpriteMaterial | a plane turned to the camera: `code A { p = plane(Card, size=1, pos=[0, 0, 1], rot=[90, 0, 0]) }` | code |
| Line, LineSegments, LineLoop, Line2 (fat) | `code A { obj(mesh=tube([[0, 0, 0], [1, 1, 0], [2, 0, 1]], r=0.01, n=6)) }` | code |
| LineDashedMaterial | `code A { for i in 0..10 { obj(mesh=tube([[i*0.2, 0, 0], [i*0.2 + 0.1, 0, 0]], r=0.01, n=6)) } }` | code |
| Points, PointsMaterial | `code A { for i in 0..2000 { ico(r=0.02, pos=normalize(rand([-1, -1, -1], [1, 1, 1]))*2, emit=[1, 1, 1]) } }` | code |
| SkinnedMesh, Skeleton, Bone, IK | `bone`, `pose`, `ik` lines ([RIG.md](RIG.md)) | native, no row test |
| Reflector, Refractor | `mat Mirror base=0.9,0.9,0.9 metal=1 rough=0` | native |
| Water, Water2 | `mat Water base=0.01,0.05,0.07 rough=0.05`<br>`code A { obj(Sea, mesh=grid(40, 200, 200), mat=Water) }`<br>`code W verts on=Sea { pos.z += 0.2*fbm(pos*0.5 + [0, 0, time*0.4], 5) }` | code |
| Sky (analytic) | a colour, or an environment image | missing |
| Lensflare | `comp glare type=ghosts` ([COMP.md](COMP.md)) | native, no row test |
| Helpers (axes, grid, box) | drawn by the viewer, not in renders | live web only |
| CSS2D, CSS3D, HTML labels | none | live web only |

## Materials

| three.js | Kiln | status |
|---|---|---|
| MeshStandardMaterial | `mat Gold base=1,0.76,0.34 metal=1 rough=0.3` | native |
| MeshPhysicalMaterial: clearcoat, transmission, anisotropy | `mat Glass base=1,1,1 rough=0 transmission=1 ior=1.5`<br>`mat Paint base=0.6,0,0 clearcoat=1`<br>`mat Brushed metal=1 aniso=0.8` | native |
| MeshPhysicalMaterial: sheen, iridescence, dispersion | `mat Velvet base=0.2,0.01,0.03 rough=1 sheen=1`<br>`mat Soap base=1,1,1 rough=0 transmission=1 ior=1.33 film=400`<br>`mat Prism base=1,1,1 rough=0 transmission=1 dispersion=0.4` | native |
| MeshBasicMaterial | `mat Flat base=1,0,0 unlit=true` | native |
| MeshToonMaterial | `ramp Two constant 0:0.3,0.3,0.4 0.5:1,1,1`<br>`mat Toon base=1,0.4,0.2 toon=Two` | native |
| MeshLambertMaterial, MeshPhongMaterial | `mat Dull base=0.5,0.5,0.5 rough=1` | native |
| MeshMatcapMaterial, MeshNormalMaterial, MeshDepthMaterial | none | missing |
| ShadowMaterial | none | missing |
| Vertex colours | `mat Paint base=1,1,1 vcol=true`<br>`code V { g = grid(4, 40, 40); c = []; for v in g.verts { c.push(hsv(v.x/4 + 0.5, 0.7, 0.9)) }; obj(Sheet, mesh={verts=g.verts, faces=g.faces, colors=c}, mat=Paint) }` | code |
| Alpha map, alphaTest, transparent | `mat Leaf base=0.2,0.5,0.1 alpha=mask cutoff=0.5` | native |
| Displacement map | `code D verts on=Ball { pos += normal*0.1*noise(pos*4) }` | code |
| Wireframe | `lineart L source=Ball` | native |
| Clipping planes, stencil | none | missing |
| ShaderMaterial, onBeforeCompile, TSL nodes (surface) | none | missing |
| ShaderMaterial (vertex part) | `code W verts on=Ball { pos.x += 0.2*sin(pos.z*4 + time*3) }` | code |
| Material values over time | none | missing |

## Textures

| three.js | Kiln | status |
|---|---|---|
| TextureLoader, map, normalMap, roughnessMap | `mat Wood base_tex="wood.jpg" normal_tex="wood_n.jpg"` | native, needs files |
| CanvasTexture | `code I { px = []; for y in 0..64 { for x in 0..64 { px.push([x/64, y/64, 0.5]) } }; image(Pic, 64, px); mat(Shown, base_tex=Pic) }` | code |
| DataTexture | `code D { px = []; for i in 0..256 { px.push(hsv(i/256, 0.8, 0.9)) }; image(Data, 16, px); mat(Shown, base_tex=Data, base_tex_filter=nearest) }` | code |
| VideoTexture | none (films play in the sequencer) | missing |
| CubeTexture, equirectangular | `world hdri="sky.hdr" rot=90` | native, needs files |
| Compressed textures (KTX2) | none | missing |
| Data3DTexture, volumes, clouds | none | missing |

## Lights and shadows

| three.js | Kiln | status |
|---|---|---|
| DirectionalLight | `light Sun sun strength=3 rot=45,0,30` | native |
| PointLight | `light Lamp point power=100 pos=0,0,3` | native |
| SpotLight, penumbra | `light Spot spot power=300 cone=40 blend=0.3 pos=0,0,5` | native |
| RectAreaLight | `light Soft area power=200 size=2,1 pos=0,-3,3 rot=45,0,0` | native |
| AmbientLight, HemisphereLight | `world color=0.5,0.6,0.8 strength=0.5` | native |
| LightProbe, baked light maps | `render mode=pt` works light out instead of baking it | native |
| Shadow maps, soft and contact shadows | `light Sun sun strength=3 angle=3` | native |
| obj.castShadow = false | `obj Ghost mesh=Cube shadow=false` | native |
| IES profile, projected picture | none | missing |
| Lights that move or change | `code L frame { Key.power = 100 + 80*sin(time*5); Key.pos.x = 3*cos(time) }` | code |

## Scene, camera and fog

| three.js | Kiln | status |
|---|---|---|
| PerspectiveCamera, fov, near, far | `cam Wide lens=20 clip=0.1,500 pos=0,-8,2 rot=80,0,0` | native |
| OrthographicCamera | `cam Flat ortho=10 pos=0,-8,2 rot=90,0,0` | native |
| Depth of field (BokehPass) | `cam Close lens=85 focus=4 fstop=1.8 pos=0,-4,1 rot=85,0,0` | native |
| Fog, FogExp2 | `world color=0.7,0.8,0.9 fog=0.05 fog_color=0.7,0.8,0.9` | native |
| scene.background | `world color=0.1,0.1,0.12` | native |
| scene.environment | `world hdri="sky.hdr"` | native, needs files |
| ArrayCamera, stereo, VR, AR | none | live web only |
| Orbit, fly and pointer-lock controls, raycasting, dragging | the viewer orbits; scenes do not react | live web only |

## Animation and simulation

| three.js | Kiln | status |
|---|---|---|
| KeyframeTrack, AnimationClip | `code A { key(Ball, 0, pos=[0, 0, 0]); key(Ball, 20, pos=[0, 0, 3], ease=smooth) }` | code |
| A render loop that sets values | `code A frame { Ball.pos.z = abs(sin(time*3)); Ball.rot.z = time*90 }` | code |
| Morph targets | `code M verts on=Ball { pos.z *= 1 + 0.5*sin(time*4) }` | code |
| AnimationMixer, blended clips | `clip` lines play and mix imported motion | native, no row test |
| Birds, flocks (GPGPU) | `code A { for i in 0..50 { box(size=0.1, pos=rand([-3, -3, 0], [3, 3, 3])) } }`<br>`code F sim on=A { state v = [0, 0, 0]; v += (curl(pos*0.3) - pos*0.1)*dt; pos += v*dt }` | code |
| Particles, rain, snow | `particles` lines ([PARTICLES.md](PARTICLES.md)) | native, no row test |
| Rigid bodies (Rapier, Ammo, Jolt) | `mesh G plane size=10`<br>`obj Floor mesh=G pos=0,0,-2`<br>`body Floor passive`<br>`body Ball active mass=1` | native |
| Cloth, rope | `cloth` lines ([PHYSICS.md](PHYSICS.md)) | native, no row test |
| Water ripples (GPGPU) | needs state per vertex | missing |
| Fluid | none | missing |
| Things made or removed while it runs | `code A frame { Ball.visible = time > 0.5 }`<br>(the number of things is fixed; they hide and show) | code |
| Audio, positional audio | sound in the sequencer; it can follow an object's speed, height and distance ([CLI.md](CLI.md#kiln-seq)) | native, no row test |

## Picture effects

| three.js | Kiln | status |
|---|---|---|
| Unreal bloom | `bloom threshold=0.8 strength=0.5 size=0.5` | native |
| ACES, AgX, Neutral tone mapping, exposure | `render view=aces exposure=0.5` (also AgX, khronos) | native |
| Outline pass | `obj Inked mesh=Cube outline=0.02` | native |
| Film grain, RGB shift, vignette, sobel | `comp` lines ([COMP.md](COMP.md)) | native, no row test |
| LUT pass | `render lut="film.cube"` | native |
| SSAO, GTAO, SSR, SSGI | `render mode=pt` traces the real thing | native |
| FXAA, SMAA, TAA, SSAA | `render spp=128` | native |
| God rays | a fog box: `world color=0.3,0.4,0.6 fog=0.07 fog_min=-9,-9,0 fog_max=9,9,7` | native |
| Glitch, halftone, ASCII, pixel, afterimage | none | missing |
| Selective bloom, masks, render layers | none | missing |

## Files

| three.js | Kiln | status |
|---|---|---|
| GLTFLoader | `kiln import scene.glb` | native, no row test |
| Draco, Meshopt, KTX2 inside a glTF | none: unpack the file with another tool first | missing |
| GLTFExporter | `kiln export`; [for a page](#a-game-file-in-a-page) `kiln export --game for=three` | native, no row test |
| FBX, OBJ, PLY, STL, USDZ, Collada, 3MF loaders | through Blender: `kiln blender import` | native, no row test |
| SVGLoader | none | missing |
| Gaussian splats, point clouds, VDB, MaterialX | none | missing |

## A game file in a page

`kiln export city.kiln -o city.glb --game for=three cell=32 one` makes a model that is light to load and to draw
([all words](CLI.md#a-file-for-a-game-engine)). `GLTFLoader` reads it as it is.

With `bake=shade` corners and the places where things stand are darker, at no cost while the page draws. `GLTFLoader` makes it the
`aoMap` by itself; it shows on light from all around (`AmbientLight`, `HemisphereLight`, `scene.environment`), not on that of lamps.

With `bake=light` all light is in the pictures: the page needs no lamp and works out none. Leave `renderer.toneMapping` at
`THREE.NoToneMapping`, which is where it starts: the pictures have the view of the scene already. Glass and what moves still need a lamp or
`scene.environment`.

`lod=3` adds lighter meshes for what is far away. With `card` the last one is a few flat pictures of the thing, 8 to 18 triangles.
three.js does not look for them in a file, so a page hands them to it. Call
this once after loading:

```js
import * as THREE from 'three'

export async function far(gltf) {
  gltf.scene.updateMatrixWorld(true)
  const all = []
  gltf.scene.traverse(o => { if (o.userData.gltfExtensions?.MSFT_lod) all.push(o) })
  for (const o of all) {
    const box = new THREE.Box3().setFromObject(o), lod = new THREE.LOD(), up = o.parent
    const mid = up.worldToLocal(box.getCenter(new THREE.Vector3())), r = box.getSize(new THREE.Vector3()).length() / 2
    const ids = o.userData.gltfExtensions.MSFT_lod.ids
    const levels = [o, ...await Promise.all(ids.map(i => gltf.parser.getDependency('node', i)))]
    up.add(lod)
    lod.position.copy(mid)
    levels.forEach((m, i) => {
      m.position.sub(mid)
      lod.addLevel(m, i ? o.userData.lod_metres[i - 1] + r : 0)
    })
  }
}
```

## Which side is ahead

three.js runs in a page and reacts to people; Kiln does not. It also has surface shaders in full, text, CSG, marching
cubes, volumes and many picture effects that Kiln still lacks (rows above). Kiln has traced light and shadow, physics,
rigs and scene text that one edit call checks and runs. Twelve official examples written again are in `examples/three`, counted in [THREEJS_EXAMPLES.md](THREEJS_EXAMPLES.md).

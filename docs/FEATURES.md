# What works and what doesn't yet

## What works

**Pictures**
- Two renderers of our own. `pt` traces light like Blender Cycles; `fast` looks like EEVEE and takes 7 to 15 ms for a
  preview frame once the scene is loaded (laptop RTX 3050). Linux (Vulkan) and Apple silicon (Metal).
- [Materials](LOOKS.md): metal, clear coat, brushed metal, skin, wax and marble, thin leaves and cloth that let light
  through, rounded edges, normal maps, toon looks with outlines, or [your own, written as text](MATERIALS.md).
  Velvet, coloured lacquer, soap film and clay too, or a whole material in the names of [OpenPBR](MATERIALS.md).
- [Photos and 360° places](PICTURES.md) from a link or a file, [paint, splats and dirt](PAINT.md) on a mesh, and
  [picture layers](LAYERS.md) (depth, normals, masks) as EXR.
- [Cameras](CAMERAS.md): real lenses and sensors, focus and aperture, 360° and stereo, and moves such as `orbit`,
  `dolly`, `follow`, `handheld` and `drone`, one line each.
- Light and air: sun, lamps, HDRI skies, fog, motion blur, and [lens effects](COMP.md): bloom, flare, grain, vignette.
  `render look=cinematic` sets them for you.

**Things that move**
- [Physics](PHYSICS.md): solid bodies, soft bodies, joints and cloth.
- [Liquids](LIQUID.md): water, milk, oil or honey that pours, splashes and fills a glass. [Smoke and fire](SMOKE.md).
- [The open sea](WATER.md): waves to the horizon, big breakers with foam and spray, and things that float on them.
- [Particles](PARTICLES.md): 12 ready presets (rain, snow, sparks, smoke, fireworks, a flock, ...), forces, rules,
  or your own code.
- [Rigs](RIG.md): bones, IK, skinning and automatic weights.
- [Code blocks](CODE.md): a small language inside the scene file. It builds meshes, places thousands of things and
  moves them every frame, in a sandbox. It cuts, joins and bevels shapes, pushes and smooths them with strokes, lays a label
  on a jar, stretches a skin around things and makes gears that fit.

**Building a scene**
- [People](PEOPLE.md) in one line: `add part=person name=Mia body=woman age=31 hair=bob top=tee pants=jeans`. Grown-ups of any size, age
  and skin colour, with real strands of hair, sewn clothes and bones. `move Mia walk by=4` lets her walk.
  With `cloth=true` top and trousers are real cloth: they swing, fold at the knee and the elbow and lie on each other.
- 44 ready [parts](PARTS.md) (table, sofa, bottle, tree, fern, stone, ...) with sizes you set, [land](GEO.md#land-terrain), and
  [fur, hair and grass](LOOKS.md).
- Free CC0 models, textures and skies from Poly Haven, found and placed by name.
- [Scatter, array and grid](GEO.md), import of glTF, FBX, OBJ, STL, PLY and BVH, glTF export,
  `.blend` import through Blender. [Heads of MetaHumans](CLI.md#files-from-other-programs) (`.dna`) come in with an expression or a face that moves.
- [One light file for a game engine](CLI.md#a-file-for-a-game-engine) (`kiln export --game`): node materials as pictures, nothing
  that nobody would see, and bones, shapes and clips that move as before. Godot 4.8 opens it with skeleton, clips and shapes to
  bump into; not tried inside Unreal or Unity yet. `for=three` makes [a smaller one for a web page](THREEJS.md#a-game-file-in-a-page), `bake=shade` paints contact shade ahead of time, `bake=light` all the light.
- [Plugins](PLUGINS.md) in WebAssembly or Python.

**Films**
- A best-quality film [finds its own samples](CLI.md#kiln-tune): every stretch gets as few as people hardly tell from 64.
- A [video editor](CLI.md#kiln-seq) in text: shots, titles, fades, speed ramps, freeze and reverse, music, sound that
  follows the motion, loudness for the web. Encoding runs on the graphics card.

**For agents**
- [A real film to follow](REF.md): `kiln ref` finds how far everything stands, the camera, its way and its lens, and the colours of
  every shot. After that it holds a render against the film, every frame and every pixel, and says which shot is worst and why: outlines, lens,
  depth, colours, film noise, how many new pictures a second. `cam Cam1 like=real.mp4` puts your camera where the real one stood.
- [Anime and cartoons again in 3D](REF.md#a-drawn-film-again-with-the-same-faces): `kiln ref clip.mp4 trace` makes a scene of a drawn film with the same
  faces, lines and colours, as a relief.
- [What looks fake](CHECK.md) in a scene, with the line that fixes it, and 12 [looks](../looks) to start from.
- Every reply names new problems with a `!` line, many with a ready edit that fixes them. Undo works. A long `pt` film
  says how long it will take after its first frames.
- A new scene renders fast. Ask for best quality when you want it; the first finished picture says what that takes.

## What doesn't work yet

- There is no full editor. You get commands, the agent tools and a [live viewer](VIEWER.md): it moves, turns and sizes things,
  has sliders for lamps, cameras and materials, sets keys and has undo.
- Glass renders too dark in some scenes, in `pt` and `fast`.
- In `pt`, flat (`unlit`) colours are lit by the sun.
- Outlines and Line Art are drawn in `fast` and Blender only; `pt` leaves them out.
- Cloth does not push solid bodies. Sculpting is written as strokes in a [code block](CODE.md); there is no brush for the mouse.
- Without [Open Image Denoise](START.md#1-install) `pt` pictures keep some grain in soft shadows.
- `pt` takes seconds to a minute per 1080p frame. The first frame of a new kind of scene also waits for the
  graphics driver to compile, which can take minutes.
- Depth, lens and tilt that `kiln ref` reads from a film are estimates; a lens is often 10 to 20 % off. It finds where things stand and builds only drawn
  films, as a relief whose figures cannot be posed. It has not been tried on Windows, where it has colours and movement only, and a Mac with an Intel processor
  needs its own ONNX Runtime.
- A render writes over the output file you name.
- Toon looks and flat 2D-card films are still behind EEVEE ([numbers](SHORTS.md)).
- Windows is not tested, and speed on Macs has not been measured carefully.

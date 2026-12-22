# What works and what doesn't yet

## What works

**Pictures**
- Two renderers of our own. `pt` traces light like Blender Cycles; `fast` looks like EEVEE and takes 7 to 15 ms for a
  preview frame once the scene is loaded (laptop RTX 3050). Linux (Vulkan) and Apple silicon (Metal).
- [Materials](LOOKS.md): metal, clear coat, brushed metal, skin, wax and marble, thin leaves and cloth that let light
  through, rounded edges (`pt` only), normal maps, toon looks with outlines.
- [Cameras](CAMERAS.md): real lenses and sensors, focus and aperture, 360° and stereo, and moves such as `orbit`,
  `dolly`, `follow`, `handheld` and `drone`, one line each.
- Light and air: sun, lamps, HDRI skies, fog, motion blur, and [lens effects](COMP.md): bloom, flare, grain, vignette.
  `render look=cinematic` sets them for you.

**Things that move**
- [Physics](PHYSICS.md): solid bodies, joints and cloth.
- [Particles](PARTICLES.md): 12 ready presets (rain, snow, sparks, smoke, fireworks, a flock, ...), forces, rules,
  or your own code.
- [Rigs](RIG.md): bones, IK, skinning and automatic weights.
- [Code blocks](CODE.md): a small language inside the scene file. It builds meshes, places thousands of things and
  moves them every frame, in a sandbox.

**Building a scene**
- 37 ready [parts](PARTS.md) (table, sofa, bottle, lamp, ...) with sizes you set.
- Free CC0 models, textures and skies from Poly Haven, found and placed by name.
- [Scatter, array and grid](GEO.md), glTF import and export, `.blend` import through Blender.
- [Plugins](PLUGINS.md) in WebAssembly or Python.

**Films**
- A [video editor](CLI.md#kiln-seq) in text: shots, titles, fades, speed ramps, freeze and reverse, music, sound that
  follows the motion, loudness for the web. Encoding runs on the graphics card.

**For agents**
- Every reply names new problems with a `!` line, many with a ready edit that fixes them. Undo works. A long `pt` film
  says how long it will take after its first frames.
- A new scene starts in best quality, and the agent asks you once whether you want best or fast.

## What doesn't work yet

- There is no editor window. You get commands, the agent tools and a [live viewer](VIEWER.md).
- Glass renders too dark in some scenes, in `pt` and `fast`.
- In `pt`, flat (`unlit`) colours are lit by the sun, and `shadow=off` on a light has no effect.
- Outlines and Line Art are drawn in `fast` and Blender only; `pt` leaves them out.
- The video editor draws scene shots with `fast`. Render a shot with `pt` first and put the film in as a clip.
- Cloth does not push solid bodies. There is no fluid simulation, sculpting or texture painting.
- Without [Open Image Denoise](START.md#1-install) `pt` pictures keep some grain in soft shadows.
- `pt` takes seconds to a minute per 1080p frame. The first frame of a new kind of scene also waits for the
  graphics driver to compile, which can take minutes.
- When an agent edits a scene through MCP, comments in the file and changes you make by hand at the same time can be lost.
  Keep a copy or use git. A render writes over the output file you name.
- Toon looks and flat 2D-card films are still behind EEVEE ([numbers](SHORTS.md)).
- Windows is not tested, and speed on Macs has not been measured carefully.

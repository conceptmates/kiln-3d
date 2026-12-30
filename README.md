<p align="center">
  <a href="https://kilnfilm.pages.dev"><picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/img/wordmark-dark.svg">
    <img src="docs/img/wordmark.svg" alt="Kiln" width="260">
  </picture></a>
</p>

<p align="center">
  <b>An open-source 3D tool that lets AI agents make pictures and films.</b><br>
  A scene is a text file. The agent writes it, checks it and renders it.<br>
  Works with Claude Code, Codex, Cursor and every other agent that has MCP or a shell.
</p>

<p align="center">
  <a href="https://kilnfilm.pages.dev">Website</a> ·
  <a href="https://kilnfilm.pages.dev/make-a-video-with-ai/">Make a video</a> ·
  <a href="#new-in-this-version">New</a> ·
  <a href="#gallery">Gallery</a> ·
  <a href="#try-it">Try it</a> ·
  <a href="docs/FEATURES.md">Features and limits</a> ·
  <a href="docs/INDEX.md">Docs</a>
</p>

<a href="https://github.com/conceptmates/kiln-3d/releases/download/videos-1/tokyo.mp4"><img src="docs/img/tokyo_loop.webp" alt="Tokyo: pink and white cherry blossoms, a stairway of red gates, Shibuya crossing from above, stone figures with knitted caps, Skytree, a pagoda at dusk and red lanterns, all rendered by Kiln" width="100%"></a>

*Nothing here was filmed. Agents wrote scripts that build the models, Kiln path traced every picture: 1920x1012, 24 to 48 samples, 2 to 18 s a picture on a Mac mini (M6).*

**Real video | Kiln**

<a href="https://github.com/conceptmates/kiln-3d/releases/download/videos-1/tokyo_split.mp4"><img src="docs/img/tokyo_split.webp" alt="Left the real video of Tokyo, right the same shots rendered by Kiln" width="100%"></a>

*Left: [Tokyo, Japan](https://www.youtube.com/watch?v=AcTym3OESBI) by [Around The World 4K](https://www.youtube.com/@aroundtheworld4k). Right: the same shots in Kiln. We only measured the video, no picture of it is in our scenes. [Credits](docs/CREDITS.md)*

<a href="https://github.com/conceptmates/kiln-3d/releases/download/videos-1/mole.mp4"><img src="docs/img/mole_loop.webp" alt="A young mole gets his first glasses, sees a kitten and laughs, rendered by Kiln" width="100%"></a>

<a href="https://github.com/conceptmates/kiln-3d/releases/download/videos-1/squirrel.mp4"><img src="docs/img/squirrel_loop.webp" alt="A leap through a misty forest onto a mossy branch, seen through the eyes of a squirrel, rendered by Kiln" width="100%"></a>

*Our remake of a video by [@DanielZambrini](https://x.com/danielzambrini/status/2135352552531108343). Every frame is path traced: around 12 s a picture, around 3 h for the 30 s film, on a Mac mini (M6). Drawn with a test build of this version. Trees, squirrel, skies and sound are made by our own scripts; textures and the clover are [CC0](docs/CREDITS.md).*

<a href="https://github.com/conceptmates/kiln-3d/releases/download/videos-1/room_film.mp4"><img src="docs/img/room_loop.webp" alt="Camera move through a living room, rendered by Kiln" width="100%"></a>

<table>
  <tr>
    <td width="50%"><img src="docs/img/materials_pt.jpg" alt="Gold, marble, wax, car paint and glaze"><br><a href="examples/materials.kiln">the text file</a></td>
    <td width="50%"><img src="docs/img/product_pt.jpg" alt="Bottles and a jar on round stands"><br><a href="examples/product.kiln">the text file</a></td>
  </tr>
</table>

```sh
cargo install --locked --git https://github.com/conceptmates/kiln-3d kiln-cli
claude plugin install kiln --marketplace https://kilnfilm.pages.dev/marketplace.json   # Claude Code
npx skills add conceptmates/kiln-3d                                                    # Codex, Cursor and others
```

Then ask your agent for a picture or a film: [from an idea to an MP4, step by step](https://kilnfilm.pages.dev/make-a-video-with-ai/). Only the MCP server: `claude mcp add -s user kiln -- kiln mcp`, [other agents](docs/START.md#4-let-an-agent-do-it). Needs Rust 1.99+, ffmpeg, and Linux with an NVIDIA RTX card or a Mac with Apple silicon. **Kiln is alpha.**

## Blender Cycles | Kiln

<a href="https://github.com/conceptmates/kiln-3d/releases/download/videos-1/room_split.mp4"><img src="docs/img/split_loop.webp" alt="Left half Blender Cycles, right half Kiln, same camera move" width="100%"></a>

*A 1080p frame: 41.5 s (Cycles, 128 samples) | 10.45 s (Kiln, 96 samples), both denoised, one laptop. [How we measured](docs/RESULTS.md#at-a-glance)*

![Vintage microscope: Blender Cycles left, Kiln right](docs/img/microscope_pair.jpg)

## New in this version

**Version 0.1.1**, 30 December 2026.

- **Clothes that move:** with [`cloth=true`](docs/PEOPLE.md#moving) top and trousers are real cloth on the walking body. They swing, fold at the knee and the elbow and lie on each other.
- **Faces from MetaHuman files:** [`import "Nora.dna" face=smile`](docs/CLI.md#files-from-other-programs) brings a head in with an expression, or with a face that moves.
- **Waves:** a picture with [spray and mist](docs/WATER.md) is drawn 7 times as fast on a Mac mini M6 (11 → 1.5 s) and 2.7 times as fast on an RTX 3050 (3.2 → 1.2 s), and the quick mode comes [much closer to the exact one](docs/WATER.md#not-there-yet).

30 December 2026, version 0.1.0:

- **People:** [one line](docs/PEOPLE.md) makes a grown person with skin, hair, clothes and bones, one more line lets them walk. The bodies come from Google's open model [GNM](docs/CREDITS.md).
- **The sea:** [one line](docs/WATER.md) makes an ocean to the horizon, one more line a big breaking wave with foam and spray. Boats and boards float on it and leave a wake.
- **A real film to follow:** [`kiln ref`](docs/REF.md) takes your reference video apart shot by shot: a depth map, the camera with its way and lens, a colour graph. Then it holds your render against it, every frame and every pixel, worst shot first: outlines, lens, depth, colours, film noise, and what to change. One line, `cam Cam1 like=real.mp4`, puts your camera where the real one stood. A drawn film (anime, cartoon) it makes again in 3D by itself, with the same faces and colours: [`kiln ref clip.mp4 trace`](docs/REF.md#a-drawn-film-again-with-the-same-faces).
- **Files for games:** [`kiln export --game`](docs/CLI.md#a-file-for-a-game-engine) writes one light file for a game engine or a web page: few draw calls, lighter meshes for far away, shapes to bump into, all light painted on if you like. Opened in Godot, three.js and Babylon.js so far.
- **More shapes in code:** [gears that fit into each other, labels that lie on a bottle, one skin around several shapes](docs/CODE.md), round corners.
- **Materials by their OpenPBR names:** [`mat X openpbr`](docs/MATERIALS.md) takes the names, units and defaults of that standard.
- **Your photo as a place:** [`world photo=`](docs/PICTURES.md#a-place-from-one-ordinary-photo) puts a scene into an ordinary photo, with light and ground from it and a camera that fits.
- **Films that find their own samples:** Kiln [tests](docs/CLI.md#kiln-tune) how few look the same as 64 and draws with those. A frame of our product shots took 0.46 s, with 64 samples 2.6 s; other scenes gain less or nothing.
- **Many versions at once:** up to 24 in one edit, and [all of them as files](docs/CAMERAS.md#all-of-them-as-files) if you like.

24 December 2026, over 800 changes:

- **Water and fire:** [liquids](docs/LIQUID.md) that pour and fill a glass, [smoke and flames](docs/SMOKE.md) with a camp fire ready to use.
- **Nature:** trees, bushes, ferns, moss, stones and forest floor as [ready parts](docs/PARTS.md), [land](docs/GEO.md#land-terrain), [fur, hair and grass](docs/LOOKS.md), feathers.
- **Surfaces:** [materials you write as text](docs/MATERIALS.md), [paint strokes and dirt](docs/PAINT.md), [photos and 360° places](docs/PICTURES.md) from a link or a file.
- **Shots:** say what the [camera](docs/CAMERAS.md) should show, or take the camera from a [real clip](docs/TRACK.md).
- **Help for the agent:** Kiln says [what looks fake](docs/CHECK.md) and gives the line that fixes it. 12 [looks](looks) to start from.
- **And:** soft bodies in [physics](docs/PHYSICS.md), [picture layers](docs/LAYERS.md) as EXR, import of FBX, OBJ, STL, PLY and BVH, a [viewer](docs/VIEWER.md) where you click and move things.

## Gallery

Best quality (`pt` with [Open Image Denoise](docs/START.md#1-install)) unless it says otherwise.

### Fur, wool and glass

<a href="https://github.com/conceptmates/kiln-3d/releases/download/videos-1/mole_4k.jpg"><img src="docs/img/mole.jpg" alt="A young mole with round glasses and a green woollen pullover laughs, rendered by Kiln" width="100%"></a>

*One frame from the work on the mole film ([HD](https://github.com/conceptmates/kiln-3d/releases/download/videos-1/mole.mp4), [4K](https://github.com/conceptmates/kiln-3d/releases/download/videos-1/mole_4k.mp4)), our remake of [a short film by @rezaistudio](https://x.com/rezaistudio/status/2123758967109362147). Path traced in 4K, 42 s on a Mac mini (M6). Head, fur, pullover and glasses are made by our own scripts. [Credits of the film](docs/CREDITS_MOLE.md)*

### People

<a href="https://github.com/conceptmates/kiln-3d/releases/download/videos-1/people.mp4"><img src="docs/img/people_loop.webp" alt="Six people walk past a sunlit wall, one of them runs" width="100%"></a>

*Six people, one line each: `add part=person name=Eva age=45 hair=long,red top=sweater,green`. Nobody here exists: the bodies come from Google's open model [GNM](docs/CREDITS.md), clothes, shoes and hair are made by Kiln. [How it works](docs/PEOPLE.md)*

### Water

<a href="https://github.com/conceptmates/kiln-3d/releases/download/videos-1/sea.mp4"><img src="docs/img/sea_loop.webp" alt="A turquoise wave curls over, with an island behind it" width="100%"></a>

*After a browser game by [@Leo_Elory](https://x.com/Leo_Elory/status/2135137966590984366). The models are ours.*

### Physics and particles

<table>
  <tr>
    <td width="50%"><a href="https://github.com/conceptmates/kiln-3d/releases/download/videos-1/physics.mp4"><img src="docs/img/physics_loop.webp" alt="A throw lands on a sofa, books fall over, a ball bounces"></a></td>
    <td width="50%"><img src="docs/img/particles_pt.jpg" alt="Embers, smoke, dust, glitter and light ribbons in a dark room"></td>
  </tr>
</table>

![The 12 ready particle presets: rain, snow, sparks, embers, dust, leaves, confetti, fireworks, smoke, magic, fireflies, flock](docs/img/particle_presets.jpg)

*[12 ready effects](presets/particles), a few lines each. Drawn in `fast` mode.*

### Before | after

<table>
  <tr>
    <td width="25%"><img src="docs/img/pair_focus_a.jpg" alt="A mug in front of fairy lights, before"></td>
    <td width="25%"><img src="docs/img/pair_focus_b.jpg" alt="A mug in front of fairy lights, after"></td>
    <td width="25%"><img src="docs/img/pair_shutter_a.jpg" alt="A toy car driving past, before"></td>
    <td width="25%"><img src="docs/img/pair_shutter_b.jpg" alt="A toy car driving past, after"></td>
  </tr>
  <tr>
    <td colspan="2">Focus: <code>fstop=2.8 focus=1.005</code></td>
    <td colspan="2">Motion blur: <code>shutter=0.5</code></td>
  </tr>
  <tr>
    <td><img src="docs/img/pair_translucency_a.jpg" alt="A lamp next to books, before"></td>
    <td><img src="docs/img/pair_translucency_b.jpg" alt="A lamp next to books, after"></td>
    <td><img src="docs/img/pair_no_clones_a.jpg" alt="A small forest, before"></td>
    <td><img src="docs/img/pair_no_clones_b.jpg" alt="A small forest, after"></td>
  </tr>
  <tr>
    <td colspan="2">Light through cloth: <code>translucency=0.5</code></td>
    <td colspan="2">No two alike: <code>vary=1</code> in the scene's code block</td>
  </tr>
</table>

### 12 three.js examples, written again as Kiln text

![12 official three.js examples as Kiln scenes](docs/img/three_12.jpg)

*Fast mode. [The files](examples/three), 7,010 tokens against 18,531 in three.js. three.js draws small scenes like these faster and runs in a web page. [Details](docs/THREEJS_EXAMPLES.md)*

## For agents

| Claude makes 4 short videos | Blender Python | Kiln |
|---|---:|---:|
| Tokens a run ([median of 8](docs/RESULTS.md#agent-test-second-round)) | 672k | **267k** |
| Failed runs | 1 of 8 | **0 of 8** |
| Blind AI judge, of 10 | **7.73** | 7.43 |

- **Six tools, answers in text.** Does the mug stand on the table? Is it too dark? The answer is a number, often with the line that fixes it.
- **Two modes.** `pt` for best quality, `fast` for previews in milliseconds.
- **All written as text:** [materials](docs/LOOKS.md), [cameras](docs/CAMERAS.md), [physics](docs/PHYSICS.md), [liquids](docs/LIQUID.md), [particles](docs/PARTICLES.md), [rigs](docs/RIG.md), [your own code](docs/CODE.md), [44 ready parts](docs/PARTS.md), [film editing](docs/CLI.md#kiln-seq).

**Not there yet:** no full editor, no sculpting, glass can be too dark, a whole room costs more tokens than with Blender Python, Windows is untested. [The full list](docs/FEATURES.md#what-doesnt-work-yet)

## Try it

```sh
cat > demo.kiln <<'EOF'
kiln 1
scene demo
timeline fps=24 frames=0..47
render mode=pt res=1280x720
world color=0.6,0.7,0.85 strength=0.5
mat Warm base=#c9b49a rough=0.8
mesh Plane plane size=12
obj Floor mesh=Plane mat=Warm
light Sun sun strength=3 temp=5000 angle=2 rot=-50,0,30
cam Cam pos=0,-3.4,1.5 rot=77,0,0 lens=40
EOF
kiln parts add demo.kiln table --name Table
kiln parts add demo.kiln mug --name Mug --at 0.3,0,0.75
kiln check demo.kiln
kiln render demo.kiln -o demo.png
```

Someone who walks through the sun in moving clothes, about a minute on a Mac mini M6:

```sh
kiln edit walk.kiln 'add part=person name=Mia body=woman cloth=true; move Mia walk by=4
mesh Ground plane size=80; obj Ground mesh=Ground
cam Cam shot=full of=Mia side=front_left when=36; world sun=35,215'
kiln render walk.kiln --frames 0..71 -o walk.mp4
```

On a new computer the very first render can take some minutes longer, and Kiln says so. [Full quick start](docs/START.md): cleaner pictures, films, the live viewer, other agents.

## Credits

Built on [Jolteon](https://github.com/wrong-nebula/jolteon) and [Sculta](https://github.com/wrong-nebula/sculta), with parts from Blender and Cycles. Models, textures and skies: [CC0 or public domain](docs/CREDITS.md), or ours. [All credits](docs/CREDITS.md) · [Contributing](CONTRIBUTING.md)

[GPL-3.0-or-later](LICENSE)

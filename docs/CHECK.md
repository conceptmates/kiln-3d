# What looks fake, and the line that fixes it

`kiln-check` reads a scene on the CPU, never renders, and answers with at most 10 findings in at most 250 tokens, the
one with the biggest visible gain first. Every finding carries the `.kiln` line that fixes it.

In four test runs agents acted on errors and on what they had asked for, not on advice: a line that pointed at the list
came three times and the list was never opened. So Kiln goes in this order:

1. **Right when it arrives.** `add asset=` lets light through the leaves of plants, and a second copy of a book set or a
   plant differs from the first (`variant: new order, green`), the same way each time. `rot=` and `scale=` of the agent's
   own stay. Chairs, lamps and other made things stay equal.
2. **Exposed by the camera.** A scene that sets no exposure and whose lamps do not fit its size is exposed like by a camera
   on automatic. The value is in the picture and in the reply, not in the file: `exposure 2 set by the camera, the scene
   sets none: edit `render exposure=2` keeps it, exposure=0 stops it, fix=light-level fits the lamps instead`.
3. **Named.** What else looks fake is named in the render reply, the worst thing first, each thing once, in at most 30
   tokens, with the line that fixes it: `fake: dark-leaves leaf: leaves block all light from behind (edit mat leaf
   translucency=0.4)`, or `(edit fix=no-blur)` when the lines are long.

**A render never writes the scene file.** Only an edit changes the scene.

## The exposure of the camera

It is measured in the looks `realistic` and `cinematic`, when the finding `light-level` holds and the scene sets no
exposure. A dark picture that can be read is no fault, and a scene whose name has the word night, dark, moon, dusk,
twilight, noir, candle, horror, basement, cave or low key in it (`NIGHT_ROOM`, `MoonlitLake`; not `Nightstand`, not
`DarkOakTable`) is never made brighter.

- **Measured** on small pictures, in half stops: up until the median of the picture or its subject reaches luma 0.05, never
  so far that over 1 % outside the lamps burns out. In `pt`, in `fast` when the scene's own mode is fast.
- **One value for the whole film**, whichever frames and mode are asked: at the first, middle and last frame and the middle of
  each shot when anything moves. When they are more than a stop apart, or a frame has no light, none is set, and the reply
  says so.
- **The same for everybody who renders**: an MCP `render`, `kiln render`, and all machines of `kiln render --hosts`.
- **Somebody's exposure stays**: `render exposure=` (also `exposure=0`), a `comp … exposure` line, one that came with a look.
  When the picture cannot be read at it, that is said once. `render exposure=auto` gives the scene back to the camera.
- It is measured in the render thread, before the first frame, once for each state of the scene. The call does not wait for
  it, and it does not wait for a running film: it takes its turn between two frames.

| MCP call | does |
|---|---|
| `inspect what=realism [frame=N]` | the list |
| edit `fix=1,3` | applies these findings as one step (also by rule id: `fix=no-blur`) |
| edit `fix=all` | applies the listed ones that change only small numbers of materials and edges (`base`, `rough`, `vary`, `bevel`, `translucency`, `subsurface`, segments). Whatever moves, turns, scales, swaps, removes, adds, puts on a picture or a pattern, or changes a lamp, the camera or the render line is listed: `left for you: fix=1 (swaps Sofa), fix=4 (turns Rock1 +11)` |
| edit `ignore=2` | keeps finding 2 as it is, also against a `fix=all` in the same edit; saved in the scene as `extra check_ignore "..."`; `ignore=none` empties the list |
| `inspect what=looks sel=<words>` | three looks that fit; `sel=<name>` shows the card |
| edit `add look=<name>` | puts the look's light, materials and finish on your own objects |

A **swap** puts a library model (Poly Haven, CC0) where a thing made of a few boxes stands. That changes the design, so
it is applied only when you name it: `fix=1` or `fix=simple-object`. Lamps with a closed cone for a shade are offered
Kiln's own lamp part (thin open shade, bulb inside) in the same size and materials.

What a thing is comes from its name, or, when the name says nothing (`Object.017`), from its shape: level seat with a
back, level top on legs, thin upright boxes in a row, leaves over a pot. Then the reason is a question: `looks like a
chair?`.

## Looks switch rules off

`extra style "<name>"` (every library look sets it), `extra look "toon"`, or what the scene shows (toon materials,
nothing but unlit surfaces) decides which rules run. A blueprint is not told to add motion blur, a clay figure not to add
wood grain. The groups are in `GROUPS`, each rule names the ones it is off for.

## Rules

`Example` is what the rule says and offers on its test scene. Each has a test scene where it fires, where its own fix
makes it go away, and scenes where it must stay silent (`crates/kiln-check/tests/rules.rs`).

| rule | looks for | example | offered line |
|---|---|---|---|
| `simple-object` | a big thing built from a few plain shapes | plant on 2.3% of the picture, 4 plain shapes | `add asset=polyhaven:potted_plant_01 at=2.2,1.55,0 scale=1.10` |
| `bare-material` | leather, wood, cloth or glaze by name, one flat value by content | no grain, weave or wear on 27% of the picture | `mat RugField tex=polyhaven:wool_boucle base=0.597,0.509,0.376` |
| `sun-vs-sky` | the sun lamp and the sun in the HDRI, 360 picture or photo disagree | 65° from the sun in the HDRI: two shadow directions | `light Sun rot=42,0,-54` |
| `clipped` | highlights or shadows lost in the last preview | 9% of the last preview is burnt out | `render exposure=-0.7` |
| `flat-light` | the world lights everything equally, no main light | world gives 100% of the light, lamps too weak | `light Key strength=5.48` |
| `light-level` | lamp power does not fit the scene's size | too dark, x974 off for this scene size | `light Key power=1460` |
| `key-axis` | the main light sits at the camera and hides all form | main light 2° from the camera: no shading | `light Key pos=-3.306,-3.24,4.633 rot=50,0,-49` |
| `weak-sun` | a sun hardly brighter than the sky | sun only 1.31x the sky, outdoors it is 5 to 8x | `world strength=0.333` |
| `no-key` | several equal lights from different sides | 3 sides equally bright, strongest only 41% | `light Key power=182` |
| `two-suns` | two suns cast two shadows | shadows 78° apart, one sky has one sun | `light Two hide=on` |
| `hard-shadow` | a point-sized source: razor-sharp shadows | source looks 0° wide: razor-sharp shadows | `light Key angle=2` |
| `one-colour` | all light has one neutral colour | all light is neutral white | `light Key temp=4500` |
| `dead-lamp` | a glowing lamp lights nothing around it | glows but lights nothing around it | `light BulbLight point power=13.6 color=1,0.7,0.4 radius=0.12 pos=-1.2,-0.8,0.16` |
| `buried-lamp` | a lamp inside its own pole or housing | stands inside Pole: its light does not get out | `light Lamp pos=-1,1,4.05` |
| `focus-miss` | the subject is out of focus | focus at 2 m, it is at 9.12 m: 110 px blur | `cam Cam focus=8.84` |
| `miniature` | a shallow focus makes a landscape look like a model | blur of 9 px at 70 m makes it a tabletop model | `cam Cam fstop=3` |
| `no-blur` | fast motion without motion blur | moves 118 px a frame with no motion blur | `render shutter=0.5` |
| `long-blur` | a shutter longer than a real camera's | shutter 1.5 smears; film cameras use 0.5 | `render shutter=0.5` |
| `strong-finish` | bloom, vignette, grain or fringing you notice first | bloom strength 2.5 and threshold 0.1, lens dispersion 0.2: you notice the effect first | `bloom strength=0.3 threshold=1` |
| `tex-scale` | a texture stretched over a large surface | one tile covers 12 m | `mat ground base_tex_xf=0,0,0,6,6` |
| `same-stone` | one odd stone of a photo comes back in every copy | the same spot of another colour (1.4% of the photo) comes back 11 times; or mix in a second photo, or lay a larger piece | `mat Wall laid()` |
| `flat-rough` | one roughness number over a whole surface | rough=0.4 everywhere on 52% of the picture | `mat ground vary=1` |
| `flat-colour` | ground, stone, wood or wool in exactly one colour | one flat colour on 52% of the picture | `mat ground x={"jolteon_shader":"base=base*(0.8+0.22*noise(pos*1.73)+0.18*noise(pos*27.2))"}` |
| `same-colour` | natural copies in exactly one colour | 9 natural copies in one colour | `mat bark x={"jolteon_shader":"rough=0.9*noise(pos);base=base*(0.65+0.7*noise(pos*0.238))"}` |
| `pure-colour` | pure black or white: nothing real is | pure black: no real surface is, shading disappears | `mat paint base=0.03,0.03,0.03` |
| `half-metal` | neither metal nor not | half metal: real ones are 0 or 1 | `mat paint metal=1` |
| `floats` | objects that hover or sink | hovers 12 cm over Floor | `obj Box pos+=0,0,-0.12` |
| `ink-covers` | an outline ink that hides the object it should outline | outline ink without cull=on paints over the whole object | `mat ink cull=on` |
| `clones` | natural copies with one turn and size | 10 copies, same turn and size | `obj Tree7 rot+=0,0,-1 scale=0.984,0.984,0.984 pos+=0,0,-0.011` |
| `even-spacing` | natural things in a perfect grid | 6 copies exactly 1.1 m apart | `obj Tree2 pos+=-0.16,0.177,0` |
| `razor-edge` | perfectly sharp edges near the camera | edges with no radius, they catch no highlight | `mat paint bevel=0.02` |
| `facets` | a round outline you can count the corners of | round outline shows its 16 corners (3.69 px flat) | `mesh ball seg=64 rings=32` |
| `in-sync` | chained parts all moving at once | 4 chained parts turn at the same moment | `track Wag Seg1.rot cubic 1:0,35.2941,0/0,-2.9412,0/0,35.2941,0 3:0,41.3793,0/0,0,0/0,41.3793,0 15:0,0,0/0,25,0…` |
| `linear-keys` | motion that starts, turns and stops without easing | speed changes 152% in one frame at linear keys | `track Move Ball.pos cubic 6:0,0,0/0.8,-0.3,0.4/0,0,0 20:0,0,0/1.6,-0.3,0.4/0,0,0 40:0,0,0/1,-0.3,0.4/0,0,0` |
| `speed-jump` | one frame far off the path | jumps at f13, 40x its usual speed, and back | `track Move Ball.pos linear 1:0.9,-0.3,0.4 3:0.93,-0.3,0.4 5:0.96,-0.3,0.4 7:0.99,-0.3,0.4 9:1.02,-0.3,0.4 11:1…` |
| `dark-leaves` | leaves that let no light through | leaves block all light from behind | `mat leaf translucency=0.4` |
| `hard-skin` | skin, wax or milk that light does not enter | skin or wax that no light enters looks like painted plastic | `mat skin subsurface=1` |

## Where the numbers come from

- **Light.** A white surface gets sun power/683/π, lamp power P/(π²d²)·cos, world colour × strength × the open share of
  the sky. A main light should bring at least three times the fill, sit 45° or more off the camera axis, and a clear sun
  five to eight times the sky. Real sources have a size (sun 0.5°, bulb 3 cm).
- **Camera.** Blur disc from focal length, f-stop and distance; more than 12 px of movement a frame (1920 px wide) strobes
  without blur; a film shutter is 0.5. Bloom at 2 to 12 % of the light, vignette 0.16 to 0.25 and grain of 1 to 3 codes
  are felt, more is seen.
- **Materials.** Charcoal reflects 3 %, fresh snow 80 %. Metal is on or off. Roughness that varies by a third sells a
  surface; dull walls (rough above 0.65) gain nothing from it and are left alone.
- **Shape and nature.** Made edges have a radius; copies of natural things differ in turn, in 10 to 30 % of size and a
  little in colour.
- **Motion.** Chained parts follow one to three frames after each other; motion eases in and out.

The thresholds were set by measuring how much light, blur and variation published tutorials on light, modelling and
nature scenes recommend, then moved after looking at before/after pictures of the 14 baseline scenes. What is left there
(pt, 256 spp, frame 29):

| alarm | scenes | what the pair shows |
|---|---|---|
| `no-blur` | six scenes whose camera moves 41 to 148 px a frame | the blur a film camera has; one still looks softer, the clip no longer strobes (clip not rendered) |
| `sun-vs-sky` | city, forest, car | city: two sides of a block lit before, one after; forest: faint; car: no visible change, there is no ground for a shadow |

Three alarms were taken back because the pair showed no difference: plaster relief on an evenly lit wall (52 dB between
the two pictures), skin on a figure in full view (54 dB), and wood or cloth too far away to see its grain.

## Looks (`looks/*.kiln`)

Each file is a scene that runs. Its head comment holds the card: words that find it, what to KEEP, what to CHANGE, what
to CHECK in which frame, the RISK, and the line for a control picture WITHOUT the main effect. Lines above `# technique`
are our subject and stay behind when you use the look; the lines below go onto your scene, scaled to its size and turned to
its camera.

studio-metal, glass-table, neon-night, golden-hour, misty-morning, clay, paper-cut, toon, halftone, blueprint,
shadow-picture, cosy-interior. Pictures: `looks/pic/<name>.jpg`, the control
without the main effect `<name>-0.jpg`, three looks on an agent's room `on-a-room.jpg` (before, cosy-interior,
golden-hour, clay).

Indoors a look's lamps stay in front of the walls, its sun turns to where a window lets it in (or the look says that it
can't work), fog is left out, and cosy-interior takes the daylight away, keeps the room's own lamps and lets them shine
through closed shades.

## What a fix may not do

Each of these wrecked a scene in a review and is now a test (`crates/kiln-check/tests/safe_fixes.rs`,
`tests/deliberate.rs` there, `crates/kiln-mcp/tests/repairs.rs`):

- A new lamp takes a free name (`Key2`), it never replaces an object called `Key`.
- `clones` and `even-spacing` leave made and laid things (planks, bricks, crates, books) alone, and every copy that touches
  anything but the ground: no trunk leaves its crown, no leaf its stem. What is scaled keeps standing on the ground; people
  and animals turn by 10° and grow by 5 % at most, and keep their places.
- `light-level`, `flat-light` and `no-key` count a lamp at the strongest moment of its keys: one dark beat, or the night
  after a day, is no fault. The fix of a lamp with keys changes the keys. A small spot in a dark room is judged by its circle.
- Left as they are: white and black backdrops and the neutral light of a studio; fog, overcast and dusk (`flat-light`,
  `weak-sun`); a flashlight or torch, or a lamp that hangs on the camera (`key-axis`).
- An HDRI, a photo or a 360 picture (`world photo=`, `pano=`) lights what stands in it, and a real sky (`world sky=true`) with its
  sun has the light and colours of its hour: `flat-light` and `one-colour` are silent there. A real sky without a sun gets one;
  `key-axis` turns a sun of the sky to the side and keeps its height, which is the hour.
- `bare-material` keeps the gloss of wet, polished and varnished things (`rough=` below 0.35) and takes only the relief.
- `linear-keys` writes into the clip the track came from. `in-sync` keeps a single wave a single wave that ends inside the
  shot. `speed-jump` is a key off the path of something that moves or rests, on keys as dense as the rest: a blink or a blow is
  none.
- `weak-sun` does not cut the sky below a third, and leaves an overcast HDRI with a faint sun as it is.
- `tex-scale` knows which side of a box is u and which is v. `pure-colour` keeps the opacity.
- `same-stone` reads the photo: it speaks only when the colour of one spot is far off the rest and the photo is seen three times
  or more. Many coloured stones, plain brick, `loose()` and a material somebody mixed on their own say nothing.
- `simple-object` takes numbered things that touch (`Chair0_Back`, `Chair1_Back`) for several; a row without numbers that is
  far wider than the model is not offered one.

## Lines without a score

- `+ photo:` a big near surface that a real picture would show better, with words to search for (docs/PICTURES.md).
- `+ slow:` a mesh with over a million triangles that fills a fifth of the picture or more, with two or more facing triangles
  for each pixel. Fewer look the same and render faster. The reply to a film says it too, once for each thing.

## Limits

- Known: a video edit (`strip` lines), the viewer and `edit check=fast` show the exposure in the file, 0 when there is none.
- Known: the simulation is not run for `no-blur`: the speed of a `body` is worked out from the height it falls and from its
  `vel=`. What is pushed, rolls or breaks, and `particles`, are not looked at.
- `buried-lamp` moves a lamp out of the thing it stands in, the way that frees the most light. A lamp with a parent or
  keys stays where it is, and the thing casts no shadow instead (`obj Pole shadow=off`).
- An untouched start lamp needs no rule: it goes when the edit brings the first other lamp, a sun or a sky.
- `flat-colour` on something that moves writes the pattern in the thing's own space (`mat Rock { base = base*(…noise(obj, …)) }`),
  so it turns with it. A material that has a surface program already is left out.
- Known: when things that glow bring more than a fifth of the light on the subject, nothing is said about the lamps.
- Known: a `clones` fix changes at most 512 objects, an `even-spacing` fix too; ask again for the rest.
- Known: materials that a `code` or `geo` block makes have no line of their own, so findings about them are not listed.
- Known: colours that exist only as a surface program (the covers of copied book sets, uneven cloth) do not show in Blender;
  a Blender render says `drops: colour and gloss patterns`.
- Surface programs (`x={"jolteon_shader":...}`) show in `fast` and `pt` only, so `flat-colour` and `same-colour`, and
  `flat-rough` (`vary=1`), are silent in `mode=blender`. Library maps work everywhere.
- The library has models for 11 kinds of things; anything else made of plain shapes is not named. Touching things without
  names count as one and are then not recognised.
- Measuring the exposure takes up to eight small renders for each frame it looks at, again only after the scene changed.
- `light X shadow=off` has no effect in `pt` (a lamp can't be told to cast no shadow there).
- `clipped` needs a preview (`edit check=fast`); the check does not render one itself.
- Swaps need the Poly Haven catalogue or a cached model; `KILN_ASSETS_NET=off` uses the cache only.

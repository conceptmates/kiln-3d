# A real film or photo to follow: `kiln ref`

You have a real film and want the same in 3D. `kiln ref` takes it apart first, shot by shot: how far everything stands, the camera with
its lens and its way, the colours as a graph, what lens and film add, and every frame in numbers. After your first render it holds yours
against the real one, every frame and every pixel, says which shot is worst and why, and what to turn or change there. And it puts your camera
[where the real one stood](#your-camera-where-the-real-one-stood).

```
kiln ref real.mp4                          # once, before the first line of the scene
kiln render mine.kiln -o mine.mp4
kiln ref real.mp4 vs=mine.mp4              # after every render
```
In MCP it is `inspect what=ref sel="real.mp4"` with the same words behind the file; `image=true` shows the first sheet at once. A film
that takes longer than 45 s goes on by itself, and `wait` brings the answer. A photo works like a film with one shot.

## What it writes

A folder beside you, `real_ref/`. With `at=3..8` it is `real_ref_3-8/`, with `out=<folder>` any other. It never writes into a folder that is not its own.

| file | |
|---|---|
| `shots_1.jpg`, `shots_2.jpg` .. | look at these first. A line for every shot: the picture, its depth in metres, its colour graph |
| `cams.kiln` | a scene with a camera for every shot: lens, height, tilt, its way with keys, cut as the film is cut. Build in it |
| `ref.md` | every number: camera, eye level, metres and place (x,y,z) of 12 fields of the picture, light, tints, main colours |
| `frames.csv` | a line for every frame: light, tint, strength of the colours, change, sharpness, how the picture moved |
| `shot_01.jpg`, `shot_01.npz` | the picture a shot was measured in, and its depth map: metres along the view for every pixel, `nan` in the sky |
| `drawn.kiln`, `drawn.glb`, `drawn.jpg` | with `trace`: a [drawn film](#a-drawn-film-again-with-the-same-faces) as a scene, its shapes, and four of its pictures beside the real ones |
| `vs.jpg`, `vs_2.jpg` .., `vs.csv` | the last comparison: the five worst shots, the worst of them also from near, and a line for every frame |
| `zoom.jpg` | the piece or the moments that you asked for last |
| `ref.json` | what the folder is about, what you told it, the results of the last comparison |

A shot that is long or changes much is seen at more than one moment; those parts are called 3, 3b, 3c.

**The colour graph.** Left: how much of the picture is dark, middle or light (grey), and the same for red, green and blue alone. Right: which tints it
has, grey in the middle, stronger colours further out. Below: its main colours with their share. In a comparison the grey is the real one and
the white line and the white dots are yours, and a curve between them shows how yours would have to be bent to be like it
(`comp Match grade like=real.mp4 at=<second>` puts such a grade into the scene: [CLI.md](CLI.md#match-a-real-picture)).

## What you know better

A picture alone does not say how long a metre is. Tell it one thing and everything follows; nothing is read again and no network is asked.

| | |
|---|---|
| `height=1.7`, `height=2:0.4` | how high the camera was, in every shot or in shot 2 alone |
| `size=2:0.41,0.30,0.41,0.88,1.8` | in `shot_02.jpg` these two places are 1.8 m apart (a person, a door). Places are 0..1 from the top left |
| `lens=35`, `lens=2:85` | the lens, as for 36 mm wide film |
| `at=12`, `at=3..8` | only this moment or stretch, in a folder of its own |
| `crop=0,0.34,1,0.66`, `crop=off` | where the film lies in its frame (two corners, 0..1 from the top left), or that all of the frame counts |
| `depth=off` | colours, light and movement only, without the networks |

What you said once stays in `ref.json`; the next run takes it again. A film is read up to 180 s and 40 shots at a time, the answer names the `at=` that goes on.

`kiln ref real.mp4 shot=2` says everything about that one shot, with its picture large and ten of its moments: the look before you build it.
With `zoom=0.4,0.1,0.6,0.4` you see only that piece (two corners, 0..1 from the top left), as large as the film has it: a face, a hand, a seam.

Build in `real_ref/cams.kiln`, or anywhere else. From inside that folder the film still is `real.mp4`, and what was read is used again. Once you have built in
`cams.kiln` it is yours: a later run leaves it alone and puts its cameras into `cams_new.kiln`.

**Bars.** A wide film in an upright frame, or the other way round, has bars on both sides, often with a title on them. They are found, black or of another
colour, and only the film between them is measured; the answer then says `crop=` with the place. Not found: a blurred copy of the film instead of bars, and a bar
on one side only. Look at `shots_1.jpg`: if there is something in it that is not the film, say `crop=`.

## A drawn film again, with the same faces

An anime, a cartoon or a drawing is not to be copied by eye: faces and colours come out as somebody else's. `trace` takes every picture apart and
puts it together again as 3D shapes.
```
kiln ref anime.mp4 trace                   # all of it
kiln ref anime.mp4 shot=2 trace            # one shot; also at=3.6 (one picture) and at=3..5
kiln render anime_ref/drawn.kiln -o mine.mp4
kiln ref anime.mp4 vs=mine.mp4
```
- Every new picture of the film becomes an object, `D1`, `D2` .. A picture that is held for three frames is one object; keys switch them on and off.
- Its coloured areas keep their real outlines, as soft as they are drawn, with their colours at the corners of the triangles, so nothing has to be lit.
- It is a relief, not a flat picture: the depth network is asked for every drawing. A nose stands before its cheeks, a person before the room, and what is
  hidden behind them is carried on softly. A camera may go round it by about 10 degrees.
- `drawn.kiln` has the cameras of the film, cut as it is cut. It is a normal scene: put lamps, titles, effects or things of your own into it. Once you have, a later
  `trace` leaves it alone and writes `drawn2.kiln`.

What it does not do: the figures move as in the film and in no other way, for they have no bones, and nobody can walk round them. The grain of the film is left out
(`comp Film grain` puts some back). A filmed picture works too, but every frame of a real film is a new picture, so take a second or two.

Measured on a clip of 5 s with two faces in close-up, 1080p, rebuilt by an agent that was only told "make this again in 3D": by eye 15.2 off and 29 % of the
pixels the same, in 25 minutes; with `trace` 0.8 off and over 99 % the same, outlines 99 %, in 4 minutes. 48 drawings of about 640 areas each are 13 million triangles, a
file of 240 MB and 4 GB of memory; `trace` takes 25 s, the film 45 s on a Mac mini (M6).

## Hold yours against it

```
kiln ref real.mp4 vs=mine.mp4              # the whole film
kiln ref real.mp4 vs=two.mp4 shot=2        # a render of shot 2 alone
kiln ref real.mp4 vs=f.png at=3.5          # one picture against one moment
kiln ref real.mp4 vs=mine.mp4 at=0.5,1.2,3 # these moments of both on one sheet, up to eight, each with its numbers
```
Frame n is held against frame n; if yours has another rate, against the frame of the same time. Bars around the real film do not count, and of another shape only
the middle is compared. A line of the answer:
```
1: pixels 14.4 off, 20% the same, 32% plainly other, form 0.24 (better, was 17.3, form 0.22); most in the upper far right: ours 3 lighter; worst at 1.50 s (14.6)
```
- **pixels .. off**: how far two colours are apart, the mean of all pixels (distance in Lab). Under 5 the eye sees the same colour, over 15 plainly another.
- **form**: 1 is the same drawing, whatever its colours (SSIM of the light). Low form with good colours: things stand in the wrong place.
- **better, was ..**: against the last comparison of this shot.
- **moves**: the way of the picture over the shot. If it is not the same, repair the camera before anything else.
- **ours begins 3 frames late**: the cut before this shot is at another frame. Repair that first: until then frames are held against those of another shot.

Even a good rebuild stays far from 0, because leaves, fur and waves never stand the same: three of ours that follow a real film shot by shot are 9, 18 and 22 off
on average. Use the numbers to see what gets better, and your eyes on `vs.jpg` to decide.

**Why it is off.** The three worst shots are also looked at from near, and what is found there stands under their lines:
```
  at 1.00 s 46% of the outlines meet; ours is 12% too large: lens times 0.89, or stand further back (then 94% meet); what lies elsewhere
  than the rest: lower left 5.2% of the width further right, 1.5% of the height higher
```
- **outlines**: the edges of both pictures are laid on each other. It says how many meet, how yours lies on the real one, and what brings it
  there. `vs.jpg` shows them: real cyan, yours red, white where they meet. Do this first; colours can only fit on things that stand right.
- **lens, tilt, depth**: the two networks look at your render as they looked at the film. What they get wrong they get wrong in both, so the
  difference is surer than the number itself. Where the outlines meet already, nothing is said of lens and tilt: another lens would have moved them.
- **near its start, near its end**: it fits in the middle of the shot and not there, so the way of the camera or of a thing is another one.
- **the worst piece** stands on the sheet in its own pixels, beside the same piece of the film. `vs=mine.mp4 zoom=x0,y0,x1,y1 shot=2` shows any other piece of
  both, how its outlines lie, and what its colours need.

A render of a single shot also gets eight moments of both, one under the other: how it moves.

**What lens and film add.** Noise, dark corners, the glow round lights, colour fringes and drawn steps are measured in both, and what yours has not is said
with the line that makes it. Dark corners are said only when two shots or more agree: in one alone they may be the place itself.
```
lens and film: noise 0.000 stops, real 0.027 (grey, grains of 2.1 px): `comp Film grain amount=0.13 size=2.1 color=0.0`;
colour fringes: in the corners red is 0.4 px further in than blue, real 3.5 px further in: `comp Edge lens dispersion=0.0047`
rhythm of shot 1: real: each picture stands for 2 frames, 12 new ones a second: `timeline fps=12`; ours: no steady steps
```

## Your camera where the real one stood

The cameras in `cams.kiln` are read from the film alone. Once the large things of your scene stand about right, there is a much better way: Kiln draws your scene,
looks for the pieces of the film in it, and works out the one camera that sees them all where the film has them. Then it draws again, until nothing moves any more.
```
kiln edit shot.kiln 'cam Cam1 pos=0.25,-2.8,1.6 rot=86,0,2 like=real.mp4'
```
```text
cam Cam1 like real.mp4: 95 % of the film's outlines meet, the rest is 0.01 % of the width off (before: 35 %, 11.78 %)
went 0.3 m, turned 2.81 degrees, lens 50 to 32.1 mm; sure to 0.038 m, 0.12 degrees, 0.14 mm
5 moments looked at, its way in 3 keys
what is still elsewhere at frame 24 (1 s) is the scene, not the camera:
 Ball: 4.8 % too far right, 0.8 % too far up, 5 % too small or far; it belongs -0.28,0,-0.05 m from there
```
That film was made with a camera we know: the one found is 5 mm and 0.01 degrees beside it at every moment, 3 seconds after the line. The scene gets ordinary numbers and
keys, the same as if you had written them, and `undo` takes them back. A thing that stands elsewhere does not pull the camera along; it is named, with the way to its
place (`obj Ball pos+=..` where it has numbers of its own). What hangs on the camera (a flag at the edge, a cockpit) says nothing of where that is and is left out.

| in the same line | |
|---|---|
| `shot=2`, `at=2.5`, `at=3..8` | the shot, moment or stretch of the film that this camera follows. Needed only when the film has several shots and your scene is not as long as the film. Of a stretch only its own frames change: the way before and after it stays |
| `lens=32`, `lens=32 hold=lens` | a lens to begin with; a lens that you know, and that stays |
| `pos=` `rot=` `look=` | another place to begin from, as in every `cam` line |

- **Begin roughly right.** In twelve scenes of this repository the camera was put elsewhere three times, up to a fifth of the distance beside, 6 degrees turned and with a lens a
  quarter too long. The picture came back all 36 times: 85 to 100% of the outlines met again, in 2 to 10 seconds. In 23 of them the old numbers came back too, the place within 2% of the
  distance; with few edges it was up to 5% beside. Where the two pictures have too little in common, it says so and changes nothing.
- **Round things and glass.** A flask on a round plate is the same picture from all sides, so it cannot tell where around it the camera stood. There, and with glass, the place found
  was up to 16% of the distance beside, though the outlines met, and the reply does not know it. A small thing beside the flask may then be named as standing elsewhere.
- **Lens or distance?** Is all that you see about equally far, a longer lens from further off shows nearly the same picture. The reply says how sure lens and place are. If you know one, hold it.
  A camera that sees only what is far away stays where it stood and turns, unless the film surely shows another place.
- **Zoom, step or turn?** It only turns until a moment asks for more; then it tells a zoom (keys of `lens`) from a step (keys of `pos`) by what is near and what is far.
- `move` lines of this camera give way to the measured keys. A camera led by a constraint, `shot=` words or `code` has no numbers to write: the reply has the line for a second one.
- **On a real film:** for five seconds of a wind turbine, filmed by hand, one such line took 18 seconds and brought 90% of all pixels to the same colour (150 frames). An agent
  that set the camera by hand, moment by moment, had reached 91%.

## How it finds this, and how sure it is

| what | from | how good |
|---|---|---|
| cuts, light, tints, movement | every frame, by counting pixels | exact |
| the camera's turn and way | points that are followed from frame to frame, and the depth map: what moves alike is a turn, what is near and moves more is a step aside or up | a turn of 25 degrees came out as 25.0, a step of 1.5 m ahead as 1.53 m, one of 1 m aside as 0.64 m |
| depth | Depth Anything 3, one picture for every shot | 76, 87, 95 and 98% of four pictures within 25% of the true distance, after one factor for all of it |
| lens | GeoCalib and Depth Anything 3, two networks that work in different ways | half of the pictures within 11%, nine of ten within 34% |
| tilt and roll | GeoCalib, and the ground in the depth map | half within 0.8 degrees, nine of ten within 4; roll half of that |
| metres | nothing in a picture says it: the camera is taken to be 1.5 m high | as good as what you tell it |
| noise | the plainest parts of the picture, in its own pixels | in 26 renders with a known `grain`: strength within 5%, size within 0.3 px, colour within 0.1; under 0.012 stops nothing is said |
| colour fringes | red and blue are moved along the way out until they lie on green | of 1.5, 3.7, 7.3 and 14.7 px in the corners it found 1.1, 3.2, 7.0 and 14.4 |
| new pictures a second | how much each frame differs from the one before | right in nearly every shot longer than 0.7 s of a film with 10 and one with 24 new ones a second; no false one in four smooth films |

The numbers for lens and tilt are from 54 pictures cut out of real CC0 panoramas, so the true lens and tilt were known. The answer says `+-`
behind each lens; the true one lay within it in 43 of the 54. Way and depth are from a film of our own, made of CC0 things, with a known camera.

A tilt that is wrong by 3 or 4 degrees makes far things a third nearer and steps shorter, most of all with a low camera and a long lens: that is what
happened to the step of 1 m. `ref.md` says where eye level is in the picture. If you see that it is elsewhere, tell a length with `size=`; `height=` does not help
then.

When it cannot tell, it says so in a line that begins with `!`:
- **no ground seen** (a close-up, a wall): the metres come from the part of the shot before or after it, if that has ground. If none has, they get a `?`, and the
  middle is taken to be 3 m away until you give `size=`.
- **the camera passes near things or much moves in it**: its way is not told. `kiln track` ([TRACK.md](TRACK.md)) can often solve such a shot, and the answer has the command with frames and lens.

What it gets wrong without a word:
- A **zoom** cannot be told from a step forward; it is written as a step. Once your scene stands, [`cam .. like=`](#your-camera-where-the-real-one-stood) tells them apart.
- A cut hidden in dust, smoke or a flash is put where the picture is clear again.
- A black night sky, a dusk sky, and a white one in a picture without ground keep a distance. A lamp-lit thing out of focus at the upper edge can pass for sky.
- Glass, mirrors and water have the depth of what is seen in them. Thin things (wires, leaves) melt into what is near them.
- Two shots of one place do not know of each other. Each has its own empty `Place1`, `Place2` .. in `cams.kiln`: move and turn it until they fit.

It says where things stand. It does not make the things: that is the work after it, and `library` and `effects` have much of it ready.

## The networks

They run on your own machine, on the processor. No picture leaves it. Nothing of them is in the Kiln program: the first use fetches them once, 550 MB, checks every file
against a fixed sum and keeps them in `~/.cache/kiln/nets`.

| | by | licence | size |
|---|---|---|---|
| [Depth Anything 3, base](https://github.com/ByteDance-Seed/Depth-Anything-3) | ByteDance Seed | Apache-2.0 | 413 MB |
| [GeoCalib, pinhole](https://github.com/cvg/GeoCalib) | A. Veicht, P.-E. Sarlin, P. Lindenberger, M. Pollefeys, ETH Zurich, ECCV 2024 | code Apache-2.0, weights CC BY 4.0 | 116 MB |
| [ONNX Runtime 1.32.0](https://onnxruntime.ai) | Microsoft | MIT | 39 MB on a Mac, 13 MB on Linux |

Only the base model of Depth Anything 3 is used. The larger ones may not be used in paid work, so Kiln does not fetch them.

| environment | |
|---|---|
| `KILN_NETS_DIR` | another folder for them. Copy it to a machine without internet and it works there |
| `KILN_ORT` | your own ONNX Runtime library, for machines it is not built for (Macs with an Intel processor) |
| `KILN_ASSETS_NET=off` | never fetch anything |

`kiln doctor` says whether they are there. On Windows depth and cameras are not there yet; `depth=off` works.

## How long it takes

| | Mac mini (M6) | a busy PC with 6 cores |
|---|---|---|
| a film of 10 s with 4 shots | 4 s | 43 s |
| a film of 88 s with 39 shots | 31 s | 4 minutes |
| the same again with another height or lens | 4 s | 20 s |
| `vs=`, every pixel of a film of 30 s in 1080p | 13 s | |

It takes about 2 GB of memory. The film is read once, in small pictures, and a network sees each shot once. What it found is kept in
`real_ref/.kiln-cache`, so another height or lens and every comparison ask no network again.

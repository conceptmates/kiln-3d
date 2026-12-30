# Cameras

One line, `cam Name pos= rot= lens=`, and as many `move` lines as the shot needs. Everything works in `fast` and `pt`; through the Blender bridge
panoramas need `engine=cycles` (EEVEE and Workbench cannot draw them) and a `ray=` camera is sent as a plain lens with a note.

## Lens and sensor
```
cam Hero pos=0,-4,1.2 rot=88,0,0 lens=portrait sensor=super35 fstop=2 focus_obj=Rabbit
```
| key | |
|---|---|
| `lens=` | mm, or `ultrawide wide street normal portrait tele supertele phone_wide phone_main`: the same view as that lens has on a full frame |
| `fov=` | degrees across the picture, instead of `lens=` |
| `sensor=` `sensor_height=` | mm, or `fullframe super35 35mm super16 16mm 65mm imax alexa65 alexa_lf medium apsc mft 1inch action phone` (sizes of Blender's camera presets; `phone` is a 1/1.3 inch chip) |
| `shift=x,y` | moves the picture without turning the camera, in parts of its longer side: straight walls when looking up |
| `ortho=` | no perspective, this many metres across |
| `fstop=` `focus=` `focus_obj=` | blur in front of and behind the focus |
| `blades=` `aperture_rot=` `aperture_ratio=` | the shape of blurred lights; ratio 2 = anamorphic |

Nothing is too near for Kiln's own renderers: without `clip=` they draw what stands right before the lens (clouds of splats start at 10 cm).
`clip=near,far` cuts on purpose, a wall between camera and subject for example. Blender always cuts, at 0.1 m by itself; `kiln check` and the reply
say what is missing then, and the `clip=` that shows it.

`lens`, `focus`, `fstop` and `shift` take keys: `track zoom Hero.lens linear 0:24 48:85`. Keys that can do nothing (focus without `fstop=`, lens on an
orthographic camera) are reported by `kiln check` and `kiln render`.

## Where a real camera stood: `like=`
`cam Hero like=real.jpg` in an edit, or `like=real.mp4 shot=2`: once the large things of the scene stand about where they are in the picture, Kiln finds place, turn, lens and way of the
camera that took it and writes them into the scene ([REF.md](REF.md#your-camera-where-the-real-one-stood)).

## Panoramas: `pano=`
`equirect` (`lat=a..b lon=a..b` for a part), `fisheye` (`fov=`), `equisolid` (`lens= fov=`), `poly` (`k=` five numbers, k0 to k4), `mirror`, `face` (cube face),
`cylinder` (`lon= tall= radius=`).

## Two eyes: `stereo=`
`offaxis` (the usual choice), `parallel`, `toe`; `ipd=` metres between the eyes, `converge=` metres to the plane that has no depth, `pivot=left|center|right`,
`eyes=sbs|tb|left|right`. For a 360 film: `pano=equirect stereo=offaxis spherical=true eyes=tb`, `poles=a..b` fades the depth out towards the poles.
`res=` is the size of the whole file; each eye gets half.

## A lens of your own: `ray=`
```
cam Bent pos=0,-4,1 rot=90,0,0 ray="dir = vec3(x, y + 0.2*sin(3*x), -1.5)"
```
The rule sets `dir`, and `pos` if the ray does not start in the camera, for the place `x`, `y` in the picture. It has no loops and no files; a rule
that gives no direction draws black there.

## Shots: say what to show

`cam Hero shot=closeup of=Rabbit angle=low side=left lens=85`: Kiln finds the place from the subject's real size and what stands
around it. The line keeps the words, so any of them can be changed later; `lens=`, `fstop=`, `focus_obj=` and `move` lines work as usual.

| Key | Values |
|---|---|
| `shot` | sizes: `extreme_wide wide full medium_wide medium medium_closeup closeup extreme_closeup`, `two_shot`, `over_shoulder`; recipes: `portrait landscape pov macro product top` |
| `of` | the subject; two with a comma, `of=Fox,Rabbit`, have both in the picture |
| `over` | over the shoulder of this one |
| `angle` | `eye low high top worm`, or degrees above the subject |
| `side` | `front front_left left back_left back back_right right front_right`: the subject's own left and right; or degrees from its front (-Y), counterclockwise from above |
| `dutch` | degrees the horizon leans |
| `place` | `left center right`: where it stands in the picture; else on a third with room to look into |
| `when` | the frame it is composed for, else the first of its own cut, or for a thing that grows or fades in the first where it is all there |

One word is enough: `cam Hero shot=portrait of=Rabbit`. It sets lens, distance, height, place in the picture, focus (the nearest
eye, the face or the head by its name, else the front of the upper part) and f-stop. Every key you give wins.

A new scene starts with a camera for things on a table. If the first thing you put in is larger, a person or a house, and you have not set the camera,
it steps back until all of it is in the picture, and the start lamp with it. The reply says so.

| Word | Lens | Blur | What |
|---|---|---|---|
| `extreme_wide`, `wide` | 24, 28 mm | none | the place with the subject in it |
| `full`, `medium_wide`, `medium` | 40, 45, 50 mm | soft | head to foot, from the knees up, from the waist up |
| `medium_closeup`, `closeup`, `extreme_closeup` | 70, 85, 100 mm | soft | chest up, the face, a part of it |
| `portrait` | 85 mm | strong | head and shoulders |
| `two_shot`, `over_shoulder` | 40, 50 mm | soft | `of=Fox,Rabbit`; `of=Rabbit over=Fox` |
| `landscape` | 24 mm | none | horizon on the upper third; without `of` everything but the ground |
| `pov` | 35 mm | none | through the eyes of `of`; `of=Fox,Rabbit`: the fox looks at the rabbit |
| `macro` | 100 mm | soft | a small thing as large as the picture |
| `product` | 85 mm | soft | one thing in the middle, seen a little from above |
| `top` | 35 mm | none | straight down |

In a `closeup`, `macro` or `product` shot of something with hard edges, `render round=auto` puts a thin line of light on
every edge. It is never added by itself: close by it costs 5 to 12 % more time in fast, 11 to 14 % in pt.

If something hides the subject, or the camera would stand in a wall, it goes to the nearest free place around and above, and says so.

## Blur: say how much

The last word on the focus wins: `focus=` or `focus_obj=` takes `sharp=` off the line and the other way round; `=none` takes one off.
`pos= rot= aim=` in an edit (also `pos+=`) place the camera by hand from there on, and the shot is gone.

`blur=none|soft|strong` and `sharp=<object or metres>` work on every camera, with or without a shot:
`cam Hero pos=0,-4,1.2 rot=85,0,0 lens=85 blur=strong sharp=Rabbit`. Kiln works out the f-stop from the lens, the distance and the
depth of the subject: the subject is sharp from front to back (blurred less than 0.2 % of the picture's width), the background gets
the blur asked for, 1.2 % or 3.5 % of the width, as far as f/1.2 and a sharp subject allow. The focus follows a subject or camera
that moves. An `fstop=` of your own wins.

## Cuts

`shot one frames=0..40 cam=A` and `shot two frames=41..96 cam=B`: each frame is seen by the camera of its shot, in every engine.
Motion blur and the history of `fast` stop at the cut. Frames without a shot use the first camera.

## `kiln cam`: is the picture right

```
$ kiln cam yard.kiln
Hero: Body 60% high 24% wide, 96% seen from its left; 50mm 5.48m pos=5.23,1.69,1.04 rot=86,0,115, went 25° around and 22° higher for a free view
Behind: Body 13% high 7% wide, 0% seen from behind (Wall hides it); 35mm 5.55m; fix: cam Behind pos=...
```

| Command | What |
|---|---|
| `kiln cam s.kiln [Cam]` | one line a camera: how much of the picture the subject takes, how much of it is seen, what is cut or hides it, blur, one fix |
| `kiln cam s.kiln [Cam] check` | over the timeline: subject lost, hidden or cut, horizon jumps, jerks, going through things; one line a problem with its frames |
| `kiln cam s.kiln Cam places` | up to 9 places for a camera with `shot=`, best first |
| `kiln cam s.kiln Cam sheet -o sheet.png` | the same as one picture |
| `kiln cam s.kiln Cam use 4` | writes place 4 into the camera's line |

The front of a thing is its own -Y, turned with it. `the set ends in the picture: Wall (left)` means that a wall or floor stops there and the
plain colour of the world shows: make it larger, turn the camera, or give the world a sky.

The subject is what `of=`, `focus_obj=` or a move names, else the thing nearest to the middle of the picture.

`62% seen` is the part of the subject's surface in the picture that nothing else hides, front and back alike, by area. It is counted on 64
places spread evenly over the surface, on 256 when something hides a part of it: a few points of 100 off at most in the tests (a lamp's
pole, a wall with a window). Always the same places, so the same picture gives the same number. What is outside the picture is `cut`, not
hidden. The thing in brackets hides the most of it, also when something else stands before it.

## Moves

A film with moves is drawn with a shutter of 0.5 frames (motion blur) unless the scene has its own `render shutter=`; `shutter=0` turns it off. In `pt` a picture
is traced at as many moments of the open shutter as its longest smear has pixels: slow pictures take 1 to 4, fast ones 16 and more.
`KILN_MOMENTS=<n>` sets the number, to compare.
```
move Hero orbit of=Rabbit by=90 frames=0..60 ease=smooth
move Hero handheld amount=0.6
```
Moves stay in the file as text and become plain keys when the scene is drawn. They are applied in order, each on top of the ones before. All take
`frames=a..b` (else the whole timeline) and `ease=linear|in|out|smooth|snap`. The same `seed=` gives the same shake; a frame rendered alone is the frame
of the film.

| kind | keys |
|---|---|
| `orbit` | `of= by=`degrees `rise=`m |
| `dolly` `truck` `crane` | `by=`m forward, right, up |
| `push` `pull` | `of= by=` part of the distance |
| `pan` `tilt` `roll` | `by=`degrees: left, up |
| `zoom` | `lens=` |
| `dollyzoom` | `of= lens=`: the subject keeps its size |
| `focus` | `of=` or `by=`m |
| `whip` | a fast turn: `of=` or `by=`degrees |
| `look` | keep looking at `of=`, `lag=`s late |
| `follow` `chase` | keep the place relative to `of=`; chase stays behind it. `lag=` |
| `pov` | through the eyes of `of=`, `at=` in its axes |
| `path` `drone` | `via=x,y,z/Object/...`, `ahead=`s it looks forward; a drone rolls into turns |
| `handheld` | `amount= speed= seed=`; more when the camera moves faster |
| `shake` | `hits=`frames or `bpm=`, `amount= decay=`s |
| `spring` | everything before it answers `lag=`s late |
| `bank` | rolls into the turns of everything before it, `amount=` |

### Things

`move Car path via=0,0,0/4,-2,0/6,-8,1 frames=1..72` and then `move Car bank`: things take the same lines as cameras, except `zoom`, `dollyzoom`
and `focus` (they have no lens). The front of a thing is its own -Y. A path or a turn sets `rot=` z; x and y stay as written, so a rocket lying with
`rot=90,0,0` flies lying. A thing points along its way (`ahead=0`), a camera looks half a second ahead. Under a path its own `pos` and `rot` keys do
nothing from the path's first frame on; `inspect` says so.

Things get their keys before the physics runs, cameras after it. So a body with `body Car animated` pushes others along its path and a camera can
follow what was simulated, but a thing cannot follow what physics moves, nor a camera that travels. Things can follow things, in any order of the lines.

### Figures

A figure with bones (`add part=biped_rig`, moved onto the mesh, `fit`) walks on its own legs:

```
move Hero walk via=2,-3,0/6,-3,0
move Hero run via=12,-6,0
move Hero idle
```

| key | what |
|---|---|
| `via=` or `by=` | the points after the place it stands, or metres straight ahead. With neither it goes as its own keys, a `path` line before it or its parent take it, else straight on to the last frame |
| `speed=` | m/s; 1.3 (walk) and 3.2 (run) for hips 0.88 m high, more for longer legs |
| `frames=` | the first frame; the last one follows from length and speed, or the speed from both frames |
| `ease=` | starts and ends standing; `linear` comes into the film walking and leaves it walking |
| `amount=` | how much the body sways, turns and swings its arms, 1 = natural |

Lines that touch do not stop between. A foot stays where it lands until it lifts, at every speed; the hips go as high as the standing legs
reach, the arms swing against the legs, and between two lines the figure stands and breathes. A bone's own `pose` keys win from their first to
their last frame (blended over a quarter second), a `pose` line without `frame=` always; `ik` acts after the walk.

The reply says what came of it (for `by=5`: `Hero walk: 5.0 m f0..103, 1.3 m/s, 127 steps/min, 9 steps; stands from f104`), and with a `!` what cannot be
done: too few frames, a walk that is a run for these legs, a turn over a standing foot, steps too fast for the frame rate.

The ground is found by itself: whatever stands still below, hills, stairs, terrain from a graph; `on=Stage` makes that thing the only ground.
What moves is no ground, nor a pebble. A foot lies on a slope and flat on a step, and swings over what is between. The heights of the points
count only where nothing is below. The reply names what it walks on; a wall in the way, a step over 0.45 or a drop over 0.6 of its hip height
gets a `!`, and the feet stay level there.

It takes two legs (`thigh_L shin_L foot_L`, the same with `_R`) or four (`quadruped_rig`). Four walk one foot after the other and trot, two
across from each other at a time, above 0.7 √(9.81 m/s² × hip height); the back lies along the slope.

Wings beat on top of whatever takes the bird along (`add part=bird_rig`; bones `upper_arm`, `forearm`, `hand` with `_L` and `_R`):

```
move Bird drone via=0,0,3/4,-6,4/0,-12,3
move Bird flap frames=0..60
```

The beats go with the span (5 a second at 1 m), at most a quarter of the frame rate; `speed=2` is twice as fast, `amount=` how far. Outside its
`frames=` it glides. The beat begins with the line: birds with the same start frame and speed beat as one, so give a flock different ones. A bird that walks has its wings folded.

Tails, braids and straps swing with what carries them:

```
move Hero.tail_1 spring
move Bag.strap_1 spring amount=0.6 decay=0.3
```

The line names the first bone; all that hang on it swing too. Long bones swing slowly, short ones fast, and the air holds them back; at rest they
go to their rest pose or their own keys. `amount=` is how far (1 = natural), `decay=` the seconds until a swing is down to a third, `speed=2`
twice as fast. No bone goes further than 75°, and the bones above hold it off when it
comes nearer than at rest; it does not feel the mesh.

To change single keys, turn the moves into keys: `rm move Hero keep=true` (also for cameras and things). The way is held within a millimetre by
as few keys as that takes, trunk and arms by bone keys within a degree, and each foot by two targets, `Hero.step_L` (ankle) and `Hero.toe_L`: a
footstep moves with their keys. Three seconds of walk are some 200 lines instead of one, and the figure no longer finds its ground.

## Several at once: `try`, `use`

In an `edit`, every `try` starts a version of the scene; the lines after it, up to the next `try`, are its changes. The reply has one
sheet with a small numbered picture of each and what the edit would say; the scene stays as it is. `use 3` makes the third the
scene, a later `use 1` takes the first instead.

```
try cams of=Rabbit
try night: world color=0.01,0.02,0.05; light Sun strength=0.2 temp=9000
try gold: mat Body base=0.9,0.6,0.2 metal=1 rough=0.25
use 3
```

`try cams of=Rabbit` writes the usual shots of a thing (full, medium, closeup, from below, wide from above, profile; `n=` up to 9).
Lines before the first `try` belong to every version. Up to 24 in one edit, all on one sheet; from 10 on the reply says only what differs between them.
A version whose lines change nothing shows the scene as it is, to compare with.

### All of them as files

`use .. out=` as the last line of the edit writes the versions as files, in the same call or a later one. The scene stays as it is.

```
try oak: mat Body base_tex=oak.jpg
try red: mat Body base=0.6,0.05,0.04 rough=0.4
try steel: mat Body base=0.6,0.6,0.62 metal=1 rough=0.3
use all out=crates/crate_*.glb game base tris=500
```

| part | what it says |
|---|---|
| `use all`, `use 2`, `use 1,4..6` | which versions |
| `use scene` | no version, the scene itself as it is now: `use scene out=yard.glb game cell=32` |
| `out=` | `*` is the name of the version, or its number when it has none. Without a `*` the names are put at the end of the file name, when there are several |
| `.glb` | the file `kiln export` writes; with `game` the light one for a game engine and its [words](CLI.md#a-file-for-a-game-engine) |
| `.png` | a quick picture in the size of the scene |

A file the scene itself is made of is never written over.

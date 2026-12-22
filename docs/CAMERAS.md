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

`lens`, `focus`, `fstop` and `shift` take keys: `track zoom Hero.lens linear 0:24 48:85`. Keys that can do nothing (focus without `fstop=`, lens on an
orthographic camera) are reported by `kiln check` and `kiln render`.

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

## Cuts

`shot one frames=0..40 cam=A` and `shot two frames=41..96 cam=B`: each frame is seen by the camera of its shot, in every engine.
Motion blur and the history of `fast` stop at the cut. Frames without a shot use the first camera.

## Moves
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

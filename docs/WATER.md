# Water

One line makes a sea to the horizon, one more puts a big breaking wave on it.

```kiln
kiln 1
scene sea
render mode=pt spp=64 view=AgX
world color=0.35,0.55,0.85
light Sun sun strength=5 angle=1 rot=0,-50,-25
water Sea wind=8 dir=90
cam Eye pos=0,0,3 rot=85,0,0 lens=28 clip=0.05..60000
```

The sea is a function of time: any frame can be rendered alone and is the same on every run. Nothing is baked.

## `water <name>`
| key | meaning |
|---|---|
| `wind=8` | wind 10 m up, m/s. Sets height and length of the waves |
| `dir=0` | where the waves go, degrees from +x towards +y |
| `fetch=100` | kilometres of water the wind has blown over; a lake has 1 to 10 |
| `depth=100` | metres; shallow water makes lower and slower waves |
| `chop=1` | sharpness of the crests |
| `level=0` | height of the calm surface |
| `color=tropical` | `tropical`, `ocean`, `green`, `muddy` |
| `absorb=r,g,b` `scatter=r,g,b` | own water: light lost and light scattered per metre |
| `detail=1` | fineness of the mesh, 0.1 to 3; 1 is about 0.8 million points |
| `seed=0` | another sea of the same kind |

## `wave <name>`
`name` is the sea it belongs to. A sea can have several: a second `wave` line in the same edit makes a second wave, a later one
alone changes the first. `rm wave Sea 2` takes the second away, `rm water Sea` the sea with its waves and all that floats on it.

| key | meaning |
|---|---|
| `height=5` | trough to crest, metres |
| `dir=` | where it goes; left out: as the wind |
| `speed=` | m/s; left out: natural for its height |
| `peel=9` | how fast the break runs along the crest, m/s, to the left of its way; negative = to the right. Slow = the tube opens within a short stretch of crest |
| `tube=1` | 0 = the crest tumbles down the face, 1 = a full tube |
| `at=0,0` `time=0` | at `time` seconds the crest is at `at`, and the lip starts to fall there |
| `width=400` | length of the crest, metres |
| `foam=1` | white water, 0 (none) to 3: on the crest and the falling lip, where the lip lands, at the far end of the tube, and older foam in streaks and nets |
| `spray=1` | drops and mist, 0 (none) to 3: the veil the wind tears back from the crest, drops off the lip, the splash where it lands |
| `seed=0` | another crest line |

```kiln
kiln 1
scene surf
render mode=pt spp=64 view=AgX
world color=0.35,0.55,0.85
light Sun sun strength=5 angle=1 rot=0,-50,-25
water Sea wind=9 dir=195 detail=2
wave Sea height=6 dir=0 peel=-6 at=0,0
cam Eye pos=5.5,-13,2.6 rot=88,0,11 lens=24 clip=0.05..60000
```

Put the sun behind the wave (seen from the camera): the light then comes through the thin crest and turns it turquoise.

A far coast can be a photo: a strip of mesh some km away with `mat Coast base_tex="coast.png" unlit=true` shows its own
colours to the camera only, lights nothing and is not in the water's mirror. Use a photo whose sun stands on the same side.

## `float <object>`
Lays an object on the water: a buoy, a boat, a board with somebody on it. Without a place on a wave it stays where it is and
bobs; with one it rides that wave.

```kiln
float Boat on=Sea size=6                      # bobs and tilts where the object stands
float Board on=Sea ahead=9 up=0.4             # goes with the first wave, 9 m ahead of the break
float Board on=Sea ahead=14 up=0:0.3,40:0.7,80:0.4   # up and down the face: frame:value pairs, joined smoothly
```

| key | meaning |
|---|---|
| `on=Sea` | the sea; may be left out when there is one |
| `wave=1` | which of its waves to ride: 1 is the first `wave` line |
| `ahead=9` | metres along the crest ahead of the place where the lip falls; one number or `frame:value` pairs |
| `up=0.4` | place on the face: 0 = the foot of the wave, 1 = under the lip; one number or pairs |
| `lift=0` | metres above the surface |
| `tilt=1` | how far it leans with the surface, 0 = stays upright |
| `turn=0` | degrees to turn it. A rider heads along its path, and the object's front is its -y side |
| `size=2` | its length in metres; waves shorter than this do not shake it |
| `wide=` | its width; left out: 0.3 of its length |
| `wake=1` | what it leaves on the water when it moves, 0 (none) to 3 |

Whatever floats and moves leaves a wake: churned white water behind it, two arms that spread, a clear dark gap along the
hull with a line of foam outside, and spray off its edges, most off the one that digs in. A wave carries the wake with it, up
its face. Slower than 0.7 m/s there is none, from 4 m/s on it is full. In a turn the edge throws a fan of spray to the
outside, in rays of uneven length, full from about two thirds of gravity on (10 m/s round a bend of 15 m). For the motion of a
boat give it keys (`track go Boat.pos linear 0:0,0,0 90:0,-21,0`) or a way (`move Boat path via=0,0,0/0,-20,0`); its height and
lean come from the water.

Give the figure `parent=Board` and it goes with the board. A figure with bones ([RIG.md](RIG.md)) stands on it by its feet,
and everything that moves it hangs on the board too:

```text
obj Rig parent=Board pos=0.13,0.07,-0.24 rot=0,0,-72    # key this one: the hips go down and up, the feet stay
obj FootL parent=Board pos=0.06,-0.32,0.17
obj KneeL parent=Board pos=-0.6,-0.6,0.55
ik Rig.shin_L target=FootL chain=2 pole=KneeL pole_angle=-90
```

The same with hands and elbows, and `con Rig.head track_to target=Look track=z up=y` for the eyes. It looks alive when the
hips answer the wave first, the chest a few frames later and the arms last. Set `parent=Rig` on the mesh before `bind`: the
bones take what they stand in.

The motion becomes ordinary keys when the scene is loaded, so a camera can follow the object (`move Eye chase of=Board`),
`aim=Board` and the checks look where it rides, and other bodies can hit it. A `move` of another thing that follows it goes by the
place it has without the water.

A `code` block can write `water(..)`, `wave(..)` and `float(..)` for a sea of its own.

## Camera under water
Put the camera below the surface: the picture then takes on the water's colour with distance, and the surface is seen from
below, with the bright window of sky above and the dark mirror around it (`pt`).

## How it works
- **Sea.** A measured wind-sea spectrum (JONSWAP, with the depth term of TMA) in four bands of wavelengths. Each band is
  an FFT on a square tile (433, 61.3, 9.17 and 1.73 m), and the tiles are turned against each other so that their
  repeats do not line up. Waves shorter than 1.4 cm, and all that the mesh cannot show far away, become roughness.
- **Big wave.** The profile is a table of eight moments, from swell over tube to rolling water. It bends the flat sea, and
  does nothing far from the crest, so there is no seam. The sea's small waves ride on the bent surface.
- **Lip.** The falling sheet gets thin towards its edge and comes apart into fingers, holes and strings.
- **Foam.** Each point of the mesh carries the share of its surface under foam. It is drawn on the water's resting place,
  so it rides and stretches with the water. In `pt` foam is a white layer of bubbles that lets a part of the light through.
- **Spray.** Every drop is a formula of time: a moment and a place of birth, then a path with drag, wind and weight.
  Mist is many soft round cards. They take little of the sun's light on its way to what lies behind. The wider they get,
  the fewer stay, and each of these stops the light of those that went: the same cloud for a third of the time.
- **Mesh.** Rings around the camera, close together near it, up to 30 km away, written again for each frame.
- **Look (`pt`).** The inside of the water is real: light bends at the surface, loses red first and is scattered back.
  The colour of the crest is not painted on. Light also goes on through the lip to foam and mist behind it, and there it
  keeps its direction. Floors and things in the water get it bent, and gathered by the ripples into moving light nets.

For light nets on sand and stones `detail=0.45` gives wide ones, `detail=1` fine ones (`pt`). Bubbles are small spheres with `metal=1 rough=0.02`.

## Not there yet
- Wet sand, shores, rivers; splashes of things that fall in; the wet, darker band on an object at the water line.
- A floating object does not push the water away: a boat's hull has water inside where it is under the surface.
- The ground of a picture (`world photo=`, or `pano=` with `ground=`) is flat at z = 0 and comes through where the waves go
  lower. Take `pano=` without `ground=`, or lift the sea above it with `level=`.
- `fast` draws the colour of the water, what it mirrors, the ground under it, foam and spray nearly as `pt` does, but no view
  from under water; `kiln check` says so. The wall of a breaking wave with the sun behind it is still darker than in `pt`
  (green 20 % in our test). In a tube the green glow of the wall is missing, and the mist is a fifth brighter. Take `pt` for a look
  into a tube or through a wave. The same wave in `fast` as version 0.1.0 drew it, in `fast` now, and in `pt`:

  ![A breaking wave three times: flat and blue in the old quick mode, green with white spray in the new one, glowing green in the exact mode](img/wave_modes.jpg)

- In `pt`, where a material made of nodes cuts holes, a lamp's light straight through a lip stays blocked. In `fast`,
  beside a see-through material made of nodes, drops and mist behind a lip get none either.
- Light patterns: where ripples fold the light over itself, one fold counts, so a floor under wind is too dark (8 % in our
  test, 2.5 m down). No shafts of light in the water.
- In the open shutter water moves straight on, and its foam keeps its share: very long shutters are not exact.
- `.glb`, `.obj`, `.usd`, Blender and `export --game` leave the sea out; what floats keeps its way.
- `far=` draws a film with a sea whole, and `still=auto` is off: the sea moves everywhere.

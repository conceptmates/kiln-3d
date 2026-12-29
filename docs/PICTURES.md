# Pictures from the web and from disk

Kiln has no search of its own. You, or your agent, find a picture, look at it and give Kiln the link or the file:

```kiln
mat Oak tex=https://example.org/oak-table.jpg size=1.5 by="Ann Lee" licence="CC BY 4.0" page=https://example.org/photo/1
mat Wall tex=photos/wall.jpg
world pano=https://example.org/garden-360.jpg
world photo=https://example.org/beach.jpg horizon=0.45
add photo=https://example.org/coast.jpg name=Coast far=4000
```

These are lines for `edit`. In the scene file they become plain keys (`base_tex=`, and `pano=` or `photo=` with the file in the project).

| Key | Meaning |
|---|---|
| `tex=` | a JPEG, PNG or WebP picture for a surface: an https link, or a file beside the scene |
| `size=` | metres the picture is across. Without it Kiln guesses by the name of the material or the file and says so |
| `tex_repeat=` | how often it repeats, instead of `size=` |
| `px=` | pixels it has across at most: 2048 without it, up to 4096 for the one thing near the camera. The whole photo is kept beside it |
| `bright=` | how bright it is on average, linear (wood 0.11, snow 0.8); `bright=off` leaves the photo as it is |
| `even=off` | keeps the soft fall-off of its light; `even=on` takes it out also when the name says no material |
| `pano=` | a 360° picture around the scene, twice as wide as high: a photo, or a `.hdr` or `.exr` that holds light. It lights the scene too, with its sun; with `ground=` things stand in it ([LOOKS.md](LOOKS.md)) |
| `by=` `licence=` `page=` | who made it, what may be done with it, where it was |

Picture files from 256 KB on are kept decoded in `.kiln-cache/pictures` beside the scene (1 GB at most for all scenes of that folder
together, those not used for the longest time go), found by what is in them: the next program has them at once. The folder can be
deleted at any time.

## A place from one ordinary photo

`world photo=<link or file>` puts the scene into a photo as a phone takes it: a beach, a street, a room, a table. It is the
background, the ground that takes shadows, the light, and it brings the camera that fits it.

| Key | Meaning |
|---|---|
| `horizon=` | eye level in the photo, 0 its upper and 1 its lower edge. Not given: where the sky ends in a straight line over most of the width (sea, plain), else the middle, and the reply says it is a guess. Level lines that run away from you (roofs, tables, a road) meet at eye level. It is the one number worth looking for: with a wrong one things seem to stand on a slope |
| `lens=` | mm as on a 35 mm camera. Not given: what the camera wrote into the photo, else 28, as most phones have about |
| `ground=` | how high the camera was held, 1.6 m without it. It gives the scale: people at 1.6, a table top about 0.3 to 0.5 above it. Things at z = 0 stand on the ground of the photo |
| `roll=` | degrees, when the photo was held askew. The reply says how much a straight skyline falls |
| `depth=` | how far away each pixel is: the `.npz` that [`kiln ref photo.jpg`](REF.md) writes, or a file of another depth program (`.npz` or `.npy` with an array `depth`, `.exr`, or a grey `.png` of 16 bits with `depth_ends=0.5,40`, the metres of black and white). Things can then go behind what stands in the photo. See below |
| `rot=0,0,90` | turns the photo and its light |
| `dome=` | metres to where trees or walls rise |

**The camera.** A scene without a camera gets the one of the photo, and so does the one of a new scene that nobody has moved. Any
other stays, and the reply has the line for it. Only the side in the photo is real: turn and zoom inside it, travel under a metre.
What lies beside it is made of its soft colours, good for light and mirrors, not for the eye; the reply says when a camera sees it.

**The light.** Where it comes from and a part of its colour are taken from the photo. How strong it is cannot be seen in one, but
cameras choose their exposure so that it comes out about the same: in photos taken inside eight 360° pictures whose light is known
it was 4.4 W/m² on flat ground, from 2.9 to 9.2, however dark the ground was. That much Kiln gives, more over snow, less where
nothing in the photo is bright; what the photo does not show comes from above. `world strength=` changes it for the things; the
photo stays as bright as it is. Things throw a soft shadow in it, in `fast` too (chrome in `fast` shows the shadow lamp; use `pt`). Whether there was a sun has to be seen: look at the shadows in the photo. The reply has the turn of a
`light Sun sun` for each way they can fall, and the soft light steps back for it, to a third at least.

**At night** the light comes from lamps, and Kiln takes only a part of their colour. Turn the soft light down and add the main lamp
yourself: its colour from the ground under it, its shadows as they fall in the photo. A street under yellow lamps, about as bright in the
photo as one by day:

```kiln
world photo=street.jpg strength=0.4
light Lamp sun strength=6 angle=20 color=1,0.5,0.22 rot=65,0,-70
```

A grey ball in it had 171,138,112 on top, in the real light of that street 187,147,116, and without these numbers 181,171,161. A darker
photo needs less of both: 0.1 and 2 in the same street taken two stops darker, 0.2 and no lamp in a field with lights far away.

**Behind things in the photo.** For that Kiln has to know how far away a tree or a table in it is. [`kiln ref photo.jpg`](REF.md) finds it with a
network on your machine, and the last line of its `ref.md` is the finished `world photo= depth=` line; `depth=` reads the files of other
programs too. The size may be wrong: Kiln looks for the flat ground in it, and `ground=`
then gives the metres. That ground also says where eye level is when neither you nor the sky does, and a `.npz` with `fovx` gives
the lens. What stands on the ground becomes a surface with the photo's own pixels, for the camera and mirrors only: it hides
things behind it, but takes and throws no shadow. Its edges are as good as those in the file, about two pixels.

**What does not work.** Without `depth=` things cannot go behind what stands in the photo. Stairs, slopes and heaps are flat ground to Kiln.

## Far land from one photo

`add photo=<link or file> name=Coast far=4000` puts one photo of a mountain, a coast or a city behind the scene, where the camera
looks. It becomes a mesh, a material and an object of that name; said again it is placed anew.

| Key | Meaning |
|---|---|
| `far=` | metres to what the photo shows, 4000 without it. The reply says how many pixels it slides over the shot |
| `horizon=` | where eye level is in the photo, 0 its upper and 1 its lower edge; it is put at the height of the camera. Not given: its middle, and the reply names a long level edge if there is one (a shore, a plain) |
| `lens=` | mm as on a 35 mm camera, it gives the size. Not given: what the camera wrote into the photo, else 28, and larger where the photo would not fill the view. The reply says which |
| `sky=cut` | takes its sky away along the edge of the land, so that the sky of the scene shows. Without it the photo keeps the sky its light and haze belong to, and that goes on upwards as far as the camera sees; the reply gives the `world color=` that fits water and shade to it. On 35 photos the cut was clean in about one of four; the reply says what to look at |
| `mirror=true` | the other way round, when its light comes from the wrong side. The reply says where the sun of the scene stands; look at the shadows in the photo yourself |
| `turn=` | degrees to the right of where the camera looks |
| `px=` | pixels across, up to 8192, 4096 without it |

A good photo is taken from afar and level, sharp, with nothing near in it, and for `sky=cut` under a clear sky. Its colours are kept as they were for the
`render view=` the scene has when you add it: after a new `view=`, add it again. Ground or water of the scene has to reach over its lower
edge, else the reply warns.

## Surfaces

**When.** A scan first (`tex=polyhaven:<id>`), then a photo, by hand last. A good photo is straight on, in cloudy light, sharp,
with nothing in front of it; for a place it is 360° and twice as wide as high. `inspect what=realism` names the biggest near surface that has
one colour or only noise, with words to search for. It is a hint, not a finding.

**What the reply says.** Kiln measures the picture: its size and whether there is detail down to a pixel, whether lines run
straight, the light across it in stops, how much of it is burnt to white, a spot that would show in every repeat, whether
it is blotchy from far away (over 15%), and whether its edges meet: the step from one copy to the next against the usual
step inside, over 1.5 is seen. A `!` marks what a better picture would not have. Once it is on a thing: pixels per metre, and
how many the camera needs where it comes nearest (five moments of the film; things stand as in the first frame).

What the numbers do not see: where the sun was, glints, writing, things in front. Look at the photo. A pattern with a joint
right on its edge (planks) can be called "edges do not meet" although it repeats well, and a cut through very fine grain
(gravel, linen) can pass.

**Brightness.** A camera makes coal and snow equally grey. When the name of the material or the file has a word that Kiln
knows (wood, brick, rock, bark, sand, grass, concrete, plaster ..), the photo goes halfway to how bright that usually is, and
the reply says so. Names with a colour, `painted`, `dark`, `light` or `wet` stay as they are. It is the plain `base=` factor in
the scene. A photo of such a material with more than 1% burnt to white is refused; `base_tex=<link>` takes any picture as
it is.

**Even light.** Darker corners and a side in the shade show as bands when the photo repeats. When the name of the material or
the file says a material, Kiln takes them out: one curve that bends once over the whole picture, at most 1.5 stops, with the
mean brightness kept. Dirt, moss and the shade between stones are narrower and stay. Under half a stop nothing is changed, and
scans never are. The photo itself stays in the folder beside the even one. A sun shadow, a glare or something else that covers a
part of the picture cannot be evened; the reply says so: look for another photo.

**Relief.** A photo has no depth. When the name of the material or the file says what it is, Kiln adds some, and the reply says
what it did:

| Name has | What it gets |
|---|---|
| cobble, bark, wood, oak, planks, leaves, litter, rock, cliff, brick, sand, mud, soil | normals and height read from light and dark, as steep as scans of that material are (cobbles 12°, bricks half of 15°) |
| gravel, asphalt, concrete, plaster, grass | normals and gloss of a Poly Haven scan of the same material: brightness says nothing about them |

- Brighter is taken for higher. A dark stain becomes a hollow, a pale vein a ridge: look at it. `normal_scale=0.5` halves it,
  `relief=0` beside `tex=` leaves the surface flat. Pictures, relief or a graph with `bump` of your own stay as they are.
- Roughness is that of the material too, also with `relief=0`, unless the line has its own.
- Near the camera the height moves the surface like that of a scan ([GEO.md](GEO.md)).
- Leaves, rock, sand, soil, gravel, asphalt, concrete, plaster and grass whose edges do not meet are cut so that they do: a
  sixth of the picture lies over its other end, and at each place the higher of the two is seen. Colour, normals and height
  share that cut. Bricks, planks, cobbles and bark are never cut: use a photo that repeats, or `laid()`
  ([MATERIALS.md](MATERIALS.md)) to hide the copies.

**Where it goes.** `assets/web/<number>/photo.jpg` in the scene's folder, with `CREDIT.txt`. The copy is upright and in sRGB,
and holds nothing but the picture: not the place, the time or the camera. Your own file is not changed.
A 360° picture is cleaned in the same way and never made smaller. A `.hdr` or `.exr` file of your own is not copied but used where
it lies, with all that is in it. `PROJECT.kiln.md` lists the
pictures a scene uses, and the reply to a film names those whose licence nobody gave.

**No connection.** A download is tried three times with short waits. Then the reply says `no connection to <host>, tried 3
times; the scene is unchanged`, and the same edit works later.

**What is refused.** Links that are not https, that lead into a private network (also after a redirect), pages instead of
pictures, more than 32 MB or 64 megapixels. Links go out without a proxy and with the name `kiln`, nothing else.
`KILN_ASSETS_NET=off` turns downloads off.

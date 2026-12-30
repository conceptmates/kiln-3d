# People

One line puts a grown person into a scene: body, skin, eyes, hair, clothes, shoes, and bones to move them.

```
add part=person name=Mia body=woman age=31 hair=bob,brown top=tee,navy pants=jeans at=0,0,0
```

Such lines are edits: an agent sends them with the tool `edit`, in a shell it is `kiln edit film.kiln '<lines>'`. A whole first film, about a
minute on a Mac mini M6:

```sh
kiln edit walk.kiln 'add part=person name=Mia body=woman cloth=true; move Mia walk by=4
mesh Ground plane size=80; obj Ground mesh=Ground
cam Cam shot=full of=Mia side=front_left when=36; world sun=35,215'
kiln render walk.kiln --frames 0..71 -o walk.mp4
```

- **Every word is optional.** What is missing is chosen by the name: Mia is always the same Mia, Lea is someone else.
  The reply says who came: `Mia: woman of 31, 1.67 m, 53 kg, skin=brown hair=bob,brown eyes=brown top=tee,navy ..`.
- **The same line with other words changes only those.** `add part=person name=Mia hair=long` keeps her face, clothes, place
  and keys. A colour alone keeps the cut (`top=red`), a cut alone comes in its own colour, hair keeps its colour.
- She stands on z=0 and faces **-Y**, as all parts do.

## Words

| word | takes |
|---|---|
| `body` | `woman` `man` |
| `height` `weight` | 1.4..2.15 m (`168cm` works too), kilograms |
| `chest` `waist` `hips` | girths in metres; without them they follow from height and weight |
| `age` | 18..95: folds, lines, thinner lips, spots, grey hair, a higher hairline on men |
| `skin` | `porcelain` `fair` `light` `olive` `tan` `brown` `dark` `deep`, or the shares of pigment and blood: `0.03,0.02` |
| `hair` | `long` `shoulder` `bob` `pixie` `short` `side` `swept` `buzz` `bald`, with a colour: `bob,red` |
| `eyes` | `brown` `hazel` `green` `blue` `grey` `amber` `black` |
| `beard` | `none` `stubble` `short` `full` |
| `lips` `freckles` | painted lips: a colour; 0..1 |
| `top` | `tee` `sweater`, with a colour: `tee,navy`, `sweater,#7a3040` |
| `pants` | `jeans` `chinos` `shorts`, with a colour |
| `shoes` | `sneakers` `shoes` `none`, with a colour |
| `face` | `rest` `smile` `laugh` `sad` `angry` `surprised`, and how much: `smile,0.6` |
| `detail` | `mid` (default), `near` for a face that fills the picture, `far` for a crowd |
| `cloth` | `true`: top and pants are simulated |
| `fingers` | `true`: a bone for each part of a finger (54 bones, not 24) |
| `seed` `own` | another person under the same name; 0..1.5, how far from the average |

`inspect what=parts sel=person` lists them in a scene.

## Moving

`Mia` itself is the armature, all pieces hang on it. Move, turn and key it like any object.

```
move Mia walk by=4                          # walks; also via=points
pose Mia.forearm_R rot=70,0,0               # a pose
key Mia.head frame=1 rot=0,30,0             # a movement
obj Cup parent=Mia bone=hand_R pos=0,0.05,0 # in the hand
```

Bones: `pelvis spine spine_2 chest neck head`, and with `_L` and `_R`: `eye shoulder upper_arm forearm hand thigh shin foot toes`;
with `fingers=true` also `thumb_1..3 index_1..3 middle_1..3 ring_1..3 pinky_1..3`. More: [RIG.md](RIG.md), walking: [CAMERAS.md](CAMERAS.md).

Hair and clothes go with the bones: a sleeve bends with the arm and does not swing. With `cloth=true` top and pants are real cloth
on the moving body. They swing, fold at the knee and the elbow and lie on each other:

```
add part=person name=Mia cloth=true
```

![The same step twice: clothes that go with the bones, and clothes as real cloth](img/clothes.jpg)

The same frame of a walk. Left the clothes go with the bones: tight at the ankle, and the shoe comes through. Right with
`cloth=true`: the hem falls over the shoe, the knee folds. Three seconds of walking take 21 s to simulate on a Mac mini M6.

The word writes two lines, `cloth Mia_Top cotton ..` and `cloth Mia_Pants cotton ..`, which take the keys of
[PHYSICS.md](PHYSICS.md). `kiln sim` says how far the cloth had to stretch. Where a low, sharp sun grazes a fold, the edge of the shade
is a little ragged in `pt`; a softer one (`angle=10` and more) hides it.

## The pieces

`Mia_Skin Mia_Mouth Mia_EyeL Mia_EyeR Mia_Scalp Mia_Brows Mia_Beard Mia_Lashes Mia_Top Mia_Pants Mia_Socks Mia_Shoes`. They are normal
objects with normal materials: `mat Mia_Top base=0.4,0.1,0.1`, `mesh Mia_Top mat=Wool`. What you change by hand stays when
the line comes again. Skin under clothes is left out; it is never seen.

Hair is real strands ([LOOKS.md](LOOKS.md)), skin lets light through (`subsurface`). `fast` and `pt` both draw them.

## Pictures that look good

- A face: `detail=near`, `cam Eye fstop=4 lens=85` at 1.5 m, one large lamp from the side (`light Key area size=0.8`), a dark wall
  2 m behind, `render mode=pt` with 256 samples or more. Hair needs the samples, skin is quiet much earlier.
- A street or a room: `detail=mid`, any light. Many people far away: `detail=far`.

## What it costs

The first person fetches Google's body model once: 113 MB, kept as 49 MB in `~/.cache/kiln/people` (or the folder in `KILN_GNM`;
`KILN_ASSETS_NET=off` forbids fetching). Then, on a Mac mini M6 with 12 cores:

| | |
|---|---|
| a new person | 10 to 20 s |
| another colour of clothes or eyes | 0.03 s |
| files at `mid` | 13 MB: one GLB, three pictures of the skin, guides of the hair |

Files lie in `assets/parts/`, named after what they show, so the same person is never made twice.

## How it works

- **Body and face:** GNM v4, Google's statistical model of the human head and body. Kiln looks for the likeliest body that has
  the asked height, weight and girths, then lets the arms down and the years pull at the face.
- **Skin:** its colour comes from how much pigment and blood is in it, wavelength by wavelength, and differs by region:
  redder nose, cheeks and ears, paler palms. Pores, fine lines and creases are laid down in millimetres.
- **Hair:** guide curves grow from a natural hairline, fall over head, shoulders and clothes and are cut to the style;
  60,000 to 120,000 strands follow them.
- **Clothes:** cut to the person's measures by rule while the arms are raised, then hung on the body once with gravity. Hems, seams,
  pockets, ribbing and belt loops are geometry.

## What it does not do

- Children: only grown-ups, 18 and older. Nobody without a top and trousers.
- A likeness of a real person.
- Skirts, dresses, jackets, hats, glasses, curls, braids: not yet.

Sources and licences: [CREDITS.md](CREDITS.md).

# Kiln standard parts (`crates/kiln-parts`)

Agents build scenes from a catalog of 44 parts: 9 primitives (plane, cube, sphere, ico, cylinder, cone, torus,
capsule, text3d) and 35 parametric parts (table, chair, shelf, box_lid, bottle, drinking_glass, mug, plate,
desk_lamp, picture_frame, stairs, door, window_frame, gear, pipe_elbow, column, podium, phone, laptop, sign, and
for rooms sofa, armchair, potted_plant, floor_lamp, table_lamp, books, curtain, tv; and `feather`,
`wing_fan`, `eye`, `tree`, `bush`, `tuft`, `fern`, `stone`, `trunk`, `litter`, `moss`). The room parts are open
shells that overlap (cushions on a base, leaves on stems), so they are not watertight solids.
They need no Blender and no hand-written geometry. Geometry comes from the vendored Sculta kernel
(`vendor/sculta`, see its `KILN_PATCHES.md`).

People are a part of their own, `add part=person`: [PEOPLE.md](PEOPLE.md).

## Conventions
- **Space:** metres, Z-up, front faces **-Y**. The origin is the bottom centre, so a part sits on z=0 and
  `--at x,y,z` puts it on a surface at height z.
- **Defaults:** every part looks right with no params.
- **Params:** typed, with a unit, a default and a range (`describe <part>` gives the JSON Schema). Out-of-range or
  unknown params are errors, never clamps.
- **Material slots:** named, e.g. `top`/`legs`, `body`/`cap`/`label`, `screen`, `art`, `face`, `bulb`. A slot with
  no faces for these params is dropped, and the GLB has one primitive per used slot, in slot order.
- **UVs on every face**, by slot:

  | mode | use |
  |---|---|
  | box | metric (1 UV = 1 m; textures tile) |
  | fit | 0..1 over the slot, upright: `screen`, `art`, `face` take an image whole |
  | cyl | 0..1 around Z, u=0.5 faces front: `label`, mug `body` |
  | sphere | spherical |
  | top | 0..1 from above: plane, plate |

- **Normals:** auto-smoothed below each part's angle (35–50°). Sharper edges stay flat-shaded.
- **Solids** are one closed 2-manifold. Pieces are joined with Sculta CSG union, and separate bodies (a lid
  beside its box, a lamp bulb) are their own closed shells. Tests check this with Sculta's `MeshInvariants`
  and `has_overlapping_components`. `plane` is the only open sheet.
- **Deterministic:** the same params give the same GLB bytes.
- **Content-addressed GLBs:** `<project>/assets/parts/<part>-<hash>.glb`, where
  `hash = FNV-1a64(GEN_VERSION + "\n" + key)` and `key = part?k=v&…` (every param, sorted, canonical numbers).
  - Equal params reuse the file and skip building.
  - Bump `GEN_VERSION` whenever any part's geometry changes.

## Feathers
`feather` is one feather: along +X from its quill (the origin), leading edge +Y, upper side +Z. `wing_fan` is an open
wing: `n` long feathers fan out from the wrist (the origin), `rows` of shorter ones lie on their quills.
```
kiln parts add scene.kiln feather kind=flight look=falcon l=0.24 w=0.046 seed=2
kiln parts add scene.kiln feather kind=covert look=cream l=0.09 w=0.036 detail=mid
kiln parts add scene.kiln wing_fan n=10 l=0.28 spread=105 look=slate ragged=0.7
```
- `kind`: `flight` (long, narrow leading side), `covert` (short, round), `down` (fluffy). `look`: falcon, slate, cream,
  white, black, brown. `seed` changes width, balance, bend, bars and splits: scatter three or more.
- `detail`, triangles per feather, all with one outline and the same colours, so they can be swapped by distance:
  `near` 2,100 (single barbs), `mid` 450 (bundles), `far` 220 (a smooth leaf).
- Colours are vertex colours on two slots, `vane` and `shaft` (`vcol=true`; the material's `base` multiplies them).
  UVs: u from quill to tip, v across, 0.5 at the shaft, for a picture or a material of your own.
- `shade` bakes a shadow where other feathers cover it; the strips and feathers overlap with real gaps, so sun and sky
  add their own.

## Plants and stones
```
kiln parts add scene.kiln tree kind=oak h=9 seed=1                 # kind oak, birch or fir
kiln parts add scene.kiln tree kind=birch h=11 autumn=0.8 leaves=0.7
kiln parts add scene.kiln bush h=1.2 w=1.6 seed=2
kiln parts add scene.kiln tuft h=0.35 w=0.3 blades=60 dry=0.3      # a tuft of grass
kiln parts add scene.kiln stone size=0.9 sharp=0.8 flat=0.5        # sharp 0 = river-worn, 1 = broken
```
- They stand on the origin, Z up. Make 3 to 7 seeds of each, `hide=true` on them, and spread them with
  `geo X place ... inst=OakA:3,OakB,Fir` (see GEO.md): random turn, size and colour per copy.
- Leaves have their real size at any height of the tree: oak 11 cm, birch 6 cm, needles 1.7 cm. Light shines through them.
- `detail` goes by how wide a leaf is in the picture, not by metres (10 m is far at 640 pixels and near at 1080p with a long lens):

  | detail | a leaf is | leaves are | against cards, whole tree in 1920x1080 |
  |---|---|---|---|
  | `near` | over 22 pixels wide | drawn twigs on bent cards, cut out | 1 |
  | `mid` | 2 to 22 pixels | shapes of four triangles, real size | fast 1.2 to 1.4 times, pt 1.4 to 1.6 times as fast; a wood of 150 trees about 1.9 times |
  | `far` | under 2 pixels | one shape of two triangles for six leaves | a tenth of the triangles of `mid` |

  A wood of 150 trees from two, 1920x1080, 16 samples, camera 3 m from the nearest (Mac mini M6, best of two, other work beside it):

  | detail | fast, s a frame | pt, s a frame | first picture, fast | memory |
  |---|---|---|---|---|
  | `near` | 1.70 | 3.5 | 2.0 s | 0.95 GB |
  | `mid` | 0.69 | 1.3 | 2.6 s | 3.4 to 3.6 GB |
  | `far` | 0.72 | 1.0 | 1.1 s | 0.96 to 0.99 GB |

  `detail=auto` (tree, bush) picks it once for the whole shot, from the nearest point of the camera's path, so nothing changes while the
  film runs: `kiln parts add s.kiln tree kind=oak detail=auto --at 3,8,0`. For many copies say how near the camera comes:
  `detail=auto seen=12`. The scene keeps the word that came out; write `near`, `mid` or `far` to pin it. Moved the camera? Add again.
  The steps look alike where they change: covered sky and light of the crown differ by less than 2 % (pt, mean of six sides).
  A spruce has cards at every step, its needles are too many for shapes.
- Leaves know how much sky they see. `kiln parts add` works it out when it makes a tree, spruce or bush (branches and leaves in the way,
  the ground below), and the fast mode takes that much light of the sky off a leaf deep in a crown. Nothing to set; the sun and lamps
  are not touched, and `pt` measures it itself. A tree added before kiln-parts 7 is bright inside in fast: add it again.
- On cards `kiln parts add` writes the pictures once per project (`assets/parts/oak_leaf-*.png`) and makes the material `oak_leaf`,
  `birch_leaf` (bushes too) or `fir_needles`. The picture has no hue of its own, the shape gives it, so `autumn=` works with the same one.
  With `mat.leaf=Mine` a plain material gets the picture in a copy (`Mine_oak_leaf`); one that has a picture is used as it is and
  has to cut out leaves itself.
- `leaves=0` is bare wood; `autumn=` 0 green to 1 red. Triangles of a 13 m tree: about 80k at `near`, 600k to 1 million at `mid`, 55k to 90k at `far`; higher ones have more leaves.
  Copies cost no memory, different trees do: a scene needs about 0.35 GB more while it loads for each million triangles, and the card its own copy (on a Mac both come out of one memory). So take one or
  two different trees at `mid` and place many copies (`inst=OakA,BirchA`), and more kinds at `near` or `far`.
- Needles and summer leaves have measured colours; half of the light goes through them, and the gloss comes on top. Red, green
  and blue in %: Norway spruce 7, 11, 1; oak (bushes too) 8, 14, 0.4; birch 14, 21, 2. Read from figures, only the numbers are used:
  A. Hovi and others, *Evaluating the performance of a double integrating sphere in measurement of reflectance, transmittance,
  and albedo of coniferous needles*, Silva Fennica 54(2) 10270, 2020, <https://doi.org/10.14214/sf.10270>, fig. 6;
  A. Hovi, P. Raitio, M. Rautiainen, *A spectral analysis of 25 boreal tree species*, Silva Fennica 51(4) 7753, 2017,
  <https://doi.org/10.14214/sf.7753>, fig. 1 (both CC BY-SA 4.0). Yellow and red of autumn are by eye.
- The bark is a picture: colour and slopes from one height, by kind (oak: long deep furrows; birch: white with dark pores that
  lie across; fir: scales). `kiln parts add` writes it once per project (`assets/parts/bark-*.png`) and makes the material
  `oak_bark`, `birch_bark` or `fir_bark`. One picture covers 1.5 m of trunk, always whole ones go round thick wood, so there is
  no seam, and it is finer on thin wood. The mean colour is measured, in % of red, green, blue: oak 20, 18, 12
  (*Quercus crispula*, H. Noda and others, *Reflectance and transmittance spectra of leaves and shoots of 22 vascular plant
  species and reflectance spectra of trunks and branches of 12 tree species in Japan*, Ecological Research 29:111, 2014,
  <https://doi.org/10.1007/s11284-013-1096-z>, fig. 4); birch 42, 35, 23 with its dark foot, and spruce 18, 12, 7 (A. Juola,
  A. Hovi, M. Rautiainen, Silva Fennica 54(4) 10331, 2020, <https://doi.org/10.14214/sf.10331>, fig. 3, CC BY-SA 4.0).
  Only the numbers are used.
- Your own bark photo: `mat Mine tex=<photo> size=1` in `edit`, then `add part=tree mat.bark=Mine` (or `mat oak_bark tex=...` for all oaks). The grain runs
  up the trunk and along every limb by itself, and the repeat is rounded so that the photo closes round the trunk.
- A tree stands on roots that go into the ground, with two or three dead twigs low on its trunk.
- Trees, bushes and tufts know what hangs on what, for wind. The part file has two extra vertex attributes: `_PIVOT`
  (three floats: where this branch, twig, leaf or blade is held, in the mesh's own axes) and `_SWAY` (four bytes: level 0
  trunk, 1 limb, stem or blade, 2 twig, 3 leaves; the piece's own random number; the number of the limb that carries it;
  the way along the wood from the trunk, 255 = the farthest tip). To bend without tearing: move every vertex by
  something that depends only on its height, then by its limb's number and way, then turn the piece about its pivot by its own number.
  Both sides of a joint have the same way, and a leaf has one way all over. The numbers are the same at every `detail`.
  Kiln keeps them in `PrimData::pivot` and `sway` and in exported files; nothing moves by them yet.

### Forest floor and trunks
```
kiln parts add scene.kiln trunk kind=oak h=9 r=0.25 moss=0.4 stubs=8      # kind oak, birch or fir; flare=0 is a log
kiln parts add scene.kiln litter cover=Ground density=6 autumn=0.5           # fallen leaves over any object, one line
kiln parts add scene.kiln litter cover=Ground near=Wood:1.2 density=14       # thicker round the copies of the line `geo Wood place`
kiln parts add scene.kiln moss cover=Rock density=8
kiln parts add scene.kiln tuft cover=Ground h=0.17 blades=34 dry=0.2 fade=5,20
```
- `cover=<object>` works for every part (also `add part=litter cover=Ground` in `edit`): it makes three seeds, hidden, and one
  `geo <name> place` line that spreads them. Keys the part does not have go to that line (GEO.md); the rest follows the
  part: litter and moss lie flat and in patches, tufts differ in height and lean, trees keep apart. Edit the lines after.
- `trunk`: the foot spreads into roots that run on into the ground, bark furrows are real shape (`rough=` depth), `bend=`,
  `taper=`, `stubs=` broken branches, `moss=` from the foot up. A 9 m trunk has 140k triangles, `mid` 6k, `far` 200.
- `litter`: `leaves= twigs= crumbs= size= curl=`; `kind=fir` is needles. The leaves are as long as on the tree.
- `trunk` has the bark picture and colour of the `tree` of its kind, so the two match side by side; the cut wood is by eye.
- Moss and fallen leaves have measured colours, in % of red, green, blue. Moss 6, 7, 1 fresh and 11, 12, 4 dry
  (*Sphagnum girgensohnii*, S.-S. Salko and others, Ecology and Evolution 13(6) e10197, 2023, <https://doi.org/10.1002/ece3.10197>,
  fig. 4, CC BY 4.0). Fallen leaves: oak 23, 14, 8, birch 32, 17, 7, pine needles 40, 24, 15 (S. Kothari and others, *Spectral and
  trait data for rapid estimates of leaf litter chemistry using reflectance spectroscopy*, <https://doi.org/10.5061/dryad.hdr7sqvrk>,
  CC0); three in ten are darkened as last year's, by eye.
- `fern`: `h= fronds= wide= bend= autumn=`; every leaflet is a shape, some side parts are missing, broken or brown.
- Moss `tips=0.008` has upright leafy shoots of that height, for a look from near; 0 is the plain cushion.
- Bark, leaves and moss come with `specular=0.2`. Give the earth under them `specular=0.1` too: with the default 1 the
  shine of a low sun turns any dark ground grey.

## Eyes
`eye` looks along -Y; the origin is the middle of the ball.
```
kiln parts add scene.kiln eye look=blue wide=0.35                  # a person, r=0.012 m
kiln parts add scene.kiln eye look=black iris=0.8 r=0.009 open=1.1   # a falcon
kiln parts add scene.kiln eye look=green pupil=slit iris=0.8 lids=false
```
- Slots: `white` (with the iris on its glossy bulge), `lid`, `wet` (the line of water on the lower lid). `cornea=true`
  sinks the iris behind a clear shell and adds the slots `iris` and `cornea`: right for a close-up from the side, but
  the iris gets less light and `fast` does not show it. `wide` is the pupil; `open` 0 closes the lids.

## Using parts (CLI)
```
kiln-parts list                                    # whole catalog, one line each (398 o200k tokens)
kiln-parts describe table                          # JSON: params schema, slots, conventions
kiln-parts make mug r=0.05 -o mug.glb --check      # one GLB + Sculta invariants
kiln-parts add scene.kiln table w=1.4 --name Desk --at 0,0,0 --rot 0,0,90 --mat top=oak
kiln-parts bench --reps 10                         # per-part median gen+write ms vs the 2 / 20 ms bars
```
`add` parses the `.kiln` file (or starts an empty scene if it does not exist) and makes or reuses the GLB next to
it. It then applies **one kiln-ir `Tx`** (one new rev, one `ChangeSet`), writes the canonical text back and
prints one line: `added Desk rev=3 mesh=part_table_1a2b3c4d glb=assets/parts/table-….glb mats=top:oak,legs:table_legs`.

The `Tx` does three things:
- **Materials:** a slot without `--mat` gets a default IR material `<part>_<slot>` (reused if the scene already
  has it).
- **Mesh:** `mesh part_<part>_<hash8> from "assets/parts/<file>.glb#mesh:@0" mat=<one per slot>
  x={"part":"<key>","slots":[…]}`. An identical mesh (same GLB and materials) is shared, not duplicated.
- **Object:** `obj <name> mesh=… pos=… rot=… src="<file>.glb#node:@0"`.

Errors are structured (`code: message` plus `hint:`, exit 2): `unknown_part`, `unknown_param`, `bad_value`,
`out_of_range`, `unknown_slot`, `unknown_material`, `name_taken`, `geometry`, `scene_parse`, `io`.

From Rust, the same calls are `kiln_parts::add_part(&mut scene, project_dir, "table", &kv, &AddOpts{..})`,
`make(name, &kv)` → `Made { mesh, slots, .. }`, `ensure_glb(project, def, &params)` and `list_text()`.

## Writing a new part
1. **Params.** In `crates/kiln-parts/src/catalog.rs`, add a param list with `len`/`deg`/`num`/`int`/`flag`/
   `text`/`choice`. Each param has a default, a range and a one-line doc. Keep the keys short, since
   `list` shows them.
2. **Slots.** Add a slot list: `Slot::new("body", [r,g,b] /*display sRGB*/, roughness)`, with `.metal(m)`,
   `.glass()`, `.emit(strength)` and `.uv(Uv::Fit|Cyl|…)` as needed.
3. **Build function.** Write `fn mypart(p: &Params, b: &mut B) -> R`:
   - Build pieces with the `build.rs` helpers (`cuboid`, `cyl`, `cone`, `revolve`, `tube`, `rbox`, `diff`,
     `place`, `mv`, `rot`) or any `sculta_core::primitives` call.
   - Make the pieces overlap by 1–2 mm, not just touch. Avoid coplanar flush faces: inset one piece by 2 mm.
   - `b.add(slot, piece)` unions the piece into the solid. `b.add_sep(slot, piece)` adds a separate, non-touching
     closed shell.
   - Build around the origin with the bottom at z=0 and the front at -Y. `finish` lifts the part to z=0 anyway.
4. **Register.** Add a `part!("mypart", P, "short what", P_MY, S_MY, smooth_deg, solid, mypart)` row to
   `CATALOG`, plus aliases if any.
5. **Test.** Add a bbox case to `tests/parts.rs`. `every_part_is_watertight_and_manifold`,
   `deterministic_bytes_and_hashes` and `glbs_import_through_kiln_io` cover the new part automatically. Check
   `kiln-parts bench` (≤ 20 ms) and that `list` stays ≤ 400 o200k tokens (the `list_text` doc test caps it at
   1330 chars).
6. **Look at it.** Run `kiln-parts-sheet sheet --out sheet.png` (`--features render`, GPU).

## Rigs
Four metarigs are built in, three of them from BoneDry's generators (MIT OR Apache-2.0, `crates/kiln-parts/src/rigs.rs`):
`biped_rig` (`tail=on|off`, `full=on|off`: with neck, hands and toes), `quadruped_rig`, `arm_rig`, and Kiln's own `bird_rig`. They have no mesh: `add` makes an empty
`<Rig>` (extras `x={"rig":…}`) with a child empty per landmark, plus control empties (`arm_rig`:
`<Rig>.target` for its IK). `describe biped_rig` lists landmarks and bones.
```
kiln-parts add scene.kiln biped_rig --name Hero --at 0,0,0     # 19 landmark empties Hero.hips, Hero.knee_L, ...
# move landmarks onto the mesh (any object edit: obj Hero.knee_L pos=...)
kiln-parts rig scene.kiln Hero                                 # bone lines (kiln-rig) from the landmarks
kiln-parts rig scene.kiln Hero --bind Body --weights w.json    # + Blender-equal automatic weights
```
From Rust: `rigs::scene_rig`, `rigs::fit`, `rigs::rig_lines`, `rigs::scene_mesh` (welds the GLB's
split vertices) and `rigs::bind`. Blender parity is in [RIG.md](RIG.md#metarigs).

## MCP placement
`edit` takes `add part=<name> ... at=x,y,z`; `on=Obj` drops the part onto Obj instead: x,y from `at=` (Obj's
bbox centre without it), z = the first surface of Obj straight below at's z, or Obj's top when `at=` has no z
(`add part=books w=0.6 on=Bookshelf at=1.85,2.44,1.0` stands on the board below 1.0 m). `inspect what=parts
sel=sofa,books` describes several parts in one call.

## Later: MCP and the `part:` mesh source
- **MCP.** `add_part` is already one transaction on a `Scene`, so MCP exposure is a thin wrapper. `edit add
  part=table w=1.4 at=0,0,0 mat.top=oak` would call it with the project dir and return `Added::summary`.
  `list_text()` is the catalog tool text.
- **`part:` scheme.** The proposed `MeshSrc::Part("table?w=1.4&…")` would make the key itself the mesh source,
  with GLBs as a cache that any loader rebuilds on demand. Today the key rides in mesh `extras`.

## Your own library
A folder of things you want to use again: `$KILN_LIB` (several folders with `:` between them, `;` on Windows; things are
saved to the first), else `~/.kiln/library`. Put `.kiln` files and models (glb, gltf, obj, stl, ply, fbx) in it, in folders
if you like, or save them from a scene:
```
save lib=furniture/chair obj=Chair about="oak chair, four legs"
add lib=chair at=1,0 rot=0,0,90
add lib=chair on=Terrace name=Second
```
- `save` keeps the objects with all that hangs on them: children, materials, bones, clips, `geo` partners and every file they
  use. `replace=1` overwrites an earlier one.
- `inspect what=assets sel="oak chair"` finds things by name and description, before it asks Poly Haven; `sel=lib` lists the
  whole library.
- `add` puts the bottom centre at the spot, under one new parent, and copies the files to `assets/lib/` in the project. The
  project never depends on the library. Cameras, suns and cuts of a saved scene stay behind. `rm Second` takes its objects out.
- The first comment lines of a `.kiln` file are its description.

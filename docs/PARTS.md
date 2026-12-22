# Kiln standard parts (`crates/kiln-parts`)

Agents build scenes from a catalog of 37 parts: 9 primitives (plane, cube, sphere, ico, cylinder, cone, torus,
capsule, text3d) and 28 parametric parts (table, chair, shelf, box_lid, bottle, drinking_glass, mug, plate,
desk_lamp, picture_frame, stairs, door, window_frame, gear, pipe_elbow, column, podium, phone, laptop, sign, and
for rooms sofa, armchair, potted_plant, floor_lamp, table_lamp, books, curtain, tv). The room parts are open
shells that overlap (cushions on a base, leaves on stems), so they are not watertight solids.
They need no Blender and no hand-written geometry. Geometry comes from the vendored Sculta kernel
(`vendor/sculta`, see its `KILN_PATCHES.md`).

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
Three metarigs come from BoneDry's generators (MIT OR Apache-2.0, `crates/kiln-parts/src/rigs.rs`):
`biped_rig` (`tail=on|off`), `quadruped_rig`, `arm_rig`. They have no mesh: `add` makes an empty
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

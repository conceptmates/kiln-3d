# Rigging (kiln-rig)

`kiln-rig` evaluates Blender-style armatures on the CPU, deterministically: rest bones, pose
channels, constraints, Blender's standard IK, relative shape keys and Armature-modifier skinning,
plus Blender's automatic weights (bone heat) and glTF skins to editable bones. The math is ported
from Blender's source (`armature.cc`, `armature_utils.cc`, `constraint.cc`, `armature_deform.cc`,
`key.cc`, `intern/iksolver`, `meshlaplacian.cc`, `mesh_tessellate.cc`, `polyfill_2d.cc`); those
files keep their GPL-2.0-or-later notice. The skin layout follows Blender's bundled glTF importer
(Apache-2.0).
No dependencies (serde_json for tests only, MIT OR Apache-2.0).

A person with bones, skin and clothes is one line: `add part=person` ([PEOPLE.md](PEOPLE.md)).

## What scenes use (survey, 2026-12-21)

Blender 5.3 headless over 49 .blend files (baseline, agent-test starts and runs, 10 third-party
scenes: third-party models used for testing, not included in this repository) plus the K8 `.kiln` finals; the shorts are 2D card rigs with no armature.

1. Object Track To on cameras and lights: 14 files, 28 uses.
2. FK skinning: character_anim's `Rig` (18 bones, 12 connected, Euler XYZ, full inherit scale,
   linear keys on every frame for hips location and rotations), Body skinned with up to 5
   influences, Head bone-parented with 3 shape keys; 8 files, plus the K8 character finals as glTF skins.
3. Third-party character_swat: 66 bones, quaternions, 35 skinned meshes, 233-frame action.
4. Shape keys without an armature (mech_buster_drone).

None used: IK, Copy Rotation, Damped Track, Child Of, Stretch To, drivers, B-bones, preserve
volume, envelopes, non-full inherit scale, hinge. kiln-rig still covers IK, Damped Track and every
inherit mode because agents will ask for them.

## Lines

In a `.kiln` scene these are kiln-lang statements on an armature object (an empty), named
`<Arm>.<bone>` (the longest dotted prefix naming an object is the armature, so `Rig.upper_arm.L`
works). kiln-lang checks them with kiln-rig's parser and prints them back canonically;
`kiln_rig::parse(text)` still reads bare rig text (no prefix).

```text
obj Rig                                          # the armature
bone Rig.<name> head=x,y,z tail=x,y,z [roll=deg] [parent=<bone>] [connect]
     [inherit_rotation=off] [inherit_scale=full|fix_shear|aligned|average|none|none_legacy]
     [local_location=off] [deform=off] [stiffness=x,y,z]
pose Rig.<bone> [frame=N [interp=linear|step]] [loc=x,y,z] [rot=x,y,z order=XYZ | quat=w,x,y,z |
     axis_angle=x,y,z,deg] [scale=x,y,z|s]       # no frame: rest-time pose; frame=: a bone key
ik Rig.<bone> target=<name> [head_tail=f] [pole=<name>] [pole_angle=deg] [chain=n] [tail=on|off]
   [iterations=n] [position=on|off] [weight=f] [rotation=on] [orient_weight=f] [influence=f]
con Rig.<bone> track_to|damped_track target=<name> [head_tail=f] [track=x|y|z|-x|-y|-z] [up=x|y|z]
    [target_z=on] [influence=f]
con <Obj> track_to|damped_track target=<obj or Arm.bone> ...   # object constraint
obj Body mesh=<skinned mesh> armature=Rig parent=Rig     # Armature modifier (joints bind by name)
obj Hat mesh=hat parent=Rig bone=<bone> pos=...          # bone parenting, relative to the tail
```

- `head` / `tail` / `roll` are armature space, as in Blender's edit mode. Angles are degrees.
- A target or pole names a bone of the rig, otherwise a scene object.
- Bone keys interpolate per component like Blender's F-curves (linear, or held after a `step`
  key; constant before the first and after the last).
- Defaults follow Blender: quaternion pose channels, IK chain 0 (to the root), use_tail on, 500
  iterations, Track To `track=y up=z`, Damped Track `track=y`.
- A `skin` line without a file (`skin Sk root=Rig joints=a,b`) takes its joints as their lines
  place them, without keys, for the rest pose. So the mesh stands where its own file puts it: the
  `pos=` of its object does nothing, and that of the root says where in the mesh the joints turn.
  Keys move the figure, by as much as they take the root from its `pos=`.
- Errors: `E_RIG_PARSE`, `E_RIG_REF` (unknown bone / target), `E_RIG_BONE` (zero length,
  duplicate), `E_RIG_IK` (shared chains), `E_RIG_CYCLE` (a constraint targets its own subtree).

Over MCP (kiln-mcp): `edit` takes `key Rig.<bone> frame=N rot=.. pos=.. scale=..` as a bone key
(merged into the key at that frame) and `rm bone|pose|ik|con ...`; `inspect what=joints` lists
each bone's world head / tail at the asked frames and runs the rig checks (limb through the body,
foot sliding, Euler keys flipping across ±180), each `!` line with a `fix:` edit; `what=keys`
lists the bone keys. Native renders (fast / pt) and the oracles pose the rig with kiln-rig and
render the skinned meshes deformed; Blender mode builds a real armature (bones, channels,
constraints, keys, Armature modifier with vertex groups, bone parenting).

Example, a two-bone arm with a pole (bare kiln-rig text; in a scene, prefix the bones `Rig.`):

```text
bone upper head=0,0,1 tail=0.1,0,1.5
bone lower parent=upper connect head=0.1,0,1.5 tail=0,0.1,2
ik lower target=hand_goal chain=2 pole=elbow_pole pole_angle=-90
pose upper rot=0,0,20
```

## API

- `parse(text) -> RigDoc`, `RigDoc::build(objects) -> (Rig, Vec<Channel>)`.
- `Rig::evaluate(chans, armature_world, object_worlds) -> Pose`: armature-space `pose_mat`,
  `head`, `tail` and `deform` (`pose_mat · rest⁻¹`) per bone; `Pose::bone_parent_matrix` for
  bone-parented objects.
- `blend_shape_keys(keys, values)`, `armature_deform(co, weights, pose, mesh_to_armature)`.
- `anim::Curve` / `eval_channels`: constant and linear keys for channels and shape-key values.
- `rig::solve_constraints(owner_world, stack)`: object-level Track To / Damped Track (cameras, lights).
- `heat::auto_weights(armature, armature_world, verts_world, tris) -> Weights`: Blender's "With
  Automatic Weights"; `heat::triangulate(verts, polys)` splits faces exactly like Blender (quad flip
  test, polyfill ear clipping for n-gons); `heat::bone_heat` works on bare segments.
- `skin::skin_to_bones(joints, armature_bound) -> Vec<BoneDef>` and `skin::bone_lines(bones)`: a
  glTF skin (joints plus the nodes between them and the armature node, node-local matrices and
  inverse bind matrices through `skin::from_gltf`) to bones placed exactly like Blender's glTF
  importer (default "Blender" bone heuristic, bind pose guessed from the inverse bind matrices).

## Automatic weights and skins

Same steps as Blender: each deform bone is a heat source along its segment; a vertex is attached
to the nearest bones (distance divided by `0.5·(cos+1.001)` against its normal) that it can see
(watertight ray test against back-facing triangles, BVH); the heat equilibrium
`(Δ + H) w = H p` over the cotangent Laplacian (Voronoi areas, weights divided by the edge's face
count) spreads them; weights below 0.025 are dropped and 0.025–0.05 ramped. The sparse system is
solved with Jacobi-preconditioned CG in f64 (Blender: Eigen least squares). A part hidden inside
another (no vertex sees a bone) gets zero weights; Blender gives zero too, or fails the whole
bind ("failed to find solution") when its LU pivots come out exactly zero.

| Case (`parity/bauto.py`, `examples/heat_parity.rs`) | Verts / bones | Weight error max | Blender / kiln ms |
|---|---|---|---|
| character_anim Body (boxes, 8-gon caps) | 544 / 18 | 1.8e-7 | 4.8 / 5.0 |
| character_swat Object_9 (third-party, organic) | 2,685 / 66 | 4.4e-5 | 60 / 54–79 |
| BoneDry biped proxy, fitted `biped_rig` (kiln-parts) | 1,650 / 14 | 2.6e-6 | 19.8 / 17.5 |

Four other character_swat meshes make Blender fail ("failed to find solution"); kiln binds them
with the hidden parts at zero. Posed EEVEE render with kiln's weights against Blender's own
(`parity/weights_ssim.sh`, character_anim frame 30): **SSIM 1.00000, 0 pixels above 1/255**;
control with rigid (argmax) weights 0.99871, 1,242 pixels.

glTF skins (`parity/bskin.py`, `examples/skin_parity.rs`, Blender's importer with default
options): character_anim exported by Blender, 18 bones, head / tail max 4.2e-7, roll 2.6e-5°;
Third-party character_swat (66 bones in centimetres under a scaled armature node, no `skeleton`),
head / tail max 6.3e-5 (1e-7 relative), roll 1e-3°, parents equal. `tests/auto_parity.rs`
replays these without Blender.

## Blender parity

Blender 5.3.1 exports (`parity/bexport.py`, headless, read-only) against kiln
(`examples/rig_parity.rs`), every frame. Rigs rebuilt from `.kiln` lines, channels from the
action's curves evaluated natively. Errors are world-space distances (scene units).

| Case | Bones / verts | Frames | Bone head / tail max | Deformed verts max |
|---|---|---|---|---|
| character_anim `Rig` (FK, Euler, location keys) | 18 / Body 796 | 60 | 2.2e-7 | Body 3.6e-7 |
| character_anim `Head` (bone-parented, 3 shape keys) | – / 292 | 60 | – | 2.7e-7 |
| Third-party character_swat (glTF, quaternion, 35 meshes) | 66 / 46,411 | 9 | 5.4e-7 | 8.3e-7 |
| synthetic IK (pole; bone target, no tail, rotation goal, influence 0.6, stiffness) + skinned cylinder | 9 / 1,584 | 24 | 1.2e-6 | 2.2e-6 |
| synthetic Track To / Damped Track (bone and object targets, head_tail, influence) | 5 | 24 | 3.6e-7 | – |
| object Track To camera, Damped Track + Track To lamp | – | 24 | matrix 3.6e-7 | – |
| synthetic inherit modes (all 6 scales, hinge, local location off, 8 rotation modes, −Y bones) | 23 | 24 | 9.9e-7 | – |

Render check (`parity/render_ssim.sh`, EEVEE on the GPU, 960×540, character_anim frame 30):
Blender's own deformation vs the same scene with kiln-deformed Body and Head vertices injected
(modifiers and shape keys removed): **SSIM 1.00000**, max pixel difference 0.012, 2 pixels above
1/255. Blender against itself: SSIM 1.00000, 0 pixels. Control (kiln vertices from frame 22):
SSIM 0.913, so the check sees pose errors.

`tests/blender_parity.rs` replays a 46 KB fixture of these rigs without Blender (limit 2e-5).

## Timings

Release build, one thread, Linux x86_64 laptop, 200 repetitions:

| Case | Pose eval (curves + pose + constraints + IK) | Skinning + shape keys |
|---|---|---|
| character_anim (18 bones, 1,088 verts) | 0.012 ms/frame | 0.014 ms/frame |
| character_swat (66 bones, 46,411 verts) | 0.054 ms/frame | 0.66 ms/frame |
| synthetic IK (2 chains, 500 iterations max) | 0.087 ms/frame | 0.026 ms/frame |

For scale: Blender's whole `frame_set` on the same files takes 0.095 ms (character_anim) and
1.4 ms (character_swat) per frame, multi-threaded.

## Metarigs

kiln-parts ships BoneDry's generators (MIT OR Apache-2.0) as rig parts: `biped_rig` (pelvis,
spine, chest, head, legs with feet, arms; `tail=on` adds BoneDry's tail, `full=on` a neck,
hands and toes), `quadruped_rig` (spine,
neck, head, tail, four two-bone legs) and `arm_rig` (BoneDry's 3-joint SDLS robot arm, with
`ik wrist target=<Rig>.target chain=3`). `bird_rig` is Kiln's own: body, neck, head, tail, wings of three bones,
legs with feet. `add part=biped_rig` adds an empty `<Rig>` with one child
empty per named landmark (`<Rig>.hips`, `<Rig>.knee_L`, `<Rig>.wrist_R`, …). The agent moves the
landmarks onto its mesh; `kiln-parts rig <scene> <Rig>` fits the bones (head / tail on landmarks,
roll kept to the template's axis) and prints `bone` / `ik` lines; `--bind <Mesh> --weights w.json`
runs the automatic weights; posing is `pose` lines / `Rig::evaluate` + `armature_deform`. See
[PARTS.md](PARTS.md#rigs).

Over MCP the same flow is four edits, no Blender (`inspect what=parts sel=biped_rig` lists the
landmarks and the flow; kiln-mcp `rigbind`, test `tests/rig.rs` `agent_rig_flow`):

```text
add part=biped_rig name=Rig                     # landmark empties Rig.hips, Rig.knee_L, ...
obj Rig.knee_L pos=0.11,-0.04,0.48              # move landmarks onto the mesh; knees stay a little to the front, or `ik` cannot bend them
fit Rig                                          # landmarks -> bone / ik lines (the empties go)
bind Body ArmL rig=Rig                           # automatic weights -> armature=Rig
key Rig.upper_arm_L frame=30 rot=0,0,-80         # bone keys; renders deform the meshes
```

`bind` writes the weighted mesh to `assets/rigs/<obj>-<hash>.glb` (JOINTS_0 / WEIGHTS_0, the 4
strongest bones per vertex as glTF allows, renormalised; Blender keeps every group) and the joint
names to the mesh's `kiln_joints` extra; the object's old mesh stays for other users.
Mesh and bones are compared where they stand in the world, so put the mesh on its rig (`parent=Rig`) first.

Parity (`kiln-parts/examples/metarig_parity.rs` + `parity/metarig_ssim.sh`): BoneDry's biped proxy
mesh ×1.2 as the agent's `Body`, every landmark moved ×1.2, fitted, bound and posed on 7 bones.
Against Blender doing "With Automatic Weights" on the same bones and mesh: weight error max 2.6e-6
(0 vertices above 0.01), posed vertices max 3.7e-7, posed EEVEE render **SSIM 1.00000** (0 pixels
above 1/255; Blender against itself 1.00000; rigid-weights control 0.99788, 11,809 pixels).

## Gaps

- IK: lock / limit / stretch on bones, tree IK (chains sharing bones), iTaSC, auto IK. Other
  constraints (Copy Rotation, Child Of, Stretch To, …), drivers, B-bones, envelopes, preserve
  volume (dual quaternions), shape-key vertex groups, Bézier keys. None appear in the surveyed scenes.
- `skin_to_bones` is not wired to imported `skin` lines (an `armature=` mesh reads the glb's own
  skin) and bound weights are not written back as a skin. Shape keys on an `armature=` mesh are
  dropped in Blender mode (kept natively). Native renders of keyed rigs reload the shot each frame.
- Automatic weights: B-bone segments (one segment per bone), subdivision-surface limit positions,
  X-mirror, weight-paint selection masks. Envelope weights are not ported.
- Skins: the importer's "Temperance" / "Fortune" heuristics, armature-object scale, bones the
  importer adds for non-joint nodes outside the joints' common ancestor.
- Metarigs: BoneDry's biped has no clavicles (neck, hands and toes are Kiln's, with `full=on`); no IK controls on biped and
  quadruped legs yet; no mirror-move of landmarks.

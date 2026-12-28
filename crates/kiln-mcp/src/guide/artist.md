# What a 3D artist sets and to what, per help topic

`## <help topic or a new word>`, then up to 5 lines `- ..`, 90 tokens in all. The help shows them under the topic; a new word
is one of its own. Text before the first `##` is not shown. `tests/guide.rs` runs every line.

## light
- Main light 45° to the side, 40° up; beside the lens: flat.
- power = 10 x distance² (area), 40 x (point, spot), sun 3.
- size / distance: 0.1 hard, 0.6 soft.
- Fill 1/4 of Key; rim equal, dark thing more.
- temp 2700 bulb, 6500 white.

## world
- Inside 0.02-0.05, a blue 0.2-0.3 by day with a sun, grey 0.6-1 overcast. More makes all flat.
- With a sky or a sun your own Key stays on: rm Key, or make it the fill.
- hdri: rot=0,0,120 turns its sun to the side or behind. Never a second sun.

## fog
- fog = 0.2 / distance to the background: haze; 0.5 / distance: thick. Beams 0.1-0.3.
- By day set fog_min= fog_max=. Without a box the sun goes dark.
- Beam: lamp behind the subject, shining to the camera, cone=18, 4 x the power. From the front it does not show.

## bloom
- strength 0.1-0.3, threshold 1: only lamps and glints glow. Under 0.7 white walls turn milky.
- Bloom lights nothing: put a lamp there too.

## effects
- vignette amount=0.2, grain amount=0.1, halation strength=0.25, lens dispersion=0.006: felt, not seen; defaults are twice that.
- Not on top of look=cinematic, which has them.
- Grain last: it ties photos, mist and drawings together.
- Too orange: comp wb color_balance mode=whitepoint in_temp=4000 out_temp=6500

## lineart
- outline 0.002-0.005 on a 1 m thing, dark brown and not black. Not on floors.

## render
- shutter 0.5 film (automatic), 0.25 crisp, 0 stutters.
- lamps first, then exposure ±0.7; films look=contrast.
- spp: leave out; hero still 256; fast 32, no bounces: weak fill.
- White dots (pt): x={"cycles":{"sample_clamp_indirect":3}}
- Slow? Coarser meshes, not cut ones.

## mat
- bevel (pt) = 0.8 % of the size, max 0.005: edges glint.
- translucency 0.5: leaf, shade, curtain glow.
- metal 0 or 1; if black, add a card.
- base 0.02-0.8, never 0 or 1.
- emit_strength 0.5-1 keeps its colour; more: white.

## mesh
- seg=64 rings=32 for a round hero, 128 close up. Corners in the outline look cheap.
- Sharp cubes look like CG: add part=cube bevel=0.003 bseg=3

## obj
- Real size: mug 0.095, seat 0.45, table 0.75, door 2.1 high.
- Turn things by 12 or 37°, not 0 or 90.
- Helper cards and glowing panels: camera=off shadow=off

## geo
- Nature: scale=0.7..1.3 rot_z=rand. Made things: scale=0.97..1.03.
- Hide the source object. Scatter ignores its own scale and turn.
- Dense only in the first 8 m.

## code
- Hand-placed: rand offset 1-6 mm, turn 0.3-3°, books 8°.
- Rocks: fbm of 1-2.5, 1 : 0.7 : 0.5 wide. A bent sphere shows.
- Swaying rows: sin(time*tau + i*2.4), or all dance in step.

## add
- on=Table puts it down in the middle; at=x,y elsewhere.
- One to three scans (polyhaven) in front, parts behind.
- mat table_lamp_shade translucency=0.5, also curtain_fabric, potted_plant_leaves: else they stay dead.

## tex
- Label 0.5 mm in front of the wall, rough 0.7. At 0 it flickers.
- Photo: a cube needs tex_repeat = size / tile, a part 1 / tile. Fractions are right.

## cam
- lens 24 room, 35-50 person, 85 face, product. Wide and close grows noses.
- Hero fills 25-50 %, wide shot 5-20 %.
- Rooms: rot=90,0,0 shift=0,0.1: straight walls.
- focus= takes the origin. For an eye: obj Eye pos=0,-0.1,1.6, focus=Eye

## move
- push by=0.25 in 3-5 s; under 0.15 nobody sees it. orbit 15-45° in 4-6 s.
- One move per shot, ease=smooth.
- handheld amount 0.2-0.4, close up 0.05.
- Two kinds of move on one camera add up.

## shot
- 2-5 s each. At a cut change the size and turn 30° or more.
- Start one frame after the last ends: a gap shows the first camera.
- Same side of the action.

## key
- Small 6-12 frames, normal 12-24, heavy 24-48.
- interp=cubic stops softly at every key. Linear starts like a machine.
- Read it: inspect sel=Box frames=1,6,12. Small, big, small steps look eased.

## track
- Flicker: power +-30 % every 4-6 frames, uneven.
- Focus pull: 0.6-1 s at fstop 2-2.8.

## pose
- Bones have no soft keys: write one pose per frame in code.
- Upper arm 20-30°, forearm half of it and 1-2 frames later.

## ik
- Walk: 24 frames for two steps, 1.3 m; a foot stands still 60 % of it.
- Bend the knee a little first (3 cm forward). A straight leg does not know the way.

## con
- track=-y for things that face the front. Without it you see the back of the head.
- Late, as in life: move Cam look of=Hero lag=0.3

## physics
- Real metres: 1 m falls in 11 frames at 24 fps. Too big floats.
- Slow motion x4: gravity 0,0,-0.613

## body
- bounce rubber 0.8, wood 0.4, book 0.1. The larger of two counts: keep the floor at 0.
- density wood 600, glass 2500, steel 7850.
- Moved by keys: animated. passive goes through.

## cloth
- detail 0.1 to try, 0.03-0.05 final.
- Start 2 cm above, turned 10-25°: uneven corners.
- The table under it needs body Table passive

## joint
- at= is a place in the world at the first frame.
- A pendulum swings in 1 s at 0.25 m, 2 s at 1 m, 4 s at 4 m.

## wind
- 1 m flag: 1 m/s hangs lazy, 3 flies, 6 and more straight. gust=0.4; 0 looks like a fan.
- Particles need drag=1 or more to feel it. Bodies do not.

## particles
- Dust: opacity 0.1-0.3, drag=4, burst on the frame of contact.
- fade=0.05,0.7 or it pops. warm = the fall time.
- Rain: vel=0.5,0,-8 size=0.004 draw=streak, in front of dark.

## force
- Leaves: turbulence strength=2 scale=1.1 speed=0.6 with gravity=0.2 drag=1.8

## fire
- Night: smoke Fire lamp=10, render exposure=1, moon and world dim.

## timeline
- fps 24 story, 30 product. A new scene is 2 s at 30.
- Hold 24 frames after the action ends.

## strip
- scene= is drawn as its scene renders (mode=). movie= or images=: finished shots.
- Title size 90-140 at 1080, 2 s or more, fade=12.
- Crossfade 12 frames: fade_in= on the upper strip only, or it dips.

## sound
- Music vol 0.6, under a voice 0.2.
- A hit on the frame of contact, never before.
- Last: seq loudness=-14 peak=-1

## time
- speed 0.5 graceful, 0.25 impact; ramp over 6 frames.
- Only scene= strips are smooth. A movie repeats frames.

## glass
- mat Glass transmission=1 rough=0 ior=1.5 (water 1.33). It shows only what is behind and beside it: give it a bright card and a dark edge.
- Colour: base= alone stays clear. Add x={"jolteon_shader":"trans_color=base"}
- Walls of a glass need thickness; one sheet bends nothing.

## interior
- add part=window name=Win at=0,2.9,1.2; then add lights=interior window=Win
- cam Cam lens=24 rot=90,0,0 pos=0,-3,1.2 | world 0.03, ceiling 2.5 m.
- fast has no bounced light: add a fill of 1/4.

## portrait
- cam Cam lens=85 fstop=2.8 | at eye height, eyes on the upper third.
- Key 45° to the side, 40° up, size half the distance; Rim behind.
- mat Skin subsurface=1

## product
- cam Cam lens=85 fstop=8 | thing at 25-50 % of the picture, seen from slightly above.
- One big lamp behind or to the side, size = distance; its mirror image draws the shape. bevel=0.002 (pt).

## window
- A room: sel=interior. Its light on a wall: light Key pattern=window aim=Hero (also blinds, leaves).
- mode=fast lights a room by itself, mirrors show it soft; off: world room_light=false
- The pane: part=window_frame lets the sun in (off: mat window_frame_glass shadow=full); your own: mat Pane transmission=1 rough=0 shadow=clear

## night
- world color=0.01,0.015,0.03; light Moon sun strength=0.1 temp=8000 rot=50,0,150 | from behind
- Warm lamps in the picture (temp 2700) carry it; what they do not reach keeps an edge light.
- Exposure stays: dark, but the subject reads.

## noise
- Uneven gloss and colour: mat Oak vary=1 | relief: a normal map
- Grain on the picture: comp Film grain amount=0.1
- White dots in pt: more spp; in a film where they are: `tune` that stretch. Sound: sel=sound.

## rim
- light Rim area size=0.4 | behind the subject, opposite Key, as strong as Key; 2 x for black things.
- It must not hit the lens or the floor in front.

## softbox
- light Key area size=1.5 soft=0.6 | at 1.5-2 m; spread=60 keeps it off the wall
- In gloss and glass its mirror image is the shape you see: long strips for bottles.

## reflection
- Metal and gloss show what stands round them: a sky, or a lit card with camera=off.
- world reflect=0.5 | a soft studio in the mirror only.
- rough 0.05-0.2 polished, 0.3-0.5 satin.

## scale
- 1 = 1 m. Mug 0.095, seat 0.45, table 0.75, door 2.1 high.
- Read it: inspect what=bbox. Wrong size: shadows, blur and falling all look like a toy.

## still
- render frames=1 spp=256 out=a.png
- 4:5 or 1:1 for a product, 16:9 for a place: render res=1080x1350

## wood
- A photo: mat Oak tex=polyhaven:oak_veneer_01 | more: inspect what=assets sel=wood.
- rough 0.4-0.6, varnish clearcoat=0.5, vary=1. Grain runs along the board.

## wet
- Wet: base half as bright, rough 0.05-0.15, clearcoat=1. Puddles are flat mirrors.
- A lamp or sky behind makes it shine.

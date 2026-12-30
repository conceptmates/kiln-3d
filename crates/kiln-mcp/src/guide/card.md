# Kiln for 3D artists
One line = one thing; naming it again changes only the keys given. Metres, Z up, front = -Y, degrees. aim= goes to its middle, focus= to its origin (a part's foot).
Without MCP: kiln edit a.kiln '<lines>'; kiln inspect a.kiln what=<..>; kiln render a.kiln --frames 1 -o a.png. In the file itself: first lines "kiln 1", "scene a"; no ";", add, import, key, aim=.

STEPS
1 Length, format, text, music as asked. Best quality: render mode=pt.
2 Look at 3 photos. Reference film: kiln ref real.mp4 (depth, camera). scene open=a.kiln. Grey shapes, real size, camera. 3 One main light. 4 Edge light, fill, surfaces. 5 Motion.
6 Each step: edit check=image, look; moving: 3 frames.

TEN SETTINGS THAT HELP
1 light Key area power=120 pos=-2,-2,2 aim=Hero | 45° aside, 30-50° up. power = 10 x distance² (area), 40 x (point, spot); sun strength=3
2 light Key size=1.5 | size / distance: 0.1 hard, 0.3 natural, 0.6 soft
3 light Rim area power=80 size=0.4 pos=1,2,2 aim=Hero | behind: bright edge
4 light Fill area power=20 size=2 temp=7500 pos=2,-2,1 aim=Hero | cool, a quarter of Key; Key temp=4000
5 cam Cam lens=85 aim=Hero | room 24, person 35-50; hero fills 25-50 %
6 cam Cam focus=Hero fstop=2.8 | portrait 2-4, product 8, wide none
7 render shutter=0.5 | motion blur
8 mat Steel bevel=0.002 | pt, 0.8 % of the size; fast: add part=cube bevel=0.003
9 mat Leaf translucency=0.5 | leaf, shade, paper; skin, wax: subsurface=1
10 geo Trees scatter on=Floor inst=Pine density=2 scale=0.7..1.3 rot_z=rand | no clones

YOU WANT -> USE
shape: mesh ball sphere r=0.2 seg=64; obj Hero mesh=ball
ready-made: add part=mug on=Table; add asset=polyhaven:food_apple_01 at=1,0
own file: import "car.glb"
any shape, row: code Row { for i in 0..9 { box(pos=[i*2,3,0]) } }
cut, join, bevel (fuse, shell): code Wall { cut(box(size=[4,0.2,3]), box(size=1)) }
metal: mat Gold base=1,0.77,0.34 metal=1 rough=0.2
real surface: mat Oak tex=polyhaven:oak_veneer_01, or a web photo: tex=<link> (photo)
label: tex Tag rect fill=#ffeecc
cartoon: mat Toy toon=3; obj Hero outline=0.004; ramp, lineart
sky: world hdri=polyhaven:residential_garden, or pano=<360° photo>
far mountain, coast, city: add photo=<photo> far=4000 (backdrop)
three lamps: add lights=main,soft,edge of=Hero
day room: add lights=interior window=Win
beams: world fog=0.1 fog_min=-3,-3,0 fog_max=3,3,3, a spot behind
glow: bloom threshold=1 strength=0.2
film look: render look=cinematic; comp Edge vignette amount=0.2
camera move: move Cam push of=Hero by=0.25
cuts: shot a frames=1..48 cam=Wide
move a thing: key Box frame=24 pos=2,0,0; clip, track
person: add part=person name=Mia body=woman hair=bob ..; move Mia walk by=4
figure: add part=biped_rig; fit, bind, pose, ik, bone, skin
look at: con Head track_to target=Hero track=-y
fall: body Ball active bounce=0.5; body Floor passive; physics
hinge: joint Door hinge at=0,0,1 axis=0,0,1 (world)
fur: strands Hero count=2000 length=0.03
cloth, wind: cloth Flag silk pin=left; physics wind=5,0,0
rain, smoke, fire: add preset=campfire; particles, force, rule
water, milk: liquid Water pos=0,0,1 pour=0.2
sea, boat: water Sea wind=8; wave, float
title, sound, join (own file): strip t text="END" frames=1..48 ch=2; seq, sound, time, finish
length: timeline fps=24 frames=1..96
also: extra, try, save, paint, graph, shader, tune

MISTAKES: light at the camera, equal lights, world too bright, hero small

CHECK
inspect what=frame,contacts sel=Hero frame=48; what=light. Fix every "!" line.
[realism] Looks fake: what=realism, edit fix=1
MORE: inspect what=help sel=light; kiln guide light

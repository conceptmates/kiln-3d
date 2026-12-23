# Picture layers

`render layers=...` takes a picture apart for later work, as Blender's render passes do: depth, normals, colours, light
and a mask for every object, in one file per frame.

```text
render layers=all out=shot.png                    shot.png and shot.exr
render layers=depth,object out=shot.png           only these (the linear picture is always in)
render layers=all layers_as=png out=shot.png      a folder shot_layers/ of PNGs instead
render out=shot.exr                               the EXR alone, all layers
render layers=all frames=0..59 out=shot.png       a picture and an EXR for every frame
```

On the command line: `kiln render shot.kiln --layers all --layers-as exr,png -o shot.png`. An MP4 or a video edit has no
layers: render the scene to PNG names.

## What is in the file

The channels are named `ViewLayer.<Pass>.<X>`, with the pass names Blender 5.3 writes. Half floats; depth and the masks
in full floats; ZIP, without loss.

| `layers=` | Pass | What it is |
|---|---|---|
| (always) | `Combined` | the linear picture before `comp` lines, exposure and the view transform |
| `depth` | `Depth` | metres **along the view axis**, not the distance to the camera; 1e10 where nothing is. In a panorama it is the distance |
| `normal` | `Normal` | the direction a surface faces, in world space |
| `color` | `Color` | the surface's own colour without light; metals too |
| `glow` | `Emission` | the light a surface gives off |
| `sky` | `Environment` | the world, fog, and lamps the camera sees directly |
| `light` | `Light` | the light on the surfaces, shadows and reflections in it, without their colour |
| `shadow` | `Shadow` | 1 = no shadow; the picture over the same picture whose lamps cast none. Shade from the sky is not in it |
| `object` | `CryptoObject`, `CryptoAsset` | which object covers a pixel, and how much of it; `CryptoAsset` by the topmost parent, so a chair of ten parts is one name |
| `material` | `CryptoMaterial` | the same for materials |

With `render transparent=true` the alpha of `Combined` is the picture's: 0 where the world was, and its colour is mixed
with black by it. On an object with `shadow_catcher=true` the shadow of the lamps is in `Shadow`, all of it (the sky's too)
in the alpha. Catchers and holdouts are in `Depth` and `Normal`, not in the masks.

The parts give the picture back:

```text
Combined = max(Color, 0.02) x Light + Emission + Environment
```

Masks are [Cryptomatte](https://github.com/Psyop/Cryptomatte): the names stand in the file's header, so the Cryptomatte
node of Blender or Nuke picks a mask by name. A pixel keeps its six largest names.

PNGs (`layers_as=png`) are to look at: depth from white (near) to dark (far), normals as colours, light by 1 - e^-light, each object
in a colour of its own, and `mask_<object>.png` for the 32 largest topmost objects.

## In `comp` lines

`depth`, `normal`, `color`, `glow`, `sky`, `shadow`, `mask:<object>` (with its children) and `mat:<material>` are
inputs like `render`, in fast, pt and Blender. Nothing has to be asked for in `render`:

```text
comp up exposure in=render ev=1                      brighten only the chair
comp out mix in=render b=up fac=mask:Chair

comp far map_range in=depth from_min=5 from_max=40   fog by depth
comp fog mix in=render b=0.6,0.7,0.8,1 fac=far

comp soft blur in=render size=12                     blur by depth
comp out mix in=render b=soft fac=far
```

## How they are made

Fast mode draws the layers, for `pt` frames too: the same camera, a few more pictures with other materials, no new
shader. Colour, glow, sky and shadow have the edges, motion blur and depth of field of a fast picture. Depth, normal and
the masks are sharp: no motion blur, no depth of field; the masks have smooth edges (16 places in a pixel; 4 with
`spp=1`), depth and normal are those of the pixel's centre.

## Blender mode

`mode=blender layers=...` switches on Blender's own passes and saves its EXR (no PNGs). A material `Wood` is called
`kiln:Wood` in that file. Two layers differ: `color` is
Blender's `Diffuse Color`, where metals are black, and `light` comes as its diffuse and glossy light passes. `shadow` is there with
EEVEE only. With `transparent=true` and shadow catchers the file has Blender's own alpha and passes; that was not compared
with fast.

## Not there

- `motion` in fast and pt (`mode=blender` has it, as `Vector`): the renderer knows it only inside motion blur.
- Light split by lamp, by bounce, or into diffuse and glossy.
- Light that a shader graph's `emit` paints counts as `light`, not `glow`.
- What is seen through glass, or in a mirror, has no layer of its own: the masks and the depth show the glass. A surface
  with `alpha=blend` is in colour and light, but not in depth, normal and the masks: they show what is behind it.

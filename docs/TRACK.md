# A camera from a real clip: `kiln track`

`kiln track` watches a clip and finds how the camera moved and which lens it had. The result is a normal scene with a normal camera, so
your 3D objects can move with the clip. To build a whole film again from a real one, with depth, colours and a camera for every shot: [`kiln ref`](REF.md).

```
kiln track walk.mp4 --floor 0,0.7,1,1 --size 0.42,0.81,0.57,0.81,0.6 --look look.png
```
It writes `walk.kiln`: `cam Real` with a key for every frame, `Ground1..` on the floor and `Mark1..` elsewhere as empties, metres, z up,
floor at 0. Put your objects next to an empty and render.

## Put something into the clip

In `walk.kiln`, add `transparent=true` to the `render` line for a clear background. Then add a floor that shows only shadows, your object next to a `Ground` point, and a lamp from the
side the light in the clip comes from.
```
mesh floor plane size=30
obj Catch mesh=floor shadow_catcher=true
mesh cube cube size=0.5
obj Cube mesh=cube pos=-0.79,-3.08,0.25
light Sun sun strength=3 rot=40,15,38
```
Render a frame as PNG and lay it over the same frame of the clip:
```
kiln render walk.kiln --frames 45 -o f45.png
ffmpeg -i walk.mp4 -i f45.png -filter_complex "[0]select=eq(n\,45)[a];[a][1]overlay" -frames:v 1 out.png
```
The scene knows only the floor. When a shadow reaches a real thing, build that thing roughly and give it
`shadow_catcher=true` too. With `holdout=true` it would throw a second shadow beside the one in the clip.

## Options

| option | |
|---|---|
| `-o clip.kiln` | where to write (never over a file that is there, unless `--force`) |
| `--floor x0,y0,x1,y1[@frame]` | this part of the picture is floor and nothing else |
| `--size x0,y0,x1,y1,m[@frame]` | these two places on the floor are `m` metres apart |
| `--height m` | the camera's height in the first frame, instead of `--size` |
| `--lens mm` | the lens is known (as phones write it, for 36 mm wide film) |
| `--frames a..b` | only this part; at most 1200 frames at once |
| `--look look.png` | first, middle and last frame with 1 m squares on the floor and the points drawn in |

Places in the picture are 0..1 from the top left. A clip alone does not say what is floor or how long a metre is. Without
`--floor` and `--size`/`--height` Kiln guesses (largest level plane, camera 1.5 m up) and says so in lines that begin with `!`.
Look at `look.png`: the squares must lie still on the floor in all three frames.

The `+-` behind the lens is three times its standard error. It knows nothing of moving things, a zoom or a rolling shutter.

## When it cannot

It writes nothing and says why:

| `cannot solve, because` | do |
|---|---|
| the camera only turns, it does not move | walk some steps; a turn alone shows no depth |
| the camera stands still | same |
| too few points can be followed | more texture, more light, less blur |
| the points are lost at frame N (a cut or a very fast turn) | `--frames` before or after it |
| the points do not fit one camera | too much of the picture moves by itself, or the clip was stabilised or zoomed |

## Limits
- One lens for the whole clip: no zoom while filming. Digital stabilising warps the picture; switch it off.
- One number for the lens's bend. Kiln's camera has none, so for a lens that bends lines the command prints the ffmpeg line that
  straightens the clip.
- Rolling shutter is not modelled.
- Frames are read with `ffmpeg` (at most 1280 pixels wide), everything runs on the CPU.

How it works: [DESIGN.md](../crates/kiln-track/DESIGN.md).

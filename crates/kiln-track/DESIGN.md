# kiln track: the camera of a real clip

`kiln track clip.mp4 -o clip.kiln` finds how the camera moved and which lens it had, and writes both as an ordinary
`cam` with keys, plus a few points of the place as empties. Or it says `cannot solve, because ...` and writes nothing.

## Steps
1. **Frames** (`video.rs`). ffmpeg gives grey frames, at most 1280 pixels on the long side, turned upright, at a steady rate.
2. **Points** (`klt.rs`). Corners (smallest eigenvalue, Shi and Tomasi 1994), one per cell of a grid so that they cover the
   picture; cells that become empty get new ones. Each is followed from frame to frame with a pyramid (Lucas and Kanade), then
   matched against the patch where it was first seen, allowing it to stretch and to change brightness. That second match
   stops the slow drift that ruins long tracks. A point that no longer looks like itself ends.
3. **Only turning?** (`solve.rs`). The whole clip is first solved with a camera that turns but never moves. If that explains
   the picture as well as a moving camera does, there is no depth to be had, and the answer is no.
4. **First views.** Two frames with many common points and the most depth are taken. Six lenses from wide to long are tried,
   each with two starts: the essential matrix (8 points, RANSAC), and all points on one flat plane (works for a table top or
   a small shake, where the first start fails), also with near and far swapped. The start with the smallest error wins.
5. **All frames.** Frames are added outwards from there: place the camera from known points, add new points, adjust, drop
   points that do not fit. Things that move by themselves drop out here as long as most of the picture stands still.
6. **Bundle adjustment** (`ba.rs`). Levenberg-Marquardt over all cameras, all points, one focal length and one distortion
   number, with a robust (Cauchy) loss and the usual Schur trick, so only a small dense system is solved.
   Lens: `r' = r (1 + k r^2)`, the middle of the picture is the middle of the lens.
7. **Floor and size** (`world.rs`). A film alone cannot tell metres. The agent says
   - `--floor x0,y0,x1,y1[@frame]`: this part of the picture is floor (0..1 from the top left). Without it the largest level
     plane below the camera is taken, and the reply says that it is a guess.
   - `--size x0,y0,x1,y1,metres[@frame]`: these two places on the floor are so far apart; or `--height metres`: the camera's
     height at the first frame. Without either it is 1.5 m, said to be a guess.
   The floor becomes z = 0, the first camera looks along +Y.

## When it refuses
Too few points, or all in one corner; a camera that stands still or only turns; a cut or blur in which all points are lost;
an error above 1.5 pixels; a lens that the clip leaves open (more than 8 % uncertain; `--lens` settles it).
Each has its own sentence with the frame and what to try.

## Not in it
Rolling shutter, zoom during the clip, wide fisheye lenses, masks for things that move, object tracking.

## How it is tested
A clip made by Kiln itself has a known camera. The solved path is laid over the true one (move, turn, one scale) and three
numbers are compared: distance from the path in % of its length, lens in %, error of the points in pixels. Clips that must
fail: only turning, standing still, a blurred wall.

## Licences
Own code from the published methods. `nalgebra` (Apache-2.0) was in the tree before. ffmpeg runs as a program.

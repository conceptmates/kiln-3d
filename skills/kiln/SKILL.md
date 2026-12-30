---
name: kiln
description: Make 3D pictures, animations and videos with Kiln, a free and open-source 3D program that agents drive with a short text file and a few shell commands. Use when the user wants a 3D scene, a render, a product shot, an animation, a physics or particle shot, a title, or a 3D video, or gives a video or photo to recreate in 3D. For a whole film with several shots, titles and music use the skill kiln-video.
---

# Kiln

A scene is one `.kiln` text file. You write lines, Kiln checks them and renders a PNG or an MP4. No Blender needed.

Not for: the code of a live web page or a game (Kiln makes the models for them: `kiln export --game`), flat charts, or changing
real photos.

## Before you start

1. `kiln doctor` says what works on this machine and how to fix the rest. No `kiln`? Ask the user, then run
   `cargo install --locked --git https://github.com/conceptmates/kiln-3d kiln-cli`. It takes about ten minutes and needs
   Rust 1.99 or newer, ffmpeg, and a Mac with Apple silicon, or Windows or Linux with an NVIDIA RTX card.
2. Ask the user once: **best quality or fast?** Best = `render mode=pt` (seconds to a minute a frame). Fast =
   `render mode=fast` (well under a second). No answer: stills in `pt`, long films in `fast`, and say so.
3. If `kiln --help` lists `guide`, run `kiln guide`: one page, "you want this, use that". Otherwise read the files in
   `docs/` named below.

4. Did the user give a video or a photo to follow or copy? Run `kiln ref real.mp4` before the first line of the scene. It
   finds every shot, how far things stand, the camera with its lens and its way, and the colours. Look at `shots_1.jpg` in
   the folder it makes, and start from its `cams.kiln`: the cameras are in it.

If the `kiln` MCP tools are connected, use those instead of the shell: they stay open between calls and show pictures in the
reply. `kiln edit` and `kiln inspect` are the same two tools for the shell.

## The loop

```sh
kiln parts list                                   # ready objects: table, chair, bottle, mug, ...
kiln edit shot.kiln 'add part=mug name=Mug at=0,0,0.75; light Key aim=Mug'   # change lines; a new name starts a scene
kiln inspect shot.kiln what=frame,contacts sel=Mug   # measured: size in the picture, what floats, what is cut
kiln edit shot.kiln undo                          # takes back the last edit
kiln check shot.kiln                              # errors with line, column and a hint; must say ok
kiln render shot.kiln --mode fast --frames 0,24,47   # quick look at three frames, PNGs in renders/
kiln render shot.kiln -o final.png                # final still, in the scene's own mode
kiln render shot.kiln --frames 0..47 -o final.mp4 # final film
kiln ref real.mp4 vs=final.mp4                    # with a reference: every frame of yours against it, worst shot first
```

Write the file yourself, starting from lines like these (metres, Z is up, degrees, colours linear or `#hex`):

```text
kiln 1
scene shot
timeline fps=24 frames=0..47
render mode=pt res=1920x1080
world color=0.6,0.7,0.85 strength=0.5
light Sun sun strength=3 temp=5000 angle=2 rot=-50,0,30
cam Cam pos=0,-3.4,1.5 rot=77,0,0 lens=40
```

## Rules

- **Look at a picture before you say it is done.** Open the PNG. For a film look at the first, middle and last frame.
  Check: is the subject in view, does it stand on something, is it too dark or too bright?
- Change one thing, `kiln check`, look again. Read the whole error: the hint usually holds the fix.
- Use real sizes: a mug is 0.1 m, a table 0.75 m high.
- With a reference: compare after every render (`vs=`), mend the worst shot first: outlines, then colours, then what lens and film add
  (noise, dark corners, rhythm). Look at `vs.jpg` each time, and stop only when the numbers no longer get better.
- Preview small and fast; render the final once. Say the path of the final file at the end.

## Where to read more

In `docs/` of the repository, or `https://raw.githubusercontent.com/conceptmates/kiln-3d/main/docs/<NAME>.md`:

shapes and motion by code `CODE.md` · parts `PARTS.md` · materials and light `LOOKS.md` · camera `CAMERAS.md` · falling
things and cloth `PHYSICS.md` · rain, smoke, sparks `PARTICLES.md` · bones `RIG.md` · a video to follow `REF.md` · every command, and
one light file for a game engine or a web page (`kiln export --game`), `CLI.md`

---
name: kiln-video
description: Make a finished video on the user's own computer, from an idea to an MP4 with shots, titles, music and sound. Use when the user asks to make a video, film, animation, cartoon, trailer, product video, explainer, intro, loop or 3D render, or wants to follow the camera or look of a real clip. Uses Kiln, a free and open-source 3D program that agents drive with text files. Not for real-looking people who talk, screen recordings, or cutting existing footage only.
license: GPL-3.0-or-later
---

# From an idea to a finished film with Kiln

A shot is one `.kiln` text file. The cut is another one. You write lines, Kiln checks them, you look at small pictures, and Kiln
renders the MP4. Everything runs on the user's computer and costs nothing but your tokens.

If the user named another tool, use that one.

## 0. Is Kiln there?

```sh
kiln doctor
```

No `kiln`? Tell the user what it needs (Rust 1.99 or newer, ffmpeg, and macOS on Apple silicon, or Windows or Linux with an NVIDIA RTX card) and
ask before you install it. The build takes about ten minutes.

```sh
cargo install --locked --git https://github.com/conceptmates/kiln-3d kiln-cli
claude mcp add -s user kiln -- kiln mcp       # Claude Code; Codex: codex mcp add kiln -- kiln mcp
```

With the MCP tools (`scene`, `edit`, `inspect`, `render`, `wait`, `run`) use those. Without them every step below works in the shell.
`kiln guide` is one page that says which line does what, `kiln guide cloth` explains one word.

## 1. Agree on the film

Ask only what you cannot decide yourself: length, format (16:9, 9:16 or 1:1), words on the screen, music file, and best quality or fast.
The user does not want questions? Decide yourself, say in one line what you decided, and go on without waiting.
Then write a shot list and show it to the user:

| Shot | Seconds | What we see | Camera |
|---|---|---|---|
| 1 | 3 | table at a window with a bottle, a mug and a plant, morning sun | slowly round the table |
| 2 | 3 | the mug, soft background | moves in, title over it |

One idea for each shot. 2 to 5 seconds a shot. Say the total length.

**A clip to follow?** Do this before the first scene line:

```sh
kiln ref real.mp4          # every shot: depth, camera with lens and way, colours; look at shots_1.jpg, start from cams.kiln
```

The first use downloads 550 MB of models that measure depth and lens. Say so before you start it.

Measure the clip, do not copy its pictures or its sound.

## 2. Write shot 1

Metres, Z is up, degrees. Real sizes: a mug is 0.1 m, a table 0.75 m, a door 2 m.

```sh
cat > shot1.kiln <<'END'
{{SHOT1}}
END
kiln parts list                                          # 44 ready things
{{PARTS}}
```

- Own shapes: `code` blocks. Own models: `kiln import model.glb`. Free models, textures and skies: `add asset=polyhaven:<id>`.
- Camera in words: `cam Cam shot=closeup of=Mug`, also `wide`, `medium`, `product`, `macro`, `portrait`, `top`. It chooses the side, the
  lens and a soft background. `side=left`, `angle=high` and `place=right` change that; `pos=` and `rot=` put the camera where you want it.
- Soft background for any camera: `blur=strong sharp=Mug`. It stays right while the camera moves.
- A room needs all its walls, as in this one. Leave out the wall behind the camera and light comes from everywhere, and the picture goes flat.
- Real wood, bricks or marble: `mat Wall bricks()`, for a ready part by the name of its material, `mat table_top planks()`. More words in
  `MATERIALS.md`. A pattern makes `pt` about three times slower, so use it where people see it.
- A whole look in one line: `kiln edit shot1.kiln 'add look=golden-hour'` (12 looks, `kiln inspect shot1.kiln what=looks`). It brings its own light.
  Do it while the camera still has `pos=`, not `shot=`.

## 3. Check before you render

```sh
kiln check shot1.kiln                                    # must say ok
kiln inspect shot1.kiln what=contacts,frame,exposure     # floats? cut off? too dark?
kiln render shot1.kiln --mode fast --frames 0,24,47 --res 640x360   # three small pictures in renders/
kiln inspect shot1.kiln what=realism                     # what looks fake, with the line that fixes it
```

Open the pictures and look at them. Ask yourself: do I see at once what the shot is about? Does everything stand on something? Is
there a bright and a dark side? Change one thing, check, look again. A line that starts with `!` in an answer names something that may
be wrong. The picture decides: indoors, for example, a missing horizon is no mistake.
`kiln edit shot1.kiln undo` takes back the last edit.

## 4. The other shots

Copy the file and change the camera and what is new, so light, colours and things stay the same from shot to shot.

```sh
{{SHOT2}}
```

Then show the user one small picture of every shot and wait for a yes before the long render, unless they told you not to ask.

## 5. Cut, titles, music

```sh
cat > edit.kiln <<'END'
{{EDIT}}
END
kiln seq render edit.kiln draft.mp4 --mode fast --spp 1  # the whole film as a draft, in seconds
kiln seq render edit.kiln film.mp4                       # best quality, says how long it will take
```

`frames=` are pictures of the film; a scene starts with its own first picture. Higher `ch` lies on top. Two strips that overlap, the
upper one with `fade_in=`, make a soft change. `fade=` is in and out, so a title that stays to the end takes `fade_in=`. `speed=` keys
make slow motion. A title's `pos=` is its middle, counted from the left and from the top, 0 to 1.
`sound k hits=Ball frames=..` makes knocks from physics hits, `at=Car` puts a sound where the car is.
No music file? Say so and leave the film silent, or make simple sounds with ffmpeg. Never take music the user has no right to.

## 6. Look at the film before you say it is done

```sh
ffmpeg -v error -y -i film.mp4 -vf "fps=1,scale=480:-2,tile=4x3" -frames:v 1 sheet.jpg
kiln ref real.mp4 vs=film.mp4                            # only with a clip to follow: worst shot first
```

Open `sheet.jpg`. First and last picture right? Title readable and inside the picture? No black or empty pictures? Same light in every
shot? Mend the worst shot first and render only that part again.

Tell the user where the film is, how long it is, and what you would still improve.

## Time

`fast` draws a simple 1080p scene in a third of a second. Patterns, glass and blur can make that a few seconds. `pt` takes seconds to a
minute. 10 seconds of film are 240 pictures: at 10 seconds each that is 40 minutes. Say this before you start. The very first render takes some minutes more and prints nothing.

## Where to read more

https://raw.githubusercontent.com/conceptmates/kiln-3d/main/docs/INDEX.md lists all documents: `CODE.md` shapes and motion, `PARTS.md`
ready things, `MATERIALS.md` and `LOOKS.md` surfaces and light, `CAMERAS.md`, `PHYSICS.md`, `PARTICLES.md`, `WATER.md`, `SMOKE.md`, `REF.md`, `CLI.md`.
The same guide for people: {{SITE}}/make-a-video-with-ai/

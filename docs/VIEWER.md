# kiln-view: the simple viewer

`kiln-view scene.kiln` opens a window on a resident kiln-render session: Vulkan on Linux (X11, Wayland
without client-side decorations), Metal on macOS. You can orbit, scrub and play the scene, and the window
updates live when an agent or an editor saves the file. It is not an editor. Build it with
`cargo build --release -p kiln-viewer`.

## Keys and mouse
| input | action |
|---|---|
| drag | orbit the viewer camera (any camera input switches to it) |
| shift-drag, right- or middle-drag, shift + two-finger scroll | pan |
| wheel, pinch, ctrl/cmd + two-finger scroll | zoom |
| two-finger scroll | orbit |
| `c` / `f` | switch between the scene camera and the viewer camera / reset the viewer camera to the scene camera's pose |
| space / left, right (shift: x10) / home, end | play and pause at the scene fps / step a frame / jump to the first or last frame |
| click or drag on the bottom bar | scrub |
| `1` / `2` / `m` | fast / pt, which refines in 1, 2, 4 … `--spp` passes while idle, until one pass would take over 2 s / switch between the two |
| `h` / `r` / `s` / `q`, esc | hide the HUD / force a full reload / save a PNG / quit |

The HUD has two lines:
- mode and size, the median frame time over the last 60 frames (render, readback, blit and present), fps,
  frame, play state, rev and camera;
- the last live edit.

## Live reload
The viewer watches the file's directory (inotify, FSEvents; rename saves count), plus a 250 ms mtime poll.
On a save it:
1. re-parses the file with kiln-lang;
2. calls `adopt_ids` to keep ids stable by name;
3. diffs the result against the loaded IR with `kiln_ir::diff`;
4. sends the ChangeSet to `Session::apply`, the incremental path kiln-mcp uses.

Moves, visibility and base colour / metal / rough edits update in place. Anything else re-uploads that
shot, and the HUD gives the reason. Example HUD line:
`rev 3: mat red_plastic | in place 0.04 ms | save->pixels 41 ms`. Rev is the file's `rev=` or the last rev
plus one. A save that does not parse leaves the last good rev on screen, and the HUD shows the error.

## Headless, for agents
```
kiln-view scene.kiln --once --out f.png [--frame 30] [--res 1920x1080] [--mode pt --spp 64]
kiln-view scene.kiln --script steps.txt --out dir/ [--hud] [--log run.jsonl]
```
A script has one step per line; `#` starts a comment. Each step that changes the view writes `NN_<step>.png`,
where NN is the line number, and prints one line of text.
- **camera:** `orbit <yaw°> [pitch°]`, `spin <yaw°> <frames>`, `pan <dx> <dy>`, `zoom <factor>`,
  `cam scene|viewer|home`
- **timeline:** `frame <n>`, `step <±n>`, `play <frames>`
- **render:** `mode fast|pt [spp]`, `size <w> <h>`
- **edit:** `edit "<old text>" "<new text>"` saves the .kiln like an agent and waits for the live reload
- **timing and output:** `wait <ms>`, `shot [name]`, `capture <file>`

Options:
- `--window` plays the same script in the real window, and `--exit` closes the window at the end.
- In the window, `capture` grabs the screen after the frame is presented: `screencapture` on macOS,
  `import -window root` or `ffmpeg -f x11grab` on X11. When the OS refuses, it saves the presented
  framebuffer as `<file>_framebuffer.png`.
- `--bench N` orbits 360° over N frames in the window and prints the median and p95 frame time.
- `--log` writes one JSON line per frame (update, render, readback, blit, present, total) and one per edit
  (parse, apply, in place or reloaded, save->pixels).
- `KILN_ENV_DIRS` or `--env-dir` points at world HDRI copies the renderer can read.

Errors print as `E_CODE: message`: `E_PARSE`, `E_IO`, `E_NO_GPU`, `E_EDIT`, `E_RELOAD`, `E_SCRIPT`, `E_CAPTURE`.

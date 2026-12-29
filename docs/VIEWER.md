# kiln-view: the simple viewer

`kiln-view scene.kiln` opens a window on a resident kiln-render session: Vulkan on Linux (X11, Wayland
without client-side decorations), Metal on macOS. You can orbit, scrub and play the scene, and the window
updates live when an agent or an editor saves the file. You can also select a thing, move it with the mouse and
change its light, lens or material with sliders. Build it with `cargo build --release -p kiln-viewer`.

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
| `h` / `r` / `s` / `q` | hide the HUD / force a full reload / save a PNG / quit |

The HUD has two lines, and more when something is selected or was written:
- mode and size, the median frame time over the last 60 frames (render, readback, blit and present), fps,
  frame, play state, rev and camera;
- the last live edit.

After a change made here, a line with `!` shows the first thing it brought up, such as a new contact.

## Click and move
| input | action |
|---|---|
| click | select the thing under the cursor; a click on nothing selects nothing |
| `w` / `e` / `t` | tool: move / turn around the vertical axis / size |
| drag on the selected thing | use the tool; hold ctrl or alt to move up and down |
| drag a slider at the right | lamp: power, colour, size; camera: lens, f-stop, focus; other things: colour and surface of their first material |
| `k` | set a key at this frame for what the tool changes |
| `z` / shift-`z` | undo / redo |
| esc | cancel the drag, else select nothing, else quit |

The picture follows the mouse. When you let go, one line of the `.kiln` file changes, for example
`obj Table pos=1,0.5,0.5`, through the same writer as the MCP server's `edit`: comments and the changes of others
stay. Undo takes back only what was done in this window. If somebody else changed the same value since, nothing is
written and the HUD says `E_CHANGED`.

- A thing whose place, turn or size has keys gets a key at the current frame when you drag it. The time bar shows the
  keys of the selected thing as white marks.
- A thing with `move` lines and a camera with `shot=` are placed by those and cannot be dragged. When you drag its subject, a
  `shot=` camera follows once you let go.
- A volume has no sliders. Of a material with a graph, only the numbers that still count have one.
- Things made by a `code`, `geo` or parts line cannot be moved with the mouse; the HUD says so.
- A material can belong to several things: its sliders change all of them.
- Sliders of values that have keys do not write; change the keys in the file.

## Live reload
The viewer watches the file's directory (inotify, FSEvents; rename saves count), plus a 250 ms mtime poll.
On a save it:
1. re-parses the file with kiln-lang;
2. calls `adopt_ids` to keep ids stable by name;
3. diffs the result against the loaded IR with `kiln_ir::diff`;
4. sends the ChangeSet to `Session::apply`, the incremental path kiln-mcp uses.

Moves, visibility, base colour / metal / rough / glow, what a light or a camera is set to, and the colour or
picture of the world, its strength and its turn update in place. Anything else re-uploads that shot (also a
light or a glow that goes on or off, another kind of light, a world picture of another size, and with `disp=`
relief the camera's place and lens), and the HUD gives the reason. Example HUD line:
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
- **click and move:** `click <x> <y>`, `select <name>`, `move <x> <y> <z>` (metres in the world), `turn <degrees>`,
  `grow <factor>`, `tool move|turn|size`, `drag <x0> <y0> <x1> <y1> [up]`, `set <slider> <value>`, `key`, `undo`,
  `redo`; the pictures show the selection's box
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

Errors print as `E_CODE: message`: `E_PARSE`, `E_IO`, `E_NO_GPU`, `E_EDIT`, `E_RELOAD`, `E_SELECT`, `E_CHANGED`, `E_READONLY`,
`E_SCRIPT`, `E_CAPTURE`.

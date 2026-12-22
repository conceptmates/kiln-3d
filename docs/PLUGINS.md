# Writing Kiln plugins

A plugin is a folder. Drop it into `./plugins/<name>/` (project) or `~/.kiln/plugins/<name>/`
(user; `$KILN_HOME` overrides `~/.kiln`) and it works at once: nothing is rebuilt. The project
copy wins on a name clash. A plain `.py` file with `def run(scene, args)` in either folder is a
script.

```
kiln-plugin list                                   # one line per operator (agent-friendly)
kiln-plugin install ./my-plugin | plugin.zip | tool.py [--project DIR] [--force]
kiln-plugin run array scene.kiln --sel Bottle --args '{"count":3}'      # writes scene.kiln
kiln-plugin run-script fix.py scene.kiln --sel 'Wheel*' [-o out.kiln | --dry-run]
```

**Operators never edit the scene.** They get a read-only view plus args and return *proposed
edits*. The host checks them against the manifest's capabilities and applies them as one kiln-ir
transaction: one rev bump, one ChangeSet, undo. Bad output is rejected as a whole, and the scene
is left untouched.

## Manifest: `kiln-plugin.toml`

```toml
name = "array"                # [a-z][a-z0-9_-]*, at most 40 chars
version = "0.1.0"
kind = "wasm"                 # wasm | python
entry = "array.wasm"          # a file inside the folder
capabilities = ["scene.read", "scene.edit"]
assets = []                   # project-relative files that assets.read may open
[limits]                      # optional; the host caps them (30 s, 2 GB)
timeout_ms = 2000             # default 2000
memory_mb = 64                # default: 256 for wasm, 1024 for python (address space)
[[op]]
name = "array"
desc = "duplicate the selection N times along an offset"    # one line
selection = true              # the operator needs a non-empty `sel`
args = '{"type":"object","properties":{"count":{"type":"integer","minimum":1,"default":2}}}'
```

`args` is a JSON Schema, given as a JSON string or a TOML table. The host supports this subset:
`type`, `properties`, `required`, `additionalProperties` (false by default), `items`,
`minItems`/`maxItems`, `minimum`/`maximum`, `enum`, `default`, `description`. The host validates
the args, fills in defaults, and rejects unknown keys before the plugin runs.

| Capability | Grants | Without it |
|---|---|---|
| `scene.read` | the whole scene in the view, plus material and mesh names | the view holds only the selected objects |
| `scene.edit` | returning edits | any edit is rejected (`E_CAP`) |
| `assets.read` | reading the files listed in `assets` | no file access at all |
| `assets.write` | returning new `files`, which the host writes under the scene folder | rejected (`E_CAP`) |
| `render.request` | returning `render` requests, which go to the caller | rejected |
| `net` | network access (Python only; ABI 1 WASM has no network import) | sockets are blocked |

Edits can also be rejected when they touch an object outside the view, or use a parent, source
or material that the plugin cannot see.

### Writing files: `assets.write`

A plugin never opens a file for writing, in either language. It returns the files, and the host
checks and writes them together with the edits:

```python
# kiln-plugin.toml: capabilities = ["scene.read", "scene.edit", "assets.write"]
import kiln_plugin

def heights(scene, args):
    e = kiln_plugin.Edits(scene)
    rows = ["name,top"] + ["%s,%.3f" % (o.name, o.bbox[5]) for o in scene.objects if o.bbox]
    e.write("data/heights.csv", "\n".join(rows) + "\n")   # str or bytes
    e.log("wrote data/heights.csv")
    return e
```

In the raw JSON output (WASM) that is `"files":[{"path":"data/heights.csv","text":"..."}]`, or
`"base64"` for binary data. Rules:

- Paths are relative to the scene folder and made of plain names: no `..`, no hidden names, no
  `plugins/`, no symlinked folder on the way.
- Types: `png jpg jpeg webp exr hdr glb gltf bin obj wav json csv txt`.
- New files only: an existing file is never changed.
- At most 64 files and 16 MB per call.
- All or nothing: if one file or the edits fail, everything the call wrote is removed.

## The call: view in, edits out (JSON, ABI 1)

Input: `{"abi":1, "op":"array", "args":{...}, "scene":VIEW}`. The view looks like this:

```json
{"abi":1,"scene":"product_pbr","rev":3,"full":true,"sel":["Bottle"],
 "objects":[{"id":12,"name":"Bottle","type":"mesh","mesh":"Bottle","parent":"Rig",
             "pos":[-0.35,0.55,0.9],"rot":[0,0,0],"scale":[1,1,1],
             "bbox":[-0.4,0.5,0.9,-0.3,0.6,1.2],"tags":["hero"],"hidden":true}],
 "materials":["brushed_metal"],"meshes":["Bottle"]}
```

Units are metres, radians (XYZ Euler) and Z-up. `pos`/`rot`/`scale` are relative to the
parent. `bbox` is the world AABB of a mesh object.

Output: `{"edits":[...], "log":"one line", "render":[{...}], "files":[{...}]}`, or
`{"error":{"code":"E_ARG","msg":"...","hint":"..."}}`. The edit ops are:

- `{"op":"add","name":"B.001","from":"B","pos":[..]}` makes a linked duplicate.
  - `"prim":"cube"` (with optional `"mat"`) makes a new primitive instead.
  - Omitting both makes an empty.
  - Optional keys: `parent`, `rot`, `scale`, `visible`, `tags`.
- `{"op":"set","name":"B","pos":[..],"rot":[..],"scale":[..],"visible":true,"tags":[..]}`
- `{"op":"remove","name":"B"}`

Unknown keys, wrong shapes, NaN/inf and numbers above 1e6 are rejected (`E_OUTPUT`). More than
10k edits, or output over 4 MB, is also rejected.

## WASM plugins (any language that targets `wasm32-unknown-unknown`)

The module must export the following:

- `memory`;
- `kiln_abi() -> i32`, which returns 1;
- `kiln_reserve(len) -> ptr`, which returns a buffer that the host fills with the input JSON;
- `kiln_call(len) -> i64`, which returns `(out_ptr << 32) | out_len`.

It may import these functions from module `kiln`:

- `log(ptr, len)`;
- `read_asset(path_ptr, path_len, out_ptr, out_cap) -> i64`. This returns the file's size and
  copies the file when `out_cap` is large enough. It returns -1 when access is denied, -2 when
  the file is not found, -3 when the file is too large, and -4 when the pointers are out of
  bounds.

Any other import is refused when the plugin loads (`E_ABI`), and that includes all of WASI. So
the plugin has no filesystem, network, clock or randomness. Every call runs in a fresh instance,
with an epoch timeout and a linear-memory cap (`E_TIMEOUT`, `E_MEMORY`, `E_TRAP`).

**Rust in 20 lines** (Cargo: `crate-type=["cdylib"]`, `serde_json`; build with
`cargo build --release --target wasm32-unknown-unknown`; full version in
`plugins/examples/array`):

```rust
use serde_json::{json, Value}; use std::cell::RefCell;
thread_local! { static IN: RefCell<Vec<u8>> = RefCell::new(vec![]); static OUT: RefCell<Vec<u8>> = RefCell::new(vec![]); }
#[no_mangle] pub extern "C" fn kiln_abi() -> i32 { 1 }
#[no_mangle] pub extern "C" fn kiln_reserve(len: i32) -> i32 {
    IN.with(|b| { let mut b = b.borrow_mut(); b.clear(); b.resize(len as usize, 0); b.as_mut_ptr() as usize as i32 })
}
#[no_mangle] pub extern "C" fn kiln_call(len: i32) -> i64 {
    let out = IN.with(|b| run(&serde_json::from_slice(&b.borrow()[..len as usize]).unwrap_or_default()));
    OUT.with(|o| { let mut o = o.borrow_mut(); *o = out.to_string().into_bytes();
        ((o.as_ptr() as usize as i64) << 32) | o.len() as i64 })
}
fn run(v: &Value) -> Value {                       // lift every selected object by args.dz
    let dz = v["args"]["dz"].as_f64().unwrap_or(1.0);
    let edits: Vec<Value> = v["scene"]["objects"].as_array().into_iter().flatten()
        .filter(|o| v["scene"]["sel"].as_array().is_some_and(|s| s.contains(&o["name"])))
        .map(|o| { let p = &o["pos"];
            json!({"op":"set","name":o["name"],"pos":[p[0],p[1],p[2].as_f64().unwrap_or(0.0)+dz]}) })
        .collect();
    json!({"edits": edits, "log": format!("lifted {}", edits.len())})
}
```

## Python plugins and scripts

The host starts one warm `python3 -I` process per plugin (set `$KILN_PYTHON` to use a venv). It
talks to the process with newline JSON-RPC 2.0 over stdio:

- `init {entry, memory_mb, net}` returns `{abi, ops}`;
- `call {op, args, scene, assets, root}` returns the output object, or a JSON-RPC error whose
  `data` is `{code, msg, hint}`.

The plugin's `print` output goes to stderr, so it never breaks the channel. The host enforces
these limits:

- a timeout, after which the process is killed (`E_TIMEOUT`); the next call starts a new one;
- an `RLIMIT_AS` memory limit (`E_MEMORY`; Linux only);
- an output cap;
- crashes are reported as `E_CRASH` with the exit status and the last lines of stderr;
- exceptions are reported as `E_PLUGIN` with `file.py:line`.

An audit hook blocks file writes, subprocesses, ctypes and sockets (unless the plugin has
`net`). It also limits reads to Python's own files, the plugin folder and the listed assets. This
hook is a guard rail for honest code, not a security boundary: run untrusted code as WASM.

The helper module, `crates/kiln-plugin/python/kiln_plugin.py` (`import kiln_plugin`), provides:

- `Scene`: `objects`, `selected`, `get(name)`, `scene["Name"]` (which suggests similar names when
  one is missing), `materials`;
- `Obj`: `name`, `type`, `pos`, `rot`, `scale`, `bbox`, `min`, `max`, `size`, `center`,
  `parent`, `tags`;
- `Edits`: `add(name, src=, prim=, mat=, parent=, pos=, rot=, scale=)`, `duplicate(obj, pos=)`
  (which picks a free `Name.001` name), `set(obj, ...)`, `remove(obj)`, `log(msg)` and
  `render(**req)`;
- `PluginError(code, msg, hint)`.

**Python plugin**: `plugins/examples/scatter/` (manifest with `kind = "python"`):

```python
import math, random
from kiln_plugin import Edits, PluginError

def scatter(scene, args):                          # function name = op name
    src, tgt = scene[args["source"]], scene[args["target"]]
    if tgt.bbox is None:
        raise PluginError("E_ARG", "target has no mesh", "pick a mesh object")
    rng = random.Random(args["seed"])              # deterministic per seed
    lo, hi = tgt.min, tgt.max
    z = hi[2] + (src.pos[2] - src.min[2])          # copy's bottom on the target's top
    e = Edits(scene)
    for _ in range(args["count"]):
        e.duplicate(src, pos=(rng.uniform(lo[0], hi[0]), rng.uniform(lo[1], hi[1]), z),
                    rot=(0, 0, rng.uniform(0, 2 * math.pi)))
    e.log("scattered %d" % args["count"])
    return e                                       # or a list of edit dicts
```

**Script** (no manifest). A script gets `scene.read` and `scene.edit`. The first line of its
docstring is the listing's description. A `kiln:` line declares a selection and the args
schema:

```python
"""Drop the selected objects onto the floor (z=0, or args z) by their bounding boxes.

kiln: selection=true args={"type":"object","properties":{"z":{"type":"number","default":0}}}
"""
from kiln_plugin import Edits

def run(scene, args):
    e = Edits(scene)
    for o in scene.selected:
        if o.bbox is not None and not o.parent:
            e.set(o, pos=(o.pos[0], o.pos[1], o.pos[2] + args.get("z", 0) - o.min[2]))
    return e
```

## Errors

Errors read `CODE: msg; hint: h`, with at most 5 per reply. The codes are:

- `E_MANIFEST`, `E_NOT_FOUND`, `E_ARG`, `E_SEL`, `E_ABI`, `E_LOAD`;
- `E_TIMEOUT`, `E_MEMORY`, `E_TRAP`, `E_CRASH`, `E_PLUGIN`;
- `E_OUTPUT`, `E_CAP`, `E_EDIT`, `E_IO`, `E_INSTALL`.

Changes to a `.wasm` or `.py` file are picked up on the next call (hot reload).

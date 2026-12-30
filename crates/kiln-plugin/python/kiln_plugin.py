# SPDX-License-Identifier: GPL-3.0-or-later
"""kiln_plugin: helper module and runner for Kiln Python plugins and scripts (ABI 1).

An operator is a function `op(scene, args)` that returns proposed edits; it never changes the
scene itself. The host checks the edits against the plugin's capabilities and applies them as
one kiln-ir transaction (one rev, undo, a ChangeSet).

    from kiln_plugin import Edits

    def lift(scene, args):
        e = Edits(scene)
        for o in scene.selected:
            e.set(o, pos=(o.pos[0], o.pos[1], o.pos[2] + args["dz"]))
        return e

Units: metres, radians (XYZ Euler), Z-up. `bbox` is the world AABB (minx,miny,minz,maxx,maxy,maxz).
The host runs this file as the plugin process (`python3 -I -c <this file> serve`); plugins import
it as `kiln_plugin`. Python 3.8+, standard library only.
"""
import json
import os
import sys

ABI = 1


class PluginError(Exception):
    """Raise to return a structured error: code (E_ARG, E_SEL, ...), message and fix hint."""

    def __init__(self, code, msg, hint=""):
        Exception.__init__(self, msg)
        self.code, self.msg, self.hint = code, msg, hint


class Obj(object):
    """One object of the scene view (read-only)."""

    __slots__ = ("_d",)

    def __init__(self, d):
        self._d = d

    name = property(lambda s: s._d["name"])
    id = property(lambda s: s._d.get("id"))
    type = property(lambda s: s._d.get("type", "empty"))
    mesh = property(lambda s: s._d.get("mesh"))
    parent = property(lambda s: s._d.get("parent"))
    tags = property(lambda s: tuple(s._d.get("tags", ())))
    hidden = property(lambda s: bool(s._d.get("hidden", False)))
    pos = property(lambda s: tuple(s._d.get("pos", (0.0, 0.0, 0.0))))
    rot = property(lambda s: tuple(s._d.get("rot", (0.0, 0.0, 0.0))))
    scale = property(lambda s: tuple(s._d.get("scale", (1.0, 1.0, 1.0))))

    @property
    def bbox(self):
        b = self._d.get("bbox")
        return tuple(b) if b else None

    @property
    def min(self):
        b = self.bbox
        return b[:3] if b else self.pos

    @property
    def max(self):
        b = self.bbox
        return b[3:] if b else self.pos

    @property
    def size(self):
        lo, hi = self.min, self.max
        return tuple(hi[i] - lo[i] for i in range(3))

    @property
    def center(self):
        lo, hi = self.min, self.max
        return tuple((hi[i] + lo[i]) / 2.0 for i in range(3))

    def __repr__(self):
        return "Obj(%s %s pos=%s)" % (self.type, self.name, self.pos)


class Scene(object):
    """The read-only scene view: `objects`, `selected`, `get(name)`, `materials`, `rev`."""

    def __init__(self, view):
        self.view = view
        self.name = view.get("scene", "")
        self.rev = view.get("rev", 0)
        self.full = view.get("full", False)
        self.objects = [Obj(o) for o in view.get("objects", [])]
        self._by = dict((o.name, o) for o in self.objects)
        self.selected = [self._by[n] for n in view.get("sel", []) if n in self._by]
        self.materials = list(view.get("materials", []))
        self.meshes = list(view.get("meshes", []))

    def get(self, name):
        return self._by.get(name)

    def __getitem__(self, name):
        o = self._by.get(name)
        if o is None:
            import difflib

            near = difflib.get_close_matches(str(name), list(self._by), n=3, cutoff=0.5)
            hint = ("did you mean %s?" % ", ".join(near)) if near else "check the name (or grant scene.read)"
            raise PluginError("E_ARG", "no object '%s' in the view" % name, hint)
        return o

    def __contains__(self, name):
        return name in self._by

    def __iter__(self):
        return iter(self.objects)


def _vec(v, what):
    try:
        r = [float(x) for x in v]
    except (TypeError, ValueError):
        raise PluginError("E_OUTPUT", "%s must be 3 numbers, got %r" % (what, v))
    if len(r) != 3:
        raise PluginError("E_OUTPUT", "%s must be 3 numbers, got %r" % (what, v))
    return r


def _name(o):
    return o.name if isinstance(o, Obj) else str(o)


class Edits(object):
    """Edit builder. Names added here are reserved, so `free_name` never collides."""

    def __init__(self, scene=None):
        self.edits = []
        self._log = ""
        self._render = []
        self._files = []
        self._taken = set(o.name for o in scene.objects) if scene is not None else set()

    def free_name(self, base):
        """`base` if free, else Blender-style `base.001`, `base.002`, ..."""
        if base not in self._taken:
            return base
        stem = base
        if len(base) > 4 and base[-4] == "." and base[-3:].isdigit():
            stem = base[:-4]
        i = 1
        while "%s.%03d" % (stem, i) in self._taken:
            i += 1
        return "%s.%03d" % (stem, i)

    def _xf(self, e, pos, rot, scale, tags, visible):
        if pos is not None:
            e["pos"] = _vec(pos, "pos")
        if rot is not None:
            e["rot"] = _vec(rot, "rot")
        if scale is not None:
            e["scale"] = _vec(scale, "scale")
        if tags is not None:
            e["tags"] = [str(t) for t in tags]
        if visible is not None:
            e["visible"] = bool(visible)
        return e

    def add(self, name, src=None, prim=None, mat=None, parent=None, pos=None, rot=None, scale=None,
            tags=None, visible=None):
        """New object: linked duplicate of `src`, a primitive (`prim="cube"`, `mat=`), or an empty."""
        name = _name(name)
        e = {"op": "add", "name": name}
        if src is not None:
            e["from"] = _name(src)
        if prim is not None:
            e["prim"] = prim
        if mat is not None:
            e["mat"] = mat
        if parent is not None:
            e["parent"] = _name(parent)
        self.edits.append(self._xf(e, pos, rot, scale, tags, visible))
        self._taken.add(name)
        return name

    def duplicate(self, src, pos=None, rot=None, scale=None, name=None):
        """Linked duplicate of `src` under a free name (`Bottle.001`...); returns the name."""
        return self.add(name or self.free_name(_name(src)), src=src, pos=pos, rot=rot, scale=scale)

    def set(self, obj, pos=None, rot=None, scale=None, tags=None, visible=None):
        self.edits.append(self._xf({"op": "set", "name": _name(obj)}, pos, rot, scale, tags, visible))

    def remove(self, obj):
        self.edits.append({"op": "remove", "name": _name(obj)})

    def log(self, msg):
        """One line returned to the caller."""
        self._log = str(msg).splitlines()[0][:200] if msg else ""

    def render(self, **req):
        """Ask the caller for a render (needs the render.request capability)."""
        self._render.append(req)

    def write(self, path, data):
        """New file under the scene folder, written by the host (needs assets.write). str or bytes."""
        if isinstance(data, str):
            self._files.append({"path": path, "text": data})
        else:
            import binascii

            b = binascii.b2a_base64(bytes(data), newline=False).decode("ascii")
            self._files.append({"path": path, "base64": b})
        return path

    def result(self):
        r = {"edits": self.edits}
        if self._files:
            r["files"] = self._files
        if self._log:
            r["log"] = self._log
        if self._render:
            r["render"] = self._render
        return r


# ---------------------------------------------------------------------------------------------
# Runner (host side of the JSON-RPC channel). Not part of the plugin API.

_G = {"mod": None, "entry": None, "roots": [], "assets": set(), "net": False}
_BLOCK = frozenset("""subprocess.Popen os.system os.exec os.posix_spawn os.spawn os.fork os.forkpty
os.kill os.killpg pty.spawn ctypes.dlopen ctypes.dlsym ctypes.cdata ctypes.call_function os.putenv
os.unsetenv os.remove os.rename os.rmdir os.mkdir os.chmod os.chown os.truncate os.link os.symlink
os.utime os.setxattr os.removexattr shutil.rmtree shutil.copyfile shutil.move webbrowser.open
sys.addaudithook os.startfile os.startfile/2 os.add_dll_directory""".split())
# Windows: programs, files, pipes and the registry by the ways below `subprocess` and `open`
_BLOCK_ALL = ("_winapi.", "winreg.")
_WRITE_FLAGS = os.O_WRONLY | os.O_RDWR | os.O_CREAT | os.O_TRUNC | os.O_APPEND


def _real(path):
    """The one name of a file. Windows has several: with and without `\\\\?\\`, in capitals and in small letters."""
    p = os.path.realpath(os.path.abspath(path))
    if os.name == "nt":
        if p.startswith("\\\\?\\UNC\\"):
            p = "\\\\" + p[8:]
        elif p.startswith("\\\\?\\"):
            p = p[4:]
    return os.path.normcase(p)


def _readable(path):
    p = _real(path)
    if p in _G["assets"]:
        return True
    for r in _G["roots"]:
        if p == r or p.startswith(r + os.sep):
            return True
    return False


def _hook(ev, args):
    if ev == "open":
        path, mode, flags = args
        if isinstance(path, int):
            return
        if isinstance(path, bytes):
            path = os.fsdecode(path)
        if (mode and any(c in mode for c in "wax+")) or (flags or 0) & _WRITE_FLAGS:
            raise PermissionError("kiln: plugins cannot write files (%s)" % path)
        if not _readable(path):
            raise PermissionError("kiln: reading %s needs assets.read with the file listed in assets" % path)
    elif ev in ("os.listdir", "os.scandir"):
        path = args[0] if args else "."
        if isinstance(path, int):
            return
        if isinstance(path, bytes):
            path = os.fsdecode(path)
        if not _readable(path or "."):
            raise PermissionError("kiln: listing %s is not allowed" % path)
    elif ev.startswith("socket.") and not _G["net"]:
        raise PermissionError("kiln: network access needs the net capability")
    elif ev in _BLOCK or ev.startswith(_BLOCK_ALL):
        raise PermissionError("kiln: %s is not allowed in plugins" % ev)


def _where(tb):
    import traceback

    entry = _G["entry"]
    frames = traceback.extract_tb(tb)
    for f in reversed(frames):
        if entry and _real(f.filename) == entry:
            return "%s:%d in %s" % (os.path.basename(f.filename), f.lineno, f.name)
    if frames:
        f = frames[-1]
        return "%s:%d in %s" % (os.path.basename(f.filename), f.lineno, f.name)
    return ""


def _init(p):
    entry = _real(p["entry"])
    _G["entry"] = entry
    _G["net"] = bool(p.get("net"))
    mb = int(p.get("memory_mb") or 0)
    if mb > 0:
        try:
            import resource

            lim = mb << 20
            resource.setrlimit(resource.RLIMIT_AS, (lim, lim))
        except (ImportError, ValueError, OSError):
            pass  # not enforceable on this platform (macOS): the host timeout still applies
    import importlib.util  # noqa: F401  (import before the hook locks reads down)
    import traceback  # noqa: F401
    import random  # noqa: F401
    import math  # noqa: F401
    import difflib  # noqa: F401

    roots = set()
    for r in [sys.prefix, sys.base_prefix, sys.exec_prefix, sys.base_exec_prefix] + list(sys.path):
        if r and os.path.isdir(r):
            roots.add(_real(r))
    roots.add(os.path.dirname(entry))
    _G["roots"] = sorted(roots)
    sys.dont_write_bytecode = True
    sys.addaudithook(_hook)
    spec = importlib.util.spec_from_file_location("kiln_user_plugin", entry)
    if spec is None or spec.loader is None:
        raise PluginError("E_LOAD", "cannot load %s" % entry, "entry must be a .py file")
    mod = importlib.util.module_from_spec(spec)
    try:
        spec.loader.exec_module(mod)
    except SyntaxError as e:
        raise PluginError("E_LOAD", "SyntaxError: %s" % e.msg, "%s:%s" % (os.path.basename(entry), e.lineno))
    except PluginError:
        raise
    except BaseException as e:
        raise PluginError("E_LOAD", "%s: %s" % (type(e).__name__, e), _where(sys.exc_info()[2]))
    _G["mod"] = mod
    ops = sorted(n for n, v in vars(mod).items() if callable(v) and not n.startswith("_")
                 and getattr(v, "__module__", None) == "kiln_user_plugin")
    return {"abi": ABI, "ops": ops}


def _normalize(r):
    if isinstance(r, Edits):
        return r.result()
    if r is None:
        return {"edits": []}
    if isinstance(r, list):
        return {"edits": r}
    if isinstance(r, dict):
        return r
    raise PluginError("E_OUTPUT", "operator returned %s" % type(r).__name__, "return an Edits, a list of edits or a dict")


def _call(p):
    mod = _G["mod"]
    op = p.get("op", "run")
    fn = getattr(mod, op, None)
    if not callable(fn):
        raise PluginError("E_NOT_FOUND", "no function '%s' in %s" % (op, os.path.basename(_G["entry"])),
                          "def %s(scene, args): ..." % op)
    _G["assets"] = set(_real(a) for a in p.get("assets", []))
    root = p.get("root")
    if root and os.path.isdir(root):
        os.chdir(root)
    return _normalize(fn(Scene(p.get("scene") or {}), p.get("args") or {}))


class Particles:
    """What `def op(p, args)` gets each step: rows per particle (p.pos[i] = [x, y, z], p.life[i], ...), p.n, p.id,
    p.time, p.dt, p.seed, p.objects[name] (3x4 matrix, row by row), p.near[i] (distance, direction to the nearest
    body). Change them in place; p.kill(i) removes one, p.emit(...) adds one. Module globals keep their values."""

    def __init__(self, q):
        self.n = len(q["id"])
        self.id, self.time, self.dt, self.frame, self.seed = q["id"], q["time"], q["dt"], q["frame"], q["seed"]
        self.objects, self.near = q["objects"], q["near"]
        self._names = list(q["arrays"])
        for k, v in q["arrays"].items():
            setattr(self, k, v)

    def kill(self, i):
        self.life[i] = 0.0

    def emit(self, pos, vel=(0, 0, 0), life=1.0, size=0.02, color=(1, 1, 1), glow=0.0, opacity=1.0, spin=0.0,
             user=(0, 0, 0, 0)):
        new = {"pos": list(pos), "vel": list(vel), "age": 0.0, "life": life, "spin": spin, "turn": 0.0, "size": size,
               "color": list(color), "glow": glow, "opacity": opacity, "user": list(user)}
        for k in self._names:
            getattr(self, k).append(new[k])

    def rand(self, i, channel=0):
        """0..1, the same for a particle's whole life."""
        h = (self.id[i] * 0x9E3779B1 ^ (channel + 1) * 0x85EBCA77 ^ self.seed * 0xC2B2AE3D) & 0xFFFFFFFF
        h = ((h ^ h >> 15) * 0x2C1B3C6D) & 0xFFFFFFFF
        h = ((h ^ h >> 12) * 0x297A2D39) & 0xFFFFFFFF
        return ((h ^ h >> 15) & 0xFFFFFF) / float(1 << 24)


def _op(p, name):
    fn = getattr(_G["mod"], name, None)
    return fn if callable(fn) else None


def _particles(q):
    fn = _op(q, q["op"])
    p = Particles(q)
    fn(p, q["args"])
    return {"n": len(p.pos), "arrays": {k: getattr(p, k) for k in p._names}}


def _particles_init(q):
    if _op(q, q["op"]) is None:
        raise PluginError("E_NOT_FOUND", "no function '%s' in %s" % (q["op"], os.path.basename(_G["entry"])),
                          "def %s(p, args): ..." % q["op"])
    fn = _op(q, q["op"] + "_init")
    return (fn(q["args"]) if fn else None) or {}


def _serve():
    import kiln_plugin  # noqa: F401  (registered below)

    rpc = os.fdopen(os.dup(1), "w", encoding="utf-8")
    os.dup2(2, 1)  # plugin prints go to stderr, never into the RPC channel
    sys.stdout = sys.stderr
    for line in sys.stdin:
        try:
            req = json.loads(line)
        except ValueError:
            continue
        rid, method = req.get("id"), req.get("method")
        params = req.get("params") or {}
        try:
            if method == "init":
                res = _init(params)
            elif method == "call":
                res = _call(params)
            elif method == "particles":
                res = _particles(params)
            elif method == "particles_init":
                res = _particles_init(params)
            elif method == "ping":
                res = "pong"
            else:
                raise PluginError("E_PLUGIN", "unknown method %r" % method)
            out = json.dumps({"jsonrpc": "2.0", "id": rid, "result": res}, separators=(",", ":"), allow_nan=False)
        except BaseException as e:  # noqa: B902 (report everything, incl. SystemExit)
            if isinstance(e, KeyboardInterrupt):
                raise
            if isinstance(e, PluginError):
                code, msg, hint = e.code, e.msg, e.hint
            elif isinstance(e, MemoryError):
                code, msg, hint = "E_MEMORY", "plugin ran out of memory", "process less at once or raise [limits] memory_mb"
            elif isinstance(e, ValueError) and "JSON compliant" in str(e):
                code, msg, hint = "E_OUTPUT", "edit contains NaN or infinity", "check the math"
            elif isinstance(e, PermissionError) and str(e).startswith("kiln:"):
                code, msg, hint = "E_CAP", str(e)[6:], _where(sys.exc_info()[2])
            else:
                code, msg, hint = "E_PLUGIN", "%s: %s" % (type(e).__name__, e), _where(sys.exc_info()[2])
            err = {"code": -32000, "message": msg[:500], "data": {"code": code, "msg": msg[:500], "hint": hint}}
            out = json.dumps({"jsonrpc": "2.0", "id": rid, "error": err}, separators=(",", ":"))
        rpc.write(out + "\n")
        rpc.flush()


if __name__ == "__main__":
    sys.modules.setdefault("kiln_plugin", sys.modules["__main__"])
    if sys.argv[1:2] == ["serve"]:
        _serve()

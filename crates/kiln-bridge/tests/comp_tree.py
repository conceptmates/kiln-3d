# Structural parity: every kiln-comp parity case built by bref.build (the Blender reference tree) and by
# kiln_rt.comp_graph from kiln-bridge's spec must match socket for socket.
#   blender -b --factory-startup --python check.py -- <worktree> <comp_spec bin>
import bpy, sys, os, json, math, subprocess, types
argv = sys.argv[sys.argv.index("--") + 1:]
WT, SPEC = argv[0], argv[1]
sys.path.insert(0, os.path.join(WT, "crates/kiln-comp/parity"))
from cases import CASES, DEBUG
src = open(os.path.join(WT, "crates/kiln-bridge/py/kiln_rt.py")).read()
start = src.index("def _sock(")
end = src.index("_LA_POINTERS = {")
S = types.SimpleNamespace(sc=bpy.context.scene)
warns = []
ns = {"bpy": bpy, "S": S, "W": warns.append, "A": lambda m: None}
exec(src[start:end], ns)

def ref_build(case):
    tree = bpy.data.node_groups.new("ref", "CompositorNodeTree")
    tree.interface.new_socket(name="Image", in_out="OUTPUT", socket_type="NodeSocketColor")
    rl = tree.nodes.new("CompositorNodeRLayers")
    out = tree.nodes.new("NodeGroupOutput")
    sock = ns["_sock"]
    nodes = []
    for t, ins, props, links in case["nodes"]:
        n = tree.nodes.new(t)
        for k, v in props.items():
            if k not in ("curves", "tone"):
                setattr(n, k, v)
        if "curves" in props:
            m = n.mapping
            if "tone" in props:
                m.tone = props["tone"]
            for ci, pts in props["curves"].items():
                cv = m.curves[ci]
                while len(cv.points) > 2:
                    cv.points.remove(cv.points[-1])
                cv.points[0].location = pts[0]
                cv.points[1].location = pts[-1]
                for p in pts[1:-1]:
                    cv.points.new(*p)
            m.update()
        for k, v in ins.items():
            sock(n.inputs, k).default_value = tuple(v) if isinstance(v, (list, tuple)) else v
        for k, s in links.items():
            if s == "render":
                o = rl.outputs["Image"]
            elif isinstance(s, tuple):
                o = sock(nodes[s[0]].outputs, s[1])
            else:
                o = [x for x in nodes[s].outputs if x.enabled][0] if False else None
                for ident in ("Image", "Result_Color", "Mask", "Result", "Vector", "Value"):
                    if o is None:
                        o = next((x for x in nodes[s].outputs if x.identifier == ident), None)
            tree.links.new(o, sock(n.inputs, k))
        nodes.append(n)
    last = sock(nodes[-1].outputs, case["out"]) if "out" in case else None
    if last is None:
        for ident in ("Image", "Result_Color", "Mask", "Result", "Vector", "Value"):
            last = last or next((x for x in nodes[-1].outputs if x.identifier == ident), None)
    tree.links.new(last, out.inputs[0])
    return tree

def desc(tree):
    rows = []
    real = [n for n in tree.nodes if n.bl_idname not in ("CompositorNodeRLayers", "NodeGroupOutput")]
    idx = {n.name: i for i, n in enumerate(real)}
    for n in real:
        d = {"type": n.bl_idname}
        for p in n.bl_rna.properties:
            if p.is_readonly or p.identifier in ("name", "label", "location", "location_absolute", "width", "height", "select", "hide", "mute", "show_options", "show_preview", "show_texture", "use_custom_color", "color", "parent", "warning_propagation", "color_tag"):
                continue
            try:
                v = getattr(n, p.identifier)
            except Exception:
                continue
            if isinstance(v, (bool, int, float, str)):
                d["p." + p.identifier] = v
        if hasattr(n, "mapping") and n.mapping:
            m = n.mapping
            d["tone"] = m.tone
            d["extend"] = m.extend
            d["curves"] = [[tuple(round(c, 5) for c in pt.location) for pt in cv.points] for cv in m.curves]
        for s in n.inputs:
            if not s.enabled:
                continue
            if s.is_linked:
                l = s.links[0]
                fr = "render" if l.from_node.bl_idname == "CompositorNodeRLayers" else idx[l.from_node.name]
                d["i." + s.identifier] = ("link", fr, l.from_socket.identifier)
            elif hasattr(s, "default_value"):
                v = s.default_value
                if isinstance(v, str):
                    d["i." + s.identifier] = v
                    continue
                try:
                    v = tuple(round(float(x), 5) for x in v)
                except TypeError:
                    v = round(v, 5) if isinstance(v, float) else v
                d["i." + s.identifier] = v
        rows.append(d)
    out = [n for n in tree.nodes if n.bl_idname == "NodeGroupOutput"][0]
    l = out.inputs[0].links[0]
    rows.append({"out": (idx.get(l.from_node.name, "render"), l.from_socket.identifier)})
    return rows

bad = 0
allc = dict(CASES); allc.update(DEBUG)
for name, case in allc.items():
    spec = json.loads(subprocess.run([SPEC], input=case["kiln"], capture_output=True, text=True, check=True).stdout)
    a = desc(ref_build(case))
    ns["comp_graph"](spec)
    b = desc(S.sc.compositing_node_group)
    diffs = []
    for i, (x, y) in enumerate(zip(a, b)):
        for k in sorted(set(x) | set(y)):
            if x.get(k) != y.get(k):
                diffs.append(f"node{i}.{k}: ref={x.get(k)!r} kiln={y.get(k)!r}")
    if len(a) != len(b):
        diffs.append(f"node count {len(a)} vs {len(b)}")
    if diffs or warns:
        bad += 1
        print("DIFF", name, diffs[:6], warns[:3])
    warns.clear()
print(f"checked {len(allc)} cases, {bad} differ")

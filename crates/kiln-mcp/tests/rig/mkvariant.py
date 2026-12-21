# character_anim with its armature as kiln rig lines (joint objects and the glTF skin removed)
import os, re, sys
src, rig, out = sys.argv[1:4]
os.makedirs(out, exist_ok=True)
for f in ("scene.glb", "tex"):
    p = os.path.join(out, f)
    if not os.path.exists(p):
        os.symlink(os.path.join(src, f), p)
rl = open(rig).read().splitlines()
bones = {l.split()[1].split(".", 1)[1] for l in rl if l.startswith("bone ")}
bp = {}
for l in rl:
    if l.startswith("# boneparent "):
        w = l.split()
        bp[w[2]] = (w[3], w[4], " ".join(w[5:]))
lines = []
for l in open(os.path.join(src, "scene.kiln")).read().splitlines():
    w = l.split()
    if l.startswith("obj ") and w[1] in bones:
        continue
    if l.startswith("skin "):
        continue
    if l.startswith("obj ") and w[1] in bp:
        arm, bone, xf = bp[w[1]]
        keep = [x for x in w[2:] if not re.match(r"(parent|pos|rot|scale)=", x)]
        l = " ".join(["obj", w[1]] + keep + [f"parent={arm}", f"bone={bone}", xf.replace(" scale=1,1,1", "")])
    if l.startswith("obj ") and " skin=" in l:
        sk = re.search(r" skin=(\S+)", l).group(1)
        l = l.replace(f" skin={sk}", f" armature={sk}")
    lines.append(l)
lines += [l for l in rl if not l.startswith("#")]
open(os.path.join(out, "scene.kiln"), "w").write("\n".join(lines) + "\n")
print(len(lines), "lines")

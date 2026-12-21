# SPDX-License-Identifier: GPL-3.0-or-later
import json, sys
for f in sys.argv[1:]:
    R = json.load(open(f))
    for A in R["armatures"]:
        print(f, A["name"], A["solver"], "bones", len(A["bones"]), "cons", [(c["bone"], c["type"]) for c in A["cons"]],
              "curves", None if A["curves"] is None else len(A["curves"]))
    for M in R["meshes"]:
        print("  mesh", M["name"], M["armature"], M["parent_bone"], "verts", len(M["rest"]) // 3, "keys", len(M["keys"]),
              "key_curves", None if M["key_curves"] is None else len(M["key_curves"]), "pv", M["preserve_volume"])
    print("  objects", list(R["objects"]), "ocons", [d["owner"] for d in R["object_cons"]])

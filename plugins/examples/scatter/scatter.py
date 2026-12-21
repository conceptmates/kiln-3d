# SPDX-License-Identifier: GPL-3.0-or-later
"""scatter: put `count` linked copies of `source` on top of `target`, deterministic per seed."""
import math
import random

from kiln_plugin import Edits, PluginError


def scatter(scene, args):
    src, tgt = scene[args["source"]], scene[args["target"]]
    if tgt.bbox is None or src.bbox is None:
        bad = tgt if tgt.bbox is None else src
        raise PluginError("E_ARG", "'%s' has no mesh bounds" % bad.name, "source and target must be mesh objects")
    rng = random.Random(args["seed"])
    (px, py, pz), lo, hi = src.pos, src.min, src.max
    # Footprint radius around the origin (any z rotation stays inside the target).
    r = max(abs(lo[0] - px), abs(hi[0] - px), abs(lo[1] - py), abs(hi[1] - py))
    if args["rotate"]:
        r *= math.sqrt(2.0)
    inset = r + args["margin"]
    tlo, thi = tgt.min, tgt.max
    x0, x1 = tlo[0] + inset, thi[0] - inset
    y0, y1 = tlo[1] + inset, thi[1] - inset
    if x0 > x1:
        x0 = x1 = (tlo[0] + thi[0]) / 2.0
    if y0 > y1:
        y0 = y1 = (tlo[1] + thi[1]) / 2.0
    z = thi[2] + (pz - lo[2])  # bottom of each copy rests on the target's top
    e = Edits(scene)
    for _ in range(args["count"]):
        x, y = rng.uniform(x0, x1), rng.uniform(y0, y1)
        rx, ry, rz = src.rot
        if args["rotate"]:
            rz += rng.uniform(0.0, 2.0 * math.pi)
        e.duplicate(src, pos=(x, y, z), rot=(rx, ry, rz))
    e.log("scatter: %d x %s on %s (seed %d)" % (args["count"], src.name, tgt.name, args["seed"]))
    return e

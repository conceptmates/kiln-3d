# Writes the .vdb files next to it, with the OpenVDB in Blender: blender -b --python-exit-code 1 -P vdb.py
import os

import openvdb as vdb

here = os.path.dirname(os.path.abspath(__file__))


def grids(half):
    d = vdb.FloatGrid(0.0)
    a = d.getAccessor()
    for x in range(-12, 13):
        for y in range(-12, 13):
            for z in range(-12, 13):
                v = min(1.2 - (x * x + y * y + z * z) ** 0.5 / 10, 1.0)
                if v > 1e-9:
                    a.setValueOn((x, y, z), v)
    d.name = "density"
    t = vdb.FloatGrid(0.0)
    a = t.getAccessor()
    for x in range(8):
        for y in range(8):
            for z in range(8):
                a.setValueOn((x, y, z), x + 100 * y + 10000 * z)
    t.name = "temperature"
    for g in (d, t):
        g.transform = vdb.createLinearTransform([[0.1, 0, 0, 0], [0, 0.1, 0, 0], [0, 0, 0.1, 0], [1, 2, 3, 1]])
        g.saveFloatAsHalf = half
    d.prune()
    return [d, t]


vdb.write(os.path.join(here, "blosc.vdb"), grids(False))
vdb.write(os.path.join(here, "half.vdb"), grids(True))

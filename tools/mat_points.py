#!/usr/bin/env python3
"""Reference points for the CPU interpreter of material graphs (crates/kiln-mat/tests/cases.txt): what Cycles renders for
the cases of mat_parity.py, no GPU needed. Needs numpy (the Python in Blender has it).
Usage: mat_points.py WORKDIR BLENDER MAT_NODES"""
import os, subprocess, sys
import numpy as np

here = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, here)
import mat_parity as mp

work, blender, nodes = sys.argv[1:4]
os.makedirs(work, exist_ok=True)
open(work + '/cases.kiln', 'w').write(mp.scene())
open(work + '/nodes.py', 'w').write(subprocess.check_output([nodes, work + '/cases.kiln'], text=True))
r = subprocess.run([blender, '-b', '--factory-startup', '--python-exit-code', '3', '-P', here + '/mat_parity.py', '--',
                    os.path.abspath(work), here + '/../crates/kiln-bridge/py'], capture_output=True, text=True)
if r.returncode:
    sys.exit((r.stdout + r.stderr)[-2500:])
d = np.load(work + '/blender.npz')
side, N = int(d['side']), mp.N
rng = np.random.default_rng(1)
lines = []
for (i, (name, src)) in enumerate(mp.CASES.items()):
    t = (slice(i // side * N, (i // side + 1) * N), slice(i % side * N, (i % side + 1) * N))
    val, pos = d['val'][t][..., :3], d['pos'][t]
    # not beside a jump: there the last digit of the position decides
    jump = np.zeros((N, N))
    for a, b in ((0, 1), (0, -1), (1, 1), (1, -1)):
        jump = np.maximum(jump, np.abs(val - np.roll(val, b, a)).max(2))
    inner = [(y, x) for y in range(2, N - 2) for x in range(2, N - 2)]
    inner = [inner[k] for k in rng.permutation(len(inner))[:60]]
    pick = sorted(inner, key=lambda p: jump[p])[:30]
    pick = [pick[k] for k in rng.permutation(len(pick))[:6]]
    pre = 'clamp_c = abs(fract(obj*0.31+(0.1,0.4,0.7))); ' if 'clamp_c' in src else ''
    nums = ' '.join(f'{x:.7g}' for p in pick for x in (*pos[p], *val[p]))
    lines.append(f'{name}\t{pre}emit = {src}\t{nums}')
os.makedirs(here + '/../crates/kiln-mat/tests', exist_ok=True)
open(here + '/../crates/kiln-mat/tests/cases.txt', 'w').write('\n'.join(lines) + '\n')
print(len(lines), 'cases')

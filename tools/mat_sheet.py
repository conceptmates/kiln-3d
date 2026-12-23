#!/usr/bin/env python3
"""One sheet of materials: `mat_sheet.py scene OUT.kiln [looks.kiln]` writes a scene with a ball in front of a panel per
material (the starter library, or every `mat` of looks.kiln); `mat_sheet.py ssim REF.png A.png N` prints SSIM per cell."""
import os, re, sys

LIB = 'bark moss marble planks bricks rust brushed weave feather asphalt lava hologram'.split()
COLS = 4
# HDRI=file: something to reflect (Blender's own CC0 studio lights will do); without it a plain grey-blue world
WORLD = f'world hdri="{os.environ["HDRI"]}" strength=1' if os.environ.get('HDRI') else 'world color=0.35,0.4,0.5 strength=0.6'


def scene(out, looks=None):
    if looks:
        src = open(looks).read()
        mats, names = src, re.findall(r'^mat (\S+)', src, re.M)
    else:
        names = LIB
        mats = '\n'.join(f'mat {n} {n}()' for n in names)
    cols = min(COLS, len(names))
    rows = -(-len(names) // cols)
    o = ['kiln 1', 'scene sheet', 'timeline fps=24 frames=0..47', f'render res={cols * 320}x{rows * 320} spp=256', WORLD, mats,
         'mat zz_wall base=0.18,0.18,0.18 rough=0.9', 'mesh wall cube size=1 mat=zz_wall', f'obj Wall mesh=wall pos=0,0.75,0 scale={cols * 2},0.05,{rows * 2}']
    for i, n in enumerate(names):
        x, z = i % cols - (cols - 1) / 2, (rows - 1) / 2 - i // cols
        o += [f'mesh b_{n} sphere r=0.3 seg=96 rings=48 mat={n}', f'mesh p_{n} cube size=0.84 mat={n}',
              f'obj Ball_{n} mesh=b_{n} pos={x + 0.12:g},-0.2,{z - 0.12:g} rot=0,0,25',
              f'obj Panel_{n} mesh=p_{n} pos={x:g},0.6,{z:g} scale=1,0.2,1']
    o += [f'cam Cam ortho={max(cols, rows):g} pos=0,-6,0 rot=90,0,0', f'light Key area power={90 * rows:g} pos=-3,-4,3.5 rot=52,0,-36 size=1.5,1.5',
          'light Rim point power=60 radius=0.3 pos=3.5,-2,-1.5']
    open(out, 'w').write('\n'.join(o) + '\n')
    print(' '.join(names))


def cells(ref, a, names):
    import numpy as np
    import sssim  # next to this file
    r, b = sssim.load(ref)[::-1], sssim.load(a)[::-1]
    v = []
    for i, n in enumerate(names):
        c = (slice(i // COLS * 320, (i // COLS + 1) * 320), slice(i % COLS * 320, (i % COLS + 1) * 320))
        v.append((sssim.ssim(r[c], b[c]), n, float(np.abs(r[c] - b[c]).mean())))
    print(f'mean {sum(x[0] for x in v) / len(v):.4f}  ' + '  '.join(f'{n} {s:.4f}/{d:.3f}' for s, n, d in v))


if __name__ == '__main__':
    scene(*sys.argv[2:]) if sys.argv[1] == 'scene' else cells(sys.argv[2], sys.argv[3], sys.argv[4:] or LIB)

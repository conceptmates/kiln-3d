#!/usr/bin/env python3
"""Material graph nodes against real Blender: every function evaluated by the GPU interpreter and by Cycles at the same
points. Usage: mat_parity.py WORKDIR BLENDER MAT_NODES MAT_EVAL [KILN_RT_DIR]
One Blender run: a grid of tilted quads, one per case, each emitting its expression; a second render of the same samples
gives the exact object position of every pixel, which the interpreter then evaluates. Prints max / mean error per case."""
import json, os, struct, subprocess, sys

P = 'obj*0.7'
CASES = {
    'math1': f'vec(sin({P}.x*3), cos(obj.y*3), tan(obj.z))*0.2+0.5'.replace(f'{P}.x', 'obj.x*0.7'),
    'pow_log': 'vec(abs(obj.x)^1.7, log(abs(obj.y)+0.1), sqrt(obj.z))*0.2+0.5',
    'exp_inv': 'vec(exp(obj.x), invsqrt(obj.y), atan2(obj.x, obj.y))*0.1+0.5',
    'minmax': 'vec(min(obj.x, obj.y), max(obj.x, obj.z), obj.x < obj.y)*0.2+0.5',
    'smin_cmp': 'vec(smin(obj.x, obj.y, 0.5), smax(obj.x, obj.z, 0.4), compare(obj.x, obj.y, 0.3))*0.2+0.5',
    'rounding': 'vec(round(obj.x*2), trunc(obj.y*2), mod(obj.z, 0.7))*0.1+0.5',
    'sign_ceil': 'vec(sign(obj.x), ceil(obj.y*2), sign(obj.z)*floor(obj.x*3))*0.1+0.5',
    'wrap_ping': 'vec(wrap(obj.x, 0.6, -0.4), pingpong(obj.y, 0.5), snap(obj.z, 0.3))*0.2+0.5',
    'inverse_trig': 'vec(asin(obj.x*0.5), acos(obj.y*0.5), atan(obj.z))*0.2+0.5',
    'hyperbolic': 'vec(sinh(obj.x), cosh(obj.y), tanh(obj.z))*0.1+0.5',
    'vec_ops1': 'normalize(cross(obj, (1,0.5,0.2)))*0.4+0.5',
    'vec_ops2': 'reflect(obj, (0.3,0.2,1))*0.1+0.5',
    'vec_ops3': 'refract(normalize(obj), (0,0,1), 0.8)*0.4+0.5',
    'vec_ops4': 'vec(dot(obj, (1,2,3)), length(obj), distance(obj, (1,0,0)))*0.05+0.5',
    'vec_ops5': 'project(obj, (1,2,0.5))*0.1+faceforward((0.1,0.2,0.3), obj, (0,0,1))+0.5',
    'vec_math': 'fract(abs(obj)*1.7)*0.5+wrap(obj, 1, 0)*0.2+snap(obj, 0.25)*0.05+fmod(obj, 0.5)*0.1+obj%0.3*0.1+0.3',
    'mapping': 'mapping(obj, loc=(0.1,0.2,0.3), rot=(20,40,60), scale=(1,2,0.5))*0.1+0.5',
    'rotate': 'rotate(obj, (1,1,0.3), 50)*0.1+0.5',
    'map_linear': 'vec(map(obj.x, -1, 1, 0.1, 0.9), map(obj.y, -1, 1, type=smooth), map(obj.z, -1, 1, type=smoother))',
    'map_stepped': 'vec(map(obj.x, -2, 2, 0, 1, type=stepped, steps=5), map(obj.y, -1, 1, 0, 1, clamp=0)*0.2+0.5, 0)',
    'map_vec': 'map(obj, (-1,-2,-1), (1,2,2), 0, 1)',
    'hsv': 'hsv(clamp_c, hue=0.7, sat=1.3, val=0.8, fac=0.9)',
    'gamma_bri': 'gamma(clamp_c, 2.2)*0.5+bricon(clamp_c, 0.1, 0.3)*0.4',
    'invert_bw': 'invert(clamp_c, 0.7)*0.5+bw(clamp_c)*0.4',
    'to_from_hsv': 'to_hsv(clamp_c)*0.5+from_hsv(clamp_c)*0.5',
    'ramp_linear': 'ramp(obj.x*0.3+0.5, 0.1:#102030, 0.4:#a05020, 0.9:#fff)',
    'ramp_constant': 'ramp(obj.x*0.3+0.5, 0:#102030, 0.4:#a05020, 0.7:#fff, interp=constant)',
    'ramp_ease': 'ramp(obj.x*0.3+0.5, 0.1:#102030, 0.4:#a05020, 0.9:#fff, interp=ease)',
    'ramp_cardinal': 'ramp(obj.x*0.3+0.5, 0.1:#102030, 0.4:#a05020, 0.9:#fff, interp=cardinal)',
    'ramp_bspline': 'ramp(obj.x*0.3+0.5, 0.1:#102030, 0.4:#a05020, 0.9:#fff, interp=bspline)',
    'curve': 'vec(curve(obj.x*0.3+0.5, 0:0, 0.3:0.7, 0.6:0.4, 1:1), curve(obj.y*0.3+0.5, 0:0.2, 1:0.8), 0)',
    'noise_1d': 'noise(obj, 3, detail=3, w=obj.x, dim=1).color',
    'noise_2d': 'noise(obj, 3, detail=3.5, distort=0.4, dim=2).color',
    'noise_3d': 'noise(obj, 4, detail=5, rough=0.6, lac=2.2).color',
    'noise_3d_dist': 'noise(obj, 2, detail=2, distort=1.5).color',
    'noise_4d': 'noise(obj, 3, detail=2.5, distort=0.3, w=1.7).color',
    'noise_raw': 'noise(obj, 3, detail=4, norm=0)*0.3+0.5',
    'noise_multi': 'noise(obj, 3, detail=4.5, type=multi)*0.3',
    'noise_hybrid': 'noise(obj, 3, detail=4.5, type=hybrid, offset=0.6, gain=1.2)*0.2',
    'noise_ridged': 'noise(obj, 3, detail=4, type=ridged, offset=1, gain=2)*0.3',
    'noise_hetero': 'noise(obj, 3, detail=3.5, type=hetero, offset=0.4)*0.2',
    'voro_f1': 'voronoi(obj, 3).color*0.5+voronoi(obj, 3)*0.5',
    'voro_pos': 'voronoi(obj, 2).pos*0.1+0.5',
    'voro_f2': 'voronoi(obj, 3, feature=f2, detail=2, norm=1)*0.5+voronoi(obj, 3, feature=f2).color*0.4',
    'voro_smooth': 'voronoi(obj, 3, feature=smooth, smooth=0.7).color*0.5+voronoi(obj, 3, feature=smooth, smooth=0.7)*0.4',
    'voro_edge': 'voronoi(obj, 3, feature=edge, detail=1.5, norm=1)*vec(1,1,1)',
    'voro_radius': 'voronoi(obj, 3, feature=radius)*vec(1,1,1)',
    'voro_manhattan': 'voronoi(obj, 3, metric=manhattan, rand=0.8)*0.5+voronoi(obj, 3, metric=chebychev).color*0.4',
    'voro_minkowski': 'voronoi(obj, 3, metric=minkowski, exp=1.5)*vec(1,1,1)',
    'voro_2d': 'voronoi(obj, 3, dim=2).color*0.5+voronoi(obj, 3, dim=2, detail=1.4)*0.4',
    'voro_4d': 'voronoi(obj, 3, w=0.7).color*0.5+voronoi(obj, 3, w=0.7)*0.4',
    'voro_1d': 'voronoi(obj, 3, w=obj.x, dim=1).color*0.5+voronoi(obj, 3, w=obj.x, dim=1)*0.4',
    'wave_bands': 'vec(wave(obj, 1), wave(obj, 1, dir=diagonal, profile=saw), wave(obj, 1, dir=z, profile=tri, phase=1))',
    'wave_rings': 'vec(wave(obj, 1, type=rings, dir=y, distort=2, detail=3), wave(obj, 1, type=rings, dir=spherical), 0)',
    'magic': 'magic(obj, 1.3, distort=1.2, depth=5)*0.5+0.2',
    'gradients': 'vec(gradient(obj*0.4), gradient(obj*0.4, type=quadratic), gradient(obj*0.4, type=easing))',
    'gradients2': 'vec(gradient(obj*0.4, type=radial), gradient(obj*0.4, type=spherical), gradient(obj*0.4, type=diagonal))',
    'checker': 'checker(obj, #a05020, #102030, 2.3)',
    'brick': 'brick(obj, #a05020, #602010, #ccc, scale=1.7, size=0.03, smooth=0.4, bias=0.1, squash=0.7, sfreq=3)',
    'brick_fac': 'brick(obj, scale=1.7, size=0.03, smooth=0.4, offset=0.3, freq=3).fac*vec(1,1,1)',
    'loop_break': '0; z = vec(0,0,0); n = 0; for i in 0..12 { z = vec(z.x*z.x-z.y*z.y+obj.x*0.6, 2*z.x*z.y+obj.y*0.6, 0); if dot(z,z) > 4 { break }; n += 1 }; emit = vec3(n/12)',
    'if_else': '0; if obj.x > 0 && obj.y < 1 || obj.z > 1.2 { k = obj.x*0.3; emit = vec3(k) } else if obj.y > 0 { emit = vec(0.1,0.5,0.9) } else { emit = vec3(0.2) }',
    'own_fn': '0; fn ring(p, r=0.8) { d = abs(length(p)-r); return d < 0.3 ? 1-d*3 : d*0.2 }; emit = vec(ring(obj), ring(obj, 1.6), smoothstep(-1, 1, obj.x))',
    'white': 'white(floor(obj*4)+0.5).color*0.5+white(floor(obj*4), w=3)*0.4+white(floor(obj*4), dim=2)*0.1',
}
for i, b in enumerate(['mix', 'add', 'multiply', 'subtract', 'screen', 'divide', 'difference', 'darken', 'lighten', 'overlay', 'dodge',
                       'burn', 'soft', 'linear', 'exclusion', 'hue', 'saturation', 'value', 'color']):
    CASES['mix_' + b] = f'mix(clamp_c, #a0c040, 0.7, mode={b})*0.4+0.3'
N = 32  # pixels per tile side


def scene():
    # `clamp_c`: a varied colour inside 0..1
    m = [f'mat {n} {{ clamp_c = abs(fract(obj*0.31+(0.1,0.4,0.7))); emit = {e} }} base=0,0,0 specular=0'.replace('clamp_c = abs(fract(obj*0.31+(0.1,0.4,0.7))); ', '')
         if 'clamp_c' not in e else f'mat {n} {{ clamp_c = abs(fract(obj*0.31+(0.1,0.4,0.7))); emit = {e} }} base=0,0,0 specular=0' for n, e in CASES.items()]
    return 'kiln 1\nscene parity\n' + '\n'.join(m) + '\nmat zz_pos { emit = obj*0.1+0.5 } base=0,0,0 specular=0\n'


def in_blender():
    import bpy, numpy as np
    work, rt = sys.argv[sys.argv.index('--') + 1:][:2]
    sys.path.insert(0, rt)
    import kiln_rt
    bpy.ops.wm.read_factory_settings(use_empty=True)
    sc = bpy.context.scene
    exec(open(work + '/nodes.py').read(), {'mat_graph': kiln_rt.mat_graph, 'True': True, 'False': False, 'None': None})
    names = list(CASES)
    side = int(np.ceil(len(names) ** 0.5))
    obs = []
    for i, n in enumerate(names):
        me = bpy.data.meshes.new(n)
        me.from_pydata([(x, y, 0.45 * x + 0.3 * y + 0.37) for x, y in ((-2, -2), (2, -2), (2, 2), (-2, 2))], [], [(0, 1, 2, 3)])
        o = bpy.data.objects.new(n, me)
        o.location = (i % side * 4, i // side * 4, 0)
        sc.collection.objects.link(o)
        me.materials.append(bpy.data.materials['kiln:' + n])
        obs.append(o)
    cam = bpy.data.objects.new('c', bpy.data.cameras.new('c'))
    cam.data.type, cam.data.ortho_scale = 'ORTHO', side * 4
    cam.location = (side * 2 - 2, side * 2 - 2, 20)
    sc.collection.objects.link(cam)
    sc.camera = cam
    r = sc.render
    r.engine, r.resolution_x, r.resolution_y, r.resolution_percentage = 'CYCLES', side * N, side * N, 100
    r.image_settings.file_format, r.image_settings.color_depth, r.image_settings.exr_codec = 'OPEN_EXR', '32', 'ZIP'
    r.use_compositing = r.use_sequencer = False
    c = sc.cycles
    c.device, c.samples, c.use_denoising, c.use_adaptive_sampling, c.max_bounces, c.seed = 'CPU', 1, False, False, 0, 0
    c.pixel_filter_type, c.sample_clamp_direct, c.sample_clamp_indirect = 'BOX', 0, 0
    r.threads_mode, r.threads = 'FIXED', 4

    def shot(f):
        r.filepath = f
        bpy.ops.render.render(write_still=True)
        im = bpy.data.images.load(f)
        im.colorspace_settings.name = 'Non-Color'
        a = np.empty(side * N * side * N * 4, np.float32)
        im.pixels.foreach_get(a)
        return a.reshape(side * N, side * N, 4)
    val = shot(work + '/val.exr')
    for o in obs:
        o.data.materials[0] = bpy.data.materials['kiln:zz_pos']
    pos = (shot(work + '/pos.exr')[..., :3] - 0.5) * 10
    np.savez(work + '/blender.npz', val=val, pos=pos, side=side)


def main():
    import numpy as np
    work, blender, nodes, ev = sys.argv[1:5]
    rt = sys.argv[5] if len(sys.argv) > 5 else os.path.join(os.path.dirname(os.path.abspath(__file__)), '../crates/kiln-bridge/py')
    os.makedirs(work, exist_ok=True)
    kf = work + '/cases.kiln'
    open(kf, 'w').write(scene())
    open(work + '/nodes.py', 'w').write(subprocess.check_output([nodes, kf], text=True))
    r = subprocess.run([blender, '-b', '--factory-startup', '--python-exit-code', '3', '-P', os.path.abspath(__file__), '--', os.path.abspath(work), os.path.abspath(rt)],
                       capture_output=True, text=True)
    if r.returncode:
        sys.exit((r.stdout + r.stderr)[-2500:])
    d = np.load(work + '/blender.npz')
    side = int(d['side'])
    tiles = [(slice(i // side * N, (i // side + 1) * N), slice(i % side * N, (i % side + 1) * N)) for i in range(len(CASES))]
    pts = np.zeros((len(CASES) + 1, N * N, 8), np.float32)
    for i, t in enumerate(tiles):
        pts[i, :, :3] = d['pos'][t].reshape(-1, 3)
        pts[i, :, 6] = 1
    pts.tofile(work + '/pts.f32')
    subprocess.check_call([ev, kf, work + '/pts.f32', work + '/out.f32'])
    out = np.fromfile(work + '/out.f32', np.float32).reshape(len(CASES) + 1, N * N, 4)[..., :3]
    res = {}
    for i, n in enumerate(CASES):
        # emission below 0 is black in both
        e = np.abs(np.maximum(out[i], 0) - np.maximum(d['val'][tiles[i]][..., :3].reshape(-1, 3), 0)).max(1)
        res[n] = [float(e.max()), float(np.percentile(e, 99)), float(e.mean())]
    flat = [n for i, n in enumerate(CASES) if d['val'][tiles[i]][..., :3].std() < 0.01]
    if flat:
        print('test nothing (flat):', *flat)
    json.dump(res, open(work + '/parity.json', 'w'), indent=1)
    bad = {n: r for n, r in res.items() if r[1] > 2e-3}
    print(f'{len(res)} cases, {len(res) - len(bad)} within 0.002 at p99; worst max {max(r[0] for r in res.values()):.4f}')
    for n, r in sorted(res.items(), key=lambda x: -x[1][1])[:int(os.environ.get("TOP", 25))]:
        print(f'{n:16s} max {r[0]:.5f}  p99 {r[1]:.5f}  mean {r[2]:.6f}')


if __name__ == '__main__':
    in_blender() if 'bpy' in sys.modules or '--python' in sys.argv or '-P' in sys.argv else main()

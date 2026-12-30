# SPDX-License-Identifier: GPL-3.0-or-later
"""kiln_server: warm Blender session for kiln-bridge.

    blender -b --factory-startup --python kiln_server.py -- <socket> [<one-shot request json>]

Protocol: one JSON object per line each way. Requests {"id", "op", ...}; replies {"id", "ok", "ms", ...}.
  exec   {"code", "capture"?, "ns"?}      run compiled bpy calls in the kiln_rt namespace -> {"log", "warn", "result"?}
                                          (capture: also return print()/stderr output as "stdout", last 8 KB)
                                          (a snippet may set RESULT to return a JSON value)
                                          (ns="run": a user snippet, run in its own fresh namespace with
                                           bpy, C, D, math, Vector, Matrix, Euler, S and K = kiln_rt; any
                                           kiln_rt global it rebinds is restored afterwards)
  render {"engine","spp","frames","out"}  render frames to PNG -> {"frame_ms", "files", "devices"|"gpu"}
  ping   {}                               -> {"blender", "pid"}
  quit   {}
<socket> is the path of a Unix socket, or `tcp:<port>:<word>` on this computer; the word is said first.
Without a socket path the request file is run once (cold mode) and the reply is printed as `KILN_REPLY {...}`.
"""
import contextlib, io, json, os, socket, sys, time, traceback

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import bpy  # noqa: E402
import kiln_rt as K  # noqa: E402

LOG_CAP = 200


def _run_ns():
    """A fresh namespace for a user snippet, so it can never rebind the runtime's own names."""
    import math
    from mathutils import Euler, Matrix, Quaternion, Vector
    return {'__builtins__': __builtins__, '__name__': '__kiln_run__', 'bpy': bpy, 'C': bpy.context,
            'D': bpy.data, 'math': math, 'os': os, 'Vector': Vector, 'Matrix': Matrix, 'Euler': Euler,
            'Quaternion': Quaternion, 'S': K.S, 'K': K}


def _exec(code, req):
    if req.get('ns') != 'run':
        exec(code, K.__dict__)
        return None
    keep = {k: v for k, v in K.__dict__.items() if not k.startswith('__')}
    g = _run_ns()
    try:
        exec(code, g)
    finally:
        for k, v in keep.items():
            if K.__dict__.get(k) is not v:
                K.__dict__[k] = v
    return g


def handle(req):
    op = req.get('op')
    t = time.perf_counter()
    out = {'id': req.get('id'), 'ok': True}
    try:
        if op == 'exec':
            K.S.log, K.S.warn = [], []
            K.__dict__.pop('RESULT', None)
            code = compile(req['code'], '<kiln>', 'exec')
            g = None
            if req.get('capture'):
                cap = io.StringIO()
                try:
                    with contextlib.redirect_stdout(cap), contextlib.redirect_stderr(cap):
                        g = _exec(code, req)
                finally:
                    out['stdout'] = cap.getvalue()[-8000:]
            else:
                g = _exec(code, req)
            ns = g if g is not None else K.__dict__
            if 'RESULT' in ns:
                r = ns.pop('RESULT')
                try:
                    json.dumps(r)
                    out['result'] = r
                except TypeError:
                    out['result'] = repr(r)[:4000]
            out['log'] = K.S.log[:LOG_CAP]
            out['warn'] = K.S.warn[:LOG_CAP]
            out['n_log'], out['n_warn'] = len(K.S.log), len(K.S.warn)
        elif op == 'render':
            out.update(K.render_frames(req['engine'], int(req['spp']), [int(f) for f in req['frames']],
                                       req['out'], req.get('pattern', 'frame_%04d.png'), req.get('layers') or ()))
        elif op == 'ping':
            out['blender'] = bpy.app.version_string
            out['pid'] = os.getpid()
        elif op == 'quit':
            out['bye'] = True
        else:
            raise ValueError('unknown op %r' % op)
    except Exception as e:
        tb = traceback.format_exc().strip().splitlines()
        out['ok'] = False
        out['error'] = {'kind': type(e).__name__, 'msg': str(e)[:500], 'trace': tb[-6:]}
        out['warn'] = K.S.warn[:LOG_CAP]
    out['ms'] = round((time.perf_counter() - t) * 1000, 2)
    return out


def serve(path):
    if path.startswith('tcp:'):
        _, port, word = path.split(':')
        s = socket.create_connection(('127.0.0.1', int(port)))
        s.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
        s.sendall(word.encode())
    else:
        s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        s.connect(path)
    f = s.makefile('rwb', buffering=0)
    hello = {'id': 0, 'ok': True, 'op': 'hello', 'blender': bpy.app.version_string, 'pid': os.getpid()}
    f.write((json.dumps(hello) + '\n').encode())
    buf = b''
    while True:
        line = f.readline()
        if not line:
            break
        req = json.loads(line)
        rep = handle(req)
        f.write((json.dumps(rep) + '\n').encode())
        if req.get('op') == 'quit':
            break
    s.close()


def main():
    argv = sys.argv[sys.argv.index('--') + 1:] if '--' in sys.argv else []
    if argv and argv[0] != '-':
        serve(argv[0])
    elif len(argv) > 1:
        reqs = json.load(open(argv[1]))
        for req in reqs:
            rep = handle(req)
            print('KILN_REPLY ' + json.dumps(rep), flush=True)
            if not rep['ok']:
                break


main()

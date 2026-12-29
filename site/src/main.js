// The moving parts of the front page. No libraries. Every part draws only while it is on the screen.
const D = document, $ = (s, e = D) => e.querySelector(s), $$ = (s, e = D) => [...e.querySelectorAll(s)];
const root = D.documentElement; let still = !root.classList.contains('move');   // the head of the page sets it: scripts run and motion is welcome. Without it the style shows the finished pictures
const clamp = (x, a = 0, b = 1) => Math.min(b, Math.max(a, x)), mix = (a, b, t) => a + (b - a) * t;
const step = (a, b, x) => { const t = clamp((x - a) / (b - a)); return t * t * (3 - 2 * t); };
const mouse = { x: innerWidth / 2, y: innerHeight / 2, t: -1e9, type: '' };
let vw = innerWidth, vh = innerHeight;

/* one clock for all parts */
const parts = [];
const part = (el, frame, first) => { const s = { el, frame, first, p: 0, near: false }; parts.push(s); return s; };
const measure = () => { vw = D.documentElement.clientWidth; vh = innerHeight; for (const s of parts) if (s.drifts) s.el.style.transform = 'none'; for (const s of parts) { const r = s.el.getBoundingClientRect(); s.top = r.top + scrollY; s.h = r.height; } };
let last = 0;
const loop = now => {
  const dt = Math.min(.05, (now - last) / 1000 || .016), y = scrollY; last = now;
  for (const s of parts) {
    const t = clamp((y - s.top) / Math.max(1, s.h - vh)), near = y + vh * 2 > s.top && y < s.top + s.h + vh;
    if (near && !s.near) { s.near = true; s.p = t; s.first?.(); }
    const on = y + vh > s.top - 40 && y < s.top + s.h + 40; if (!on) { s.p = t; if (s.on) s.off?.(); s.on = false; continue; }
    s.on = true; s.p += (t - s.p) * (1 - Math.exp(-dt * 11)); if (Math.abs(t - s.p) < 1e-4) s.p = t;
    s.frame(s.p, dt, now, s);
  }
  requestAnimationFrame(loop);
};
addEventListener('pointermove', e => { mouse.x = e.clientX; mouse.y = e.clientY; mouse.t = performance.now(); mouse.type = e.pointerType; }, { passive: true });
addEventListener('pointerdown', e => { mouse.x = e.clientX; mouse.y = e.clientY; mouse.t = performance.now(); mouse.type = e.pointerType; }, { passive: true });

const shown = i => new Promise(r => { if (i.complete) r(); else i.onload = i.onerror = r; }).then(() => new Promise(r => requestAnimationFrame(() => setTimeout(r, 30))));   // the picture is on the screen
const picture = src => new Promise((ok, no) => { const i = new Image(); i.decoding = 'async'; i.onload = () => (i.decode ? i.decode() : Promise.resolve()).then(() => ok(i), () => ok(i)); i.onerror = no; i.src = src; });
const program = async (gl, frag) => {   // the browser builds it beside the page where it can, so scrolling stays smooth
  const mk = (t, src) => { const s = gl.createShader(t); gl.shaderSource(s, src); gl.compileShader(s); gl.attachShader(p, s); return s; }, p = gl.createProgram(), beside = gl.getExtension('KHR_parallel_shader_compile');
  mk(gl.VERTEX_SHADER, '#version 300 es\nout vec2 q;void main(){vec2 v=vec2(gl_VertexID&1,gl_VertexID>>1)*2.;q=vec2(v.x,1.-v.y);gl_Position=vec4(v*2.-1.,0,1);}');
  const f = mk(gl.FRAGMENT_SHADER, '#version 300 es\nprecision highp float;precision highp int;in vec2 q;out vec4 o;\n' + frag); gl.linkProgram(p);
  while (beside && !gl.isContextLost() && !gl.getProgramParameter(p, beside.COMPLETION_STATUS_KHR)) await new Promise(r => setTimeout(r, 16));
  if (!gl.getProgramParameter(p, gl.LINK_STATUS)) throw Error(gl.getShaderInfoLog(f) || gl.getProgramInfoLog(p)); gl.useProgram(p);
  const at = { use: () => gl.useProgram(p) }; return new Proxy({}, { get: (_, k) => k in at ? at[k] : at[k] = gl.getUniformLocation(p, k) });
};
const cover = (A, a, ox = .5, oy = .5) => A > a ? [1, a / A, 0, (1 - a / A) * oy] : [A / a, 1, (1 - A / a) * ox, 0];   // screen place * xy + zw = picture place

/* ---------- the gates: Kiln drew them with the lantern at many places, the page adds up its pictures ---------- */
// Light adds up. So a part of this picture and a part of that one is the true picture for a lantern between their places, and every shadow in it is Kiln's own.
// A picture is kept as its brightness (all pixels) and its colour (every second pixel), the way the file has it. That is a third of the memory
const SPLIT = `
uniform sampler2D uP;uniform int uK;
void main(){vec3 c=texture(uP,vec2(q.x,1.-q.y)).rgb;float y=dot(c,vec3(.299,.587,.114));o=uK==0?vec4(y):vec4((c.b-y)*.564+.5,(c.r-y)*.713+.5,0,1);}`;
const GATES = `
precision mediump sampler2DArray;
uniform sampler2D uDay,uFar,uCut,uLan;uniform sampler2DArray uY,uC;uniform vec2 uW[5],uRes;uniform vec4 uFit,uL;uniform int uN;uniform float uA,uPow,uFire,uDone,uBack,uEnd;
vec3 lin(vec3 c){return mix(c/12.92,pow((c+.055)/1.055,vec3(2.4)),step(.04045,c));}
vec3 srgb(vec3 c){return mix(c*12.92,1.055*pow(max(c,1e-5),vec3(1./2.4))-.055,step(.0031308,c));}
void main(){
  vec2 u=q*uFit.xy+uFit.zw,w=clamp(u,0.,1.);vec3 c=vec3(0),warm=vec3(1.,.64,.32)*uPow;
  for(int i=0;i<uN;i++){vec3 p=vec3(w,uW[i].x);float y=texture(uY,p,-.4).r;vec2 k=texture(uC,p,-.4).rg-.5;c+=uW[i].y*(exp2(9.*max(vec3(y+1.402*k.y,y-.344*k.x-.714*k.y,y+1.772*k.x),0.))-1.);}
  c*=warm/64.;
  // the day comes in from the far end. The night is the same day, much darker and colder
  float a=smoothstep(uFire-.2,uFire+.2,texture(uFar,w).r);
  c+=2.*lin(texture(uDay,w,-.4).rgb)*mix(vec3(.0275,.0375,.06),vec3(1),a)*mix(vec3(1),vec3(1.2,.93,.72),2.*a*(1.-a));
  // the lantern, its cord and the light in the air around it. m: place seen from the lantern, 1 = its radius
  vec2 m=(u-uL.xy)*vec2(1.,1./uA)/uL.z,z=vec2(cos(uL.w),sin(uL.w));m=vec2(z.x*m.x+z.y*m.y,z.x*m.y-z.y*m.x);
  float r=dot(m,m),px=uFit.x/uRes.x/uL.z,near=texture(uCut,vec2(w.x,w.y*.5)).r,word=texture(uCut,vec2(w.x,.5+w.y*.5)).r*uBack,hid=1.-(1.-near)*(1.-word);
  c+=warm*(.10/(1.+r*.55)+.02/(1.+r*.02))*(1.-.8*a)*(1.-.75*hid);
  vec2 t=m*vec2(.390625,.3125)+vec2(.5,.55);float in1=step(0.,min(t.x,t.y))*step(max(t.x,t.y),1.);
  vec4 L=texture(uLan,vec2(clamp(t.x,0.,1.)*.5,t.y))*in1,E=texture(uLan,vec2(clamp(t.x,0.,1.)*.5+.5,t.y))*in1;
  float cord=smoothstep(.02+px,max(.02-px,0.),abs(m.x))*step(m.y,-1.6)*min(1.,.03/px),A=max(L.a,cord)*(1.-hid);
  c=c*(1.-A)+(1.-hid)*(lin(L.rgb)*vec3(1.,.74,.42)*1.45*uPow*(.55+1.5*exp(-1.5*dot(m,m)))+lin(E.rgb)*(.04+a));
  // like film: what is too bright turns white slowly
  float k=mix(.5,.7,uDone);c=mix(c,k+(1.-k)*(1.-exp((k-c)/(1.-k))),step(k,c));c=mix(c,vec3(.00212),smoothstep(.84,1.,u.y)*uEnd);
  o=vec4(srgb(c)+(fract(52.9829189*fract(dot(gl_FragCoord.xy,vec2(.06711056,.00583715))))-.5)/255.,1);}`;
// the camera of the scene, and the places of the lantern in metres (scenes/places.js)
const EYE = [-.053723, -1.988266, 1.361988], TURN = [[.999733, -.017838, .014663], [-.011145, .183386, .982978], [-.020223, -.982879, .183138]];
const SETS = {
  l: { a: 1920 / 1012, t: [.9004, .47459], w: 1920, h: 1012, n: 25, rest: [-.0671, -1, 1.367], pane: -1.15 },
  p: { a: 1080 / 2048, t: [.25027, .47459], w: 772, h: 1464, n: 16, round: [[-.0682, .7, 1.1987], [-.26, .60, 1.10], [-.45, .56, .96], [-.42, .55, .80], [-.18, .54, .74], [.10, .54, .78], [.36, .56, .86], [.52, .62, 1.02], [.44, .74, 1.24], [.26, .93, 1.38], [.12, 1.10, 1.22], [-.04, 1.14, 1.02], [-.24, 1.13, .98], [-.42, 1.08, 1.14], [-.34, .95, 1.36], [-.17, .78, 1.32]] } };
const dot = (a, b) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const see = (S, p) => { const d = p.map((x, i) => x - EYE[i]), z = -dot(TURN[2], d); return [.5 + dot(TURN[0], d) / z / S.t[0] / 2, .5 - dot(TURN[1], d) / z / S.t[1] / 2, z]; };   // a place in the scene -> where the picture has it, and how far away
const reach = (S, u, v, y) => { const r = EYE.map((_, i) => TURN[0][i] * (u * 2 - 1) * S.t[0] + TURN[1][i] * (1 - v * 2) * S.t[1] - TURN[2][i]), k = (y - EYE[1]) / r[1]; return [EYE[0] + r[0] * k, EYE[2] + r[2] * k]; };   // and back, on the pane at depth y
const along = (P, s) => { const n = P.length, i = Math.floor(s), t = s - i, q = [-1, 0, 1, 2].map(k => P[(i + k + n) % n]); return [0, 1, 2].map(j => { const [a, b, c, d] = q.map(p => p[j]); return b + .5 * t * (c - a + t * (2 * a - 5 * b + 4 * c - d + t * (3 * (b - c) + d - a))); }); };   // a smooth way through the places
const pixels = src => window.createImageBitmap ? fetch(src).then(r => { if (!r.ok) throw Error(src); return r.blob(); }).then(b => createImageBitmap(b, { colorSpaceConversion: 'none', premultiplyAlpha: 'none' })).catch(() => picture(src)) : picture(src);   // unpacked beside the page
function gates(sec) {
  const cv = $('canvas', sec), hint = $('.hint', sec), text = $('.hero-text', sec), stage = $('.stage', sec); if (still) return;
  const dead = () => { ready = false; cv.classList.remove('on'); sec.classList.add('dead'); };   // no lantern to move: the picture under it is the same one, standing still
  const gl = cv.getContext('webgl2', { antialias: false, alpha: false, depth: false, powerPreference: 'high-performance' }); let ready = false; if (!gl) { still = true; root.classList.remove('move'); dead(); return; }
  cv.addEventListener('webglcontextlost', dead); if (navigator.connection?.saveData) return dead();
  let split, draw, all, kind = '', S, born = 0, scale = Math.min(devicePixelRatio || 1, 1.5), was = 0, fine = false, n = 0, from = 0, last = 0, W = 0, H = 0, T = 0, fit;
  const front = $('picture img', sec), fb = gl.createFramebuffer(), phone = matchMedia('(pointer: coarse)').matches, lamp = { x: 0, z: 0, s: 0, lean: 0, swing: 0, u: 0, v: 0 }, old = [], MIP = gl.LINEAR_MIPMAP_LINEAR;
  const keep = (unit, kind, min) => { gl.deleteTexture(old[unit]); gl.activeTexture(gl.TEXTURE0 + unit); gl.bindTexture(kind, old[unit] = gl.createTexture()); for (const [k, v] of [[gl.TEXTURE_MIN_FILTER, min], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(kind, k, v); };
  const flat = (unit, img, one, mip) => { keep(unit, gl.TEXTURE_2D, mip ? MIP : gl.LINEAR); gl.pixelStorei(gl.UNPACK_COLORSPACE_CONVERSION_WEBGL, gl.NONE); gl.texImage2D(gl.TEXTURE_2D, 0, one ? gl.R8 : gl.RGBA8, one ? gl.RED : gl.RGBA, gl.UNSIGNED_BYTE, img); if (mip) gl.generateMipmap(gl.TEXTURE_2D); };
  const stack = (unit, kind, w, h) => { keep(unit, gl.TEXTURE_2D_ARRAY, gl.LINEAR); gl.texParameteri(gl.TEXTURE_2D_ARRAY, gl.TEXTURE_MAX_LEVEL, 2); gl.texStorage3D(gl.TEXTURE_2D_ARRAY, 3, kind, w, h, S.n); };
  const add = (i, img) => {
    flat(6, img); split.use(); gl.uniform1i(split.uP, 6); gl.bindFramebuffer(gl.FRAMEBUFFER, fb);
    for (const k of [0, 1]) { gl.framebufferTextureLayer(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, old[4 + k], 0, i); gl.viewport(0, 0, S.w >> k, S.h >> k); gl.uniform1i(split.uK, k); gl.drawArrays(gl.TRIANGLES, 0, 3); }
    gl.bindFramebuffer(gl.FRAMEBUFFER, null); img.close?.();
  };
  const load = async k => {
    kind = k; ready = all = false; await shown(front); if (!draw) [split, draw] = await Promise.all([SPLIT, GATES].map(x => program(gl, x))); if (kind !== k) return;
    const s = k === 'l' && innerWidth * scale > 2300 ? { ...SETS.l, w: 2560, h: 1350, dir: 'l2' } : SETS[k], m = x => pixels(`/m/gate-${/^.\d/.test(x) && s.dir || k}${x}.webp`), [day, far, lan, first, cut] = await Promise.all([m('-day'), m('-far'), pixels('/m/lantern.webp'), m('/00'), k === 'p' && m('-cut')]); if (kind !== k) return;
    S = s; flat(0, day, false, true); flat(1, far, true); if (cut) flat(2, cut, true); else { keep(2, gl.TEXTURE_2D, gl.LINEAR); gl.texImage2D(gl.TEXTURE_2D, 0, gl.R8, 1, 1, 0, gl.RED, gl.UNSIGNED_BYTE, new Uint8Array(1)); } flat(3, lan, false, true);
    stack(4, gl.R8, s.w, s.h); stack(5, gl.RG8, s.w >> 1, s.h >> 1); add(0, first);
    draw.use(); ['uDay', 'uFar', 'uCut', 'uLan', 'uY', 'uC'].forEach((x, i) => gl.uniform1i(draw[x], i)); gl.uniform1f(draw.uA, s.a);
    if (k === 'l') { const [u, v] = see(s, s.rest);[s.x, s.z] = [lamp.x, lamp.z] = reach(s, u, v, s.pane); } lamp.s = 0; lamp.u = see(s, s.rest || s.round[0])[0];
    size(); ready = true; born ||= performance.now();
    const more = Array.from({ length: s.n - 1 }, (_, i) => { const get = () => m(`/${String(i + 1).padStart(2, 0)}`); return get().catch(() => new Promise(r => setTimeout(r, 2500)).then(get)).catch(() => 0); });   // the other places, one a frame, so scrolling stays smooth. What got lost on the way is asked for once more
    for (let i = 1; i < s.n; i++) { const img = await more[i - 1]; if (kind !== k) return; if (!img) return dead(); add(i, img); await new Promise(requestAnimationFrame); }
    for (const i of [4, 5]) { gl.activeTexture(gl.TEXTURE0 + i); gl.bindTexture(gl.TEXTURE_2D_ARRAY, old[i]); gl.generateMipmap(gl.TEXTURE_2D_ARRAY); gl.texParameteri(gl.TEXTURE_2D_ARRAY, gl.TEXTURE_MIN_FILTER, MIP); } gl.deleteTexture(old[6]); all = performance.now();
  };
  const size = () => {
    const r = stage.getBoundingClientRect(); W = r.width; H = r.height; T = text.offsetTop; const w = Math.round(W * scale), h = Math.round(H * scale); if (cv.width !== w || cv.height !== h) { cv.width = w; cv.height = h; }
    if (S) fit = W / H < S.a && kind === 'p' ? [1, S.a / (W / H), 0, 0] : cover(W / H, S.a, .5, .46);
  };
  // a slow graphics card gets fewer pixels. If they do not help, the browser draws 30 a second to save power, so all pixels again. Still far too slow: the picture that stands still
  const top = scale, weigh = now => {
    if (now - last > 1500) { from = now; n = 0; } last = now; n++; if (fine || now - from < 900 || n < 4) return;
    const ms = (now - from) / n, idle = was && ms > was * .88; from = now; n = was = 0;
    if (ms < 26) return; if (idle && ms < 45) { fine = true; scale = top; size(); } else if (idle || scale <= .7) { if (ms > 45) dead(); } else { was = ms; scale = Math.max(.7, scale * .75); size(); }
  };
  const pick = () => { const k = innerWidth / innerHeight < 1.32 ? 'p' : 'l'; if (k !== kind) load(k).catch(dead); else size(); };
  front.loading = 'eager'; addEventListener('resize', pick); pick();
  part(sec, (p, dt, now, me) => {
    if (!ready) return; const age = (now - born) / 1000, seen = p * (me.h / vh - 1), free = all ? (now - all) / 1000 : -1;   // seen: screens scrolled
    const fire = step(.10, .92, seen), quiet = (now - mouse.t) / 1000, follow = free > .2 && fire < .02 && quiet < (mouse.type === 'mouse' ? 7 : 2.5), alone = free > 2.5 && fire < .02;
    const Z = 1 + (kind === 'p' ? .025 : .12) * step(0, 1.3, seen), F = [fit[0] / Z, fit[1] / Z, fit[2] + fit[0] * (1 - 1 / Z) / 2, fit[3] + fit[1] * (1 - 1 / Z) * (kind === 'p' ? .34 : .5)];
    const mu = clamp(mouse.x / W) * F[0] + F[2], mv = clamp(mouse.y / H) * F[1] + F[3]; let at, far, mixes, back = 0;
    if (kind === 'l') {   // on a pane in front of the word. At rest it hangs nearer to it, as the dot of the i
      let x = S.x + .010 * Math.sin(age * .9), z = S.z, rate = 3.4;
      if (follow) { [x, z] = reach(S, mu, mv, S.pane); rate = 7; } else if (phone && alone) { const a = (free - 2.5) * .42; x = S.x + .06 * Math.sin(a * .5) + .44 * Math.sin(a); z = S.z - .16 + .16 * Math.cos(a * 1.63); rate = 2.2; }
      const e = 1 - Math.exp(-dt * rate); lamp.x += (clamp(x, -.63, .57) - lamp.x) * e; lamp.z += (clamp(z, .87, 1.53) - lamp.z) * e;
      const rest = 1 - step(0, .2, Math.hypot(lamp.x - S.x, lamp.z - S.z)), i = clamp((lamp.x + .63) / .24, 0, 4.999), j = clamp((1.53 - lamp.z) / .22, 0, 2.999), a = Math.floor(i), b = Math.floor(j), s = i - a, t = j - b, g = 1 + b * 6 + a;
      at = see(S, [lamp.x, S.pane, lamp.z]); far = mix(at[2], see(S, S.rest)[2], rest); mixes = [[0, rest], [g, (1 - rest) * (1 - s) * (1 - t)], [g + 1, (1 - rest) * s * (1 - t)], [g + 6, (1 - rest) * (1 - s) * t], [g + 7, (1 - rest) * s * t]];
    } else {              // on a round trip about the word: down its face, over it and back behind it
      const P = S.round, n = P.length; let go = 0;
      if (follow) { let best = 9; for (let s = 0; s < n; s += .125) { const c = see(S, along(P, s)), d = Math.hypot(c[0] - mu, (c[1] - mv) / S.a) + (s > 9 && s < 14 ? .06 : 0); if (d < best) { best = d; go = s; } } go = ((go - lamp.s + n * 1.5) % n) - n / 2; go = clamp(go * 5, -7, 7) * dt; }
      else if (alone) go = dt * (.62 + .5 * step(7, 9, lamp.s) * (1 - step(14, 16, lamp.s))) * step(2.5, 4, free); else if (fire > .02) go = clamp((((-lamp.s + n * 1.5) % n) - n / 2) * 3, -5, 5) * dt;
      lamp.s = (lamp.s + go + n) % n; const s = Math.floor(lamp.s) % n, t = lamp.s - Math.floor(lamp.s), q = along(P, lamp.s); at = see(S, q); far = at[2]; back = q[1] > .94 ? 1 : 0; mixes = [[s, 1 - t], [(s + 1) % n, t]];
    }
    mixes = mixes.filter(x => x[1] > .002);
    const v = clamp((at[0] - lamp.u) / Math.max(dt, .004), -3, 3); lamp.u = at[0]; lamp.swing += (v - lamp.v) * 1.1 + ((.012 * Math.sin(age * 1.3) - lamp.lean) * 42 - lamp.swing * 2.6) * dt; lamp.v = v; lamp.lean = clamp(lamp.lean + lamp.swing * dt, -.4, .4);   // it hangs on a cord: when it sets off or stops, it swings
    const r = .055 / far / S.t[0] / 2, hot = 1 + .03 * Math.sin(age * 6.1) * Math.sin(age * 13.7), u = draw;
    gl.viewport(0, 0, cv.width, cv.height); u.use(); gl.uniform2fv(u.uW, mixes.flat()); gl.uniform1i(u.uN, mixes.length); gl.uniform2f(u.uRes, cv.width, cv.height); gl.uniform4f(u.uFit, ...F); gl.uniform4f(u.uL, at[0], at[1], r, lamp.lean);
    gl.uniform1f(u.uPow, 1.1 * hot * (1 - .75 * step(.55, .95, seen))); gl.uniform1f(u.uFire, mix(1.24, -.24, fire)); gl.uniform1f(u.uDone, fire); gl.uniform1f(u.uBack, back); gl.uniform1f(u.uEnd, kind === 'p' ? 1 : 0); gl.drawArrays(gl.TRIANGLES, 0, 3);
    if (!cv.classList.contains('on')) cv.classList.add('on');
    const first = see(S, S.rest || S.round[0]), sx = (first[0] - F[2]) / F[0] * W, sy = (first[1] - F[3]) / F[1] * H, sr = .055 / first[2] / S.t[0] / 2 / F[0] * W;   // the hint stays where the lantern hung first
    const beam = (.58 - F[3]) / F[1] * H, room = kind === 'p' ? T - beam : 99;   // on a phone it stands between the beam and the text
    hint.style.transform = kind === 'p' ? `translate(${W / 2}px,${Math.min(beam + .055 / F[1] * H, beam + room / 2 - 11)}px) translateX(-50%)` : `translate(${sx - sr * .5}px,${sy - sr * 2.6}px) translateX(-100%)`; hint.style.opacity = free > .4 && !me.moved && room > 44 ? 1 : 0; if (follow && free > 1.2 && quiet < .3) me.moved = true;
    sec.classList.toggle('lit', seen > .16); sec.classList.toggle('fired', seen > .88 && seen < (vw < 900 ? 1.24 : 1.36));   // gone before the next section slides over it
    if (free > 1) weigh(now);
  });
}

/* ---------- text goes in, a picture comes out ---------- */
function vase(sec) {
  const cv = $('canvas', sec), x = cv.getContext('2d', { alpha: false }), pre = $('.code pre', sec), box = $('.code', sec), [vf, vh_, vg] = $$('.vars b', sec), small = innerWidth < 900, N = 72, pics = []; let drawn = -1, run = 0; if (still) return;
  const draw = i => { let k = i; while (k > 0 && !pics[k]) k--; const im = pics[k]; if (!im || k === drawn) return; drawn = k; x.drawImage(im, 0, 0, cv.width, cv.height); };
  const show = (p, me) => {
    const f = clamp(Math.round(mix(0, N - 1, clamp((p - .06) / .80))), 0, N - 1), t = f / 71, heat = step(.22, .46, t) * (1 - step(.52, .74, t)), done = step(.5, .66, t); draw(f);
    vf.textContent = f; vh_.textContent = heat.toFixed(2); vg.textContent = done.toFixed(2); vh_.style.color = heat > .02 ? `color-mix(in oklab,#f3f2ee,#ff6a1f ${Math.round(heat * 100)}%)` : '';
    pre.style.transform = `translate3d(0,${-run * clamp((p - .02) / .84)}px,0)`; sec.classList.toggle('done', t > .74);
  };
  const s = part(sec, p => show(p), async () => {
    cv.width = small ? 560 : 1000; cv.height = small ? 630 : 1125; run = Math.max(0, pre.scrollHeight - box.clientHeight * .82); const dir = small ? 'vase-s' : 'vase';
    const get = async i => { pics[i] = await picture(`/m/${dir}/${String(i).padStart(2, '0')}.webp`).catch(() => null); if (i === 0) { drawn = -1; draw(0); } };
    await get(0); const order = [...Array(N).keys()].sort((a, b) => (a % 8 ? a % 4 ? a % 2 ? 3 : 2 : 1 : 0) - (b % 8 ? b % 4 ? b % 2 ? 3 : 2 : 1 : 0)); for (let i = 1; i < N; i += 8) await Promise.all(order.slice(i, i + 8).map(get)).then(() => { drawn = -1; });
  });
  addEventListener('resize', () => { run = Math.max(0, pre.scrollHeight - box.clientHeight * .82); });
}

/* ---------- films start when they come near and rest when they are gone ---------- */
const films = new IntersectionObserver(es => es.forEach(e => {
  const v = e.target; if (e.isIntersecting) { if (v.dataset.small && innerWidth < 900) { v.src = v.dataset.small; delete v.dataset.small; } v.play().catch(() => {}); } else v.pause();
}), { rootMargin: '60% 0px' });

/* ---------- Tokyo through the door ---------- */
function tokyo(sec) {
  const win = $('.win', sec), v = $('video', sec), h = $('h2', sec); if (still) return;
  part(sec, p => {
    const small = vw < 900, o = step(.08, .56, p), e = o * o * (3 - 2 * o), a = small ? [(h.offsetTop + h.offsetHeight + 22) / vh * 98, 14, 0, 14] : [13, 6.5, 0, 59.5];   // where the door stands: from the top, right, bottom, left in %
    const T = a[0] / 100 * vh * 1.02 * (1 - e), R = a[1] / 100 * vw * (1 - e), L = a[3] / 100 * vw * (1 - e), r = (vw - (a[1] + a[3]) / 100 * vw) / 2 * (1 - step(.55, 1, e));
    win.style.clipPath = e > .999 ? 'none' : `inset(${T}px ${R}px 0px ${L}px round ${r}px ${r}px 0 0)`;
    const x = small ? 0 : mix(15.5, 0, e); v.style.transform = `translate3d(${x}vw,${mix(small ? 12 : 5, 0, e)}vh,0) scale(${mix(small ? .82 : .92, 1, e)})`; v.style.filter = e > .985 ? 'none' : `grayscale(${1 - step(.25, .95, e)})`;
    h.style.transform = `translate3d(0,${small ? 0 : -p * vh * .16}px,0)`; sec.classList.toggle('open', p > .56);
  });
}

/* ---------- the mole's glasses: the film is a blur, only the lenses see it sharp ---------- */
const LENS = `
uniform sampler2D uV; uniform vec4 uFit; uniform vec2 uRes; uniform vec3 uA,uB; uniform float uOpen,uAsp,uJoin;
vec3 soft(vec2 u){vec3 s=vec3(0);float a=.4;for(int i=0;i<22;i++){float r=sqrt((float(i)+.5)/22.)*.034;a+=2.39996;s+=textureLod(uV,u+vec2(cos(a),sin(a)*uAsp)*r,3.6).rgb;}return s/22.;}
void main(){
  vec2 f=q*uRes,u=q*uFit.xy+uFit.zw;float da=distance(f,uA.xy)/uA.z,db=distance(f,uB.xy)/uB.z;float K=.001+.4*uJoin,w1=clamp(.5+.5*(db-da)/K,0.,1.),d=mix(db,da,w1)-K*w1*(1.-w1);vec3 E=da<db?uA:uB;float px=1.5/E.z;
  vec3 far=soft(u);far=mix(vec3(dot(far,vec3(.3,.55,.15))),far,uOpen)*mix(.46,1.,uOpen);
  vec2 c=mix(E.xy,(uA.xy+uB.xy)*.5,uJoin)/uRes*uFit.xy+uFit.zw;float bend=mix(.93+.10*pow(min(d,1.),5.)*(1.-uJoin),1.,uOpen);vec3 near=textureLod(uV,c+(u-c)*bend,0.).rgb;
  near*=1.-.30*smoothstep(.80,1.,d)*(1.-uJoin);vec2 e=mix(f-uB.xy,f-uA.xy,w1)/E.z;near+=(1.-uJoin)*.045*smoothstep(.10,.0,abs(dot(e,vec2(.77,.64))+.34))*smoothstep(1.,.7,d);
  vec3 col=mix(near,far,smoothstep(1.-px,1.+px,d));
  float w=.052,rim=smoothstep(1.-px,1.+px,d)*smoothstep(1.+w+px,1.+w-px,d),an=atan(e.y,e.x),round_=sqrt(max(0.,1.-pow((d-1.-w*.5)/(w*.5),2.)));
  float sh=.16+.9*pow(.5+.5*cos(an*2.+1.1),6.)+.5*pow(.5+.5*cos(an-2.3),10.);
  // the bridge between the lenses
  vec2 m=(uA.xy+uB.xy)*.5,g=(f-m)/uA.z;float gap=(uB.x-uA.x)/uA.z*.5-1.,br=length(g-vec2(0,.02))-gap*1.18;float bridge=smoothstep(px,-px,abs(br)-.026)*step(g.y,.0)*step(1.0,d);
  float metal=max(rim*round_,bridge*.8)*(1.-uOpen);col=mix(col,vec3(sh)*vec3(1.,.97,.92),clamp(max(rim,bridge)*(1.-uOpen),0.,1.)*step(.001,metal+rim));
  o=vec4(col,1);}`;
function mole(sec) {
  const cv = $('canvas', sec), v = $('video', sec), stage = $('.stage', sec); if (still) return; const open = p => sec.classList.toggle('open', p > .66);
  let gl, u, have = false, fresh = true, gone = false, W, H, scale; const pos = { x: .62, y: .42 }, a = 16 / 9, lost = () => { gone = cv.hidden = true; }; cv.addEventListener('webglcontextlost', lost);
  const start = async () => {
    gl = cv.getContext('webgl2', { antialias: false, alpha: false, depth: false }); if (!gl) return lost();
    gl.bindTexture(gl.TEXTURE_2D, gl.createTexture()); for (const [k, w] of [[gl.TEXTURE_MIN_FILTER, gl.LINEAR_MIPMAP_LINEAR], [gl.TEXTURE_MAG_FILTER, gl.LINEAR], [gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE], [gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE]]) gl.texParameteri(gl.TEXTURE_2D, k, w);
    size(); addEventListener('resize', size); const i = await picture(v.poster); u = await program(gl, LENS); if (!have) put(i);
  };
  const put = src => { gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, gl.RGBA, gl.UNSIGNED_BYTE, src); gl.generateMipmap(gl.TEXTURE_2D); have = true; };
  const size = () => { const r = stage.getBoundingClientRect(); W = r.width; H = r.height; scale = Math.min(devicePixelRatio || 1, 1.5); cv.width = Math.round(W * scale); cv.height = Math.round(H * scale); gl.viewport(0, 0, cv.width, cv.height); };
  const next = () => { fresh = true; v.requestVideoFrameCallback?.(next); }; v.requestVideoFrameCallback?.(next);
  part(sec, (p, dt, now, me) => {
    open(p); if (gone || !u) return; if (v.readyState >= 2 && (fresh || !v.requestVideoFrameCallback)) { put(v); fresh = false; } if (!have) return;
    const box = stage.getBoundingClientRect(), follow = now - mouse.t < 2600 && mouse.y > box.top && mouse.y < box.bottom, b = now / 1000; let tx = .655 + .09 * Math.sin(b * .43), ty = .315 + .045 * Math.sin(b * .71 + 1); if (vw < 900) { tx = .5 + .07 * Math.sin(b * .43); ty = .36 + .08 * Math.sin(b * .71 + 1); }
    if (follow) { tx = mouse.x / W; ty = (mouse.y - box.top) / H; } const e = 1 - Math.exp(-dt * (follow ? 6.5 : 1.6)); pos.x += (tx - pos.x) * e; pos.y += (ty - pos.y) * e;
    const o = step(.34, .74, p), R = Math.min(W * (vw < 900 ? .205 : .128), H * .30) * scale, big = Math.hypot(cv.width, cv.height), r = R * Math.pow(big / R * 1.2, o * o), gap = R * 1.17 * (1 - o), x = pos.x * cv.width, y = pos.y * cv.height, f = cover(W / H, a, .5, .5);
    gl.uniform4f(u.uFit, ...f); gl.uniform2f(u.uRes, cv.width, cv.height); gl.uniform3f(u.uA, x - gap, y, r); gl.uniform3f(u.uB, x + gap, y, r); gl.uniform1f(u.uOpen, step(.45, .95, o)); gl.uniform1f(u.uJoin, step(.01, .13, o)); gl.uniform1f(u.uAsp, a); gl.drawArrays(gl.TRIANGLES, 0, 3);
  }, () => { start().catch(lost); });
}

/* ---------- a link that shows at one place of its section only: the Tab key brings the page to that place ---------- */
const PLACE = { hero: ['lit', false, 0], tokyo: ['open', true, .8], mole: ['open', true, .85] };
D.addEventListener('focusin', ({ target: e }) => {
  const s = e.closest('.pin'), k = s && PLACE[s.classList[0]]; if (still || !k || s.classList.contains(k[0]) === k[1] || !e.matches(':focus-visible')) return;
  requestAnimationFrame(() => { const r = s.getBoundingClientRect(); scrollTo({ top: r.top + scrollY + (r.height - vh) * k[2], behavior: 'instant' }); });
});

/* ---------- things that move a little slower or faster than the page ---------- */
function drift() { if (still) return; for (const el of $$('[data-drift]')) { const k = +el.dataset.drift, s = part(el, (p, dt, now, me) => { const m = (scrollY + vh / 2 - me.top - me.h / 2) / vh; el.style.transform = `translate3d(0,${(m * k * vh * (vw < 900 ? .5 : 1)).toFixed(1)}px,0)`; }); s.drifts = true; } }

/* ---------- the race: both halves need as long as they really took ---------- */
function race(sec) {
  const [a, b] = $$('.half', sec), [ca, cb] = $$('.clocks b', sec), A = +ca.dataset.s, B = +cb.dataset.s, again = $('button', sec); let t0 = 0, id = 0;
  const set = t => { const x = Math.min(t / A, 1), y = Math.min(t / B, 1); a.style.clipPath = `inset(${(1 - x) * 100}% 50% 0 0)`; b.style.clipPath = `inset(${(1 - y) * 100}% 0 0 50%)`; ca.textContent = Math.min(t, A).toFixed(t < A ? 1 : 1) + ' s'; cb.textContent = (t < B ? t.toFixed(1) : B.toFixed(2)) + ' s'; cb.classList.toggle('end', t >= B); };
  const go = now => { if (!t0) t0 = now; const t = (now - t0) / 1000; set(t); if (t < A) id = requestAnimationFrame(go); }, start = () => { cancelAnimationFrame(id); t0 = 0; id = requestAnimationFrame(go); };
  again.addEventListener('click', start); if (still) return set(99); set(0);
  const io = new IntersectionObserver(e => { if (e[0].isIntersecting) { io.disconnect(); start(); } }, { threshold: .45 }); io.observe($('.track', sec));
}

/* ---------- small things ---------- */
function rises() { const io = new IntersectionObserver(es => es.forEach(e => { if (e.isIntersecting) { e.target.classList.add('seen'); io.unobserve(e.target); } }), { rootMargin: '0px 0px -8% 0px' }); $$('.rise').forEach(e => io.observe(e)); }
const has = (s, f) => { const e = $(s); if (e) try { f(e); } catch (x) { console.error(x); } };
has('.hero', gates); has('.vase', vase); has('.tokyo', tokyo); has('.mole', mole); has('.race', race); drift(); rises(); $$('video[loop]').forEach(v => { if (still) v.controls = true; else films.observe(v); });
has('#film', d => { const v = $('video', d); $$('a[data-film]').forEach(b => b.addEventListener('click', e => { e.preventDefault(); v.src ||= v.dataset.film; d.showModal(); v.play().catch(() => {}); })); const shut = () => { v.pause(); }; d.addEventListener('close', shut); $('button', d).addEventListener('click', () => d.close()); d.addEventListener('click', e => { if (e.target === d) d.close(); }); });
measure(); addEventListener('resize', measure); addEventListener('load', measure); new ResizeObserver(measure).observe(D.body); requestAnimationFrame(loop);

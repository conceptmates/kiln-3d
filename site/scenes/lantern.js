// lantern.js lit|day OUT ['json']   a round paper lantern of radius 1 with 13 bamboo rings, black lacquer at both ends and the start of its cord. Kiln draws it once lit from inside and once by day
const fs = require('fs'), [, , what, out, more = '{}'] = process.argv, o = { power: 30, ribs: 15, sag: .017, tr: .62, exp: 0, ...JSON.parse(more) }, f = x => +x.toFixed(4);
const top = .865, H = 1.0, R = z => Math.pow(1 - Math.pow(Math.abs(z / H), 2.06), 1 / 2.06), N = o.ribs * 10, p = [], ring = [];
for (let i = 0; i <= N; i++) { const t = i / N, z = -top + 2 * top * t; p.push([f(R(z) * (1 - o.sag * Math.abs(Math.sin(Math.PI * o.ribs * t)) ** .8)), f(z)]); }
for (let i = 1; i < o.ribs; i++) { const z = -top + 2 * top * i / o.ribs; ring.push([f(R(z) - .009), f(z)]); }
const cap = (s) => { const a = R(top) + .012, z = top * s; return [[a - .10, z - .03 * s], [a, z - .03 * s], [a + .012, z], [a + .012, z + .095 * s], [a, z + .108 * s], [a - .05, z + .108 * s], [a - .06, z + .05 * s]].map(q => q.map(f)); };
const L = [`kiln 1`, `render mode=pt res=640x800 spp=256 view=Standard exposure=${o.exp} transparent=true`, `world color=${what === 'lit' ? '0,0,0 strength=0' : '0.55,0.68,0.95 strength=0.55'}`,
  `cam Cam pos=0,-14,0.16 rot=90,0,0 fov=${f(2 * Math.atan(1.6 / 14) * 180 / Math.PI)}`,
  `mat Paper { n = noise(obj*(1, 1, 5), 7, detail=6); m = noise(obj, 2.2, detail=3); base = mix(#fbf2de, #ecd9b6, clamp(n*0.7 + (m - 0.4)*0.6)) } rough=0.85 specular=0.2 translucency=${o.tr}`,
  `mat Bamboo base=0.20,0.11,0.05 rough=0.6`, `mat Lacquer base=0.012,0.010,0.010 rough=0.42 specular=0.4`, `mat Cord base=0.05,0.035,0.03 rough=0.9`,
  `code Lantern {`, `  obj(Skin, mesh=lathe(${JSON.stringify(p)}, 128), mat=Paper)`,
  ...ring.map(([r, z], i) => `  obj(Rib${i}, mesh=lathe([[${f(r - .008)}, ${z}], [${r}, ${f(z - .008)}], [${f(r + .008)}, ${z}], [${r}, ${f(z + .008)}], [${f(r - .008)}, ${z}]], 128), mat=Bamboo)`),
  `  obj(Top, mesh=lathe(${JSON.stringify(cap(1))}, 128), mat=Lacquer)`, `  obj(Bottom, mesh=lathe(${JSON.stringify(cap(-1))}, 128), mat=Lacquer)`,
  `  bar = cylinder(Bar, r=0.018, h=${f(2 * R(top))}, pos=[0, 0, ${f(top + .10)}], rot=[0, 90, 0], mat=Lacquer)`, `  cylinder(Line, r=0.020, h=1.2, pos=[0, 0, ${f(top + .10 + .6)}], mat=Cord)`, `  sphere(Knot, r=0.05, pos=[0, 0, ${f(top + .115)}], mat=Cord)`, `}`];
if (what === 'lit') L.push(`light Bulb point power=${o.power} radius=0.16 color=1,1,1 pos=0,0,-0.10`);
else L.push(`light Key area power=${f(o.power * 26)} size=2,2 pos=-7,-5,7 rot=${f(Math.acos(7 / Math.hypot(7, 5, 7)) * 180 / Math.PI)},0,${f(-Math.atan2(7, 5) * 180 / Math.PI)} color=1,0.88,0.7`);
fs.writeFileSync(out, L.join('\n') + '\n');

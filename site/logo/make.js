// node make.js   draws the Kiln logo from circles and straight lines and writes every file that holds it
// The K is a kiln: one circle is the dome, the same circle moved down is the shoulder of the leg, and the leg stands over an arched door.
const fs = require('fs'), path = require('path');
const f = n => +n.toFixed(2);
const hit = (px, py, dx, dy, cx, cy, r) => {   // where the line p + t d leaves the circle
  const a = dx * dx + dy * dy, b = 2 * ((px - cx) * dx + (py - cy) * dy), c = (px - cx) ** 2 + (py - cy) ** 2 - r * r, t = (-b + Math.sqrt(b * b - 4 * a * c)) / (2 * a);
  return [px + t * dx, py + t * dy];
};
// w, h: size. s: width of the stem. shoulder: how far the second circle sits below the first. notch: y of the notch at the stem.
// ang: angle of the arm's upper edge. flare: how much the arm opens. crotch: where arm and leg meet on the second circle.
function K({ x = 0, y = 0, w, h, s, shoulder, notch, ang, flare, crotch }) {
  const R = w / 2, cx = x + R, cy = y + R, sx = x + s, base = y + h, scy = y + shoulder + R, rad = Math.PI / 180, r = (w - 2 * s) / 2;
  const c = [cx + R * Math.sin(crotch * rad), scy - R * Math.cos(crotch * rad)];
  const a = hit(sx, y + notch, Math.cos(ang * rad), -Math.sin(ang * rad), cx, cy, R), b = hit(c[0], c[1], Math.cos((ang - flare) * rad), -Math.sin((ang - flare) * rad), cx, cy, R);
  return `M${f(x)} ${f(base)}V${f(cy)}A${f(R)} ${f(R)} 0 0 1 ${f(sx)} ${f(cy - Math.sqrt(R * R - (sx - cx) ** 2))}V${f(y + notch)}L${f(a[0])} ${f(a[1])}A${f(R)} ${f(R)} 0 0 1 ${f(b[0])} ${f(b[1])}L${f(c[0])} ${f(c[1])}`
    + `A${f(R)} ${f(R)} 0 0 1 ${f(x + w)} ${f(scy)}V${f(base)}H${f(x + w - s)}V${f(scy)}A${f(r)} ${f(r)} 0 0 0 ${f(sx)} ${f(scy)}V${f(base)}Z`;
}
const mark = K({ x: 28, y: 24, w: 200, h: 208, s: 64, shoulder: 80, notch: 98, ang: 52, flare: 12, crotch: 32 });

/* the word: K, i, l, n on one height, one stem width, one gap */
const H = 1000, s = 230, gap = 74, xh = 300, dr = 120, wK = 800, wn = 700;
const bar = (x, t) => `M${x} ${t}H${x + s}V${H}H${x}Z`, i = wK + gap, l = i + s + gap, n = l + s + gap, w = n + wn, R = wn / 2, r = R - s, dot = [i + s / 2, dr];
const letters = [K({ w: wK, h: H, s, shoulder: 320, notch: 412, ang: 52, flare: 9, crotch: 31 }), bar(i, xh), bar(l, 0),
  `M${n} ${H}V${xh + R}a${R} ${R} 0 0 1 ${wn} 0V${H}H${n + wn - s}V${xh + R}a${r} ${r} 0 0 0 ${-2 * r} 0V${H}Z`];
const ball = `M${dot[0] - dr} ${dr}a${dr} ${dr} 0 1 0 ${2 * dr} 0a${dr} ${dr} 0 1 0 ${-2 * dr} 0Z`, word = [letters[0], letters[1], ball, letters[2], letters[3]].join('');

/* the mark once more, every arc and side cut into short straight pieces, so the body in the 3D scene gets smooth curves */
function fine(d) {
  const t = d.match(/[A-Z]|-?[\d.]+/g), num = () => +t[k++], o = []; let k = 0, x = 0, y = 0, c = '';
  const to = (a, b, cmd = 'L') => { x = a; y = b; o.push(`${cmd} ${a.toFixed(3)} ${b.toFixed(3)}`); };
  const line = (a, b) => { const X = x, Y = y, m = Math.ceil(Math.hypot(a - x, b - y) / 5); for (let j = 1; j <= m; j++) to(X + (a - X) * j / m, Y + (b - Y) * j / m); };
  while (k < t.length) {
    if (/[A-Z]/.test(t[k])) c = t[k++];
    if (c === 'Z') o.push('Z'); else if (c === 'M') to(num(), num(), 'M'); else if (c === 'L') line(num(), num()); else if (c === 'H') line(num(), y); else if (c === 'V') line(x, num());
    else {
      const r = num(); num(); num(); const big = num(), sweep = num(), X = num(), Y = num(), dx = (x - X) / 2, dy = (y - Y) / 2, q = dx * dx + dy * dy, R = Math.max(r, Math.sqrt(q));
      const h = (big === sweep ? -1 : 1) * Math.sqrt(Math.max(0, R * R / q - 1)), cx = h * dy + (x + X) / 2, cy = -h * dx + (y + Y) / 2;
      let a = Math.atan2(y - cy, x - cx), b = Math.atan2(Y - cy, X - cx); if (sweep && b < a) b += 2 * Math.PI; if (!sweep && b > a) b -= 2 * Math.PI;
      const m = Math.ceil(Math.abs(b - a) / (Math.PI / 160)); for (let j = 1; j <= m; j++) { const g = a + (b - a) * j / m; to(cx + R * Math.cos(g), cy + R * Math.sin(g)); }
    }
  }
  return o.join('');
}

const svg = (box, body) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="${box}">${body}</svg>`, put = (file, text) => fs.writeFileSync(path.join(__dirname, file), text);
put('logo.json', JSON.stringify({ mark, word, letters: letters.join(''), w, h: H, dot, dr }));
put('letters.svg', svg(`0 0 ${w} ${H}`, letters.map(d => `<path d="${d}"/>`).join('')) + '\n');   // without the ball of the i: in the 3D scene that is a lamp
put('kiln-mark-fine.svg', svg('0 0 256 256', `<path d="${fine(mark)}"/>`));
put('../static/brand/kiln-mark.svg', svg('0 0 256 256', `<title>Kiln</title><path d="${mark}"/>`) + '\n');
put('../static/brand/kiln-wordmark.svg', svg(`0 0 ${w} ${H}`, `<title>Kiln</title><path d="${word}"/>`) + '\n');
/* the word with the glowing ball, for the README of the repository on a light and on a dark page */
const docs = '../../docs/img/'; if (fs.existsSync(path.join(__dirname, docs))) for (const [name, ink] of [['wordmark.svg', '#070707'], ['wordmark-dark.svg', '#f3f2ee']])
  put(docs + name, svg(`0 0 ${w} ${H}`, `<title>Kiln</title><path fill="${ink}" d="${letters.join('')}"/><circle fill="#ff8a2b" cx="${dot[0]}" cy="${dot[1]}" r="${dr}"/>`) + '\n');
console.log('mark', mark.length, 'word', w, 'x', H);

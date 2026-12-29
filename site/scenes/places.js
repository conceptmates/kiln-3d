// places.js DIR   where the lamp stands in the lamp pictures, in metres: places_l.json and places_p.json. The page (src/main.js) knows the same numbers
//   l: 0 = the dot of the i, a hand in front of the letters; then 4 rows of 6 on a pane 24 cm in front of them, from top left to bottom right
//   p: a round trip for phones: from the dot past the front of the letters, over them and back behind them
const fs = require('fs'), dir = process.argv[2] || '.', C = [-.053723, -1.988266, 1.361988];
const on = (dot, y) => { const t = (y - C[1]) / (dot[1] - C[1]); return C.map((c, i) => +(c + (dot[i] - c) * t).toFixed(4)); };   // the place at depth y that covers the dot
const l = [on([-.0692, -.845, 1.3678], -1.0)]; for (const z of [1.53, 1.31, 1.09, .87]) for (const x of [-.63, -.39, -.15, .09, .33, .57]) l.push([x, -1.15, z]);
const p = [on([-.0692, .88, 1.1878], .70), [-.26, .60, 1.10], [-.45, .56, .96], [-.42, .55, .80], [-.18, .54, .74], [.10, .54, .78], [.36, .56, .86], [.52, .62, 1.02], [.44, .74, 1.24], [.26, .93, 1.38], [.12, 1.10, 1.22], [-.04, 1.14, 1.02], [-.24, 1.13, .98], [-.42, 1.08, 1.14], [-.34, .95, 1.36], [-.17, .78, 1.32]];
fs.writeFileSync(dir + '/places_l.json', JSON.stringify(l)); fs.writeFileSync(dir + '/places_p.json', JSON.stringify(p)); console.log('rest', l[0], p[0], l.length, p.length, 'steps of the round', p.map((a, i) => Math.hypot(...a.map((v, j) => v - p[(i + 1) % p.length][j])).toFixed(2)).join(' '));

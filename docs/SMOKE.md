# Smoke and fire

One line fills a box with cells of gas and simulates them: hot gas rises, whirls, drifts with the wind and flows around
objects. `fast` and `pt` draw the cells as a real volume, lit by the scene's lamps; flames light the scene.

```text
smoke Fire pos=0,0,0.1 from=disc radius=0.27 fire=1 soot=0.3 size=1.5,1.5,2.2 detail=96 around=Log1,Log2
smoke Steam pos=1,0,0.2 radius=0.09 size=0.8,0.8,1.2 color=0.9 density=3 fade=1.5
smoke Cloud file=clouds/puff_####.vdb density=20
```

A whole camp fire: `edit` with `add preset=campfire at=2,0` ([presets/smoke](../presets/smoke)).

The name is an object. `obj Fire ...` can be declared, moved and parented as usual; otherwise the line makes one at `pos=`.

## What burns or smokes
| key | default | meaning |
|---|---|---|
| `from=` | `disc` | `disc`, `ball` (sized by `radius=`; it lies a little deep) or `mesh:Obj`. A fire is richest in the middle, so its flames run together |
| `size=` | 1.2,1.2,2 | the box in metres. It stands on the object's origin. Gas that reaches an open side leaves |
| `detail=` | 80 | cells along the longest side, 16 to 256. Twice as many are eight times the cells |
| `fire=` | 0 | how much burns: 0 smoke only, 1 a camp fire |
| `flicker=` | 0.6 | how uneven the source is |
| `speed=` | 0,0,0 | how fast it comes out, m/s |
| `around=` | | objects it flows around |

## How it moves
`lift=` upward pull of hot gas (m/s²; negative sinks), `swirl=` small lively whirls, `wind=` share of the scene's
`physics wind=`, `fade=` seconds the smoke lasts (0 = it stays), `warm=` seconds simulated before the first frame.

## How it looks
| key | default | meaning |
|---|---|---|
| `soot=` | 1 | how much smoke |
| `density=` | 6 | how much light the thickest smoke takes, 1/m |
| `color=` | 0.55 | share of the light it scatters, one number or r,g,b: 0.02 black oil smoke, 0.9 steam |
| `glow=` | 1 | brightness of the flames |
| `temp=` | 1900 | colour of the hottest flames, K |
| `lamp=` | 1 | how much the flames light the scene. 1 is the real strength for flames of that brightness (the ground 1 m away came out 7 % darker than in Blender's Cycles in one comparison), 0 none. More is brighter than real: a real fire is about a thousand times brighter than the ground beside it, more than a picture can show, so the camp fire preset uses 10 and looks right with `render exposure=1` |

## `.vdb` files
`file=` takes smoke from OpenVDB files (EmberGen, Houdini, Blender) in place of the simulation; `#` stands for the
frame's digits. Kiln's own reader takes float grids of format 222 and later, packed with Blosc (LZ4), zlib or not at all,
with whole or half precision. It uses the grids `density` (or `smoke`, `soot`) and `flame` (or `flames`, `fire`, `burn`, `temperature`, `heat`).

## Where it is computed
`crates/kiln-fluid` simulates on the CPU, the same every time. The result is kept in `.kiln-cache/phys` and used again
until the line, its objects, the wind or the frames change.

## Limits
- Blender engines and glTF get no smoke; the render says so. The fire's lamps stay.
- In `pt` surfaces with a roughness up to 0.2 mirror the flames and show a highlight of the four lamps as well.
- Four lamps, one above the other, stand for the flames of a line, so near shadows are simpler than the flames.
- Fire does not spread to objects, and gas does not push them.
- Two boxes that overlap are drawn, but their gas does not mix.

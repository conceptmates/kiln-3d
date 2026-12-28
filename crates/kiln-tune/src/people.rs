//! How much worse than another a picture is for people: the part for still pictures of ColorVideoVDP 0.5.8 (Mantiuk, Hanji,
//! Ashraf, Asano and Chapiro 2024), written new from its source with its constants, which were fitted to the answers of
//! people who compared pictures. See `LICENSES/MIT-ColorVideoVDP.txt`.
//!
//! The screen is its `standard_fhd`: 24 inch, seen from 60 cm, in an office. A picture is cut into bands of waves, each a
//! share of the brightness around it; a difference counts as much as the eye finds waves of that length at that brightness,
//! and less where both pictures are busy.
//!
//! ```
//! use kiln_tune::people::{lost, Waves};
//! let stripes = |by: u8| (0..64 * 64).flat_map(|i| [100 + by * u8::from(i % 8 < 4); 3]).collect::<Vec<u8>>();
//! let [plain, near, far] = [40, 43, 70].map(|by| Waves::of(&stripes(by), 64, 1920));
//! assert_eq!(lost(&plain, &plain), 0.0);
//! assert!(lost(&far, &plain) > lost(&near, &plain) + 0.5);
//! ```

/// cd/m²: white, black, and what the screen gives back of the light in the room.
const WHITE: f64 = 200.0;
const BLACK: f64 = 0.2;
const ROOM: f64 = 250.0 / std::f64::consts::PI * 0.005;
/// Degrees that a px takes at a width of 1 px, seen in the middle: 0.531 m of screen at 0.6 m.
const DEGREES: f64 = 0.531_312 / 0.6 * 180.0 / std::f64::consts::PI;

/// Light to the three kinds of cones.
const CONES: [[f64; 3]; 3] = [
    [0.187_596_268_556_126, 0.585_168_649_077_728, -0.026_384_263_306_304],
    [-0.133_397_430_663_221, 0.405_505_777_260_049, 0.034_502_127_690_364],
    [0.000_244_379_021_663, -0.000_542_995_890_619, 0.019_406_849_066_323],
];

/// The weights of a px and its neighbours when a picture is halved.
const NEAR: [f32; 5] = [0.05, 0.25, 0.4, 0.25, 0.05];

/// How weak a wave the eye finds (castleCSF), log10 times 1000. Along a row 32 lengths from 0.1 to 64 waves a degree, down
/// 14 brightnesses from 0.539 to 237 cd/m², both in even steps of the logarithm.
const FINDS: [[i16; 32]; 14] = [
    [874, 964, 1055, 1145, 1235, 1325, 1424, 1541, 1642, 1725, 1791, 1839, 1869, 1879, 1869, 1838, 1783, 1703, 1598, 1467, 1312, 1132, 929, 705, 462, 199, -81, -379, -694, -1026, -1375, -1741],
    [907, 997, 1088, 1178, 1268, 1358, 1448, 1561, 1670, 1763, 1838, 1895, 1934, 1954, 1954, 1931, 1885, 1815, 1719, 1598, 1451, 1281, 1087, 873, 639, 385, 114, -175, -481, -803, -1143, -1499],
    [939, 1030, 1120, 1211, 1301, 1391, 1481, 1575, 1694, 1796, 1880, 1946, 1995, 2023, 2032, 2019, 1982, 1921, 1834, 1722, 1584, 1423, 1239, 1033, 808, 564, 302, 23, -274, -588, -918, -1266],
    [972, 1062, 1153, 1243, 1333, 1424, 1514, 1603, 1712, 1823, 1916, 1992, 2049, 2087, 2104, 2100, 2072, 2020, 1943, 1839, 1711, 1558, 1383, 1187, 970, 735, 482, 212, -76, -381, -702, -1041],
    [1004, 1094, 1185, 1275, 1365, 1455, 1545, 1635, 1726, 1845, 1947, 2031, 2097, 2144, 2170, 2175, 2156, 2112, 2044, 1949, 1829, 1685, 1519, 1331, 1124, 898, 653, 391, 112, -184, -497, -826],
    [1035, 1125, 1216, 1306, 1396, 1487, 1577, 1666, 1756, 1863, 1973, 2066, 2140, 2195, 2230, 2242, 2232, 2197, 2136, 2050, 1939, 1803, 1645, 1466, 1267, 1049, 813, 560, 289, 1, -303, -624],
    [1065, 1155, 1246, 1336, 1426, 1516, 1606, 1696, 1785, 1876, 1994, 2095, 2177, 2240, 2282, 2303, 2300, 2273, 2220, 2142, 2039, 1911, 1761, 1590, 1398, 1188, 960, 715, 452, 172, -124, -437],
    [1093, 1183, 1274, 1364, 1454, 1544, 1634, 1724, 1813, 1902, 2011, 2118, 2208, 2278, 2327, 2355, 2360, 2340, 2295, 2223, 2127, 2007, 1864, 1700, 1516, 1313, 1092, 853, 598, 325, 36, -270],
    [1118, 1209, 1299, 1390, 1480, 1570, 1660, 1750, 1839, 1928, 2024, 2138, 2233, 2310, 2366, 2400, 2411, 2397, 2358, 2293, 2203, 2089, 1952, 1795, 1617, 1420, 1206, 974, 724, 458, 175, -124],
    [1141, 1231, 1322, 1412, 1502, 1592, 1682, 1772, 1861, 1950, 2038, 2153, 2254, 2336, 2397, 2436, 2453, 2444, 2410, 2351, 2266, 2157, 2026, 1873, 1701, 1510, 1300, 1073, 829, 568, 291, -4],
    [1160, 1250, 1340, 1431, 1521, 1611, 1701, 1791, 1880, 1969, 2057, 2165, 2270, 2356, 2421, 2465, 2485, 2481, 2452, 2396, 2316, 2211, 2084, 1935, 1767, 1580, 1375, 1152, 912, 655, 382, 92],
    [1175, 1265, 1355, 1446, 1536, 1626, 1716, 1806, 1895, 1984, 2072, 2174, 2282, 2371, 2440, 2487, 2510, 2509, 2483, 2430, 2353, 2251, 2127, 1982, 1817, 1633, 1431, 1212, 975, 721, 451, 164],
    [1186, 1276, 1367, 1457, 1547, 1638, 1728, 1817, 1906, 1995, 2083, 2181, 2291, 2382, 2453, 2502, 2528, 2529, 2505, 2455, 2380, 2281, 2159, 2016, 1853, 1671, 1472, 1254, 1020, 768, 500, 215],
    [1194, 1284, 1375, 1465, 1555, 1646, 1736, 1825, 1915, 2003, 2091, 2186, 2298, 2390, 2463, 2513, 2541, 2543, 2521, 2472, 2399, 2301, 2181, 2039, 1878, 1698, 1500, 1284, 1051, 801, 534, 251],
];
/// The same for red against green and for yellow against blue: there a brightness only moves the whole row, so one row will do,
/// and where it begins at each brightness.
const COLOURS: [([i16; 32], [i16; 14]); 2] = [
    (
        [1998, 2038, 2076, 2111, 2144, 2175, 2202, 2226, 2246, 2260, 2268, 2268, 2258, 2238, 2206, 2164, 2111, 2050, 1981, 1907, 1828, 1745, 1659, 1570, 1479, 1385, 1289, 1191, 1092, 990, 886, 781],
        [1448, 1545, 1641, 1735, 1827, 1915, 1998, 2074, 2140, 2196, 2240, 2273, 2297, 2313],
    ),
    (
        [1307, 1355, 1401, 1443, 1483, 1519, 1552, 1580, 1602, 1617, 1623, 1620, 1606, 1580, 1543, 1495, 1439, 1375, 1305, 1230, 1152, 1069, 984, 895, 805, 711, 616, 518, 418, 315, 211, 104],
        [851, 929, 1007, 1085, 1161, 1235, 1307, 1376, 1439, 1495, 1543, 1582, 1612, 1634],
    ),
];
/// log10 of the least brightness and of the least waves a degree in the table, and the steps.
const LIGHTS: [f64; 2] = [-0.268_439_67, 0.203_259_03];
const LENGTHS: [f64; 2] = [-1.0, 0.090_521_93];

/// Fitted to people. For the three channels: brightness, red against green, yellow against blue.
mod fitted {
    /// Of the sensitivity, dB.
    pub const LESS: f64 = -0.279_742_330_312_728_9;
    pub const GAIN: [f32; 3] = [1.0, 1.45, 1.0];
    /// A difference counts to this power.
    pub const POWER: f32 = 2.264_355_2;
    /// What a channel hides grows with this power of its contrast; the last is log10 of a factor.
    pub const HIDE: [f32; 3] = [1.302_622_7, 2.888_590_8, 3.680_771_4];
    pub const HIDES: f32 = -0.795_497_1;
    /// How much each channel (row) hides in each (column).
    pub const ACROSS: [[f32; 3]; 3] = [[0.876_908_9, 0.016_040_345, 0.050_124_3], [5.919_845, 1.269_329_9, 0.151_811_56], [14.043_564, 0.498_211_2, 0.697_692_1]];
    /// No difference counts more than ten to this.
    pub const MOST: f32 = 2.564_245_5;
    /// What is left after the last band, for the channels.
    pub const REST: [f64; 3] = [0.003_633_448_621_258_14, 1.662_772_417_068_481_4, 4.118_745_326_995_85];
    /// A still picture against a film.
    pub const STILL: f64 = 0.577_918_291_091_919;
    /// The way from differences to what people say.
    pub const SAY: [f64; 2] = [0.043_956_939_131_021_5, 0.930_204_272_270_202_6];
}
use fitted::*;

/// Waves of about one length in a picture.
#[derive(Clone, Debug)]
struct Band {
    w: usize,
    /// So many a degree.
    waves: f64,
    /// The three channels as shares of the brightness around.
    of: [Vec<f32>; 3],
    /// log10 of the brightness around, cd/m²; one number for what is left after the last band.
    around: Vec<f32>,
}

/// A picture, or a part of one, cut into its waves.
#[derive(Clone, Debug)]
pub struct Waves(Vec<Band>);

/// Each row of `w` px becomes one of `n`, of which `f` tells each px; rows become columns, so that two turns do both.
pub(crate) fn turn(v: &[f32], w: usize, n: usize, f: impl Fn(&[f32], usize) -> f32) -> Vec<f32> {
    let h = v.len() / w;
    let mut out = vec![0.0; n * h];
    for (y, row) in v.chunks_exact(w).enumerate() {
        (0..n).for_each(|x| out[x * h + y] = f(row, x));
    }
    out
}

/// Half as large. Beyond the edge the picture is mirrored.
fn halve(v: &[f32], w: usize) -> Vec<f32> {
    let f = |row: &[f32], x: usize| -> f32 {
        let mirrored = |i: usize| if i < 2 { 1 - i } else { (i - 2).min(2 * row.len() + 1 - i) };
        (0..5).map(|k| NEAR[k] * row[mirrored(2 * x + k)]).sum()
    };
    let h = v.len() / w;
    turn(&turn(v, w, w.div_ceil(2), f), h, h.div_ceil(2), f)
}

/// Back to `size` px from a picture `w` px wide: every other px is known, the rest lies between.
fn double(v: &[f32], w: usize, size: [usize; 2]) -> Vec<f32> {
    let f = |row: &[f32], x: usize| -> f32 {
        (0..5).filter(|k| (x + k).is_multiple_of(2)).map(|k| 2.0 * NEAR[k] * row[((x + k) / 2).saturating_sub(1).min(row.len() - 1)]).sum()
    };
    turn(&turn(v, w, size[0], f), v.len() / w, size[1], f)
}

/// Blurred over 3 px; small pictures stay as they are.
fn soft(v: Vec<f32>, w: usize) -> Vec<f32> {
    let h = v.len() / w;
    if w.min(h) <= 6 {
        return v;
    }
    let k: [f32; 13] = std::array::from_fn(|i| (-0.5 * ((i as f32 - 6.0) / 3.0).powi(2)).exp());
    let sum: f32 = k.iter().sum();
    let f = |row: &[f32], x: usize| -> f32 {
        let mirrored = |i: usize| if i < 6 { 6 - i } else { (i - 6).min(2 * row.len() + 4 - i) };
        k.iter().enumerate().map(|(i, k)| k / sum * row[mirrored(x + i)]).sum()
    };
    turn(&turn(&v, w, w, f), h, h, f)
}

/// Powers and roots that stay tame at 0.
fn power(v: f32, p: f32) -> f32 {
    (v + 1e-5).powf(p) - 1e-5f32.powf(p)
}

fn norm(sum: f64, p: f64) -> f64 {
    (sum + 1e-5).powf(1.0 / p) - 1e-5f64.powf(1.0 / p)
}

fn power4(v: f64) -> f64 {
    (v + 1e-5).powi(4) - 1e-20
}

impl Waves {
    /// Of a picture `w` px wide (sRGB, 3 bytes a px). `long` is the longer side of the whole one that it was cut out of.
    pub fn of(rgb: &[u8], w: usize, long: usize) -> Waves {
        let light: Vec<f64> = (0..=255).map(|v| (WHITE - BLACK) * crate::see::linear(v) + BLACK + ROOM).collect();
        let mut now: [Vec<f32>; 3] = [0, 1, 2].map(|_| Vec::with_capacity(rgb.len() / 3));
        for p in rgb.as_chunks::<3>().0 {
            let [l, m, s] = crate::see::times(&CONES, crate::see::times(&crate::see::XYZ, p.map(|v| light[usize::from(v)])));
            for (c, v) in now.iter_mut().zip([l + m, l - 2.311_130_179_947_035 * m, 50.977_571_328_718_78 * s - l - m]) {
                c.push(v as f32);
            }
        }
        let (mut w, mut h) = (w, rgb.len() / 3 / w);
        let nyquist = long as f64 / DEGREES / 2.0;
        let waves = |b: usize| if b == 0 { nyquist } else { nyquist * 0.3228 * 0.5f64.powi(b as i32 - 1) };
        let slow = (0..).position(|b| waves(b) <= 0.2).unwrap_or(0);
        let count = (slow + 1).min((w.min(h).ilog2() as usize).saturating_sub(1));
        let mut bands = Vec::with_capacity(count + 1);
        for b in 0..count {
            let next = [0, 1, 2].map(|c| halve(&now[c], w));
            let wide = [0, 1, 2].map(|c| double(&next[c], w.div_ceil(2), [w, h]));
            let around: Vec<f32> = wide[0].iter().map(|v| v.max(0.01)).collect();
            let of = [0, 1, 2].map(|c| (0..w * h).map(|i| ((now[c][i] - wide[c][i]) / around[i]).min(1000.0)).collect());
            bands.push(Band { w, waves: waves(b), of, around: around.iter().map(|v| v.log10()).collect() });
            (now, w, h) = (next, w.div_ceil(2), h.div_ceil(2));
        }
        let mean = now[0].iter().map(|v| v.max(0.01)).sum::<f32>() / now[0].len() as f32;
        let of = now.map(|c| c.iter().map(|v| (v / mean).min(1000.0)).collect());
        bands.push(Band { w, waves: 0.1, of, around: vec![mean.log10()] });
        Waves(bands)
    }
}

impl Band {
    /// The sensitivity of the three channels at each px, or one for all.
    fn finds(&self) -> [Vec<f32>; 3] {
        let place = |v: f64, [from, step]: [f64; 2], n: usize| {
            let at = ((v - from) / step).max(0.0);
            let i = (at as usize).min(n - 2);
            (i, at - i as f64)
        };
        let (i, t) = place(self.waves.log10(), LENGTHS, 32);
        let along = |row: &[i16; 32]| f64::from(row[i]) + (f64::from(row[i + 1]) - f64::from(row[i])) * t;
        let [red, yellow] = COLOURS.each_ref().map(|(row, starts)| starts.map(|s| along(row) + f64::from(s - row[0])));
        [FINDS.each_ref().map(along), red, yellow].map(|at| {
            let one = |l: &f32| {
                let (i, t) = place(f64::from(*l), LIGHTS, 14);
                let v = at[i] + (at[i + 1] - at[i]) * t.min(1.0);
                10f64.powf(v / 1000.0 + LESS / 20.0) as f32
            };
            self.around.iter().map(one).collect()
        })
    }

    /// How far each px is from the plain one in the three channels, squared. The first band counts half as much as the others,
    /// and in what is left after the last one nothing hides.
    fn apart(&self, plain: &Band, first: bool, last: bool) -> [Vec<f32>; 3] {
        let (n, finds) = (plain.of[0].len(), plain.finds());
        if last {
            return [0, 1, 2].map(|c| self.of[c].iter().zip(&plain.of[c]).map(|(a, b)| power((a - b).abs() * finds[c][0], 2.0)).collect());
        }
        let times = if first { 1.0 } else { 2.0 };
        let sees = |b: &Band| [0, 1, 2].map(|c| (0..n).map(|i| b.of[c][i] * times * finds[c][i] * GAIN[c]).collect::<Vec<f32>>());
        let (a, b) = (sees(self), sees(plain));
        let busy = [0, 1, 2].map(|c| {
            let both = a[c].iter().zip(&b[c]).map(|(a, b)| a.abs().min(b.abs())).collect();
            soft(both, plain.w).iter().map(|v| power(v * 10f32.powf(HIDES), HIDE[c])).collect::<Vec<f32>>()
        });
        let most = 10f32.powf(MOST);
        [0, 1, 2].map(|c| {
            let one = |i: usize| {
                let hidden: f32 = (0..3).map(|m| busy[m][i] * ACROSS[m][c]).sum();
                let d = power((a[c][i] - b[c][i]).abs(), POWER) / (1.0 + hidden);
                power(most * d / (most + d), 2.0)
            };
            (0..n).map(one).collect()
        })
    }
}

/// How much worse than the plain picture people find a cheap one of the same size, in JOD ("just objectionable
/// differences"; the original says 10 less this): 0 when there is nothing to see, 0.5 when 63 of 100 find the plain one
/// better, 1 when 75 do.
pub fn lost(cheap: &Waves, plain: &Waves) -> f64 {
    let first = &plain.0[0];
    lost_in(cheap, plain, first.w.max(first.of[0].len() / first.w))[0]
}

/// The same for each square of `side` px, row by row. What is left over at the right and at the bottom is not told.
pub fn lost_in(cheap: &Waves, plain: &Waves, side: usize) -> Vec<f64> {
    let first = &plain.0[0];
    let (across, down) = ((first.w / side).max(1), (first.of[0].len() / first.w / side).max(1));
    let mut sums = vec![[0.0; 3]; across * down];
    let last = plain.0.len() - 1;
    for (b, (c, p)) in cheap.0.iter().zip(&plain.0).enumerate() {
        let (apart, w) = (c.apart(p, b == 0, b == last), p.w);
        let h = p.of[0].len() / w;
        // the px of this band that a square has a part of
        let part = |i: usize, n: usize| (i * side) >> b..((i + 1) * side).div_ceil(1 << b).min(n);
        for (i, sum) in sums.iter_mut().enumerate() {
            let (xs, ys) = (part(i % across, w), part(i / across, h));
            for c in 0..3 {
                let all: f64 = ys.clone().flat_map(|y| &apart[c][y * w..][xs.clone()]).map(|v| f64::from(*v)).sum();
                sum[c] += power4(norm(all / (xs.len() * ys.len()) as f64, 2.0) * if b == last { REST[c] } else { 1.0 });
            }
        }
    }
    sums.iter().map(|s| {
        let all = norm(s.iter().map(|s| power4(norm(*s, 4.0))).sum(), 4.0) * STILL;
        // a straight line at the very beginning
        SAY[0] * if all <= 0.1 { 0.1f64.powf(SAY[1] - 1.0) * all } else { all.powf(SAY[1]) }
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A made-up picture; `kind` 0 is the plain one.
    fn picture(w: usize, h: usize, kind: usize) -> Vec<u8> {
        let wave = |x: f64, y: f64, c: f64| 118.0 + 52.0 * (0.61 * x + 0.23 * y * (c + 1.0)).sin() * (0.07 * x - 0.05 * y).cos() + 30.0 * (0.031 * x * (3.0 - c)).sin();
        (0..w * h * 3).map(|i| {
            let (x, y, c) = ((i / 3 % w) as f64, (i / 3 / w) as f64, (i % 3) as f64);
            let v = match kind {
                1 => (wave(x - 1.0, y, c) + wave(x, y, c) + wave(x + 1.0, y, c)) / 3.0,
                2 => wave(x, y, c) + ((i / 3 * 7919 % 13) as f64 - 6.0),
                3 => 0.93 * wave(x, y, c),
                4 => wave(x, y, c) + if c == 0.0 { 9.0 } else { 0.0 },
                _ => wave(x, y, c),
            };
            (v + 0.5).floor().clamp(0.0, 255.0) as u8
        }).collect()
    }

    /// What ColorVideoVDP 0.5.8 itself says of these pictures.
    #[test]
    fn as_the_original() {
        for ([w, h, long], want) in WANT {
            let plain = Waves::of(&picture(w, h, 0), w, long);
            for (kind, want) in want.into_iter().enumerate() {
                let got = 10.0 - lost(&Waves::of(&picture(w, h, kind), w, long), &plain);
                assert!((got - want).abs() < 0.004, "{w}x{h} of {long}, {kind}: {got:.4}, not {want}");
            }
        }
    }

    #[test]
    fn where_it_is() {
        let (w, h) = (300, 200);
        let (plain, mut cheap) = (picture(w, h, 0), picture(w, h, 0));
        // one square of 32 px is noisy
        (0..32 * 32).filter(|i| i % 3 > 0).for_each(|i| cheap[((96 + i / 32) * w + 160 + i % 32) * 3] ^= 63);
        let [plain, cheap] = [plain, cheap].map(|p| Waves::of(&p, w, 1920));
        let v = lost_in(&cheap, &plain, 32);
        assert_eq!(v.len(), 9 * 6);
        let most = (0..54).max_by(|a, b| v[*a].total_cmp(&v[*b]));
        assert!(most == Some(3 * 9 + 5) && v[0] < 0.1 * v[32], "{v:.3?}");
        assert_eq!(lost_in(&cheap, &plain, w)[0], lost(&cheap, &plain));
    }
    const WANT: [([usize; 3], [f64; 5]); 3] = [
        ([192, 192, 1920], [10.0, 9.9161, 9.8962, 9.9985, 9.8799]),
        ([101, 75, 1280], [10.0, 9.9464, 9.5982, 9.9949, 9.8651]),
        ([160, 90, 160], [10.0, 9.9475, 9.1546, 9.9922, 9.8793]),
    ];
}

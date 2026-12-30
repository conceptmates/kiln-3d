//! Where on the mean person things are: regions of the skin, hair, brows, a beard. Places are those of the model's mean
//! person, in its own axes: x to its left, y up, z to the front.
use crate::geo::smooth;
use crate::noise::noise;

type P = [f32; 3];

/// Straight lines through points.
pub fn line(x: f32, at: &[(f32, f32)]) -> f32 {
    let i = at.partition_point(|a| a.0 < x).clamp(1, at.len() - 1);
    let ((a, p), (b, q)) = (at[i - 1], at[i]);
    p + (q - p) * ((x - a) / (b - a)).clamp(0.0, 1.0)
}

/// Degrees around the head: 0 to the front, 180 to the back.
pub fn round(p: P) -> f32 {
    p[0].abs().atan2(p[2] - 0.015).to_degrees()
}

/// The face laid flat, in millimetres: x to the person's left, y up; the root of the nose lies at 25, the base of the
/// nose at -33, the mouth at -56, the chin at -99.
pub fn plane(p: P) -> [f32; 2] {
    [p[0] * 1000.0, line(p[1], &[(1.300, -290.0), (1.400, -178.0), (1.4834, -99.0), (1.5335, -56.0), (1.5537, -33.0), (1.6070, 25.0), (1.6330, 51.0), (1.6720, 91.0), (1.7083, 126.0)])]
}

/// What the skin is like somewhere, measured against the cheek. After "nobody" (see [`crate::tone`]).
#[derive(Clone, Copy, Debug, Default)]
pub struct Region {
    /// Pigment and blood, as natural logarithms of so many times the cheek's; how much oxygen the blood carries.
    pub mel: f32,
    pub blood: f32,
    pub oxygen: f32,
    /// Pores one sees on a square centimetre, how wide (mm) and how deep (thousandths of a mm).
    pub pores: f32,
    pub wide: f32,
    pub deep: f32,
    /// The net of fine lines: how large its fields are (mm), and how deep its lines (thousandths of a mm).
    pub net: f32,
    pub groove: f32,
    /// How oily, 0..1; how much it reddens in patches; how easily it freckles.
    pub oil: f32,
    pub red: f32,
    pub freckle: f32,
}

pub const PARTS: usize = 11;

impl Region {
    pub fn list(&self) -> [f32; PARTS] {
        [self.mel, self.blood, self.oxygen, self.pores, self.wide, self.deep, self.net, self.groove, self.oil, self.red, self.freckle]
    }
    pub fn of(v: [f32; PARTS]) -> Region {
        let [mel, blood, oxygen, pores, wide, deep, net, groove, oil, red, freckle] = v;
        Region { mel, blood, oxygen, pores, wide, deep, net, groove, oil, red, freckle }
    }
}

type Row = [f32; PARTS];
/// Percent of pigment and of blood, oxygen, pores, their width and depth, net, grooves, oil, redness, freckles.
const FOREHEAD: Row = [3.0, 2.3, 0.70, 45.0, 0.30, 85.0, 0.45, 14.0, 0.70, 0.80, 0.60];
const BETWEEN_BROWS: Row = [2.9, 2.6, 0.70, 60.0, 0.30, 90.0, 0.45, 15.0, 0.75, 0.50, 0.50];
const TEMPLE: Row = [2.8, 1.8, 0.70, 42.0, 0.29, 85.0, 0.50, 20.0, 0.32, 0.75, 0.55];
const UNDER_EYE: Row = [2.8, 2.8, 0.45, 0.0, 0.10, 15.0, 0.48, 16.0, 0.35, 0.10, 0.60];
const EYE_CORNER: Row = [2.7, 2.2, 0.65, 28.0, 0.27, 62.0, 0.50, 19.0, 0.32, 0.45, 0.60];
const NOSE_BACK: Row = [2.8, 3.0, 0.76, 50.0, 0.29, 80.0, 0.42, 7.0, 0.88, 0.90, 1.00];
const NOSE_TIP: Row = [2.1, 3.7, 0.78, 75.0, 0.33, 90.0, 0.40, 5.5, 0.92, 1.10, 0.60];
const NOSE_WING: Row = [1.8, 4.0, 0.78, 80.0, 0.36, 105.0, 0.40, 6.0, 0.92, 1.20, 0.45];
const CHEEKBONE: Row = [2.0, 3.0, 0.75, 60.0, 0.33, 92.0, 0.50, 15.0, 0.50, 1.15, 1.00];
const CHEEK: Row = [2.0, 2.3, 0.75, 45.0, 0.34, 95.0, 0.50, 15.0, 0.45, 1.25, 0.45];
const FOLD: Row = [2.1, 2.7, 0.72, 70.0, 0.35, 120.0, 0.48, 14.0, 0.65, 0.50, 0.40];
const OVER_LIP: Row = [2.1, 2.3, 0.65, 35.0, 0.26, 60.0, 0.45, 15.0, 0.50, 0.30, 0.25];
const CHIN: Row = [2.1, 1.9, 0.65, 60.0, 0.32, 90.0, 0.45, 15.0, 0.65, 0.45, 0.15];
const UNDER_CHIN: Row = [2.4, 2.1, 0.68, 20.0, 0.27, 50.0, 0.52, 18.0, 0.35, 0.40, 0.15];
const NECK: Row = [2.7, 1.9, 0.70, 15.0, 0.28, 50.0, 0.55, 22.0, 0.25, 0.35, 0.20];
const EAR: Row = [1.4, 3.3, 0.75, 26.0, 0.27, 75.0, 0.50, 13.0, 0.40, 0.40, 0.35];
const LID: Row = [2.8, 2.8, 0.50, 0.0, 0.10, 12.0, 0.44, 8.0, 0.35, 0.0, 0.10];
const SCALP: Row = [2.8, 1.9, 0.70, 30.0, 0.20, 70.0, 0.60, 14.0, 0.60, 0.10, 0.30];
const TRUNK: Row = [2.7, 1.45, 0.70, 15.0, 0.25, 45.0, 0.60, 22.0, 0.25, 0.35, 0.25];
const HAND: Row = [3.1, 3.1, 0.66, 0.0, 0.20, 30.0, 0.80, 45.0, 0.22, 0.50, 0.30];

/// Where they lie on the flat face, and how far each reaches.
const FACE: [(&Row, f32, f32, f32); 19] = [
    (&FOREHEAD, 0.0, 76.0, 20.0), (&FOREHEAD, 34.0, 74.0, 18.0), (&BETWEEN_BROWS, 0.0, 38.0, 8.0), (&TEMPLE, 64.0, 46.0, 14.0), (&UNDER_EYE, 30.0, 6.0, 7.0), (&EYE_CORNER, 57.0, 17.0, 9.0), (&NOSE_BACK, 0.0, 10.0, 9.0), (&NOSE_TIP, 0.0, -18.0, 8.0), (&NOSE_WING, 17.0, -24.0, 5.0), (&CHEEKBONE, 48.0, -8.0, 12.0),
    (&CHEEK, 52.0, -40.0, 17.0), (&FOLD, 31.0, -40.0, 4.0), (&OVER_LIP, 0.0, -44.0, 6.0), (&OVER_LIP, 15.0, -46.0, 6.0), (&CHIN, 0.0, -84.0, 12.0), (&CHIN, 20.0, -84.0, 13.0), (&UNDER_CHIN, 25.0, -108.0, 12.0), (&NECK, 0.0, -140.0, 25.0), (&NECK, 40.0, -140.0, 25.0),
];

/// The skin at a place. `head`, `ear`, `lid`, `hand`: how much of the place belongs to each.
pub fn region(p: P, head: f32, ear: f32, lid: f32, hand: f32) -> Region {
    let [x, y] = plane(p);
    let (mut r, mut all) = ([0.0f32; PARTS], 1e-30);
    for (row, cx, cy, reach) in FACE {
        for s in if cx > 0.0 { &[1.0f32, -1.0][..] } else { &[1.0][..] } {
            let w = (-0.75 * ((x - s * cx).powi(2) + (y - cy).powi(2)) / (reach * reach)).exp() + 1e-12;
            all += w;
            r.iter_mut().zip(row).for_each(|(r, v)| *r += w * v);
        }
    }
    r.iter_mut().for_each(|v| *v /= all);
    let mut over = |row: &Row, k: f32| r.iter_mut().zip(row).for_each(|(r, v)| *r += (v - *r) * k.clamp(0.0, 1.0));
    // the back of the head and the neck, then what is no head
    over(&SCALP, smooth(88.0, 105.0, round(p)) * smooth(1.50, 1.54, p[1]) + smooth(1.672, 1.690, p[1]));
    over(&NECK, smooth(1.49, 1.45, p[1]) * smooth(0.10, 0.06, p[2]) + smooth(80.0, 110.0, round(p)) * smooth(1.56, 1.50, p[1]));
    over(&TRUNK, (1.0 - head).max(smooth(1.415, 1.385, p[1])));
    over(&HAND, hand);
    over(&LID, lid);
    over(&EAR, ear);
    Region { mel: (r[0] / CHEEK[0]).ln(), blood: (r[1] / CHEEK[1]).ln(), ..Region::of(r) }
}

/// How high the hair begins there. With the years it moves back on men, at the temples first.
pub fn hairline(p: P, man: bool, age: f32) -> f32 {
    hairline_at(round(p), man, age)
}

fn hairline_at(a: f32, man: bool, age: f32) -> f32 {
    if man {
        let back = ((age - 28.0) / 40.0).clamp(0.0, 1.0);
        // the ears stand at 66 to 90 degrees, up to 1.603
        line(a, &[(0.0, 1.6690), (14.0, 1.6695), (28.0, 1.6700), (38.0, 1.6660), (45.0, 1.6560), (50.0, 1.6430), (54.0, 1.6250), (57.0, 1.6000), (60.0, 1.5780), (64.5, 1.5730), (68.0, 1.5960), (72.0, 1.6060), (86.0, 1.6060), (92.0, 1.5900), (98.0, 1.5720), (110.0, 1.5560), (130.0, 1.5440), (150.0, 1.5380), (180.0, 1.5360)])
            + back * line(a, &[(0.0, 0.007), (22.0, 0.016), (36.0, 0.026), (48.0, 0.020), (55.0, 0.006), (62.0, 0.0), (180.0, 0.0)])
    } else {
        line(a, &[(0.0, 1.6680), (22.0, 1.6690), (36.0, 1.6640), (45.0, 1.6500), (51.0, 1.6280), (56.0, 1.5980), (60.0, 1.5830), (64.5, 1.5800), (68.0, 1.5980), (72.0, 1.6060), (86.0, 1.6060), (92.0, 1.5900), (98.0, 1.5720), (110.0, 1.5540), (130.0, 1.5430), (150.0, 1.5380), (180.0, 1.5340)])
    }
}

/// 0..1: how thickly hair grows on the head. `ear`: how much of the place is ear.
pub fn scalp(p: P, man: bool, age: f32, ear: f32, seed: u32) -> f32 {
    if p[1] < 1.50 {
        return 0.0;
    }
    let ragged = 0.0036 * noise(p, 150.0, seed + 5) + 0.0026 * noise(p, 520.0, seed + 9) + 0.0016 * noise(p, 1700.0, seed + 13);
    // on old men it grows thin on top
    let thin = if man { 0.62 * ((age - 46.0) / 26.0).clamp(0.0, 1.0) * smooth(1.655, 1.690, p[1]) } else { 0.0 };
    // how far from the line, not how far above it: beside the temples it runs almost straight down
    let (a, step) = (round(p), 2.0f32);
    let rise = (hairline_at(a + step, man, age) - hairline_at(a - step, man, age)) / (2.0 * step.to_radians() * 0.080);
    smooth(-0.004, 0.009, (p[1] - hairline_at(a, man, age)) / rise.hypot(1.0) + ragged) * (1.0 - smooth(0.05, 0.4, ear)) * (1.0 - thin)
}

/// Along the brow, 0 at the nose to 1 at the temple, how far above its middle line, and half its width there. `arch`:
/// how high it rises against the usual, -1..1.
pub fn along_brow(p: P, man: bool, arch: f32) -> (f32, f32, f32) {
    let (a, b) = if man { (0.0135, 0.0560) } else { (0.0145, 0.0565) };
    let t = (p[0].abs() - a) / (b - a);
    let eye = 1.6044;
    let (mid, half) = if man {
        (line(t, &[(0.0, 0.0158), (0.2, 0.0172), (0.45, 0.0193), (0.66, 0.0201 + 0.0012 * arch), (0.82, 0.0186), (1.0, 0.0146)]), line(t, &[(0.0, 0.0034), (0.15, 0.0046), (0.45, 0.0045), (0.7, 0.0034), (1.0, 0.0011)]))
    } else {
        (line(t, &[(0.0, 0.0172), (0.2, 0.0186), (0.45, 0.0215), (0.66, 0.0230 + 0.0016 * arch), (0.82, 0.0215), (1.0, 0.0165)]), line(t, &[(0.0, 0.0026), (0.15, 0.0034), (0.45, 0.0032), (0.7, 0.0023), (1.0, 0.0007)]))
    };
    (t, p[1] - eye - mid, half)
}

/// 0..1: how thickly the brows grow.
pub fn brow(p: P, man: bool, thick: f32, arch: f32, seed: u32) -> f32 {
    if !(1.600..1.645).contains(&p[1]) || p[2] < 0.070 {
        return 0.0;
    }
    let (t, up, half) = along_brow(p, man, arch);
    if !(-0.08..1.05).contains(&t) {
        return 0.0;
    }
    let half = half * thick;
    let ragged = 0.0009 * noise(p, 420.0, seed + 11) + 0.0005 * noise(p, 1500.0, seed + 12);
    smooth(half + 0.0012, half - 0.0014, up.abs() + ragged) * smooth(-0.08, 0.26, t) * smooth(1.05, 0.80, t)
}

/// 0..1: how thickly a beard grows. `lip`: how much of the place is lip.
pub fn beard(p: P, lip: f32, seed: u32) -> f32 {
    if !(1.44..1.61).contains(&p[1]) {
        return 0.0;
    }
    let a = round(p);
    // from the ears down the cheek to the corner of the mouth, and the upper lip
    let top = line(a, &[(0.0, 1.5560), (9.0, 1.5560), (15.0, 1.5530), (20.0, 1.5450), (28.0, 1.5330), (42.0, 1.5420), (52.0, 1.5570), (57.0, 1.5760), (61.0, 1.5860), (66.0, 1.5800), (71.0, 1.5450), (80.0, 1.5250), (100.0, 1.50)]);
    let low = line(a, &[(0.0, 1.462), (40.0, 1.470), (60.0, 1.488), (70.0, 1.505), (80.0, 1.530), (90.0, 1.56)]);
    let ragged = 0.004 * noise(p, 130.0, seed + 21) + 0.003 * noise(p, 420.0, seed + 23);
    // thinner on the cheeks and beside the lower lip than on lip, chin and jaw
    let [x, y] = plane(p);
    let thin = 1.0 - 0.45 * (-((x.abs() - 40.0) / 15.0).powi(2) - ((y + 45.0) / 16.0).powi(2)).exp() - 0.6 * (-((x.abs() - 19.0) / 6.0).powi(2) - ((y + 70.0) / 6.0).powi(2)).exp();
    smooth(-0.006, 0.008, top - p[1] + ragged) * smooth(-0.006, 0.012, p[1] - low + ragged) * (1.0 - smooth(0.20, 0.46, lip)) * smooth(0.0, 0.02, p[2] + 0.01) * thin
}

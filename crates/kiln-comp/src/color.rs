// SPDX-License-Identifier: GPL-2.0-or-later
// White point balancing ported from Blender (source/blender/blenlib/intern/math_color.cc
// whitepoint_from_temp_tint / chromatic_adaption_matrix), Copyright Blender Authors, GPL-2.0-or-later.
// Kiln as a whole is GPL-3.0-or-later.

//! Colour Balance white point mode: temperature/tint white points and a Bradford adaption matrix in
//! scene-linear Rec.709.

type M3 = [[f32; 3]; 3];

/// Linear Rec.709 -> CIE XYZ (D65), Blender's scene-linear -> `cie_xyz_d65_interchange`.
const REC709_TO_XYZ: M3 = [
    [0.412_390_8, 0.357_584_33, 0.180_480_8],
    [0.212_639, 0.715_168_7, 0.072_192_32],
    [0.019_330_818, 0.119_194_78, 0.950_532_2],
];

fn mul(a: &M3, b: &M3) -> M3 {
    let mut r = [[0.0; 3]; 3];
    for (i, row) in r.iter_mut().enumerate() {
        for (j, x) in row.iter_mut().enumerate() {
            *x = (0..3).map(|k| a[i][k] * b[k][j]).sum();
        }
    }
    r
}

fn mulv(a: &M3, v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| a[i][0] * v[0] + a[i][1] * v[1] + a[i][2] * v[2])
}

fn inverse(m: &M3) -> M3 {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    let id = 1.0 / det;
    [
        [
            (m[1][1] * m[2][2] - m[1][2] * m[2][1]) * id,
            (m[0][2] * m[2][1] - m[0][1] * m[2][2]) * id,
            (m[0][1] * m[1][2] - m[0][2] * m[1][1]) * id,
        ],
        [
            (m[1][2] * m[2][0] - m[1][0] * m[2][2]) * id,
            (m[0][0] * m[2][2] - m[0][2] * m[2][0]) * id,
            (m[0][2] * m[1][0] - m[0][0] * m[1][2]) * id,
        ],
        [
            (m[1][0] * m[2][1] - m[1][1] * m[2][0]) * id,
            (m[0][1] * m[2][0] - m[0][0] * m[2][1]) * id,
            (m[0][0] * m[1][1] - m[0][1] * m[1][0]) * id,
        ],
    ]
}

/// XYZ (Y = 1) of a temperature (K) / tint white point.
pub fn whitepoint_from_temp_tint(temperature: f32, tint: f32) -> [f32; 3] {
    const INV_T: [f32; 31] = [
        0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0, 90.0, 100.0, 125.0, 150.0, 175.0,
        200.0, 225.0, 250.0, 275.0, 300.0, 325.0, 350.0, 375.0, 400.0, 425.0, 450.0, 475.0, 500.0,
        525.0, 550.0, 575.0, 600.0,
    ];
    const UV: [[f32; 2]; 31] = [
        [0.18006, 0.26352],
        [0.18066, 0.26589],
        [0.18133, 0.26846],
        [0.18208, 0.27119],
        [0.18293, 0.27407],
        [0.18388, 0.27709],
        [0.18494, 0.28021],
        [0.18611, 0.28342],
        [0.18740, 0.28668],
        [0.18880, 0.28997],
        [0.19032, 0.29326],
        [0.19462, 0.30141],
        [0.19962, 0.30921],
        [0.20525, 0.31647],
        [0.21142, 0.32312],
        [0.21807, 0.32909],
        [0.22511, 0.33439],
        [0.23247, 0.33904],
        [0.24010, 0.34308],
        [0.24792, 0.34655],
        [0.25591, 0.34951],
        [0.26400, 0.35200],
        [0.27218, 0.35407],
        [0.28039, 0.35577],
        [0.28863, 0.35714],
        [0.29685, 0.35823],
        [0.30505, 0.35907],
        [0.31320, 0.35968],
        [0.32129, 0.36011],
        [0.32931, 0.36038],
        [0.33724, 0.36051],
    ];
    const ISO: [f32; 31] = [
        -0.24341, -0.25479, -0.26876, -0.28539, -0.30470, -0.32675, -0.35156, -0.37915, -0.40955,
        -0.44278, -0.47888, -0.58204, -0.70471, -0.84901, -1.0182, -1.2168, -1.4512, -1.7298,
        -2.0637, -2.4681, -2.9641, -3.5814, -4.3633, -5.3762, -6.7262, -8.5955, -11.324, -15.628,
        -23.325, -40.770, -116.45,
    ];
    let it = (1e6 / temperature.max(1e-6)).clamp(0.0, 600.0 - 1e-6);
    let i = if it < 100.0 {
        it as usize / 10
    } else {
        (it - 100.0) as usize / 25 + 10
    };
    let f = (it - INV_T[i]) / (INV_T[i + 1] - INV_T[i]);
    let uv = [
        UV[i][0] + (UV[i + 1][0] - UV[i][0]) * f,
        UV[i][1] + (UV[i + 1][1] - UV[i][1]) * f,
    ];
    let norm = |v: [f32; 2]| {
        let l = (v[0] * v[0] + v[1] * v[1]).sqrt();
        [v[0] / l, v[1] / l]
    };
    let lo = norm([1.0, ISO[i]]);
    let hi = norm([1.0, ISO[i + 1]]);
    let iso = norm([lo[0] + (hi[0] - lo[0]) * f, lo[1] + (hi[1] - lo[1]) * f]);
    let tuv = [
        uv[0] - iso[0] * tint / 3000.0,
        uv[1] - iso[1] * tint / 3000.0,
    ];
    let d = 2.0 * tuv[0] - 8.0 * tuv[1] + 4.0;
    let x = 3.0 * tuv[0] / d;
    let y = 2.0 * tuv[1] / d;
    [x / y, 1.0, (1.0 - x - y) / y]
}

/// Bradford chromatic adaption from one XYZ white to another.
pub fn chromatic_adaption_matrix(from: [f32; 3], to: [f32; 3]) -> [[f32; 3]; 3] {
    // Rows of Blender's column-major float3x3(float3(0.8951, -0.7502, 0.0389), ...).
    let bradford: M3 = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    let fl = mulv(&bradford, [from[0] / from[1], 1.0, from[2] / from[1]]);
    let tl = mulv(&bradford, [to[0] / to[1], 1.0, to[2] / to[1]]);
    let s: M3 = [
        [tl[0] / fl[0], 0.0, 0.0],
        [0.0, tl[1] / fl[1], 0.0],
        [0.0, 0.0, tl[2] / fl[2]],
    ];
    mul(&inverse(&bradford), &mul(&s, &bradford))
}

/// The scene-linear white point balance matrix (rows).
pub fn white_point_matrix(
    in_temp: f32,
    in_tint: f32,
    out_temp: f32,
    out_tint: f32,
) -> [[f32; 3]; 3] {
    let a = chromatic_adaption_matrix(
        whitepoint_from_temp_tint(in_temp, in_tint),
        whitepoint_from_temp_tint(out_temp, out_tint),
    );
    mul(&inverse(&REC709_TO_XYZ), &mul(&a, &REC709_TO_XYZ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_white_is_identity() {
        let m = white_point_matrix(6500.0, 10.0, 6500.0, 10.0);
        for (i, row) in m.iter().enumerate() {
            for (j, x) in row.iter().enumerate() {
                assert!((x - if i == j { 1.0 } else { 0.0 }).abs() < 1e-4);
            }
        }
        // Warmer input white -> cooler correction: blue gains relative to red.
        let w = mulv(
            &white_point_matrix(4000.0, 10.0, 6500.0, 10.0),
            [1.0, 1.0, 1.0],
        );
        assert!(w[2] > w[0]);
    }
}

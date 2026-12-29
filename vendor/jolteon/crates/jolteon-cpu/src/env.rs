//! Zero-Asset Procedural Studio HDRIs, Blender 5.0 Multiple Scattering Physical Sky (Rayleigh +
//! Mie + Ozone + multi-scatter), Radiance `.hdr` RGBE RLE reader, and `<3 ms` CPU IBL Baker
//! (L2 SH + 5-mip GGX FIS + 2D Piecewise-Constant CDF for MIS path tracing).

use jolteon_ir::{kelvin_to_rgb, EnvConfig, EnvPreset, Texture2D, Vec2, Vec3, INV_PI, PI, TAU};

/// Baked environment map ready for both Fast/EEVEE-Lite (L2 SH + 5-mip GGX) and Cycles-Lite (2D CDF).
#[derive(Clone, Debug)]
pub struct BakedEnv {
    pub width: usize,
    pub height: usize,
    /// Linear HDR equirectangular pixels (`width * height`).
    pub pixels: Vec<Vec3>,
    /// L2 Spherical Harmonics (9 RGB coefficients) for diffuse irradiance (`~1% error`).
    pub sh_l2: [Vec3; 9],
    /// Kiln patch k216: the soft light of the whole sky, for what shines softly. `sh_l2` lacks the part that is a wide lamp
    /// ([`BakedEnv::build_kiln_lamp`]); without such a lamp the two are equal.
    pub sh_shine: [Vec3; 9],
    /// 5-mip prefiltered specular equirectangular pyramid (`roughness` levels 0.0..1.0).
    pub spec_mips: Vec<(usize, usize, Vec<Vec3>)>,
    /// Kiln patch m08: `pixels` hold a sun that the world lighting does not see: clamp them to this value for a mirror
    /// (0 = no sun).
    pub sun_clamp: f32,
    /// 2D piecewise-constant CDF for importance sampling, weighted by `L · sin_band(y)` where
    /// `sin_band(y)` is the mean of `sin θ` over row `y`. Each texel's weight is then exactly
    /// proportional to its luminance times its solid angle.
    pub row_cdf: Vec<f32>,
    pub cond_cdf: Vec<f32>,
    pub total_weight: f32,
    pub rotation_rad: f32,
    pub exposure_scale: f32,
    pub bg_blur: f32,
    pub bg_exposure_scale: f32,
}

/// Kiln patch k19: Blender EEVEE's world sun extraction (World > Settings > Sun, `sun_threshold`): world radiance
/// above the threshold (brightest channel) is cut from the world lighting and returned as one sun.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct KilnWorldSun {
    /// Unit world-space direction towards the sun (excess-weighted mean direction).
    pub dir_to_sun: Vec3,
    /// Linear RGB irradiance (W/m², perpendicular to the sun) of the cut radiance.
    pub irradiance: Vec3,
}

/// Kiln patch k19: clamp `pix` (an equirect of `w x h`, rotated by `rot_rad` like the SH bake) at `threshold`
/// on its brightest channel and sum the excess into a [`KilnWorldSun`] (`None` when nothing exceeds it).
///
/// ```
/// use jolteon_cpu::env::kiln_extract_world_sun;
/// use jolteon_ir::Vec3;
/// let (w, h) = (16, 8);
/// let mut pix = vec![Vec3::splat(1.0); w * h];
/// pix[0] = Vec3::new(50.0, 40.0, 30.0); // top row: near the +Z pole
/// let sun = kiln_extract_world_sun(&mut pix, w, h, 0.0, 10.0).unwrap();
/// assert!(sun.dir_to_sun.z > 0.9);
/// assert_eq!(pix[0], Vec3::new(10.0, 8.0, 6.0));
/// assert!(kiln_extract_world_sun(&mut pix, w, h, 0.0, 10.0).is_none());
/// ```
pub fn kiln_extract_world_sun(pix: &mut [Vec3], w: usize, h: usize, rot_rad: f32, threshold: f32) -> Option<KilnWorldSun> {
    let (d_phi, d_theta) = (TAU / w as f32, PI / h as f32);
    let (mut e, mut dsum) = (Vec3::ZERO, Vec3::ZERO);
    for y in 0..h {
        let theta = ((y as f32 + 0.5) / h as f32) * PI;
        let (st, ct) = (theta.sin(), theta.cos());
        let d_omega = st * d_phi * d_theta;
        for x in 0..w {
            let p = &mut pix[y * w + x];
            let m = p.x.max(p.y).max(p.z);
            if m <= threshold {
                continue;
            }
            let clamped = *p * (threshold / m);
            let excess = (*p - clamped) * d_omega;
            *p = clamped;
            let phi = ((x as f32 + 0.5) / w as f32) * TAU - rot_rad;
            e += excess;
            dsum += Vec3::new(st * phi.cos(), st * phi.sin(), ct) * excess.x.max(excess.y).max(excess.z);
        }
    }
    (e.x.max(e.y).max(e.z) > 0.0 && dsum.dot(dsum) > 0.0).then(|| KilnWorldSun { dir_to_sun: dsum.normalize(), irradiance: e })
}

/// Kiln patch k210: how wide the lamp of [`kiln_extract_sky_lamp`] is, degrees, and how far from straight above it may stand.
pub const KILN_SKY_LAMP: f32 = 100.0;
const KILN_SKY_LAMP_LEAN: f32 = 40.0;

/// Kiln patch k210: `fast` sees no shadow of a sky, so things on a cloudy day float. A part of the light, all that is equal in
/// a wide circle around where most of it comes from, is taken out of `pix` (as in [`kiln_extract_world_sun`]) and comes back
/// as a lamp as wide as that circle: the same light, with a soft shadow under things.
///
/// ```
/// use jolteon_cpu::env::kiln_extract_sky_lamp;
/// use jolteon_ir::Vec3;
/// let (w, h) = (128, 64);
/// // an even sky over black ground
/// let mut pix: Vec<Vec3> = (0..w * h).map(|i| Vec3::splat(if i < w * h / 2 { 1.0 } else { 0.0 })).collect();
/// let lamp = kiln_extract_sky_lamp(&mut pix, w, h, 0.0).unwrap();
/// assert!(lamp.dir_to_sun.z > 0.999);
/// // 100 degrees of it: the square of the sine of 50 of the light on flat ground
/// assert!((lamp.irradiance.x / std::f32::consts::PI - 0.587).abs() < 0.02, "{lamp:?}");
/// assert!(pix[0].x < 0.01 && pix[w * 31].x == 1.0);
/// ```
pub fn kiln_extract_sky_lamp(pix: &mut [Vec3], w: usize, h: usize, rot_rad: f32) -> Option<KilnWorldSun> {
    let at = |i: usize| {
        let (theta, phi) = (((i / w) as f32 + 0.5) / h as f32 * PI, ((i % w) as f32 + 0.5) / w as f32 * TAU - rot_rad);
        let st = theta.sin();
        (Vec3::new(st * phi.cos(), st * phi.sin(), theta.cos()), st * (TAU / w as f32) * (PI / h as f32))
    };
    let half = w * (h / 2);
    let mut to = Vec3::ZERO;
    for (i, p) in pix[..half].iter().enumerate() {
        let (d, omega) = at(i);
        to += d * (p.luminance() * d.z * omega);
    }
    let side = to.x.hypot(to.y);
    let lean = side.atan2(to.z).min(KILN_SKY_LAMP_LEAN.to_radians());
    let part = lean.sin() / side.max(1e-12);
    let axis = Vec3::new(to.x * part, to.y * part, lean.cos());
    let near = (KILN_SKY_LAMP / 2.0).to_radians().cos();
    let (mut all, mut even) = (0.0f32, Vec3::ZERO);
    let on: Vec<(usize, f32)> = (0..half)
        .filter_map(|i| {
            let (d, omega) = at(i);
            let c = d.dot(axis);
            (c > near).then_some((i, c * omega))
        })
        .collect();
    for &(i, c) in &on {
        all += c;
        even += pix[i] * c;
    }
    even = even / all.max(1e-12);
    let mut e = Vec3::ZERO;
    for (i, c) in on {
        let l = Vec3::new(pix[i].x.min(even.x), pix[i].y.min(even.y), pix[i].z.min(even.z));
        pix[i] = pix[i] - l;
        e += l * c;
    }
    (e.x.max(e.y).max(e.z) > 1e-4).then_some(KilnWorldSun { dir_to_sun: axis, irradiance: e })
}

/// Kiln patches k210, k216: `sh` gives flat ground the light that `pix` really has for it; the little it lacks comes from above.
fn kiln_level_sh(sh: &mut [Vec3; 9], pix: &[Vec3], w: usize, h: usize) {
    let mut real = Vec3::ZERO;
    for y in 0..h / 2 {
        let theta = (y as f32 + 0.5) / h as f32 * PI;
        let row = pix[y * w..(y + 1) * w].iter().fold(Vec3::ZERO, |a, p| a + *p);
        real += row * (theta.sin() * theta.cos() * (TAU / w as f32) * (PI / h as f32));
    }
    let half = (real - flat_light(sh)) * 0.5;
    sh[0] += half * (0.282095 / 0.25);
    sh[2] += half * (0.488603 / 0.5);
}

/// What flat ground gets from the three bands of `sh`.
fn flat_light(sh: &[Vec3; 9]) -> Vec3 {
    sh[0] * (0.25 / 0.282095) + sh[2] * (0.5 / 0.488603) + sh[6] * (0.315392 * PI / 2.0)
}

impl BakedEnv {
    pub fn build(cfg: &EnvConfig) -> Self {
        Self::build_inner(cfg, None, false).0
    }

    /// Kiln patch k19: [`BakedEnv::build`] with EEVEE's world sun extraction: the specular mips and SH (the world
    /// lighting) use the HDRI clamped at `sun_threshold`; the camera background and the NEE CDF keep the full
    /// HDRI. The excess comes back as a sun for the caller to add to the scene lights.
    ///
    /// ```
    /// use jolteon_cpu::env::BakedEnv;
    /// use jolteon_ir::EnvConfig;
    /// let (env, sun) = BakedEnv::build_kiln(&EnvConfig::default(), 1e9);
    /// assert!(sun.is_none() && env.spec_mips.len() == 5);
    /// ```
    pub fn build_kiln(cfg: &EnvConfig, sun_threshold: f32) -> (Self, Option<KilnWorldSun>) {
        let (env, sun, _) = Self::build_inner(cfg, Some(sun_threshold), false);
        (env, sun)
    }

    /// Kiln patch k210: [`BakedEnv::build_kiln`] with a part of the sky as a wide lamp ([`kiln_extract_sky_lamp`]), the third.
    /// Only `sh_l2` loses that light. What things mirror, sharp (`spec_mips`) or soft (`sh_shine`), keeps it, so the lamp is to light only
    /// what is matt (k215).
    ///
    /// ```
    /// use jolteon_cpu::env::BakedEnv;
    /// use jolteon_ir::{EnvConfig, EnvPreset, Vec3};
    /// let sky = EnvConfig { preset: EnvPreset::Solid(Vec3::splat(1.0)), ..EnvConfig::default() };
    /// let ((all, _), (rest, _, lamp)) = (BakedEnv::build_kiln(&sky, 10.0), BakedEnv::build_kiln_lamp(&sky, 10.0));
    /// assert!(lamp.is_some() && rest.sh_l2[0].x < 0.9 * all.sh_l2[0].x);
    /// assert_eq!(rest.spec_mips, all.spec_mips);
    /// assert!((rest.sh_shine[0].x / all.sh_l2[0].x - 1.0).abs() < 1e-3);
    /// ```
    pub fn build_kiln_lamp(cfg: &EnvConfig, sun_threshold: f32) -> (Self, Option<KilnWorldSun>, Option<KilnWorldSun>) {
        Self::build_inner(cfg, Some(sun_threshold), true)
    }

    fn build_inner(cfg: &EnvConfig, sun_threshold: Option<f32>, sky_lamp: bool) -> (Self, Option<KilnWorldSun>, Option<KilnWorldSun>) {
        let exposure_scale = 2.0f32.powf(cfg.exposure_ev);
        let bg_blur = cfg.bg_blur.clamp(0.0, 1.0);
        let bg_exposure_scale = 2.0f32.powf(cfg.bg_exposure_ev);
        let rotation_rad = cfg.rotation_deg * (PI / 180.0);

        let (width, height, mut pixels) = match &cfg.preset {
            EnvPreset::Solid(c) => (16, 8, vec![*c * exposure_scale; 16 * 8]),
            EnvPreset::Hdri(tex) => {
                let w = (tex.width as usize).clamp(32, 2048);
                let h = (tex.height as usize).clamp(16, 1024);
                let mut pix = vec![Vec3::ZERO; w * h];
                let exact_f32 = tex.width as usize == w
                    && tex.height as usize == h
                    && tex.rgba32f.len() >= w * h * 4;
                let pix_ptr = pix.as_mut_ptr() as usize;
                crate::sampler::parallel_for_chunks(h, |y| {
                    // SAFETY: Each row `y` writes disjoint `[y*w .. (y+1)*w)` in `pix`.
                    let row = unsafe {
                        std::slice::from_raw_parts_mut((pix_ptr as *mut Vec3).add(y * w), w)
                    };
                    if exact_f32 {
                        let base = y * w * 4;
                        for x in 0..w {
                            let i = base + x * 4;
                            let r = tex.rgba32f[i];
                            let g = tex.rgba32f[i + 1];
                            let b = tex.rgba32f[i + 2];
                            row[x] = Vec3::new(
                                if r.is_finite() { r.max(0.0) } else { 0.0 },
                                if g.is_finite() { g.max(0.0) } else { 0.0 },
                                if b.is_finite() { b.max(0.0) } else { 0.0 },
                            ) * exposure_scale;
                        }
                    } else {
                        let v = (y as f32 + 0.5) / h as f32;
                        for x in 0..w {
                            let u = (x as f32 + 0.5) / w as f32;
                            let c = tex.sample_bilinear(u, v).xyz();
                            row[x] = Vec3::new(
                                if c.x.is_finite() { c.x.max(0.0) } else { 0.0 },
                                if c.y.is_finite() { c.y.max(0.0) } else { 0.0 },
                                if c.z.is_finite() { c.z.max(0.0) } else { 0.0 },
                            ) * exposure_scale;
                        }
                    }
                });
                (w, h, pix)
            }
            EnvPreset::PhysicalSky {
                sun_elevation_deg,
                sun_azimuth_deg,
                air_density,
                dust_density,
                ozone_density,
                altitude_m,
            } => {
                let (w, h) = (128, 64);
                let pix = synthesize_ms_sky(
                    w, h, *sun_elevation_deg, *sun_azimuth_deg,
                    *air_density, *dust_density, *ozone_density, *altitude_m,
                );
                (w, h, pix)
            }
            EnvPreset::ClearDaySky => {
                let (w, h) = (128, 64);
                let pix = synthesize_ms_sky(w, h, 42.0, 35.0, 1.0, 1.0, 1.0, 0.0);
                (w, h, pix)
            }
            EnvPreset::GoldenHourSky => {
                let (w, h) = (128, 64);
                let pix = synthesize_ms_sky(w, h, 8.0, 55.0, 1.15, 1.8, 1.4, 0.0);
                (w, h, pix)
            }
            EnvPreset::StudioSoft => synthesize_studio_hdri(128, 64, 0),
            EnvPreset::Studio3Point => synthesize_studio_hdri(128, 64, 1),
            EnvPreset::ProductDarkRim => synthesize_studio_hdri(128, 64, 2),
            EnvPreset::ArchOvercast => synthesize_studio_hdri(128, 64, 3),
        };

        if !matches!(cfg.preset, EnvPreset::Solid(_) | EnvPreset::Hdri(_)) {
            for p in &mut pixels {
                *p *= exposure_scale;
            }
        }

        // kiln patch k19: world lighting from the HDRI clamped at the sun threshold.
        let (mut sun, mut lamp) = (None, None);
        let mut clamped = sun_threshold.map(|t| {
            let mut c = pixels.clone();
            sun = kiln_extract_world_sun(&mut c, width, height, rotation_rad, t);
            c
        });

        // 1. Build the 5-mip prefiltered specular pyramid. kiln patch k215: with the light of the wide lamp, which lights only what is matt
        let spec_mips = bake_specular_mips(width, height, clamped.as_deref().unwrap_or(&pixels));

        // 2. Project onto L2 Spherical Harmonics using specular base (<=256x128, <0.15 ms)
        let (sh_w, sh_h) = (width.min(256), height.min(128));
        let project = |pix: &[Vec3]| {
            let small = ((sh_w, sh_h) != (width, height)).then(|| downsample_box(width, height, pix, sh_w, sh_h));
            bake_sh_l2(sh_w, sh_h, small.as_deref().unwrap_or(pix), rotation_rad)
        };
        let whole = sky_lamp.then(|| project(clamped.as_deref().unwrap_or(&pixels))); // kiln patch k216
        if let (true, Some(c)) = (sky_lamp, &mut clamped) {
            lamp = kiln_extract_sky_lamp(c, width, height, rotation_rad);
        }
        let light_pix: &[Vec3] = clamped.as_deref().unwrap_or(&pixels);
        let mut sh_l2 = project(light_pix);
        if sky_lamp {
            // kiln patch k216: all three bands are used beside such a lamp, so none is shortened
            kiln_level_sh(&mut sh_l2, light_pix, width, height);
        } else if sun_threshold.is_some() {
            kiln_limit_sh_l1(&mut sh_l2);
        }

        // 3. Build 2D Piecewise-Constant CDF weighted by L * (mean sin(theta) over the row)
        let mut row_cdf = vec![0.0f32; height];
        let mut cond_cdf = vec![0.0f32; width * height];
        let mut row_sums = vec![0.0f32; height];
        let cond_ptr = cond_cdf.as_mut_ptr() as usize;
        let sums_ptr = row_sums.as_mut_ptr() as usize;
        crate::sampler::parallel_for_chunks(height, |y| {
            let sin_t = row_mean_sin(y, height);
            // SAFETY: Each row `y` writes disjoint `[y*width .. (y+1)*width)` and `row_sums[y]`.
            let row_out = unsafe {
                std::slice::from_raw_parts_mut((cond_ptr as *mut f32).add(y * width), width)
            };
            let mut row_sum = 0.0f32;
            let row_in = &pixels[y * width..(y + 1) * width];
            for x in 0..width {
                let w = row_in[x].luminance().max(1e-5) * sin_t;
                row_sum += w;
                row_out[x] = row_sum;
            }
            if row_sum > 0.0 {
                let inv = 1.0 / row_sum;
                for v in row_out.iter_mut() {
                    *v *= inv;
                }
                row_out[width - 1] = 1.0;
            }
            unsafe {
                *(sums_ptr as *mut f32).add(y) = row_sum;
            }
        });
        let mut total_weight = 0.0f32;
        for y in 0..height {
            total_weight += row_sums[y];
            row_cdf[y] = total_weight;
        }
        if total_weight > 0.0 {
            let inv = 1.0 / total_weight;
            for r in &mut row_cdf { *r *= inv; }
            row_cdf[height - 1] = 1.0;
        }

        (
            Self {
                width,
                height,
                pixels,
                sh_l2,
                sh_shine: whole.unwrap_or(sh_l2),
                spec_mips,
                sun_clamp: if sun.is_some() { sun_threshold.unwrap_or(0.0) } else { 0.0 },
                row_cdf,
                cond_cdf,
                total_weight,
                rotation_rad,
                exposure_scale,
                bg_blur,
                bg_exposure_scale,
            },
            sun,
            lamp,
        )
    }

    #[inline]
    pub fn eval_dir(&self, dir: Vec3) -> Vec3 {
        let d = dir.normalize();
        let phi = (d.y.atan2(d.x) + self.rotation_rad).rem_euclid(TAU);
        let theta = d.z.clamp(-1.0, 1.0).acos();
        let u = phi / TAU;
        let v = theta * INV_PI;
        sample_equirect(&self.pixels, self.width, self.height, u, v)
    }

    /// Evaluate camera-visible sky background respecting `bg_blur` and `bg_exposure_ev`
    /// without altering scene lighting.
    #[inline]
    pub fn eval_background(&self, dir: Vec3) -> Vec3 {
        let c = if self.bg_blur <= 1e-4 {
            self.eval_dir(dir)
        } else {
            self.eval_specular_ibl(dir, self.bg_blur)
        };
        c * self.bg_exposure_scale
    }

    /// Evaluate diffuse irradiance `E(n)` from L2 Spherical Harmonics (Ramamoorthi & Hanrahan 2001).
    #[inline]
    pub fn eval_irradiance_sh(&self, n: Vec3) -> Vec3 {
        let n = n.normalize();
        let c = &self.sh_l2;
        let basis = [
            0.282095 * PI,
            0.488603 * n.y * (2.0 * PI / 3.0),
            0.488603 * n.z * (2.0 * PI / 3.0),
            0.488603 * n.x * (2.0 * PI / 3.0),
            1.092548 * n.x * n.y * (PI * 0.25),
            1.092548 * n.y * n.z * (PI * 0.25),
            0.315392 * (3.0 * n.z * n.z - 1.0) * (PI * 0.25),
            1.092548 * n.x * n.z * (PI * 0.25),
            0.546274 * (n.x * n.x - n.y * n.y) * (PI * 0.25),
        ];
        let mut out = Vec3::ZERO;
        for i in 0..9 {
            out += c[i] * basis[i];
        }
        out.max(Vec3::ZERO)
    }

    /// Evaluate prefiltered specular radiance from 5-mip pyramid (`roughness` in `[0, 1]`).
    #[inline]
    pub fn eval_specular_ibl(&self, r_dir: Vec3, roughness: f32) -> Vec3 {
        let d = r_dir.normalize();
        let phi = (d.y.atan2(d.x) + self.rotation_rad).rem_euclid(TAU);
        let theta = d.z.clamp(-1.0, 1.0).acos();
        let u = phi / TAU;
        let v = theta * INV_PI;
        let max_mip = (self.spec_mips.len().saturating_sub(1)) as f32;
        // kiln patch k18: EEVEE's sphere-probe roughness -> mip mapping, and its blend to the SH above 0.7.
        let lod = kiln_probe_roughness_lod(roughness).clamp(0.0, max_mip);
        let m0 = lod.floor() as usize;
        let m1 = (m0 + 1).min(self.spec_mips.len() - 1);
        let t = lod - m0 as f32;
        let (w0, h0, ref p0) = self.spec_mips[m0];
        let (w1, h1, ref p1) = self.spec_mips[m1];
        let c0 = sample_equirect(p0, w0, h0, u, v);
        let c1 = sample_equirect(p1, w1, h1, u, v);
        c0.lerp(c1, t).lerp(self.eval_irradiance_sh(d) * INV_PI, kiln_probe_sh_mix(roughness))
    }

    /// Fast Real-Time specular IBL (single nearest mip; falls back to L2 SH for very rough surfaces >= 0.85).
    #[inline]
    pub fn eval_specular_ibl_fast(&self, r_dir: Vec3, roughness: f32) -> Vec3 {
        if roughness >= 0.85 {
            return self.eval_irradiance_sh(r_dir) * INV_PI;
        }
        let d = r_dir.normalize();
        let phi = d.y.atan2(d.x) + self.rotation_rad;
        let u = phi * (1.0 / TAU);
        let u = u - u.floor();
        let v = d.z.clamp(-1.0, 1.0).acos() * INV_PI;
        let max_mip = self.spec_mips.len().saturating_sub(1);
        let m = ((roughness.clamp(0.0, 1.0) * max_mip as f32 + 0.5) as usize).min(max_mip);
        let (wm, hm, ref pm) = self.spec_mips[m];
        sample_equirect(pm, wm, hm, u, v)
    }

    /// Importance-sample the environment map via 2D Piecewise-Constant CDF -> `(dir, radiance, pdf)`.
    pub fn sample(&self, u: Vec2) -> (Vec3, Vec3, f32) {
        if self.total_weight <= 0.0 {
            let d = crate::sampler::sample_uniform_sphere(u);
            return (d, Vec3::ZERO, 1.0 / (4.0 * PI));
        }
        let (y, fy) = pick_bin(&self.row_cdf, u.y);
        let row = &self.cond_cdf[y * self.width..(y + 1) * self.width];
        let (x, fx) = pick_bin(row, u.x);

        // A uniform point in the texel's solid angle: uniform in `phi` and in `cos(theta)`.
        let phi = (x as f32 + fx) / self.width as f32 * TAU - self.rotation_rad;
        let (cos0, cos1) = row_cos_bounds(y, self.height);
        let cos_t = (cos0 + (cos1 - cos0) * fy).clamp(-1.0, 1.0);
        let sin_t = (1.0 - cos_t * cos_t).max(0.0).sqrt();
        let dir = Vec3::new(sin_t * phi.cos(), sin_t * phi.sin(), cos_t);
        // Radiance as BSDF-sampled rays see it, so both MIS strategies estimate the same integral.
        let rad = self.eval_dir(dir);
        let lum = self.pixels[y * self.width + x].luminance().max(1e-5);
        let pdf = (lum / self.total_weight) * ((self.width * self.height) as f32 / (2.0 * PI * PI));
        (dir, rad, pdf.max(1e-6))
    }

    pub fn pdf_dir(&self, dir: Vec3) -> f32 {
        if self.total_weight <= 0.0 { return 1.0 / (4.0 * PI); }
        let d = dir.normalize();
        let phi = (d.y.atan2(d.x) + self.rotation_rad).rem_euclid(TAU);
        let theta = d.z.clamp(-1.0, 1.0).acos();
        let x = ((phi / TAU) * self.width as f32) as usize % self.width;
        let y = ((theta * INV_PI) * self.height as f32).min((self.height - 1) as f32) as usize;
        let lum = self.pixels[y * self.width + x].luminance().max(1e-5);
        ((lum / self.total_weight) * ((self.width * self.height) as f32 / (2.0 * PI * PI))).max(1e-6)
    }
}

/// `cos(theta)` at the top and bottom edges of equirectangular row `y`.
#[inline]
fn row_cos_bounds(y: usize, height: usize) -> (f32, f32) {
    let step = PI / height as f32;
    ((y as f32 * step).cos(), ((y + 1) as f32 * step).cos())
}

/// Mean of `sin(theta)` over row `y`, so `(2π / w) · (π / h) · row_mean_sin` is a texel's exact
/// solid angle.
#[inline]
fn row_mean_sin(y: usize, height: usize) -> f32 {
    let (cos0, cos1) = row_cos_bounds(y, height);
    ((cos0 - cos1) / (PI / height as f32)).max(1e-7)
}

/// Pick the bin of a normalized CDF holding `u`, and return `u`'s position within it in `[0, 1)`
/// so the same random number also places the sample inside the bin.
#[inline]
fn pick_bin(cdf: &[f32], u: f32) -> (usize, f32) {
    let i = cdf.partition_point(|&v| v < u).min(cdf.len() - 1);
    let lo = if i == 0 { 0.0 } else { cdf[i - 1] };
    let width = cdf[i] - lo;
    let f = if width > 0.0 { (u - lo) / width } else { 0.5 };
    (i, f.clamp(0.0, 0.999_999))
}

#[inline]
fn sample_equirect(pix: &[Vec3], w: usize, h: usize, u: f32, v: f32) -> Vec3 {
    let uf = u - u.floor();
    let fx = uf * w as f32 - 0.5;
    let fy = v.clamp(0.0, 0.99999) * h as f32 - 0.5;
    let flx = fx.floor();
    let fly = fy.floor();
    let ix0 = flx as i32;
    let x0 = if ix0 < 0 { w - 1 } else if (ix0 as usize) >= w { 0 } else { ix0 as usize };
    let x1 = if x0 + 1 < w { x0 + 1 } else { 0 };
    let y0 = (fly as i32).clamp(0, h as i32 - 1) as usize;
    let y1 = (y0 + 1).min(h - 1);
    let tx = fx - flx;
    let ty = fy - fly;
    let c00 = pix[y0 * w + x0];
    let c10 = pix[y0 * w + x1];
    let c01 = pix[y1 * w + x0];
    let c11 = pix[y1 * w + x1];
    c00.lerp(c10, tx).lerp(c01.lerp(c11, tx), ty)
}

/// Procedural studio HDRI synthesizer (0 KB bundled assets, <1 ms on CPU).
fn synthesize_studio_hdri(w: usize, h: usize, style: u32) -> (usize, usize, Vec<Vec3>) {
    struct Softbox { dir: Vec3, half_ang: f32, power: f32, color: Vec3 }
    let (zenith, horizon, ground, boxes): (Vec3, Vec3, Vec3, Vec<Softbox>) = match style {
        // 1: Studio 3-Point (Key + Fill + Cool Rim)
        1 => (
            Vec3::new(0.24, 0.26, 0.30),
            Vec3::new(0.16, 0.17, 0.19),
            Vec3::new(0.07, 0.07, 0.08),
            vec![
                Softbox { dir: Vec3::new(0.65, -0.55, 0.52).normalize(), half_ang: 0.34, power: 6.5, color: kelvin_to_rgb(5600.0) },
                Softbox { dir: Vec3::new(-0.75, -0.40, 0.52).normalize(), half_ang: 0.45, power: 2.2, color: kelvin_to_rgb(6500.0) },
                Softbox { dir: Vec3::new(-0.35, 0.85, 0.38).normalize(), half_ang: 0.28, power: 5.0, color: kelvin_to_rgb(7800.0) },
            ],
        ),
        // 2: Product Dark Rim (dramatic dark studio with crisp overhead & side strips)
        2 => (
            Vec3::new(0.05, 0.06, 0.08),
            Vec3::new(0.03, 0.03, 0.04),
            Vec3::new(0.015, 0.015, 0.02),
            vec![
                Softbox { dir: Vec3::new(0.0, 0.1, 0.99).normalize(), half_ang: 0.25, power: 9.0, color: Vec3::new(1.0, 0.99, 0.96) },
                Softbox { dir: Vec3::new(0.85, 0.45, 0.25).normalize(), half_ang: 0.22, power: 7.5, color: kelvin_to_rgb(5200.0) },
                Softbox { dir: Vec3::new(-0.85, 0.45, 0.25).normalize(), half_ang: 0.22, power: 6.5, color: kelvin_to_rgb(7600.0) },
            ],
        ),
        // 3: Architectural Overcast
        3 => (
            Vec3::new(0.75, 0.82, 0.92),
            Vec3::new(0.95, 0.96, 0.98),
            Vec3::new(0.18, 0.18, 0.17),
            vec![
                Softbox { dir: Vec3::new(0.2, -0.3, 0.93).normalize(), half_ang: 0.65, power: 1.8, color: Vec3::ONE },
            ],
        ),
        // 0: Studio Soft (neutral balanced CAD/product softbox dome)
        _ => (
            Vec3::new(0.32, 0.35, 0.40),
            Vec3::new(0.24, 0.25, 0.27),
            Vec3::new(0.10, 0.10, 0.11),
            vec![
                Softbox { dir: Vec3::new(0.55, -0.50, 0.67).normalize(), half_ang: 0.42, power: 4.8, color: kelvin_to_rgb(5800.0) },
                Softbox { dir: Vec3::new(-0.65, -0.35, 0.67).normalize(), half_ang: 0.50, power: 2.0, color: kelvin_to_rgb(6800.0) },
                Softbox { dir: Vec3::new(0.0, 0.85, 0.52).normalize(), half_ang: 0.36, power: 3.0, color: kelvin_to_rgb(7400.0) },
            ],
        ),
    };

    let mut pix = vec![Vec3::ZERO; w * h];
    for y in 0..h {
        let theta = ((y as f32 + 0.5) / h as f32) * PI;
        let (st, ct) = (theta.sin(), theta.cos());
        for x in 0..w {
            let phi = ((x as f32 + 0.5) / w as f32) * TAU;
            let d = Vec3::new(st * phi.cos(), st * phi.sin(), ct);
            let mut c = if d.z >= 0.0 {
                horizon.lerp(zenith, d.z.powf(0.6))
            } else {
                horizon.lerp(ground, (-d.z).powf(0.45))
            };
            for sb in &boxes {
                let cos_a = d.dot(sb.dir);
                let ang = cos_a.clamp(-1.0, 1.0).acos();
                if ang < sb.half_ang {
                    let t = 1.0 - (ang / sb.half_ang);
                    let falloff = (t * t * (3.0 - 2.0 * t)).powf(1.5);
                    c += sb.color * (sb.power * falloff);
                }
            }
            pix[y * w + x] = c;
        }
    }
    (w, h, pix)
}

/// Blender 5.0-style Multiple Scattering Physical Sky (Rayleigh + Mie + Ozone + multi-scatter, 0 KB assets).
fn synthesize_ms_sky(
    w: usize,
    h: usize,
    sun_elev_deg: f32,
    sun_az_deg: f32,
    air_density: f32,
    dust_density: f32,
    ozone_density: f32,
    altitude_m: f32,
) -> Vec<Vec3> {
    let el = sun_elev_deg * (PI / 180.0);
    let az = sun_az_deg * (PI / 180.0);
    let sun_dir = Vec3::new(az.sin() * el.cos(), -az.cos() * el.cos(), el.sin()).normalize();

    let alt_scale = (-altitude_m.max(0.0) / 8500.0).exp();
    let beta_r = Vec3::new(5.8e-3, 13.5e-3, 33.1e-3) * (air_density.max(0.1) * alt_scale);
    let beta_m = Vec3::splat(3.5e-3 * dust_density.max(0.05) * alt_scale);
    let beta_o = Vec3::new(0.65e-3, 1.88e-3, 0.085e-3) * ozone_density.max(0.0);
    let g_mie = 0.76f32;
    let sun_intensity = 18.0f32;

    let mut pix = vec![Vec3::ZERO; w * h];
    for y in 0..h {
        let theta = ((y as f32 + 0.5) / h as f32) * PI;
        let (st, ct) = (theta.sin(), theta.cos());
        for x in 0..w {
            let phi = ((x as f32 + 0.5) / w as f32) * TAU;
            let d = Vec3::new(st * phi.cos(), st * phi.sin(), ct);
            if d.z < 0.0 {
                // Ground albedo bounce illuminated by sun + ambient sky
                let sun_vis = (sun_dir.z * 3.0).clamp(0.05, 1.0);
                let ground_c = Vec3::new(0.18, 0.17, 0.15) * (0.25 + 1.2 * sun_vis);
                pix[y * w + x] = ground_c;
                continue;
            }
            // Optical airmass (Kasten-Young approximation)
            let view_m = 1.0 / (d.z + 0.15 * (d.z * 57.3 + 3.885).max(0.1).powf(-1.253));
            let sun_m = 1.0 / (sun_dir.z.max(0.0) + 0.15 * (sun_dir.z.max(0.0) * 57.3 + 3.885).max(0.1).powf(-1.253));
            let opt_r_v = beta_r * (view_m * 10.0);
            let opt_m_v = beta_m * (view_m * 4.0);
            let opt_o_v = beta_o * (view_m * 12.0);
            let opt_sun = (beta_r * 10.0 + beta_m * 4.0 + beta_o * 12.0) * sun_m;

            let trans_v = (-(opt_r_v + opt_m_v + opt_o_v)).exp();
            let trans_s = (-opt_sun).exp();

            let cos_g = d.dot(sun_dir).clamp(-1.0, 1.0);
            let phase_r = (3.0 / (16.0 * PI)) * (1.0 + cos_g * cos_g);
            let phase_m = (1.0 / (4.0 * PI)) * ((1.0 - g_mie * g_mie) / (1.0 + g_mie * g_mie - 2.0 * g_mie * cos_g).powf(1.5));

            let scatter_1 = (beta_r * phase_r * 10.0 + beta_m * phase_m * 4.0)
                * (Vec3::ONE - trans_v)
                * trans_s
                * sun_intensity;

            // Multiple-scattering isotropic fill (keeps shadows & twilight naturally lit)
            let ms_fill = (beta_r * 14.0 + beta_m * 3.0) * (Vec3::ONE - trans_v) * (0.35 + 0.65 * sun_dir.z.max(0.0)) * 2.4;

            // Smooth analytical solar disc (kept moderate to avoid fireflies)
            let sun_disc = if cos_g > 0.9994 {
                trans_s * 24.0
            } else {
                Vec3::ZERO
            };

            pix[y * w + x] = (scatter_1 + ms_fill + sun_disc).max(Vec3::ZERO);
        }
    }
    pix
}

/// Kiln patch m14: the most directional light EEVEE's world probe holds. A world lit from one side has an L1 band longer
/// than 0.75 of its L0; EEVEE then shortens the band, by one factor for all three channels (the one the worst needs).
/// Measured on spheres under step, cone and gradient skies: the ratio of directed to mean light stops at 0.866.
///
/// ```
/// use jolteon_ir::Vec3;
/// let mut sh = [Vec3::ZERO; 9];
/// (sh[0], sh[2]) = (Vec3::new(1.0, 1.0, 1.0), Vec3::new(1.5, 0.5, 0.0));
/// jolteon_cpu::env::kiln_limit_sh_l1(&mut sh);
/// assert_eq!(sh[2], Vec3::new(0.75, 0.25, 0.0));
/// ```
pub fn kiln_limit_sh_l1(sh: &mut [Vec3; 9]) {
    let ratio = |l0: f32, a: f32, b: f32, c: f32| if l0 > 0.0 { (a * a + b * b + c * c).sqrt() / l0 } else { 0.0 };
    let [z, a, b, c] = [sh[0], sh[1], sh[2], sh[3]];
    let top = ratio(z.x, a.x, b.x, c.x).max(ratio(z.y, a.y, b.y, c.y)).max(ratio(z.z, a.z, b.z, c.z));
    if top > 0.75 {
        for v in &mut sh[1..4] {
            *v *= 0.75 / top;
        }
    }
}

fn bake_sh_l2(w: usize, h: usize, pix: &[Vec3], rot_rad: f32) -> [Vec3; 9] {
    let mut sh = [Vec3::ZERO; 9];
    let d_phi = TAU / w as f32;
    let d_theta = PI / h as f32;
    for y in 0..h {
        let theta = ((y as f32 + 0.5) / h as f32) * PI;
        let (st, ct) = (theta.sin(), theta.cos());
        let d_omega = st * d_phi * d_theta;
        for x in 0..w {
            let phi = ((x as f32 + 0.5) / w as f32) * TAU - rot_rad;
            let d = Vec3::new(st * phi.cos(), st * phi.sin(), ct);
            let c = pix[y * w + x] * d_omega;
            sh[0] += c * 0.282095;
            sh[1] += c * (0.488603 * d.y);
            sh[2] += c * (0.488603 * d.z);
            sh[3] += c * (0.488603 * d.x);
            sh[4] += c * (1.092548 * d.x * d.y);
            sh[5] += c * (1.092548 * d.y * d.z);
            sh[6] += c * (0.315392 * (3.0 * d.z * d.z - 1.0));
            sh[7] += c * (1.092548 * d.x * d.z);
            sh[8] += c * (0.546274 * (d.x * d.x - d.y * d.y));
        }
    }
    sh
}

fn downsample_box(w: usize, h: usize, src: &[Vec3], nw: usize, nh: usize) -> Vec<Vec3> {
    let mut dst = vec![Vec3::ZERO; nw * nh];
    let sx = w as f32 / nw as f32;
    let sy = h as f32 / nh as f32;
    for y in 0..nh {
        let y0 = ((y as f32 * sy).floor() as usize).min(h - 1);
        let y1 = (((y + 1) as f32 * sy).ceil() as usize).clamp(y0 + 1, h);
        for x in 0..nw {
            let x0 = ((x as f32 * sx).floor() as usize).min(w - 1);
            let x1 = (((x + 1) as f32 * sx).ceil() as usize).clamp(x0 + 1, w);
            let mut sum = Vec3::ZERO;
            let mut cnt = 0.0f32;
            for py in y0..y1 {
                let row = py * w;
                for px in x0..x1 {
                    sum += src[row + px];
                    cnt += 1.0;
                }
            }
            dst[y * nw + x] = sum / cnt.max(1.0);
        }
    }
    dst
}

/// Kiln patch k18: EEVEE's `sphere_probe_roughness_to_lod` (Frostbite eq. 53 mixed with linear), 0..4.
///
/// ```
/// use jolteon_cpu::env::kiln_probe_roughness_lod;
/// assert_eq!(kiln_probe_roughness_lod(0.0), 0.0);
/// assert!((kiln_probe_roughness_lod(0.9) - 4.0).abs() < 1e-6);
/// ```
pub fn kiln_probe_roughness_lod(roughness: f32) -> f32 {
    let ratio = (roughness / 0.7).clamp(0.0, 1.0);
    (ratio * 0.6 + ratio.sqrt() * 0.4) * 4.0
}

/// Kiln patch k18: EEVEE's `sphere_probe_roughness_to_mix_fac`: how much a rough reflection uses the world's
/// diffuse SH instead of the sphere probe (0 below roughness 0.7, 1 above 0.9, squared ramp).
///
/// ```
/// use jolteon_cpu::env::kiln_probe_sh_mix;
/// assert_eq!(kiln_probe_sh_mix(0.5), 0.0);
/// assert!((kiln_probe_sh_mix(0.8) - 0.25).abs() < 1e-5);
/// assert_eq!(kiln_probe_sh_mix(1.0), 1.0);
/// ```
pub fn kiln_probe_sh_mix(roughness: f32) -> f32 {
    let f = ((roughness - 0.7) / 0.2).clamp(0.0, 1.0);
    f * f
}

/// Kiln patch m08: the filter EEVEE gives sphere-probe mips 1 to 4, measured on mirror balls under one disc of light:
/// a cone with weight `(1 - x)^p`, `x = (1 - cos a) / (1 - cos cone)`. `(cone in degrees, p)`.
const KILN_PROBE_CONES: [(f32, i32); 4] = [(4.4, 6), (28.8, 8), (70.0, 6), (125.0, 4)];

/// Kiln patch m08: filter an equirect map with one of [`KILN_PROBE_CONES`]. Only the texels inside the cone are read.
///
/// Kiln patch k139: the weight of a texel depends on its row, the row of the result and the distance between their columns,
/// so it is worked out once for a row of the result and not for each of its pixels: the same result, to the last bit.
fn kiln_cone_convolve(sw: usize, sh: usize, src: &[Vec3], nw: usize, nh: usize, (deg, p): (f32, i32)) -> Vec<Vec3> {
    // with these sizes a distance is a whole number of `1 / fine` texels, without rounding
    if !(sw.is_power_of_two() && nw.is_power_of_two() && nw >= sw) {
        return kiln_cone_convolve_any(sw, sh, src, nw, nh, (deg, p));
    }
    let fine = 2 * nw / sw;
    let cone = deg.to_radians();
    let inv = 1.0 / (1.0 - cone.cos());
    let rows: Vec<(f32, f32)> = (0..sh).map(|y| ((y as f32 + 0.5) / sh as f32 * PI).sin_cos()).collect();
    let turn: Vec<f32> = (0..=fine * (sw / 2 + 1)).map(|d| (d as f32 / fine as f32 / sw as f32 * TAU).cos()).collect();
    let mut out = vec![Vec3::ZERO; nw * nh];
    let out_ptr = out.as_mut_ptr() as usize;
    crate::sampler::parallel_for_chunks(nh, |row| {
        // SAFETY: each `row` writes its own `[row * nw .. (row + 1) * nw)` of `out`.
        let line = unsafe { std::slice::from_raw_parts_mut((out_ptr as *mut Vec3).add(row * nw), nw) };
        let th = (row as f32 + 0.5) / nh as f32 * PI;
        let (sn, cn) = th.sin_cos();
        let y0 = (((th - cone) / PI * sh as f32 - 0.5).floor().max(0.0)) as usize;
        let y1 = (((th + cone) / PI * sh as f32 - 0.5).ceil() as usize).min(sh - 1);
        // for each row of the source: half the width of the cone there, and the weight at each distance (< 0: outside)
        let weights: Vec<(f32, Vec<f32>)> = (y0..=y1)
            .map(|y| {
                let (st, ct) = rows[y];
                let ss = (st * sn).max(1e-9);
                let half = ((cone.cos() - ct * cn) / ss).clamp(-1.0, 1.0).acos() / TAU * sw as f32;
                let most = (((half + 1.0) * fine as f32) as usize + 1).min(turn.len());
                let weight = |cd: &f32| {
                    let k = 1.0 - (1.0 - (ct * cn + ss * cd)) * inv;
                    if k > 0.0 { k.powi(p) * st } else { -1.0 }
                };
                (half, turn[..most].iter().map(weight).collect())
            })
            .collect();
        for (i, o) in line.iter_mut().enumerate() {
            let cx = (i as f32 + 0.5) / nw as f32 * sw as f32 - 0.5;
            let (mut sum, mut wsum) = (Vec3::ZERO, 0.0f32);
            for (y, (half, w)) in (y0..).zip(&weights) {
                let (x0, x1) = ((cx - half).ceil() as i32, (cx + half).floor() as i32);
                for x in x0..=x1.min(x0 + sw as i32 - 1) {
                    let w = w[((x as f32 - cx).abs() * fine as f32) as usize];
                    if w >= 0.0 {
                        sum += src[y * sw + (x as usize & (sw - 1))] * w;
                        wsum += w;
                    }
                }
            }
            *o = if wsum > 0.0 {
                sum / wsum
            } else {
                // a cone smaller than a texel
                src[((th / PI * sh as f32) as usize).min(sh - 1) * sw + (cx.round() as i32).rem_euclid(sw as i32) as usize]
            };
        }
    });
    out
}

/// [`kiln_cone_convolve`] for maps of any size.
fn kiln_cone_convolve_any(sw: usize, sh: usize, src: &[Vec3], nw: usize, nh: usize, (deg, p): (f32, i32)) -> Vec<Vec3> {
    let cone = deg.to_radians();
    let inv = 1.0 / (1.0 - cone.cos());
    let rows: Vec<(f32, f32)> = (0..sh).map(|y| ((y as f32 + 0.5) / sh as f32 * PI).sin_cos()).collect();
    let mut out = vec![Vec3::ZERO; nw * nh];
    let part = nh.div_ceil(std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8));
    std::thread::scope(|s| {
        for (ci, chunk) in out.chunks_mut(part * nw).enumerate() {
            let rows = &rows;
            s.spawn(move || {
                for (i, o) in chunk.iter_mut().enumerate() {
                    let idx = ci * part * nw + i;
                    let th = ((idx / nw) as f32 + 0.5) / nh as f32 * PI;
                    let (sn, cn) = th.sin_cos();
                    let cx = ((idx % nw) as f32 + 0.5) / nw as f32 * sw as f32 - 0.5;
                    let y0 = (((th - cone) / PI * sh as f32 - 0.5).floor().max(0.0)) as usize;
                    let y1 = (((th + cone) / PI * sh as f32 - 0.5).ceil() as usize).min(sh - 1);
                    let (mut sum, mut wsum) = (Vec3::ZERO, 0.0f32);
                    for (y, &(st, ct)) in rows.iter().enumerate().take(y1 + 1).skip(y0) {
                        let ss = (st * sn).max(1e-9);
                        let half = ((cone.cos() - ct * cn) / ss).clamp(-1.0, 1.0).acos() / TAU * sw as f32;
                        let (x0, x1) = ((cx - half).ceil() as i32, (cx + half).floor() as i32);
                        for x in x0..=x1.min(x0 + sw as i32 - 1) {
                            let cd = ((x as f32 - cx) / sw as f32 * TAU).cos();
                            let k = 1.0 - (1.0 - (ct * cn + ss * cd)) * inv;
                            if k > 0.0 {
                                let w = k.powi(p) * st;
                                sum += src[y * sw + x.rem_euclid(sw as i32) as usize] * w;
                                wsum += w;
                            }
                        }
                    }
                    *o = if wsum > 0.0 {
                        sum / wsum
                    } else {
                        // a cone smaller than a texel
                        src[((th / PI * sh as f32) as usize).min(sh - 1) * sw + (cx.round() as i32).rem_euclid(sw as i32) as usize]
                    };
                }
            });
        }
    });
    out
}

/// The map at up to 1024 x 512, and four mips of half the size each, filtered as EEVEE's sphere probe (k18, m08).
fn bake_specular_mips(w: usize, h: usize, base: &[Vec3]) -> Vec<(usize, usize, Vec<Vec3>)> {
    let (w0, h0) = if w > 1024 { (1024, h.min(512)) } else { (w, h) };
    let mut mips = Vec::with_capacity(5);
    mips.push((w0, h0, if (w0, h0) == (w, h) { base.to_vec() } else { downsample_box(w, h, base, w0, h0) }));
    let (mut cw, mut ch) = (w0, h0);
    for (i, cone) in KILN_PROBE_CONES.into_iter().enumerate() {
        (cw, ch) = ((cw / 2).max(8), (ch / 2).max(4));
        // each cone still spans several texels of its source
        let (sw, sh) = ((cw >> i.min(1)).max(8).min(w0), (ch >> i.min(1)).max(4).min(h0));
        let next = kiln_cone_convolve(sw, sh, &downsample_box(w0, h0, &mips[0].2, sw, sh), cw, ch, cone);
        mips.push((cw, ch, next));
    }
    mips
}

/// Zero-dependency Radiance `.hdr` (RGBE: uncompressed, legacy RLE, and new-style adaptive RLE) loader.
pub fn load_radiance_hdr(name: &str, bytes: &[u8]) -> Result<Texture2D, String> {
    let mut pos = 0usize;
    let read_line = |pos: &mut usize| -> Option<&[u8]> {
        if *pos >= bytes.len() { return None; }
        let start = *pos;
        while *pos < bytes.len() && bytes[*pos] != b'\n' { *pos += 1; }
        let end = *pos;
        if *pos < bytes.len() { *pos += 1; }
        Some(&bytes[start..end])
    };

    // Parse header until blank line (accumulating Radiance EXPOSURE= lines)
    let mut found_blank = false;
    let mut header_exposure = 1.0f32;
    while let Some(line) = read_line(&mut pos) {
        let s = std::str::from_utf8(line).unwrap_or("").trim();
        if s.is_empty() { found_blank = true; break; }
        if let Some(rest) = s.strip_prefix("EXPOSURE=") {
            if let Ok(v) = rest.trim().parse::<f32>() {
                if v > 1e-6 && v.is_finite() {
                    header_exposure *= v;
                }
            }
        }
    }
    if !found_blank { return Err("hdr: missing blank header separator".into()); }
    let inv_hdr_exp = 1.0 / header_exposure;

    let res_line = std::str::from_utf8(read_line(&mut pos).ok_or("hdr: missing resolution")?)
        .map_err(|_| "hdr: invalid utf8 resolution")?;
    let parts: Vec<&str> = res_line.split_whitespace().collect();
    if parts.len() < 4 { return Err(format!("hdr: bad resolution line '{res_line}'")); }
    let flip_y = parts[0] == "+Y";
    let height: usize = parts[1].parse().map_err(|_| "hdr: bad height")?;
    let flip_x = parts[2] == "-X";
    let width: usize = parts[3].parse().map_err(|_| "hdr: bad width")?;
    if width == 0 || height == 0 || width > 16384 || height > 8192 {
        return Err("hdr: invalid dimensions".into());
    }

    let mut rgba32f = vec![0.0f32; width * height * 4];
    let mut scan = vec![[0u8; 4]; width];

    for y in 0..height {
        if pos + 4 > bytes.len() { return Err("hdr: unexpected EOF".into()); }
        let is_new_rle = width >= 8 && width <= 0x7FFF
            && bytes[pos] == 2 && bytes[pos + 1] == 2
            && ((bytes[pos + 2] as usize) << 8 | bytes[pos + 3] as usize) == width;
        if is_new_rle {
            pos += 4;
            for ch in 0..4 {
                let mut x = 0usize;
                while x < width {
                    if pos >= bytes.len() { return Err("hdr: truncated RLE".into()); }
                    let code = bytes[pos]; pos += 1;
                    if code > 128 {
                        let run = (code - 128) as usize;
                        if pos >= bytes.len() { return Err("hdr: truncated RLE run".into()); }
                        let val = bytes[pos]; pos += 1;
                        for _ in 0..run {
                            if x < width { scan[x][ch] = val; x += 1; }
                        }
                    } else {
                        let run = code as usize;
                        for _ in 0..run {
                            if pos >= bytes.len() { return Err("hdr: truncated RLE raw".into()); }
                            if x < width { scan[x][ch] = bytes[pos]; x += 1; }
                            pos += 1;
                        }
                    }
                }
            }
        } else {
            // Uncompressed or legacy Radiance RLE (`1, 1, 1, count`)
            let mut x = 0usize;
            let mut rshift = 0u32;
            while x < width {
                if pos + 4 > bytes.len() { return Err("hdr: truncated scanline".into()); }
                let px = [bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]];
                pos += 4;
                if px[0] == 1 && px[1] == 1 && px[2] == 1 && x > 0 {
                    let count = (px[3] as usize) << rshift;
                    let prev = scan[x - 1];
                    for _ in 0..count {
                        if x < width { scan[x] = prev; x += 1; }
                    }
                    rshift += 8;
                } else {
                    scan[x] = px;
                    x += 1;
                    rshift = 0;
                }
            }
        }

        let dst_y = if flip_y { height - 1 - y } else { y };
        for x in 0..width {
            let [r, g, b, e] = scan[x];
            let dst_x = if flip_x { width - 1 - x } else { x };
            let idx = (dst_y * width + dst_x) * 4;
            if e == 0 {
                rgba32f[idx..idx + 4].copy_from_slice(&[0.0, 0.0, 0.0, 1.0]);
            } else {
                let f = 2.0f32.powi(e as i32 - 128 - 8) * inv_hdr_exp;
                rgba32f[idx] = (r as f32 + 0.5) * f;
                rgba32f[idx + 1] = (g as f32 + 0.5) * f;
                rgba32f[idx + 2] = (b as f32 + 0.5) * f;
                rgba32f[idx + 3] = 1.0;
            }
        }
    }

    Ok(Texture2D::from_rgba32f(name, width as u32, height as u32, rgba32f))
}

/// Encode linear HDR RGB pixels into standard Radiance `.hdr` (RGBE) bytes.
pub fn encode_radiance_hdr(width: u32, height: u32, pixels: &[Vec3]) -> Vec<u8> {
    let mut out = format!("#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y {height} +X {width}\n").into_bytes();
    out.reserve((width * height * 4) as usize);
    for c in pixels.iter().take((width * height) as usize) {
        let r = c.x.max(0.0);
        let g = c.y.max(0.0);
        let b = c.z.max(0.0);
        let v = r.max(g).max(b);
        if v < 1e-32 || !v.is_finite() {
            out.extend_from_slice(&[0, 0, 0, 0]);
        } else {
            let exp = (v.log2().floor() as i32) + 1;
            let scale = 2.0f32.powi(8 - exp);
            let e = (exp + 128).clamp(1, 255) as u8;
            out.push((r * scale).clamp(0.0, 255.0) as u8);
            out.push((g * scale).clamp(0.0, 255.0) as u8);
            out.push((b * scale).clamp(0.0, 255.0) as u8);
            out.push(e);
        }
    }
    out
}

/// IEEE 754 binary16 (half-float) to binary32 decoder (clamping NaN/Inf safely to `0.0`).
#[inline]
pub fn f16_to_f32(bits: u16) -> f32 {
    let sign = ((bits >> 15) as u32) << 31;
    let exp = (bits >> 10) & 0x1F;
    let mant = (bits & 0x03FF) as u32;
    let f = if exp == 0 {
        if mant == 0 {
            f32::from_bits(sign)
        } else {
            let mut m = mant;
            let mut e = -14i32;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03FF;
            f32::from_bits(sign | (((e + 127) as u32) << 23) | (m << 13))
        }
    } else if exp == 31 {
        0.0
    } else {
        f32::from_bits(sign | (((exp as u32) + 112) << 23) | (mant << 13))
    };
    if f.is_finite() { f } else { 0.0 }
}

pub(crate) fn exr_rle_decompress(src: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected);
    let mut i = 0usize;
    while i < src.len() && out.len() < expected {
        let count = src[i] as i8;
        i += 1;
        if count < 0 {
            let n = (-(count as i32)) as usize;
            if i + n > src.len() {
                return Err("exr: truncated RLE literal run".into());
            }
            out.extend_from_slice(&src[i..i + n]);
            i += n;
        } else {
            let n = (count as usize) + 1;
            if i >= src.len() {
                return Err("exr: truncated RLE repeat value".into());
            }
            let v = src[i];
            i += 1;
            out.resize((out.len() + n).min(expected), v);
        }
    }
    if out.len() != expected {
        return Err(format!("exr: RLE size mismatch ({} != {expected})", out.len()));
    }
    Ok(out)
}

pub(crate) fn exr_unpredict_and_deinterleave(raw: &mut [u8]) -> Vec<u8> {
    for i in 1..raw.len() {
        raw[i] = raw[i - 1].wrapping_add(raw[i]).wrapping_sub(128);
    }
    let half = (raw.len() + 1) / 2;
    let mut out = vec![0u8; raw.len()];
    for i in 0..half {
        out[i * 2] = raw[i];
    }
    for i in 0..(raw.len() - half) {
        out[i * 2 + 1] = raw[half + i];
    }
    out
}

/// Zero-dependency pure-Rust OpenEXR scanline reader for custom HDRI environment maps.
/// Supports `NONE`, `RLE`, `ZIPS`, `ZIP`, `PIZ`, `DWAA` and `DWAB` compression (kiln patch k45: DWA, the
/// format of Blender's bundled world HDRIs, via [`crate::exr_dwa`]; k64: PIZ, common in HDRI libraries,
/// via [`crate::exr_piz`]) with `HALF` (`f16`) and
/// `FLOAT` (`f32`) RGB/RGBA/Y channels, parallelized across scanline chunks.
pub fn load_openexr_env(name: &str, bytes: &[u8]) -> Result<Texture2D, String> {
    if bytes.len() < 8 || &bytes[0..4] != b"\x76\x2f\x31\x01" {
        return Err("exr: invalid OpenEXR magic header".into());
    }
    let ver_flags = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    let version = ver_flags & 0xFF;
    if version != 2 {
        return Err(format!("exr: unsupported OpenEXR version {version}"));
    }
    if (ver_flags & (1 << 9)) != 0 {
        return Err("exr: tiled OpenEXR images are not yet supported; please use a scanline .exr or .hdr".into());
    }
    if (ver_flags & ((1 << 11) | (1 << 12))) != 0 {
        return Err("exr: deep or multipart OpenEXR images are not supported for environment maps".into());
    }

    #[derive(Clone)]
    struct ExrChan {
        name: String,
        pixel_type: i32, // 0=UINT, 1=HALF, 2=FLOAT
        p_linear: bool,
    }

    let mut pos = 8usize;
    let read_cstr = |pos: &mut usize| -> Result<String, String> {
        let start = *pos;
        while *pos < bytes.len() && bytes[*pos] != 0 {
            *pos += 1;
        }
        if *pos >= bytes.len() {
            return Err("exr: unexpected EOF reading string".into());
        }
        let s = std::str::from_utf8(&bytes[start..*pos])
            .map_err(|_| "exr: invalid utf8 string")?
            .to_string();
        *pos += 1;
        Ok(s)
    };

    let mut channels: Vec<ExrChan> = Vec::new();
    let mut compression: u8 = 0;
    let mut data_window: Option<[i32; 4]> = None;

    loop {
        let attr_name = read_cstr(&mut pos)?;
        if attr_name.is_empty() {
            break;
        }
        let attr_type = read_cstr(&mut pos)?;
        if pos + 4 > bytes.len() {
            return Err("exr: truncated attribute size".into());
        }
        let attr_size = i32::from_le_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
        pos += 4;
        if pos + attr_size > bytes.len() {
            return Err("exr: truncated attribute payload".into());
        }
        let payload = &bytes[pos..pos + attr_size];
        pos += attr_size;

        match (attr_name.as_str(), attr_type.as_str()) {
            ("channels", "chlist") => {
                let mut cp = 0usize;
                while cp < payload.len() {
                    let s0 = cp;
                    while cp < payload.len() && payload[cp] != 0 {
                        cp += 1;
                    }
                    if cp >= payload.len() {
                        break;
                    }
                    let cname = std::str::from_utf8(&payload[s0..cp]).unwrap_or("").to_string();
                    cp += 1;
                    if cname.is_empty() {
                        break;
                    }
                    if cp + 16 > payload.len() {
                        return Err("exr: truncated channel entry".into());
                    }
                    let pixel_type = i32::from_le_bytes([
                        payload[cp], payload[cp + 1], payload[cp + 2], payload[cp + 3],
                    ]);
                    let p_linear = payload[cp + 4] != 0;
                    cp += 16;
                    channels.push(ExrChan { name: cname, pixel_type, p_linear });
                }
            }
            ("compression", "compression") if !payload.is_empty() => {
                compression = payload[0];
            }
            ("dataWindow", "box2i") if payload.len() >= 16 => {
                data_window = Some([
                    i32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]),
                    i32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]),
                    i32::from_le_bytes([payload[8], payload[9], payload[10], payload[11]]),
                    i32::from_le_bytes([payload[12], payload[13], payload[14], payload[15]]),
                ]);
            }
            _ => {}
        }
    }

    let [x_min, y_min, x_max, y_max] = data_window.ok_or("exr: missing dataWindow")?;
    if x_max < x_min || y_max < y_min {
        return Err("exr: invalid dataWindow bounds".into());
    }
    let width = (x_max - x_min + 1) as usize;
    let height = (y_max - y_min + 1) as usize;
    if width == 0 || height == 0 || width > 16384 || height > 8192 {
        return Err(format!("exr: unsupported image dimensions {width}x{height}"));
    }
    if channels.is_empty() {
        return Err("exr: missing channel list".into());
    }

    let lines_per_block: usize = match compression {
        0 => 1,  // NO_COMPRESSION
        1 => 1,  // RLE_COMPRESSION
        2 => 1,  // ZIPS_COMPRESSION
        3 => 16, // ZIP_COMPRESSION
        4 => crate::exr_piz::PIZ_LINES, // PIZ_COMPRESSION (kiln patch k64)
        8 => 32,  // DWAA_COMPRESSION (kiln patch k45)
        9 => 256, // DWAB_COMPRESSION (kiln patch k45)
        other => return Err(format!("exr: unsupported compression mode {other} (supported: NONE=0, RLE=1, ZIPS=2, ZIP=3, PIZ=4, DWAA=8, DWAB=9)")),
    };
    let dwa_chans: Vec<crate::exr_dwa::DwaChannel> = channels
        .iter()
        .map(|c| crate::exr_dwa::DwaChannel { name: c.name.clone(), pixel_type: c.pixel_type, p_linear: c.p_linear })
        .collect();
    let pixel_types: Vec<i32> = channels.iter().map(|c| c.pixel_type).collect();

    let find_chan = |exact: &str, suffix: &str| -> Option<usize> {
        channels
            .iter()
            .position(|c| c.name.eq_ignore_ascii_case(exact))
            .or_else(|| channels.iter().position(|c| c.name.ends_with(suffix)))
    };
    let ch_r = find_chan("R", ".R");
    let ch_g = find_chan("G", ".G");
    let ch_b = find_chan("B", ".B");
    let ch_y = find_chan("Y", ".Y");
    if ch_r.is_none() && ch_g.is_none() && ch_b.is_none() && ch_y.is_none() {
        return Err("exr: no R/G/B or Y luminance channel found".into());
    }

    let bytes_per_sample = |pt: i32| -> Result<usize, String> {
        match pt {
            0 => Ok(4),
            1 => Ok(2),
            2 => Ok(4),
            _ => Err(format!("exr: unknown pixel type {pt}")),
        }
    };
    let mut chan_strides = Vec::with_capacity(channels.len());
    let mut scanline_bytes = 0usize;
    for ch in &channels {
        let bps = bytes_per_sample(ch.pixel_type)?;
        chan_strides.push((ch.pixel_type, bps, width * bps));
        scanline_bytes += width * bps;
    }

    let num_blocks = (height + lines_per_block - 1) / lines_per_block;
    if pos + num_blocks * 8 > bytes.len() {
        return Err("exr: truncated line offset table".into());
    }
    let mut offsets = Vec::with_capacity(num_blocks);
    for bi in 0..num_blocks {
        let o = pos + bi * 8;
        let off = u64::from_le_bytes([
            bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3],
            bytes[o + 4], bytes[o + 5], bytes[o + 6], bytes[o + 7],
        ]) as usize;
        offsets.push(off);
    }

    let mut rgba32f = vec![0.0f32; width * height * 4];
    let out_ptr = rgba32f.as_mut_ptr() as usize;
    let first_err: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

    crate::sampler::parallel_for_chunks(num_blocks, |bi| {
        if first_err.lock().map(|g| g.is_some()).unwrap_or(false) {
            return;
        }
        let res: Result<(), String> = (|| {
            let off = offsets[bi];
            if off + 8 > bytes.len() {
                return Err(format!("exr: chunk {bi} offset out of bounds"));
            }
            let y_coord = i32::from_le_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
            let packed_size = i32::from_le_bytes([bytes[off + 4], bytes[off + 5], bytes[off + 6], bytes[off + 7]]) as usize;
            let data_start = off + 8;
            if data_start + packed_size > bytes.len() {
                return Err(format!("exr: chunk {bi} data truncated"));
            }
            let row0 = (y_coord - y_min) as isize;
            if row0 < 0 || (row0 as usize) >= height {
                return Err(format!("exr: chunk {bi} y={y_coord} outside dataWindow"));
            }
            let row0 = row0 as usize;
            let n_rows = (height - row0).min(lines_per_block);
            let expected_bytes = n_rows * scanline_bytes;
            let packed = &bytes[data_start..data_start + packed_size];

            let decoded: Vec<u8>;
            let block_bytes: &[u8] = if compression == 0 || packed_size == expected_bytes {
                if packed.len() < expected_bytes {
                    return Err(format!("exr: uncompressed chunk {bi} too short"));
                }
                packed
            } else if compression == 8 || compression == 9 {
                decoded = crate::exr_dwa::dwa_decompress(packed, &dwa_chans, width, n_rows)?;
                &decoded
            } else if compression == 4 {
                decoded = crate::exr_piz::piz_decompress(packed, &pixel_types, width, n_rows)?;
                if decoded.len() != expected_bytes {
                    return Err(format!("exr: PIZ chunk {bi} size {} != {expected_bytes}", decoded.len()));
                }
                &decoded
            } else {
                let mut tmp = match compression {
                    1 => exr_rle_decompress(packed, expected_bytes)?,
                    2 | 3 => crate::encode::zlib_decompress_with_capacity(packed, expected_bytes)?,
                    _ => return Err(format!("exr: unsupported compression {compression}")),
                };
                if tmp.len() != expected_bytes {
                    return Err(format!("exr: decompressed chunk {bi} size {} != {expected_bytes}", tmp.len()));
                }
                decoded = exr_unpredict_and_deinterleave(&mut tmp);
                &decoded
            };

            let read_sample = |slice: &[u8], x: usize, pt: i32| -> f32 {
                match pt {
                    1 => {
                        let o = x * 2;
                        f16_to_f32(u16::from_le_bytes([slice[o], slice[o + 1]]))
                    }
                    2 => {
                        let o = x * 4;
                        let v = f32::from_le_bytes([slice[o], slice[o + 1], slice[o + 2], slice[o + 3]]);
                        if v.is_finite() { v } else { 0.0 }
                    }
                    _ => 0.0,
                }
            };

            for r in 0..n_rows {
                let line_slice = &block_bytes[r * scanline_bytes..(r + 1) * scanline_bytes];
                let mut ch_slices: Vec<&[u8]> = Vec::with_capacity(chan_strides.len());
                let mut off_c = 0usize;
                for &(_, _, stride) in &chan_strides {
                    ch_slices.push(&line_slice[off_c..off_c + stride]);
                    off_c += stride;
                }
                let dst_y = row0 + r;
                // SAFETY: Each scanline block owns disjoint rows `[row0 .. row0 + n_rows)`.
                let dst_row = unsafe {
                    std::slice::from_raw_parts_mut(
                        (out_ptr as *mut f32).add(dst_y * width * 4),
                        width * 4,
                    )
                };
                for x in 0..width {
                    let (rv, gv, bv) = if let Some(yi) = ch_y.filter(|_| ch_r.is_none() && ch_g.is_none() && ch_b.is_none()) {
                        let v = read_sample(ch_slices[yi], x, chan_strides[yi].0).max(0.0);
                        (v, v, v)
                    } else {
                        let rv = ch_r.map_or(0.0, |ci| read_sample(ch_slices[ci], x, chan_strides[ci].0)).max(0.0);
                        let gv = ch_g.map_or(0.0, |ci| read_sample(ch_slices[ci], x, chan_strides[ci].0)).max(0.0);
                        let bv = ch_b.map_or(0.0, |ci| read_sample(ch_slices[ci], x, chan_strides[ci].0)).max(0.0);
                        (rv, gv, bv)
                    };
                    let o = x * 4;
                    dst_row[o] = rv;
                    dst_row[o + 1] = gv;
                    dst_row[o + 2] = bv;
                    dst_row[o + 3] = 1.0;
                }
            }
            Ok(())
        })();
        if let Err(e) = res {
            if let Ok(mut g) = first_err.lock() {
                if g.is_none() {
                    *g = Some(e);
                }
            }
        }
    });

    if let Some(e) = first_err.into_inner().ok().flatten() {
        return Err(e);
    }
    Ok(Texture2D::from_rgba32f(name, width as u32, height as u32, rgba32f))
}

/// Load any supported custom environment map (`.exr`, `.hdr`/`.pic`, `.png`, `.jpg`/`.jpeg`)
/// into a linear HDR [`Texture2D`], detecting format by magic bytes with extension fallback.
pub fn load_env_image(name: &str, bytes: &[u8]) -> Result<Texture2D, String> {
    if bytes.len() >= 4 && &bytes[0..4] == b"\x76\x2f\x31\x01" {
        return load_openexr_env(name, bytes);
    }
    if bytes.starts_with(b"#?RADIANCE") || bytes.starts_with(b"#?RGBE") {
        return load_radiance_hdr(name, bytes);
    }
    if (bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n")
        || (bytes.len() >= 2 && bytes[0] == 0xFF && bytes[1] == 0xD8)
    {
        let (w, h, rgba8) = crate::loaders::decode_image_rgba(bytes)?;
        let mut rgba32f = vec![0.0f32; (w as usize) * (h as usize) * 4];
        for i in 0..(w as usize * h as usize) {
            let o = i * 4;
            rgba32f[o] = jolteon_ir::srgb_u8_to_linear(rgba8[o]);
            rgba32f[o + 1] = jolteon_ir::srgb_u8_to_linear(rgba8[o + 1]);
            rgba32f[o + 2] = jolteon_ir::srgb_u8_to_linear(rgba8[o + 2]);
            rgba32f[o + 3] = 1.0;
        }
        return Ok(Texture2D::from_rgba32f(name, w, h, rgba32f));
    }
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".exr") {
        load_openexr_env(name, bytes)
    } else if lower.ends_with(".hdr") || lower.ends_with(".pic") {
        load_radiance_hdr(name, bytes)
    } else {
        Err(format!(
            "env '{name}': unsupported image format (supported: .exr, .hdr, .pic, .png, .jpg)"
        ))
    }
}

/// Returns true if `s` looks like a custom environment image file path.
pub fn is_env_image_path(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.ends_with(".exr")
        || lower.ends_with(".hdr")
        || lower.ends_with(".pic")
        || lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The lamp of a sky and what is left of it give flat ground the light of the whole sky, and only the lighting of `fast`
    /// loses it: what `pt` and a mirror see stays.
    #[test]
    fn the_lamp_of_a_sky_and_the_rest_are_the_whole_sky() {
        for preset in [EnvPreset::ArchOvercast, EnvPreset::ClearDaySky, EnvPreset::StudioSoft] {
            for rotation_deg in [0.0, 70.0] {
                let cfg = EnvConfig { preset: preset.clone(), rotation_deg, ..EnvConfig::default() };
                let (whole, _) = BakedEnv::build_kiln(&cfg, 1e9);
                let (env, sun, lamp) = BakedEnv::build_kiln_lamp(&cfg, 1e9);
                let lamp = lamp.expect("a lamp");
                assert!(sun.is_none() && env.pixels == whole.pixels && env.cond_cdf == whole.cond_cdf);
                let (w, h) = (env.width, env.height);
                let real: f32 = (0..w * h / 2)
                    .map(|i| {
                        let theta = ((i / w) as f32 + 0.5) / h as f32 * PI;
                        env.pixels[i].y * theta.sin() * theta.cos() * (TAU / w as f32) * (PI / h as f32)
                    })
                    .sum();
                // what shines softly has all of it in a table of its own (k216)
                let all = flat_light(&env.sh_shine).y;
                assert!((all / real - 1.0).abs() < 0.05 && whole.sh_shine == whole.sh_l2, "{preset:?}: {all}, not {real}");
                let rest = flat_light(&env.sh_l2).y;
                let by_lamp = lamp.irradiance.y * lamp.dir_to_sun.z;
                assert!(((rest + by_lamp) / real - 1.0).abs() < 0.03, "{preset:?}: {rest} + {by_lamp}, not {real}");
                // it is the larger part, or things float
                assert!(by_lamp > 0.3 * real, "{preset:?}: {by_lamp} of {real}");
            }
        }
    }

    /// The weights by the row are those by the pixel, for every cone and size a map gets.
    #[test]
    fn cones_by_the_row_are_the_same_to_the_last_bit() {
        for (sw, sh, nw, nh) in [(64, 32, 64, 32), (128, 64, 256, 128), (32, 16, 64, 32), (16, 8, 16, 8), (8, 4, 8, 4), (64, 40, 128, 40)] {
            let mut n = 7u32;
            let mut some = || {
                n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (n >> 8) as f32 / 16_777_216.0
            };
            let src: Vec<Vec3> = (0..sw * sh).map(|_| Vec3::new(some(), some() * 40.0, some() * some())).collect();
            for cone in KILN_PROBE_CONES {
                let bits = |v: Vec<Vec3>| v.iter().map(|c| [c.x, c.y, c.z].map(f32::to_bits)).collect::<Vec<_>>();
                let (fast, slow) = (kiln_cone_convolve(sw, sh, &src, nw, nh, cone), kiln_cone_convolve_any(sw, sh, &src, nw, nh, cone));
                assert!(bits(fast) == bits(slow), "{sw}x{sh} to {nw}x{nh}, {cone:?}");
            }
        }
    }


    fn f32_to_f16_test(val: f32) -> u16 {
        let bits = val.to_bits();
        let sign = ((bits >> 16) & 0x8000) as u16;
        let exp = ((bits >> 23) & 0xFF) as i32 - 127;
        let mant = bits & 0x007F_FFFF;
        if exp > 15 {
            sign | 0x7BFF
        } else if exp < -14 {
            sign
        } else {
            sign | (((exp + 15) as u16) << 10) | ((mant >> 13) as u16)
        }
    }

    fn exr_interleave_and_predict(src: &[u8]) -> Vec<u8> {
        let half = (src.len() + 1) / 2;
        let mut t = vec![0u8; src.len()];
        for i in 0..half {
            t[i] = src[i * 2];
        }
        for i in 0..(src.len() - half) {
            t[half + i] = src[i * 2 + 1];
        }
        let mut p = vec![0u8; src.len()];
        if !t.is_empty() {
            p[0] = t[0];
            for i in 1..t.len() {
                p[i] = t[i].wrapping_sub(t[i - 1]).wrapping_add(128);
            }
        }
        p
    }

    fn zlib_stored_block(data: &[u8]) -> Vec<u8> {
        // Minimal valid RFC 1950 zlib stream with uncompressed DEFLATE blocks
        let mut out = vec![0x78u8, 0x01];
        let mut pos = 0usize;
        while pos < data.len() || (data.is_empty() && pos == 0) {
            let chunk_len = (data.len() - pos).min(65535);
            let is_final = pos + chunk_len >= data.len();
            out.push(if is_final { 1 } else { 0 });
            let l = chunk_len as u16;
            out.extend_from_slice(&l.to_le_bytes());
            out.extend_from_slice(&(!l).to_le_bytes());
            out.extend_from_slice(&data[pos..pos + chunk_len]);
            pos += chunk_len;
            if data.is_empty() {
                break;
            }
        }
        let mut s1 = 1u32;
        let mut s2 = 0u32;
        for &b in data {
            s1 = (s1 + b as u32) % 65521;
            s2 = (s2 + s1) % 65521;
        }
        out.extend_from_slice(&((s2 << 16) | s1).to_be_bytes());
        out
    }

    fn exr_rle_encode_test(data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0usize;
        while i < data.len() {
            let mut run = 1usize;
            while i + run < data.len() && run < 127 && data[i + run] == data[i] {
                run += 1;
            }
            if run >= 3 {
                out.push((run - 1) as u8);
                out.push(data[i]);
                i += run;
            } else {
                let start = i;
                while i < data.len() && i - start < 127 {
                    if i + 2 < data.len() && data[i] == data[i + 1] && data[i] == data[i + 2] {
                        break;
                    }
                    i += 1;
                }
                let n = i - start;
                out.push((-(n as i8)) as u8);
                out.extend_from_slice(&data[start..i]);
            }
        }
        out
    }

    fn build_synthetic_exr(w: usize, h: usize, pixels: &[Vec3], compression: u8, use_half: bool) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"\x76\x2f\x31\x01");
        buf.extend_from_slice(&2u32.to_le_bytes());

        // channels attribute (B, G, R sorted alphabetically per OpenEXR spec)
        let pt = if use_half { 1i32 } else { 2i32 };
        let mut chlist = Vec::new();
        for cname in ["B", "G", "R"] {
            chlist.extend_from_slice(cname.as_bytes());
            chlist.push(0);
            chlist.extend_from_slice(&pt.to_le_bytes());
            chlist.extend_from_slice(&[0, 0, 0, 0]);
            chlist.extend_from_slice(&1i32.to_le_bytes());
            chlist.extend_from_slice(&1i32.to_le_bytes());
        }
        chlist.push(0);
        let write_attr = |dst: &mut Vec<u8>, name: &str, ty: &str, payload: &[u8]| {
            dst.extend_from_slice(name.as_bytes());
            dst.push(0);
            dst.extend_from_slice(ty.as_bytes());
            dst.push(0);
            dst.extend_from_slice(&(payload.len() as i32).to_le_bytes());
            dst.extend_from_slice(payload);
        };
        write_attr(&mut buf, "channels", "chlist", &chlist);
        write_attr(&mut buf, "compression", "compression", &[compression]);
        let mut dw = Vec::new();
        for v in [0i32, 0, (w - 1) as i32, (h - 1) as i32] {
            dw.extend_from_slice(&v.to_le_bytes());
        }
        write_attr(&mut buf, "dataWindow", "box2i", &dw);
        write_attr(&mut buf, "displayWindow", "box2i", &dw);
        write_attr(&mut buf, "lineOrder", "lineOrder", &[0]);
        buf.push(0); // end of header

        let lpb = if compression == 3 { 16 } else { 1 };
        let n_blocks = (h + lpb - 1) / lpb;
        let offset_table_pos = buf.len();
        buf.resize(offset_table_pos + n_blocks * 8, 0);

        for bi in 0..n_blocks {
            let y0 = bi * lpb;
            let n_rows = (h - y0).min(lpb);
            let mut raw = Vec::new();
            for r in 0..n_rows {
                let row = &pixels[(y0 + r) * w..(y0 + r + 1) * w];
                for ch in [2usize, 1, 0] { // B, G, R
                    for c in row {
                        let v = match ch { 0 => c.x, 1 => c.y, _ => c.z };
                        if use_half {
                            raw.extend_from_slice(&f32_to_f16_test(v).to_le_bytes());
                        } else {
                            raw.extend_from_slice(&v.to_le_bytes());
                        }
                    }
                }
            }
            let payload = match compression {
                0 => raw,
                1 => {
                    let pred = exr_interleave_and_predict(&raw);
                    let enc = exr_rle_encode_test(&pred);
                    if enc.len() < raw.len() { enc } else { raw }
                }
                2 | 3 => {
                    let pred = exr_interleave_and_predict(&raw);
                    // Force a smaller compressed payload by using deflate or fallback
                    let z = zlib_stored_block(&pred);
                    // Note: stored zlib is slightly larger than raw; test both uncompressed fallback and compressed via RLE/DEFLATE
                    let _ = z;
                    // Build a tiny valid fixed-Huffman DEFLATE block via crate::encode helper?
                    // Test real deflate compression by using a repetitive scanline when compression is ZIP/ZIPS!
                    crate::encode::zlib_compress_for_test(&pred)
                }
                _ => raw,
            };
            let chunk_off = buf.len() as u64;
            buf[offset_table_pos + bi * 8..offset_table_pos + (bi + 1) * 8]
                .copy_from_slice(&chunk_off.to_le_bytes());
            buf.extend_from_slice(&(y0 as i32).to_le_bytes());
            buf.extend_from_slice(&(payload.len() as i32).to_le_bytes());
            buf.extend_from_slice(&payload);
        }
        buf
    }

    #[test]
    fn openexr_env_roundtrip_none_rle_zips_zip_half_and_float() {
        let (w, h) = (32, 20);
        let mut pixels = vec![Vec3::new(0.15, 0.25, 0.45); w * h];
        // Bright HDR sun hotspot (> 10.0) + gradient rows
        pixels[4 * w + 10] = Vec3::new(14.5, 9.25, 3.5);
        pixels[18 * w + 25] = Vec3::new(0.8, 2.25, 6.0);

        for &(comp, use_half) in &[
            (0u8, true),
            (0u8, false),
            (1u8, true),
            (2u8, true),
            (3u8, true),
            (3u8, false),
        ] {
            let exr = build_synthetic_exr(w, h, &pixels, comp, use_half);
            let tex = load_env_image("studio.exr", &exr)
                .unwrap_or_else(|e| panic!("comp={comp} half={use_half} failed: {e}"));
            assert_eq!((tex.width as usize, tex.height as usize), (w, h));
            let tol = if use_half { 0.02 } else { 1e-5 };
            for i in [0, 4 * w + 10, 18 * w + 25, w * h - 1] {
                let got = Vec3::new(tex.rgba32f[i * 4], tex.rgba32f[i * 4 + 1], tex.rgba32f[i * 4 + 2]);
                let exp = pixels[i];
                assert!(
                    (got - exp).len() <= tol,
                    "comp={comp} half={use_half} px={i}: got={got:?} exp={exp:?}"
                );
            }
        }
    }

    #[test]
    fn ldr_png_env_map_decodes_srgb_and_bg_blur_isolates_backdrop() {
        let (w, h) = (64u32, 32u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let hot = x >= 28 && x < 36 && y >= 12 && y < 20;
                rgba[i] = if hot { 255 } else { 32 };
                rgba[i + 1] = if hot { 255 } else { 40 };
                rgba[i + 2] = if hot { 255 } else { 64 };
                rgba[i + 3] = 255;
            }
        }
        let png = crate::encode::encode_png_rgba(w, h, &rgba);
        let tex = load_env_image("sky.png", &png).expect("decode PNG env");
        assert_eq!((tex.width, tex.height), (w, h));
        // Dark pixel (32/255 sRGB) must decode to linear ~0.014, NOT raw 0.125
        assert!(tex.rgba32f[0] < 0.03, "expected linear sRGB decode, got {}", tex.rgba32f[0]);

        let cfg_sharp = EnvConfig {
            preset: EnvPreset::Hdri(tex.clone()),
            exposure_ev: 0.0,
            rotation_deg: 0.0,
            bg_blur: 0.0,
            bg_exposure_ev: 0.0,
        };
        let cfg_blur_dim = EnvConfig {
            preset: EnvPreset::Hdri(tex),
            exposure_ev: 0.0,
            rotation_deg: 0.0,
            bg_blur: 1.0,
            bg_exposure_ev: -2.0,
        };
        let sharp = BakedEnv::build(&cfg_sharp);
        let blur_dim = BakedEnv::build(&cfg_blur_dim);
        // Hotspot direction (u=0.5 -> phi=PI -> -X, v=0.5 -> equator z=0)
        let hot_dir = Vec3::new(-1.0, 0.0, 0.0);
        // Scene lighting (`eval_dir`) must remain identical regardless of bg_blur / bg_exposure_ev!
        assert!((sharp.eval_dir(hot_dir) - blur_dim.eval_dir(hot_dir)).len() < 1e-5);
        // Blurred + dimmed background must be much softer/darker at the hotspot peak
        let peak_sharp = sharp.eval_background(hot_dir).luminance();
        let peak_blur = blur_dim.eval_background(hot_dir).luminance();
        assert!(
            peak_blur < peak_sharp * 0.25,
            "expected blurred & dimmed backdrop ({peak_blur}) << sharp ({peak_sharp})"
        );
    }

    #[test]
    fn kiln_probe_cones_keep_constant_and_widen_mip_by_mip() {
        let (w, h) = (64usize, 32usize);
        let flat = vec![Vec3::splat(2.0); w * h];
        for v in KILN_PROBE_CONES.iter().flat_map(|&c| kiln_cone_convolve(w, h, &flat, 32, 16, c)) {
            assert!((v.x - 2.0).abs() < 1e-3 && (v.y - 2.0).abs() < 1e-3 && (v.z - 2.0).abs() < 1e-3, "{v:?}");
        }
        // One bright row at the north pole: every mip has less of it there than the one before, and more far from it.
        let mut pole = vec![Vec3::ZERO; w * h];
        pole[..w].fill(Vec3::splat(100.0));
        let mips = KILN_PROBE_CONES.map(|c| kiln_cone_convolve(w, h, &pole, 32, 16, c));
        for m in mips.windows(2) {
            assert!(m[0][0].x > m[1][0].x, "peak {} then {}", m[0][0].x, m[1][0].x);
        }
        let far = 7 * 32; // 84 degrees from the pole: only the widest cone (125 degrees) reaches it
        assert_eq!(mips[2][far].x, 0.0);
        assert!(mips[3][far].x > 0.0);
    }
}

//! Optional native GPU renderer. Metal and Vulkan share scene packing, shader
//! arithmetic, render passes, neural weights and the CPU image-quality audit.

/// kiln patch k92: the flag bits of instances, frames and materials.
pub mod flags;
#[cfg(target_os = "macos")]
mod metal_ffi;
#[cfg(any(target_os = "macos", test))]
mod shader_preamble;
#[cfg(all(feature = "oidn", any(target_os = "linux", target_os = "macos")))]
mod oidn;
/// kiln patch k41 (k63): without the `oidn` feature, and on Windows, path tracing keeps the built-in denoiser.
#[cfg(not(all(feature = "oidn", any(target_os = "linux", target_os = "macos"))))]
#[allow(dead_code)]
mod oidn {
    use jolteon_ir::Vec3;
    pub(crate) struct Oidn {
        pub(crate) last: std::cell::Cell<[f64; 4]>, // kiln patch k95
    }
    impl Oidn {
        pub(crate) fn probe() -> Result<Self, String> {
            Err(if cfg!(feature = "oidn") { "not supported on this platform" } else { "built without the oidn feature" }.into())
        }
        pub(crate) fn kind_name(&self) -> &'static str {
            "none"
        }
        pub(crate) fn version(&self) -> String {
            String::new()
        }
        pub(crate) fn lib_path(&self) -> &str {
            ""
        }
        pub(crate) fn denoise(&self, _: usize, _: usize, _: &mut [Vec3], _: &[Vec3], _: &[Vec3], _: bool, _: &dyn Fn() -> Option<u64>) -> Result<(), String> {
            Err("OIDN is not available".into())
        }
        // kiln patch k184
        #[allow(clippy::too_many_arguments)]
        pub(crate) fn denoise_parts(&self, _: (usize, usize), _: &mut Vec<Vec3>, _: &[Vec3], _: &[Vec3], _: bool, _: ([usize; 2], usize), _: &dyn Fn() -> Option<u64>) -> Result<(), String> {
            Err("OIDN is not available".into())
        }
        pub(crate) fn let_go(&self) {}
    }
    pub(crate) fn is_out_of_memory(_: &str) -> bool {
        false
    }
    pub(crate) fn auto_scale(_: &[Vec3], _: usize, _: usize) -> f32 {
        1.0
    }
}

/// kiln patch k63: Open Image Denoise status without a GPU context: `Ok("cuda 2.5.1 /path/libOpenImageDenoise...")`
/// when path tracing would denoise with it, else why not (library missing, disabled, no device, no `oidn` feature).
///
/// ```no_run
/// match jolteon_gpu::oidn_probe() { Ok(s) => println!("oidn: {s}"), Err(e) => println!("oidn off: {e}") }
/// ```
pub fn oidn_probe() -> Result<String, String> {
    let o = oidn::Oidn::probe()?;
    Ok(format!("{} {} {}", o.kind_name(), o.version(), o.lib_path()))
}

/// kiln patch k190: the brightness scale that the denoiser takes for a whole picture of `w` x `h` (1 without the `oidn` feature).
#[doc(hidden)]
pub fn oidn_scale(px: &[jolteon_ir::Vec3], w: usize, h: usize) -> f32 {
    oidn::auto_scale(px, w, h)
}

/// kiln patch k183: `, 12 MB of the card free`, for a message about memory that ran out; empty where the driver does not
/// tell (Metal), and before there is a device.
pub fn kiln_card_free() -> String {
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    return free_txt(vulkan::free_memory_mb());
    #[cfg(not(any(target_os = "linux", target_os = "windows")))]
    String::new()
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
fn free_txt(mb: Option<u64>) -> String {
    mb.map_or(String::new(), |mb| format!(", {mb} MB of the card free"))
}

pub mod kiln_agx;
mod pose; // kiln patch k126
pub mod round; // kiln patch k119
pub mod upload;

#[inline]
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
fn halton(mut idx: u32, base: u32) -> f32 {
    let mut f = 1.0f32;
    let mut r = 0.0f32;
    let inv_b = 1.0f32 / base as f32;
    while idx > 0 {
        f *= inv_b;
        r += f * (idx % base) as f32;
        idx /= base;
    }
    r
}

#[cfg(any(target_os = "linux", target_os = "windows"))]
mod vulkan;

#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
mod imp {
    use super::halton;
    use crate::flags::frame;
    #[cfg(target_os = "macos")]
    use crate::metal_ffi::{
        MetalAccelerationStructure as AccelerationStructure, MetalArg as Arg, MetalBuffer as Buffer,
        MetalCommandQueue as CommandQueue, MetalComputePipeline as ComputePipeline,
        MetalDevice as Device, MetalLibrary as Library,
    };
    #[cfg(any(target_os = "linux", target_os = "windows"))]
    use crate::vulkan::{AccelerationStructure, Arg, Buffer, CommandQueue, ComputePipeline, Device, Library};
    #[cfg(target_os = "macos")]
    use crate::upload::{pack_scene_metadata_only, pack_textures_into, plan_texture_heap};
    #[cfg(not(target_os = "macos"))]
    use crate::upload::pack_scene_non_geometry_only;
    use crate::upload::PackedNonGeometryArrays;
    use crate::upload::{
        build_frame_params, pack_unique_meshes_into, plan_instanced_scene, GpuFrameParams,
        GpuNeuralParams, GpuPixelOut, GpuPostParams, GpuVertex,
    };
    use jolteon_bvh::SceneBvh;
    use jolteon_cpu::env::BakedEnv;
    use jolteon_cpu::postfx::RenderBuffers;
    use jolteon_cpu::sampler::parallel_for_chunks;
    use jolteon_cpu::{oracle, postfx, realtime, RenderOutput};
    use jolteon_ir::{Camera, DenoiseMode, RenderConfig, RenderEngineKind, Scene, ToneMapper, Vec3};
    use std::cell::OnceCell;
    use std::time::Instant;

    // kiln patch k02: resident scenes with incremental GPU updates (Vulkan and Metal).
    mod kiln; // src/imp/kiln.rs
    mod kiln_tiles; // src/imp/kiln_tiles.rs (kiln patch k143)
    pub use kiln_tiles::RawHook;
    mod kiln_parts; // src/imp/kiln_parts.rs (kiln patch k184)
    pub mod kiln_mat; // src/imp/kiln_mat.rs (kiln patch m02)
    pub mod kiln_warm; // src/imp/kiln_warm.rs (kiln patch m04)
    pub use kiln::{DeformInput, DeformMesh, KilnRoom, MeshCopy, ResidentScene, StrandView};
    mod kiln_linear; // kiln patch e01: src/imp/kiln_linear.rs
    pub use kiln_linear::{LinearFrame, LinearHook};
    mod kiln_smear; // kiln patch k135: src/imp/kiln_smear.rs
    pub use kiln_smear::{smear_asked, smear_poses};
    pub use kiln_linear::{CardFrame, CardHook};

    #[cfg(target_os = "macos")]
    const MSL_SOURCE: &str = include_str!("shaders.metal");
    const METAL_SR_WEIGHTS: &[u8] = include_bytes!("../weights/metal_sr_kpcn.bin");
    const METAL_RR_WEIGHTS: &[u8] = include_bytes!("../weights/metal_rr_kpcn.bin");
    const METAL_RR_BANK_BYTES: usize = 1416;
    const METAL_RR_V7_BYTES: usize = METAL_RR_BANK_BYTES * 5;
    const _: () = assert!(METAL_SR_WEIGHTS.len() == 552);
    const _: () = assert!(
        METAL_RR_WEIGHTS.len() == METAL_RR_BANK_BYTES || METAL_RR_WEIGHTS.len() == METAL_RR_V7_BYTES
    );
    const SHARC_SLOTS: usize = 65536;
    /// kiln patch k40: longest path-tracing dispatch Metal aims for above 128 spp (macOS stops command buffers that
    /// hold the GPU for seconds); `None` = one full-frame dispatch per 128-spp pass.
    const PT_TILE_BUDGET_S: Option<f64> = if cfg!(target_os = "macos") { Some(0.25) } else { None };

    /// Promote a legacy 1,416 B v6 `KPCNWeights` bank into an exact-equivalent 7,080 B v7 5-bank table.
    fn expand_v6_rr_weights_to_v7(v6: &[u8]) -> Vec<u8> {
        let mut out = vec![0u8; METAL_RR_V7_BYTES];
        // Bank 0 (diffuse step=1): copy v6 bank and zero outputs 9..11 (W2 rows 9..12, B2[9..12])
        out[..METAL_RR_BANK_BYTES].copy_from_slice(v6);
        out[1248..1392].fill(0);
        out[1410..1416].fill(0);
        // Banks 1 & 2 (diffuse step=2, 4): exact v6 3x3 Gaussian logits in B2[0..9]
        const F16_LN_0625: u16 = 0xC18C;
        const F16_LN_125: u16 = 0xC029;
        const F16_LN_25: u16 = 0xBD8C;
        const GAUSS_B2: [u16; 9] = [
            F16_LN_0625, F16_LN_125, F16_LN_0625,
            F16_LN_125,  F16_LN_25,  F16_LN_125,
            F16_LN_0625, F16_LN_125, F16_LN_0625,
        ];
        for bank in [1usize, 2usize] {
            let base = bank * METAL_RR_BANK_BYTES + 1392;
            for (i, bits) in GAUSS_B2.iter().enumerate() {
                let le = bits.to_le_bytes();
                out[base + i * 2] = le[0];
                out[base + i * 2 + 1] = le[1];
            }
        }
        // Banks 3 & 4 (specular step=1, 2): exact v6 center=1.0, neighbors=0.5 logits in B2[0..9]
        const F16_LN_50: u16 = 0xB98C;
        const SPEC_B2: [u16; 9] = [
            F16_LN_50, F16_LN_50, F16_LN_50,
            F16_LN_50, 0x0000,    F16_LN_50,
            F16_LN_50, F16_LN_50, F16_LN_50,
        ];
        for bank in [3usize, 4usize] {
            let base = bank * METAL_RR_BANK_BYTES + 1392;
            for (i, bits) in SPEC_B2.iter().enumerate() {
                let le = bits.to_le_bytes();
                out[base + i * 2] = le[0];
                out[base + i * 2 + 1] = le[1];
            }
        }
        out
    }

    /// Native compute device with ray queries, `MetalSR` v6 (552 B), and `MetalRR` v7 (7,080 B 5-bank KPCN + SHaRC) pipelines.
    /// Compute pipelines are compiled lazily on first use so cold single-mode renders skip unused kernels.
    pub struct GpuContext {
        device: Device,
        queue: CommandQueue,
        lib: Library,
        #[cfg(target_os = "macos")]
        lib_mat: [OnceCell<Library>; 7],
        kiln_fast: kiln_mat::FastGraphs,
        kiln_paths: OnceCell<kiln_mat::Paths>,
        kiln_tiles: kiln_tiles::Tiles,
        /// kiln patch k184: see [`GpuContext::set_parts`].
        kiln_parts: std::cell::Cell<u32>,
        pso_realtime: OnceCell<ComputePipeline>,
        #[cfg(target_os = "macos")]
        lib_rich: OnceCell<Library>,
        pso_rich: OnceCell<ComputePipeline>,
        /// `kernel_pathtrace`, one per [`crate::upload::BUILDS`].
        pso_path: [OnceCell<ComputePipeline>; crate::upload::BUILDS.len()],
        /// The build of the path tracer (kiln patch k160) for the scene that `path_tracer` was last asked about.
        pub kiln_build: std::cell::Cell<usize>,
        /// Path trace with the whole kernel where a smaller one would do, to compare them; `KILN_PT_WHOLE=1`.
        pub kiln_whole: std::cell::Cell<bool>,
        pso_shadow_denoise: OnceCell<ComputePipeline>,
        pso_tonemap_cas: OnceCell<ComputePipeline>,
        pso_sr_analysis: OnceCell<ComputePipeline>,
        pso_sr_resolve: OnceCell<ComputePipeline>,
        pso_copy_prev_nd: OnceCell<ComputePipeline>,
        pso_tonemap_cas_sr: OnceCell<ComputePipeline>,
        pso_rr_sharc_pre: OnceCell<ComputePipeline>,
        pso_rr_kpcn_diffuse: OnceCell<ComputePipeline>,
        pso_rr_spec_filter: OnceCell<ComputePipeline>,
        pso_rr_remod: OnceCell<ComputePipeline>,
        sr_weights: Buffer,
        rr_weights: Buffer,
        filmic_lut: Buffer,
        /// kiln patch k47: tonemap tables with a Blender AgX look's cube (built on first use per look).
        kiln_look_luts: [OnceCell<Buffer>; 9],
        /// kiln patch s02: the scene's colour table, the look it was built with, and the tonemap table that holds both.
        kiln_lut: Option<(std::sync::Arc<jolteon_ir::KilnLut>, Option<u8>, Buffer)>,
        device_name: String,
        /// kiln patch k41 (k63): optional OIDN denoiser for path tracing, loaded on first use (`Err`: why not).
        oidn: OnceCell<Result<crate::oidn::Oidn, String>>,
        /// kiln patch k63: the last path-traced render's denoiser ("oidn-cuda", "kiln", "off") and its ms.
        last_denoise: std::cell::Cell<(&'static str, f64)>,
        /// kiln patch k95: wall ms of the named stages since [`GpuContext::take_stages`].
        stages: std::cell::RefCell<Vec<(&'static str, f64)>>,
        /// kiln patch k95: `skip_audit`.
        no_audit: std::cell::Cell<bool>,
        /// kiln patch k57: the path tracer's buffers from the last call, reused at the same resolution. kiln patch k143:
        /// and those of a much smaller picture, see `take_pt_buffers`.
        pt_buffers: std::cell::RefCell<Vec<PtBuffers>>,
        /// kiln patch k135: the kernels of `KILN_PT_SMEAR`.
        smear: OnceCell<kiln_smear::Kernels>,
    }

    /// kiln patch k57: the path tracer's per-call buffers, kept on the context between calls: allocating them cost
    /// ~35 ms of a 1080p call on Vulkan (0.1 ms on Metal). The kernels write every pixel of each before reading it
    /// (k40), so reuse needs no clearing; the SHaRC cache is still zeroed per call.
    struct PtBuffers {
        n: usize,
        /// kiln patch k184: made by `PtBuffers::lean`.
        lean: bool,
        out_buf: Buffer,
        rr_diff_a: Buffer,
        rr_diff_b: Buffer,
        rr_spec_a: Buffer,
        rr_spec_b: Buffer,
        rr_diff_alb: Buffer,
        rr_spec_alb: Buffer,
        rr_wpos: Buffer,
        rr_emit: Buffer,
        sharc_buf: Buffer,
        /// kiln patch k184: stands for all `rr_` buffers (which hold nothing then) while a picture in parts is traced.
        one: Option<Buffer>,
    }

    impl PtBuffers {
        /// Buffers for `n` pixels. kiln patch k40: the denoiser scratch is GPU-only (the path tracer and every RR pass
        /// write each pixel before it is read), so it lives in device memory. Host-mapped buffers were zero-filled by
        /// the CPU on every call (~150 MB at 1080p, across PCIe on Vulkan). `mapped` (`JOLTEON_DUMP_AOV`) maps them.
        fn new(ctx: &GpuContext, n: usize, mapped: bool) -> Result<Self, String> {
            let scratch = |bytes: usize| {
                if mapped {
                    ctx.device.new_buffer_empty(bytes)
                } else {
                    ctx.device.new_device_buffer(bytes)
                }
            };
            Ok(Self {
                n,
                lean: false,
                out_buf: ctx.device.new_readback_buffer(n * std::mem::size_of::<GpuPixelOut>())?,
                rr_diff_a: scratch(n * 8)?,
                rr_diff_b: scratch(n * 8)?,
                rr_spec_a: scratch(n * 8)?,
                rr_spec_b: scratch(n * 8)?,
                rr_diff_alb: scratch(n * 8)?,
                rr_spec_alb: scratch(n * 8)?,
                rr_wpos: scratch(n * 16)?,
                rr_emit: scratch(n * 8)?,
                sharc_buf: ctx.device.new_buffer_empty(SHARC_SLOTS * 8)?,
                one: None,
            })
        }
    }

    impl GpuContext {
        /// kiln patch k57: the last call's path-tracing buffers when the pixel count matches. kiln patch k143: only one
        /// set that is at least eight times larger or smaller stays beside the new one, so a small picture traced before
        /// every frame does not drop the buffers of the frames, and at most an eighth more memory is held.
        /// kiln patch k184: `lean` = made by `PtBuffers::lean`; a picture that needs all of them never gets such a set.
        fn take_pt_buffers(&self, n: usize, lean: bool) -> Option<PtBuffers> {
            let mut kept = self.pt_buffers.borrow_mut();
            kept.retain(|b| b.lean == lean);
            let found = kept.iter().position(|b| b.n == n).map(|i| kept.swap_remove(i));
            kept.retain(|b| b.n >= n * 8 || b.n * 8 <= n);
            found
        }
    }

    pub const BACKEND_NAME: &str = if cfg!(target_os = "macos") { "metal" } else { "vulkan" };

    impl GpuContext {
        pub fn new() -> Result<Self, String> {
            let sr_env = std::env::var("JOLTEON_SR_WEIGHTS")
                .ok()
                .filter(|s| !s.is_empty())
                .map(|p| std::fs::read(&p).map_err(|e| format!("read JOLTEON_SR_WEIGHTS '{p}': {e}")))
                .transpose()?;
            let rr_env = std::env::var("JOLTEON_RR_WEIGHTS")
                .ok()
                .filter(|s| !s.is_empty())
                .map(|p| std::fs::read(&p).map_err(|e| format!("read JOLTEON_RR_WEIGHTS '{p}': {e}")))
                .transpose()?;
            Self::new_with_weights(sr_env.as_deref(), rr_env.as_deref())
        }

        pub fn new_with_weights(
            sr_override: Option<&[u8]>,
            rr_override: Option<&[u8]>,
        ) -> Result<Self, String> {
            let sr_bytes = match sr_override {
                Some(b) => {
                    if b.len() != METAL_SR_WEIGHTS.len() {
                        return Err(format!(
                            "MetalSR weights must be {} bytes, got {} bytes",
                            METAL_SR_WEIGHTS.len(),
                            b.len()
                        ));
                    }
                    b
                }
                None => METAL_SR_WEIGHTS,
            };
            let rr_raw = rr_override.unwrap_or(METAL_RR_WEIGHTS);
            let rr_expanded: Vec<u8>;
            let rr_bytes: &[u8] = match rr_raw.len() {
                METAL_RR_V7_BYTES => rr_raw,
                METAL_RR_BANK_BYTES => {
                    rr_expanded = expand_v6_rr_weights_to_v7(rr_raw);
                    &rr_expanded
                }
                other => {
                    return Err(format!(
                        "MetalRR weights must be {} bytes (v7) or {} bytes (v6), got {} bytes",
                        METAL_RR_V7_BYTES, METAL_RR_BANK_BYTES, other
                    ));
                }
            };
            let device = Device::system_default()?;
            let device_name = device.name();
            let queue = device.new_command_queue()?;
            #[cfg(target_os = "macos")]
            let lib = {
                if !device.supports_raytracing() {
                    return Err(format!("Metal device '{}' does not support Metal 3 hardware ray tracing", device.name()));
                }
                let source = crate::shader_preamble::generate() + MSL_SOURCE;
                device.new_library_with_source(&source)?
            };
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            let lib = Library;
            let sr_weights = device.new_buffer_from_slice(sr_bytes)?;
            let rr_weights = device.new_buffer_from_slice(rr_bytes)?;
            // kiln patch k09: the table also carries Blender's exact AgX (matrix + 57^3 cube) after the Filmic LUT.
            let filmic_lut = device.new_buffer_from_slice(&crate::kiln_agx::tonemap_table(&postfx::FILMIC_LUT))?;
            Ok(Self {
                device,
                queue,
                lib,
                pso_realtime: OnceCell::new(),
                #[cfg(target_os = "macos")]
                lib_rich: Default::default(),
                pso_rich: Default::default(),
                pso_path: Default::default(),
                kiln_build: Default::default(),
                kiln_whole: std::env::var("KILN_PT_WHOLE").is_ok_and(|v| v == "1").into(),
                pso_shadow_denoise: OnceCell::new(),
                #[cfg(target_os = "macos")]
                lib_mat: Default::default(),
                kiln_fast: Default::default(),
                kiln_paths: OnceCell::new(),
                kiln_tiles: Default::default(),
                kiln_parts: kiln_parts::asked().into(),
                pso_tonemap_cas: OnceCell::new(),
                pso_sr_analysis: OnceCell::new(),
                pso_sr_resolve: OnceCell::new(),
                pso_copy_prev_nd: OnceCell::new(),
                pso_tonemap_cas_sr: OnceCell::new(),
                pso_rr_sharc_pre: OnceCell::new(),
                pso_rr_kpcn_diffuse: OnceCell::new(),
                pso_rr_spec_filter: OnceCell::new(),
                pso_rr_remod: OnceCell::new(),
                sr_weights,
                rr_weights,
                filmic_lut,
                kiln_look_luts: Default::default(),
                kiln_lut: None,
                device_name,
                oidn: OnceCell::new(),
                last_denoise: std::cell::Cell::new(("none", 0.0)),
                stages: Default::default(),
                no_audit: Default::default(),
                pt_buffers: std::cell::RefCell::new(Vec::new()),
                smear: OnceCell::new(),
            })
        }

        fn pso_for<'a>(
            &'a self,
            slot: &'a OnceCell<ComputePipeline>,
            name: &'static str,
        ) -> Result<&'a ComputePipeline, String> {
            if let Some(p) = slot.get() {
                return Ok(p);
            }
            let built = self.device.new_compute_pipeline(&self.lib, name)?;
            Ok(slot.get_or_init(|| built))
        }

        /// kiln patch k84: `kernel_realtime` with the rarely used features (`KILN_RICH`).
        fn pso_rich(&self) -> Result<&ComputePipeline, String> {
            if let Some(p) = self.pso_rich.get() {
                return Ok(p);
            }
            let built = self.rich_pipeline("kernel_realtime")?;
            Ok(self.pso_rich.get_or_init(|| built))
        }

        /// `kernel_realtime` or, since k227, `kernel_kiln_transparent` with `KILN_RICH`.
        fn rich_pipeline(&self, name: &str) -> Result<ComputePipeline, String> {
            #[cfg(target_os = "macos")]
            {
                if self.lib_rich.get().is_none() {
                    let source = "#define KILN_RICH 1\n".to_string() + &crate::shader_preamble::generate() + MSL_SOURCE;
                    let _ = self.lib_rich.set(self.device.new_library_with_source(&source)?);
                }
                self.device.new_compute_pipeline(self.lib_rich.get().ok_or("no library")?, name)
            }
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            {
                let rich = if name == "kernel_realtime" { "kernel_realtime_rich" } else { "kernel_kiln_transparent_rich" };
                self.device.new_compute_pipeline(&self.lib, rich)
            }
        }

        fn pso_realtime_for(&self, scene: &Scene) -> Result<&ComputePipeline, String> {
            if crate::upload::kiln_rich(scene) { self.pso_rich() } else { self.pso_realtime() }
        }

        /// kiln patch k160: the path tracer `build` of [`crate::upload::BUILDS`].
        fn pso_path(&self, build: usize) -> Result<&ComputePipeline, String> {
            if let Some(p) = self.pso_path[build].get() {
                return Ok(p);
            }
            let built = self.path_pipeline(build)?;
            Ok(self.pso_path[build].get_or_init(|| built))
        }

        fn path_pipeline(&self, build: usize) -> Result<ComputePipeline, String> {
            #[cfg(target_os = "macos")]
            {
                let source = kiln_mat::build_defines(build) + &crate::shader_preamble::generate() + MSL_SOURCE;
                self.device.new_compute_pipeline(&self.device.new_library_with_source(&source)?, "kernel_pathtrace")
            }
            #[cfg(any(target_os = "linux", target_os = "windows"))]
            self.device.new_path_tracer("kernel_pathtrace", build)
        }

        fn pso_realtime(&self) -> Result<&ComputePipeline, String> { self.pso_for(&self.pso_realtime, "kernel_realtime") }
        fn pso_shadow_denoise(&self) -> Result<&ComputePipeline, String> { self.pso_for(&self.pso_shadow_denoise, "kernel_shadow_denoise") }
        fn pso_tonemap_cas(&self) -> Result<&ComputePipeline, String> { self.pso_for(&self.pso_tonemap_cas, "kernel_tonemap_cas") }
        fn pso_sr_analysis(&self) -> Result<&ComputePipeline, String> { self.pso_for(&self.pso_sr_analysis, "kernel_sr_analysis") }
        fn pso_sr_resolve(&self) -> Result<&ComputePipeline, String> { self.pso_for(&self.pso_sr_resolve, "kernel_sr_resolve") }
        fn pso_copy_prev_nd(&self) -> Result<&ComputePipeline, String> { self.pso_for(&self.pso_copy_prev_nd, "kernel_copy_prev_nd") }
        fn pso_tonemap_cas_sr(&self) -> Result<&ComputePipeline, String> { self.pso_for(&self.pso_tonemap_cas_sr, "kernel_tonemap_cas_sr") }
        fn pso_rr_sharc_pre(&self) -> Result<&ComputePipeline, String> { self.pso_for(&self.pso_rr_sharc_pre, "kernel_rr_sharc_pre") }
        fn pso_rr_kpcn_diffuse(&self) -> Result<&ComputePipeline, String> { self.pso_for(&self.pso_rr_kpcn_diffuse, "kernel_rr_kpcn_diffuse") }
        fn pso_rr_spec_filter(&self) -> Result<&ComputePipeline, String> { self.pso_for(&self.pso_rr_spec_filter, "kernel_rr_spec_filter") }
        fn pso_rr_remod(&self) -> Result<&ComputePipeline, String> { self.pso_for(&self.pso_rr_remod, "kernel_rr_remod") }

        pub fn device_name(&self) -> &str {
            &self.device_name
        }

        /// kiln patch k41 (k63): the OIDN device path tracing denoises with ("cuda", "metal", "cpu", ...), or `None`
        /// when it uses Jolteon's built-in denoiser (no OIDN library, `KILN_OIDN=off`, no device).
        ///
        /// ```no_run
        /// let ctx = jolteon_gpu::GpuContext::new().unwrap();
        /// println!("pt denoiser: {}", ctx.oidn_device().unwrap_or("built-in"));
        /// ```
        pub fn oidn_device(&self) -> Option<&'static str> {
            self.oidn().map(|o| o.kind_name())
        }

        /// kiln patch k63: why OIDN is not used (`Ok(())` when it is).
        pub fn oidn_error(&self) -> Result<(), String> {
            self.oidn.get_or_init(crate::oidn::Oidn::probe).as_ref().map(|_| ()).map_err(Clone::clone)
        }

        /// kiln patch k63: the denoiser of the last path-traced render ("oidn-cuda", "oidn-cpu", "kiln", "off",
        /// "none" before any) and the time it took in ms.
        pub fn last_denoise(&self) -> (&'static str, f64) {
            self.last_denoise.get()
        }

        /// kiln patch k96: before a path-traced frame that asks for OIDN: open its device. An error when the card has no
        /// memory for it (asked again at the next frame); a missing or disabled library is none: the built-in denoiser runs.
        fn want_oidn(&self, cfg: &RenderConfig) -> Result<(), String> {
            if cfg.denoise == DenoiseMode::Off || !cfg.oidn || self.oidn.get().is_some() {
                return Ok(());
            }
            match crate::oidn::Oidn::probe() {
                Err(e) if crate::oidn::is_out_of_memory(&e) => Err(no_oidn(&e)),
                r => {
                    let _ = self.oidn.set(r);
                    Ok(())
                }
            }
        }

        /// kiln patch k95: leave out the CPU audit of the next frames (nobody reads it). The picture stays the same;
        /// `RenderOutput::audit` then says "not audited" and `summary` is empty.
        pub fn skip_audit(&self, skip: bool) {
            self.no_audit.set(skip);
        }

        /// kiln patch k95: add `ms` to the stage `name` of the running frame.
        pub fn stage(&self, name: &'static str, ms: f64) {
            let mut s = self.stages.borrow_mut();
            match s.iter_mut().find(|e| e.0 == name) {
                Some(e) => e.1 += ms,
                None => s.push((name, ms)),
            }
        }

        /// kiln patch k95: where the time since the last call went, in ms per named stage (wall time; `gpu_*` = GPU
        /// timestamps: every submission, and inside scene updates the deform passes, BLAS refits and TLAS builds; Metal has
        /// none inside a command buffer, so only every one and those of scene updates: kiln patch k165).
        pub fn take_stages(&self) -> Vec<(&'static str, f64)> {
            #[cfg(not(target_os = "macos"))]
            let names = ["gpu_all", "gpu_deform", "gpu_blas", "gpu_tlas"];
            #[cfg(target_os = "macos")]
            let names = ["gpu_all", "gpu_update"];
            for (n, ms) in names.into_iter().zip(self.queue.take_gpu_ms()) {
                self.stage(n, ms);
            }
            std::mem::take(&mut *self.stages.borrow_mut())
        }

        fn oidn(&self) -> Option<&crate::oidn::Oidn> {
            let r = self.oidn.get_or_init(crate::oidn::Oidn::probe);
            if let Err(e) = r {
                if std::env::var_os("JOLTEON_PROFILE").is_some() {
                    eprintln!("jolteon: OIDN off: {e}");
                }
            }
            r.as_ref().ok()
        }

        /// Pre-warm the exact compute pipelines needed for `cfg` (safe to call on the background
        /// startup thread while scene loading runs on the main thread).
        /// `scene` (kiln patch k160): path tracing it takes one build of six, which is compiled; without one, what most scenes take.
        pub fn warm_pipelines(&self, cfg: &RenderConfig, scene: Option<(&GpuUploadedScene, &Scene)>) {
            match cfg.engine {
                RenderEngineKind::Path => {
                    let _ = self.warm_path(scene);
                    if cfg.denoise != DenoiseMode::Off {
                        let _ = self.pso_rr_sharc_pre();
                        let _ = self.pso_rr_kpcn_diffuse();
                        let _ = self.pso_rr_spec_filter();
                        let _ = self.pso_rr_remod();
                    }
                }
                RenderEngineKind::Realtime => {
                    let _ = self.pso_realtime();
                    if cfg.denoise != DenoiseMode::Off {
                        let _ = self.pso_shadow_denoise();
                    }
                    let scale = cfg.rt_render_scale.clamp(0.5, 1.0);
                    let rw = scaled_extent(cfg.width, scale);
                    let rh = scaled_extent(cfg.height, scale);
                    if rw != cfg.width || rh != cfg.height {
                        let _ = self.pso_sr_analysis();
                        let _ = self.pso_sr_resolve();
                        let _ = self.pso_copy_prev_nd();
                        let _ = self.pso_tonemap_cas_sr();
                    }
                }
                RenderEngineKind::Fast => {
                    let _ = self.pso_realtime();
                    if cfg.denoise != DenoiseMode::Off {
                        let _ = self.pso_shadow_denoise();
                    }
                }
            }
        }
    }

    /// Scene geometry (2-level BLAS/TLAS + compact indexed vertices/instances), materials,
    /// mipmapped RGBA8 textures, power-CDF lights, and environment buffers.
    /// Reused across turntable / interactive camera frames with 0 ms re-upload.
    pub struct GpuUploadedScene {
        pub accel: AccelerationStructure,
        pub verts: Buffer,
        pub tri_indices: Buffer,
        pub tri_mats: Buffer,
        pub instances: Buffer,
        pub materials: Buffer,
        pub shader_ops: Buffer,
        pub tex_descs: Buffer,
        pub tex_pixels: Buffer,
        pub lights: Buffer,
        pub decals: Buffer,
        pub env_header: Buffer,
        pub env_pixels: Buffer,
        pub env_row_cdf: Buffer,
        pub env_cond_cdf: Buffer,
        pub root_node: u32,
        pub num_lights: u32,
        pub num_decals: u32,
        pub has_transmissive: bool,
        pub has_alpha_mask: bool,
        pub has_area_lights: bool,
        /// kiln patch k81: instances and deformed vertex positions one shutter slice earlier.
        kiln_prev: Option<(Buffer, Buffer)>,
        /// kiln patch k89: particle quads or mesh copies were written (k90).
        kiln_particles: bool,
        /// kiln patch k142: see `upload::kiln_blend_only`.
        kiln_blend_only: bool,
    }

    impl GpuUploadedScene {
        /// Upload geometry via 2-level BLAS/TLAS instancing and compact indexed vertex attributes
        /// directly from `Scene` without building a CPU `SceneBvh`.
        pub fn upload_scene(
            ctx: &GpuContext,
            scene: &Scene,
            env: &BakedEnv,
            include_hulls: bool,
            lod_level: u8,
        ) -> Result<Self, String> {
            let plan = plan_instanced_scene(scene, include_hulls, lod_level);
            if plan.total_tris == 0 || plan.total_verts == 0 || plan.tlas_instances.is_empty() {
                return Err("GPU HW-BVH: empty scene geometry".into());
            }

            #[cfg(target_os = "macos")]
            {
                // Zero-copy Apple Silicon Unified Memory path: pack unique local-space vertices
                // and indices directly into shared MTLBuffers and build unique BLASes + 1 TLAS
                // while overlapping zero-copy texture + material/light/env upload on CPU.
                let mut verts = ctx
                    .device
                    .new_buffer_empty(plan.total_verts * std::mem::size_of::<GpuVertex>())?;
                let mut tri_indices = ctx
                    .device
                    .new_buffer_empty(plan.total_tris * 3 * std::mem::size_of::<u32>())?;
                let mut tri_mats = ctx
                    .device
                    .new_buffer_empty(plan.total_tris * std::mem::size_of::<u32>())?;
                pack_unique_meshes_into(
                    scene,
                    &plan,
                    verts.as_mut_slice::<GpuVertex>(plan.total_verts),
                    tri_indices.as_mut_slice::<u32>(plan.total_tris * 3),
                    tri_mats.as_mut_slice::<u32>(plan.total_tris),
                );
                let (accel, rest) = ctx.device.build_instanced_acceleration_structure_with_overlap(
                    &ctx.queue,
                    &verts,
                    &tri_indices,
                    &plan.meshes,
                    &plan.tlas_instances,
                    || {
                        let instances = ctx.device.new_buffer_from_slice(&plan.gpu_instances)?;
                        let tex_plan = plan_texture_heap(scene);
                        let mut tex_pixels = ctx.device.new_buffer_empty(tex_plan.total_bytes)?;
                        pack_textures_into(
                            scene,
                            &tex_plan,
                            tex_pixels.as_mut_slice::<u8>(tex_plan.total_bytes),
                        );
                        let tex_descs = ctx.device.new_buffer_from_slice(&tex_plan.descs)?;
                        let meta = pack_scene_metadata_only(
                            scene,
                            env,
                            plan.has_transmissive,
                            plan.has_alpha_mask,
                        );
                        let materials = ctx.device.new_buffer_from_slice(&meta.materials)?;
                        let shader_ops = ctx.device.new_buffer_from_slice(&meta.shader_ops)?;
                        let lights = ctx.device.new_buffer_from_slice(&meta.lights)?;
                        let decals = ctx.device.new_buffer_from_slice(&meta.decals)?;
                        let mut env_header = ctx.device.new_buffer_from_slice(&meta.env_words)?;
            env_header.as_mut_slice::<crate::upload::GpuEnvHeader>(1)[0] = meta.env_header; // kiln patch s03
                        let env_pixels = ctx.device.new_buffer_from_slice(&meta.env_pixels)?;
                        let env_row_cdf = ctx.device.new_buffer_from_slice(&meta.env_row_cdf)?;
                        let env_cond_cdf = ctx.device.new_buffer_from_slice(&meta.env_cond_cdf)?;
                        Ok((
                            instances,
                            materials,
                            shader_ops,
                            tex_descs,
                            tex_pixels,
                            lights,
                            decals,
                            meta.num_decals,
                            env_header,
                            env_pixels,
                            env_row_cdf,
                            env_cond_cdf,
                            meta.has_transmissive,
                            meta.has_alpha_mask,
                            meta.has_area_lights,
                        ))
                    },
                )?;
                let (
                    instances,
                    materials,
                    shader_ops,
                    tex_descs,
                    tex_pixels,
                    lights,
                    decals,
                    num_decals,
                    env_header,
                    env_pixels,
                    env_row_cdf,
                    env_cond_cdf,
                    has_transmissive,
                    has_alpha_mask,
                    has_area_lights,
                ) = rest;
                Ok(Self {
                    kiln_prev: None,
                    kiln_particles: false,
                    kiln_blend_only: crate::upload::kiln_blend_only(scene),
                    accel,
                    verts,
                    tri_indices,
                    tri_mats,
                    instances,
                    materials,
                    shader_ops,
                    tex_descs,
                    tex_pixels,
                    lights,
                    decals,
                    env_header,
                    env_pixels,
                    env_row_cdf,
                    env_cond_cdf,
                    root_node: 0,
                    num_lights: scene.lights.len() as u32,
                    num_decals,
                    has_transmissive,
                    has_alpha_mask,
                    has_area_lights,
                })
            }

            #[cfg(not(target_os = "macos"))]
            {
                let mut v_vec = vec![GpuVertex::default(); plan.total_verts];
                let mut i_vec = vec![0u32; plan.total_tris * 3];
                let mut m_vec = vec![0u32; plan.total_tris];
                pack_unique_meshes_into(scene, &plan, &mut v_vec, &mut i_vec, &mut m_vec);
                let accel = ctx.device.build_instanced_acceleration_structure(
                    &ctx.queue,
                    &v_vec,
                    &i_vec,
                    &plan.meshes,
                    &plan.tlas_instances,
                )?;
                let verts = ctx.device.new_buffer_from_slice(&v_vec)?;
                let tri_indices = ctx.device.new_buffer_from_slice(&i_vec)?;
                let tri_mats = ctx.device.new_buffer_from_slice(&m_vec)?;
                let instances = ctx.device.new_buffer_from_slice(&plan.gpu_instances)?;
                let packed = pack_scene_non_geometry_only(
                    scene,
                    env,
                    plan.has_transmissive,
                    plan.has_alpha_mask,
                );
                Self::upload_non_geometry(
                    ctx,
                    scene,
                    accel,
                    verts,
                    tri_indices,
                    tri_mats,
                    instances,
                    packed,
                )
            }
        }

        pub fn upload(
            ctx: &GpuContext,
            scene: &Scene,
            _bvh: &SceneBvh,
            env: &BakedEnv,
        ) -> Result<Self, String> {
            Self::upload_scene(ctx, scene, env, false, 0)
        }

        #[allow(clippy::too_many_arguments)]
        fn upload_non_geometry(
            ctx: &GpuContext,
            scene: &Scene,
            accel: AccelerationStructure,
            verts: Buffer,
            tri_indices: Buffer,
            tri_mats: Buffer,
            instances: Buffer,
            packed: PackedNonGeometryArrays,
        ) -> Result<Self, String> {
            let materials = ctx.device.new_buffer_from_slice(&packed.materials)?;
            let tex_descs = ctx.device.new_buffer_from_slice(&packed.tex_descs)?;
            let tex_pixels = ctx.device.new_buffer_from_slice(&packed.tex_pixels)?;
            let lights = ctx.device.new_buffer_from_slice(&packed.lights)?;
            let decals = ctx.device.new_buffer_from_slice(&packed.decals)?;
            let mut env_header = ctx.device.new_buffer_from_slice(&packed.env_words)?;
            env_header.as_mut_slice::<crate::upload::GpuEnvHeader>(1)[0] = packed.env_header; // kiln patch s03
            let env_pixels = ctx.device.new_buffer_from_slice(&packed.env_pixels)?;
            let env_row_cdf = ctx.device.new_buffer_from_slice(&packed.env_row_cdf)?;
            let env_cond_cdf = ctx.device.new_buffer_from_slice(&packed.env_cond_cdf)?;
            Ok(Self {
                kiln_prev: None,
                kiln_particles: false,
                kiln_blend_only: crate::upload::kiln_blend_only(scene),
                accel,
                verts,
                tri_indices,
                tri_mats,
                instances,
                materials,
                shader_ops: ctx.device.new_buffer_from_slice(&packed.shader_ops)?,
                tex_descs,
                tex_pixels,
                lights,
                decals,
                env_header,
                env_pixels,
                env_row_cdf,
                env_cond_cdf,
                root_node: 0,
                num_lights: scene.lights.len() as u32,
                num_decals: packed.num_decals,
                has_transmissive: packed.has_transmissive,
                has_alpha_mask: packed.has_alpha_mask,
                has_area_lights: packed.has_area_lights,
            })
        }
    }

    /// Reusable per-resolution Unified Memory ping-pong buffers for zero-alloc GPU real-time + `MetalSR` v6 frames.
    pub struct GpuRealtimeSession {
        out_buf: Buffer,
        history_buf: Buffer,
        mv_buf: Buffer,
        prev_nd_buf: Buffer,
        shadow_vis_a: Buffer,
        shadow_vis_b: Buffer,
        direct_unocc: Buffer,
        sd_np1: Buffer,
        sd_np2: Buffer,
        /// kiln patch k142: `sd_np2` for the samples before the last: they leave no history.
        sd_mid: Buffer,
        sr_ctrl0: Buffer,
        sr_ctrl1: Buffer,
        sr_ycc_m1: Buffer,
        sr_ycc_sig: Buffer,
        sr_hist_a: Buffer,
        sr_hist_b: Buffer,
        fp_buf: Buffer,
        np_buf: Buffer,
        pp_buf: Buffer,
        rgba8_buf: Buffer,
        render_w: u32,
        render_h: u32,
        out_w: u32,
        out_h: u32,
        frame_idx: u32,
        ping_pong: bool,
        prev_cam: Option<Camera>,
        // kiln patch k02: geometry / lights / materials changed since the last step, so the step must not
        // blend with (or reuse) history even when the camera is still.
        scene_changed: bool,
        // kiln patch k05: wall time of the last step's GPU passes and of its RGBA8 readback, in ms.
        last_gpu_ms: f64,
        last_readback_ms: f64,
        // kiln patch k06: GPU FXAA after tonemap + CAS.
        kiln_fxaa: Option<KilnFxaa>,
        // kiln patch k34: one-sample preview reconstruction filter (Gaussian sigma in px, 0 = off) and its pass.
        kiln_preview_filter: f32,
        kiln_film: Option<KilnFilm>,
        // kiln patch e01: the caller's hook on the final linear beauty.
        kiln_linear: Option<kiln_linear::KilnLinear>,
        // kiln patch k07: translucent-layer compositing pass for BLEND materials.
        kiln_transparent: Option<(u8, ComputePipeline)>,
        // kiln patch k08: Blender bloom (compositor Glare, type Bloom) on the HDR beauty.
        kiln_bloom: Option<KilnBloom>,
        // kiln patch k10: samples per frame (1 = preview) and the final-quality accumulation resources.
        kiln_samples: u32,
        kiln_accum: Option<KilnAccum>,
        // kiln patch k81: motion-blur smear passes.
        kiln_mb: Option<KilnMb>,
        kiln_few: Option<KilnFew>,
        /// [`KilnMotion::travel`] of the frame being drawn.
        kiln_travel: Option<f32>,
        // kiln patch k11: post-process depth of field.
        kiln_dof: Option<KilnDof>,
        // kiln patch k12: AO [reach m, floor]; reach 0 = upstream.
        kiln_ao: [f32; 2],
        // kiln patch k15: ray-cone texture LOD (`opts.x` bit 4).
        kiln_tex_lod: bool,
        // kiln patch k16: L1 world irradiance (`opts.x` bit 5).
        kiln_sh_l1: bool,
        // kiln patch k20: EEVEE draw order for BLEND materials (`opts.x` bit 6).
        kiln_blend_overlap: bool,
        kiln_particles: bool,
        // kiln patch k38: isotropic specular (`opts.x` bit 7).
        kiln_isotropic: bool,
        // kiln patch k52: EEVEE's light-centre shadow maps (`opts.x` bit 10).
        kiln_centre_shadows: bool,
        // kiln patch k53: compositor passes: on/off, the kernel with its output buffer (and pixel count), and the
        // last step's readback `(width, height, pixels)`.
        kiln_passes: bool,
        kiln_passes_res: Option<(ComputePipeline, Buffer, usize)>,
        kiln_passes_out: Option<(u32, u32, Vec<[f32; 4]>)>,
        // kiln patch k39: EEVEE traced reflections (`opts.x` bit 8), their feedback buffer (with its pixel count)
        // and the copy kernel that fills it.
        kiln_ssr: bool,
        kiln_refraction: bool,
        kiln_ssr_buf: Option<(Buffer, usize)>,
        kiln_ssr_copy: Option<ComputePipeline>,
        // Whether `kiln_ssr_buf` holds this history's last lit frame (false after `reset_history` or a resize).
        kiln_ssr_valid: bool,
        // kiln patch k23: film filter radius in pixels for the final-quality jitter (0 = box).
        kiln_film_filter: f32,
        // kiln patch k43: Line Art pass (None = off) and its resources (edge and draw kernels, per-pixel edge
        // buffer with its pixel count, 12-word params).
        kiln_lineart: Option<jolteon_ir::KilnLineArt>,
        kiln_la: Option<KilnLineArtRes>,
    }

    /// kiln patch k43: GPU resources of the Line Art pass.
    struct KilnLineArtRes {
        edges_pso: ComputePipeline,
        draw_pso: ComputePipeline,
        edges: Buffer,
        params: Buffer,
        n: usize,
    }

    /// kiln patch k43: the Line Art pass parameters for a `w` x `h` render (12 words): linear RGB and alpha
    /// (colour alpha x opacity), the width factor (`2 * radius * f_px`: a line at view depth z is that over z
    /// pixels wide; orthographic: the width), cos(pi - crease), flags (1 contour, 2 crease, 4 intersection,
    /// 8 material, 16 orthographic), the search radius in pixels, w, h.
    ///
    /// ```ignore
    /// let p = kiln_lineart_params(&jolteon_ir::KilnLineArt::default(), 1920, 1080, 1867.0, false);
    /// assert_eq!(p[8], 1920);
    /// ```
    fn kiln_lineart_params(la: &jolteon_ir::KilnLineArt, w: u32, h: u32, px_per_unit: f32, ortho: bool) -> [u32; 12] {
        let wk = 2.0 * la.radius * px_per_unit;
        // Lines nearer than 2 m are capped at 2R - 1 pixels (R <= 8).
        let reach = if ortho { 0.5 * wk } else { 0.25 * wk };
        let r = (reach + 0.5).ceil().clamp(1.0, 8.0) as u32;
        let flags = u32::from(la.contour)
            | (u32::from(la.crease_edges) << 1)
            | (u32::from(la.intersection) << 2)
            | (u32::from(la.material) << 3)
            | (u32::from(ortho) << 4);
        [
            la.color[0].to_bits(),
            la.color[1].to_bits(),
            la.color[2].to_bits(),
            (la.color[3] * la.opacity).clamp(0.0, 1.0).to_bits(),
            wk.to_bits(),
            (std::f32::consts::PI - la.crease).cos().to_bits(),
            flags,
            r,
            w,
            h,
            0,
            0,
        ]
    }

    /// kiln patch k23: sub-pixel jitter of final-quality sample `k` (1-based). `radius <= 0`: uniform over the
    /// pixel (box filter). Otherwise Gaussian, as Blender EEVEE's film filter (a Gaussian fitted to Blackman-Harris,
    /// sigma = 0.284 x `render.filter_size`), importance-sampled and truncated at the radius.
    fn kiln_film_jitter(k: u32, radius: f32) -> (f32, f32) {
        let (u1, u2) = (halton(k, 2), halton(k, 3));
        if radius <= 0.0 {
            return (u1 - 0.5, u2 - 0.5);
        }
        let sigma = 0.284 * radius;
        let tail = 1.0 - (-radius * radius / (2.0 * sigma * sigma)).exp();
        let r = sigma * (-2.0 * (1.0 - u1 * tail).ln()).sqrt();
        let a = std::f32::consts::TAU * u2;
        (r * a.cos(), r * a.sin())
    }

    /// kiln patch k11: post-process DOF pipelines (CoC, tile max, gather), the CoC + colour buffer, the tile
    /// buffer and the per-pass parameters for one render size.
    struct KilnDof {
        coc: ComputePipeline,
        tile: ComputePipeline,
        gather: ComputePipeline,
        prep: Buffer,
        tiles: Buffer,
        coc_params: Buffer,
        tile_params: Buffer,
        w: u32,
        h: u32,
    }

    /// kiln patch k81: fast motion blur: pipelines, screen motion of the slice, longest motion per 16 px tile.
    struct KilnMb {
        velocity: ComputePipeline,
        tile: ComputePipeline,
        accum: ComputePipeline,
        resolve: ComputePipeline,
        vel: Buffer,
        tiles: Buffer,
        /// k142: the picture alone, without the rest of the G-buffer: what the smear reads.
        hdr: Buffer,
        w: u32,
        h: u32,
    }

    /// kiln patch k140: 16 x 16 pixel tiles that look the same with a few of the samples get only those.
    struct KilnFew {
        measure: ComputePipeline,
        decide: ComputePipeline,
        params: Buffer,
        /// Frame parameters of the sample that shows what each tile needs.
        look: Buffer,
        /// `KilnDof::coc_params` of the first sample: a zoom changes it before that one is drawn.
        coc: Buffer,
        /// Shadow denoiser parameters (first pass, second pass) of the samples every tile gets, of the others and of the
        /// last one.
        sd: [[Buffer; 2]; 3],
        w: u32,
        h: u32,
    }

    /// Every how many samples a tile that needs only a few gets one (k140), besides the last; 1 = all of them. At least
    /// four remain.
    fn kiln_few_stride(n: u32) -> u32 {
        [4, 3, 2].into_iter().find(|s| n % s == 0 && n / s >= 4).unwrap_or(1)
    }

    /// Largest step between two pixels (relative) and least blur radius (px) of k140; `KILN_FAST_FEW=step,radius` for
    /// tests, `0` = every tile gets every sample.
    fn kiln_few_limits() -> Option<[f32; 2]> {
        static LIMITS: std::sync::OnceLock<Option<[f32; 2]>> = std::sync::OnceLock::new();
        *LIMITS.get_or_init(|| {
            let v = std::env::var("KILN_FAST_FEW").unwrap_or_default();
            let mut n = v.split(',').filter_map(|x| x.trim().parse::<f32>().ok());
            let step = n.next().unwrap_or(0.03);
            (step > 0.0).then(|| [step, n.next().unwrap_or(4.0)])
        })
    }

    /// kiln patch k10: final-quality accumulation: pipeline, HDR sum, and per-sample frame / pass parameters.
    struct KilnAccum {
        pso: ComputePipeline,
        acc: Buffer,
        fps: Vec<Buffer>,
        params: Vec<Buffer>,
        w: u32,
        h: u32,
    }

    /// kiln patch k08: GPU bloom pipelines, the highlight chain (level 0 = full size, then halves) and the
    /// per-pass size parameters, for one render size and chain length.
    struct KilnBloom {
        pre: ComputePipeline,
        down: ComputePipeline,
        up: ComputePipeline,
        apply: ComputePipeline,
        levels: Vec<(Buffer, u32, u32)>,
        /// `down_params[i - 1]`: level i - 1 -> level i. `up_params[i]`: level i + 1 added into level i.
        down_params: Vec<Buffer>,
        up_params: Vec<Buffer>,
        pre_params: Buffer,
        apply_params: Buffer,
        w: u32,
        h: u32,
    }

    /// kiln patch k08: Blender's bloom chain length for a `w` x `h` image (`size` is a fraction of the smaller
    /// side), as `jolteon_cpu::postfx::apply_blender_glare_bloom`.
    fn kiln_bloom_chain(w: u32, h: u32, size: f32) -> usize {
        (w.min(h) as f32 * size).max(1.0).log2().floor() as usize
    }

    /// kiln patch k34: preview filter pipeline, its RGBA8 input, its parameters (size, weights) and its sigma.
    struct KilnFilm {
        pso: ComputePipeline,
        src: Buffer,
        params: Buffer,
        w: u32,
        h: u32,
        sigma: f32,
    }

    /// kiln patch k34: normalised 1D Gaussian weights of `sigma` px at offsets 1 and 2 px (the centre weight is
    /// `1 - 2 (w1 + w2)`); `[0, 0]` for `sigma` ~ 0 (identity).
    fn kiln_film_weights(sigma: f32) -> [f32; 2] {
        if sigma <= 1e-3 {
            return [0.0, 0.0];
        }
        let g = |d: f32| (-d * d / (2.0 * sigma * sigma)).exp();
        let sum = 1.0 + 2.0 * (g(1.0) + g(2.0));
        [g(1.0) / sum, g(2.0) / sum]
    }

    #[cfg(test)]
    mod k34_tests {
        #[test]
        fn film_weights_are_a_normalised_gaussian() {
            assert_eq!(super::kiln_film_weights(0.0), [0.0, 0.0]);
            let [w1, w2] = super::kiln_film_weights(0.6);
            let w0 = 1.0 - 2.0 * (w1 + w2);
            // scipy.ndimage.gaussian_filter(sigma=0.6, truncate=3) taps: 0.6638, 0.1655, 0.0026.
            assert!((w0 - 0.6638).abs() < 1e-3 && (w1 - 0.1655).abs() < 1e-3 && (w2 - 0.0026).abs() < 1e-3);
            assert!(w0 > w1 && w1 > w2 && w2 > 0.0);
        }
    }

    /// kiln patch k06: FXAA pipeline, its RGBA8 input (tonemap output) and its size parameters.
    struct KilnFxaa {
        pso: ComputePipeline,
        src: Buffer,
        params: Buffer,
        w: u32,
        h: u32,
    }

    fn pixel_count(width: u32, height: u32) -> Result<usize, String> {
        let count = width.checked_mul(height).filter(|&n| n > 0)
            .ok_or("GPU image dimensions must fit a nonempty 32-bit pixel grid")? as usize;
        if count > isize::MAX as usize / std::mem::size_of::<GpuPixelOut>() {
            return Err("GPU image buffers exceed the address space".into());
        }
        Ok(count)
    }

    fn scaled_extent(full: u32, scale: f32) -> u32 {
        if scale >= 1.0 { return full; }
        let rounded = (full as f32 * scale).round() as u32;
        (rounded.saturating_add(1) & !1).max(32).min(full)
    }

    impl GpuRealtimeSession {
        pub fn new(ctx: &GpuContext, render_w: u32, render_h: u32, _num_lights: usize) -> Result<Self, String> {
            Self::new_with_out(ctx, render_w, render_h, render_w, render_h, false)
        }

        fn new_with_out(ctx: &GpuContext, render_w: u32, render_h: u32, out_w: u32, out_h: u32, cpu_readback: bool) -> Result<Self, String> {
            let n = pixel_count(render_w, render_h)?;
            let n_out = pixel_count(out_w, out_h)?;
            // kiln-phase0 patch 09: realtime steps never read out_buf on the CPU; keep the 64 B/px G-buffer in VRAM
            // instead of host-cached RAM (it was written and re-read across PCIe by 3-4 passes every frame).
            // kiln patch k140: and a row per 16 x 16 pixel tile
            let n_tiles = render_w.div_ceil(16) as usize * render_h.div_ceil(16) as usize;
            let out_bytes = (n + n_tiles) * std::mem::size_of::<GpuPixelOut>();
            let out_buf = if cpu_readback { ctx.device.new_readback_buffer(out_bytes)? } else { ctx.device.new_device_buffer(out_bytes)? };
            // kiln patch k142: only the GPU uses these; system memory when the card is full
            let gpu_only = |bytes: usize| ctx.device.new_device_buffer(bytes).or_else(|_| ctx.device.new_buffer_empty(bytes));
            let history_buf = gpu_only(n * std::mem::size_of::<[f32; 4]>())?;
            let mv_buf = gpu_only(n * std::mem::size_of::<[f32; 2]>())?;
            let prev_nd_buf = ctx.device.new_buffer_empty(n * std::mem::size_of::<[f32; 4]>())?;
            let shadow_vis_a = gpu_only(n * 8)?; // half4
            let shadow_vis_b = gpu_only(n * 8)?; // half4
            let direct_unocc = gpu_only(n * 8)?; // half4
            let sd_np1 = ctx.device.new_buffer_from_slice(&[GpuNeuralParams {
                dims: [render_w, render_h, 1, 0],
                jit_flags: [0.0; 4],
            }])?;
            let sd_np2 = ctx.device.new_buffer_from_slice(&[GpuNeuralParams {
                dims: [render_w, render_h, 2, 1],
                jit_flags: [0.0; 4],
            }])?;
            let sd_mid = ctx.device.new_buffer_from_slice(&[GpuNeuralParams {
                dims: [render_w, render_h, 2, 1 | 8],
                jit_flags: [0.0; 4],
            }])?;
            let sr_ctrl0 = ctx.device.new_buffer_empty(n * 8)?;    // half4
            let sr_ctrl1 = ctx.device.new_buffer_empty(n * 8)?;    // half4
            let sr_ycc_m1 = ctx.device.new_buffer_empty(n * 8)?;   // half4
            let sr_ycc_sig = ctx.device.new_buffer_empty(n * 8)?;  // half4
            let sr_hist_a = ctx.device.new_buffer_empty(n_out * 8)?; // half4
            let sr_hist_b = ctx.device.new_buffer_empty(n_out * 8)?; // half4
            let fp_buf = ctx.device.new_buffer_empty(std::mem::size_of::<GpuFrameParams>())?;
            let np_buf = ctx.device.new_buffer_empty(std::mem::size_of::<GpuNeuralParams>())?;
            let pp_buf = ctx.device.new_buffer_empty(std::mem::size_of::<GpuPostParams>())?;
            let rgba8_buf = ctx.device.new_readback_buffer(n_out * 4)?;
            Ok(Self {
                out_buf,
                history_buf,
                mv_buf,
                prev_nd_buf,
                shadow_vis_a,
                shadow_vis_b,
                direct_unocc,
                sd_np1,
                sd_np2,
                sd_mid,
                sr_ctrl0,
                sr_ctrl1,
                sr_ycc_m1,
                sr_ycc_sig,
                sr_hist_a,
                sr_hist_b,
                fp_buf,
                np_buf,
                pp_buf,
                rgba8_buf,
                render_w,
                render_h,
                out_w,
                out_h,
                frame_idx: 0,
                ping_pong: false,
                prev_cam: None,
                scene_changed: false,
                last_gpu_ms: 0.0,
                last_readback_ms: 0.0,
                kiln_fxaa: None,
                kiln_preview_filter: 0.0,
                kiln_film: None,
                kiln_linear: None,
                kiln_transparent: None,
                kiln_bloom: None,
                kiln_samples: 1,
                kiln_accum: None,
                kiln_mb: None,
                kiln_few: None,
                kiln_travel: None,
                kiln_dof: None,
                kiln_ao: [0.0, 0.0],
                kiln_tex_lod: false,
                kiln_sh_l1: false,
                kiln_blend_overlap: false,
                kiln_particles: false,
                kiln_isotropic: false,
                kiln_centre_shadows: false,
                kiln_passes: false,
                kiln_passes_res: None,
                kiln_passes_out: None,
                kiln_ssr: false,
                kiln_refraction: false,
                kiln_ssr_buf: None,
                kiln_ssr_copy: None,
                kiln_ssr_valid: false,
                kiln_film_filter: 0.0,
                kiln_lineart: None,
                kiln_la: None,
            })
        }

        /// kiln patch k11: create (or resize) the post-process DOF resources for a `w` x `h` beauty.
        fn ensure_kiln_dof(&mut self, ctx: &GpuContext, w: u32, h: u32) -> Result<(), String> {
            if self.kiln_dof.as_ref().is_some_and(|d| d.w == w && d.h == h) {
                return Ok(());
            }
            let (coc, tile, gather) = match self.kiln_dof.take() {
                Some(d) => (d.coc, d.tile, d.gather),
                None => (
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_dof_coc")?,
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_dof_tile")?,
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_dof_gather")?,
                ),
            };
            let (tw, th) = (w.div_ceil(16), h.div_ceil(16));
            let prep = ctx.device.new_device_buffer(w as usize * h as usize * 16)?;
            let tiles = ctx.device.new_device_buffer(tw as usize * th as usize * 16)?;
            let coc_params = ctx.device.new_buffer_from_slice(&[w, h, 0u32, 0, 0, 0, 0, 0, 0, 0, 0, 0])?;
            let tile_params = ctx.device.new_buffer_from_slice(&[w, h, tw, th, 0, 0, 0, 0])?;
            self.kiln_dof = Some(KilnDof { coc, tile, gather, prep, tiles, coc_params, tile_params, w, h });
            Ok(())
        }

        /// kiln patch k10: samples per frame for the next steps. 1 = preview (one sample; temporal AA while the
        /// view is still); n > 1 = final quality: n jittered samples (pixel jitter, varying shadow / AO noise)
        /// averaged in HDR before depth of field, bloom and tonemap, in one submission.
        pub fn set_kiln_samples(&mut self, n: u32) {
            self.kiln_samples = n.clamp(1, 1024);
        }

        /// kiln patch k12: ray-traced AO reach in metres and floor (the ambient kept when fully occluded) for
        /// the next steps. `reach <= 0` restores upstream (1.8 m, 0.32); `floor >= 1` turns AO off and skips its
        /// rays (Blender 5.3 EEVEE's 0.1 m-thick horizon scan barely occludes, so Kiln matches it with AO off).
        ///
        /// ```no_run
        /// fn eevee_like(rt: &mut jolteon_gpu::GpuRealtimeSession) {
        ///     rt.set_kiln_ao(1.8, 1.0);
        /// }
        /// ```
        pub fn set_kiln_ao(&mut self, reach: f32, floor: f32) {
            self.kiln_ao = if reach > 0.0 { [reach, floor.clamp(0.0, 1.0)] } else { [0.0, 0.0] };
        }

        /// kiln patch k15: texture level of detail in the realtime step. Textures are sampled trilinearly from
        /// their mip chains at the pixel's ray-cone footprint (2x anisotropy, like Blender's default filtering),
        /// and alpha-tested cut-outs are tested on the filtered alpha, as EEVEE does. Off by default: mip 0.
        ///
        /// ```no_run
        /// fn eevee_like(rt: &mut jolteon_gpu::GpuRealtimeSession) {
        ///     rt.set_kiln_tex_lod(true);
        /// }
        /// ```
        pub fn set_kiln_tex_lod(&mut self, on: bool) {
            self.kiln_tex_lod = on;
        }

        /// kiln patch k16: evaluate the world's diffuse light with the L1 spherical-harmonic band only (Blender
        /// EEVEE's world irradiance) instead of L2, in the realtime step. Off by default.
        ///
        /// ```no_run
        /// fn eevee_like(rt: &mut jolteon_gpu::GpuRealtimeSession) {
        ///     rt.set_kiln_world_sh_l1(true);
        /// }
        /// ```
        pub fn set_kiln_world_sh_l1(&mut self, on: bool) {
            self.kiln_sh_l1 = on;
        }

        /// kiln patch k20: composite BLEND materials in Blender EEVEE's draw order (Transparency Overlap on, the
        /// Blender default): every BLEND fragment in front of the opaque hit, objects back to front by origin
        /// depth, triangles in index order, instead of sorted by depth with near-opaque layers treated as opaque.
        /// Needs alpha blending (k07) on. Off by default.
        ///
        /// ```no_run
        /// fn eevee_like(rt: &mut jolteon_gpu::GpuRealtimeSession) {
        ///     rt.set_kiln_blend_overlap(true);
        /// }
        /// ```
        pub fn set_kiln_blend_overlap(&mut self, on: bool) {
            self.kiln_blend_overlap = on;
        }

        /// kiln patch k90: the scene has particles, so BLEND surfaces are composited sorted by depth and up to 96
        /// layers deep instead of in EEVEE's draw order (k20). Off by default.
        ///
        /// ```no_run
        /// fn sparks(rt: &mut jolteon_gpu::GpuRealtimeSession) {
        ///     rt.set_kiln_particles(true);
        /// }
        /// ```
        pub fn set_kiln_particles(&mut self, on: bool) {
            self.kiln_particles = on;
        }

        /// kiln patch k38: shade specular lobes isotropically in the realtime step (anisotropy ignored), as
        /// Blender EEVEE does. Off by default.
        ///
        /// ```no_run
        /// fn eevee_like(rt: &mut jolteon_gpu::GpuRealtimeSession) {
        ///     rt.set_kiln_isotropic(true);
        /// }
        /// ```
        pub fn set_kiln_isotropic(&mut self, on: bool) {
            self.kiln_isotropic = on;
        }

        /// kiln patch k52: shadow rays to point, spot and area lights pass through surfaces whose plane contains
        /// the light's centre, as Blender EEVEE's shadow maps (rendered from that centre, where such a surface is
        /// edge-on) do: a light against or half inside a wall lights the room with its whole shape. Off by
        /// default (the physical shadow, as Cycles).
        ///
        /// ```no_run
        /// fn eevee_like(rt: &mut jolteon_gpu::GpuRealtimeSession) {
        ///     rt.set_kiln_centre_shadows(true);
        /// }
        /// ```
        pub fn set_kiln_centre_shadows(&mut self, on: bool) {
            self.kiln_centre_shadows = on;
        }

        /// kiln patch k53: also write Blender's Normal and Depth passes in each realtime step, read with
        /// [`Self::take_kiln_passes`]. Off by default.
        ///
        /// ```no_run
        /// fn passes(rt: &mut jolteon_gpu::GpuRealtimeSession) {
        ///     rt.set_kiln_passes(true);
        /// }
        /// ```
        pub fn set_kiln_passes(&mut self, on: bool) {
            self.kiln_passes = on;
        }

        /// kiln patch k53: the last realtime step's passes as `(width, height, pixels)` at the render resolution,
        /// rows top-down, each pixel `[n.x, n.y, n.z, z]`: the opaque first hit's world shading normal and camera-space
        /// Z, from the sample nearest the pixel centre (EEVEE's data passes); `[0, 0, 0, 1e10]` where nothing was
        /// hit. `None` when passes are off or on the MetalSR (upscaling / TAA) path.
        pub fn take_kiln_passes(&mut self) -> Option<(u32, u32, Vec<[f32; 4]>)> {
            self.kiln_passes_out.take()
        }

        /// kiln patch k39: Blender EEVEE's ray-traced reflections (Raytracing on, screen tracing, max roughness
        /// 0.5): glossy closures trace one GGX ray per sample and reuse the previous sample's lit frame where the
        /// hit is on screen, else the world probe in the ray direction. Off by default (EEVEE's default).
        ///
        /// ```no_run
        /// fn eevee_raytracing(rt: &mut jolteon_gpu::GpuRealtimeSession) {
        ///     rt.set_kiln_ssr(true);
        /// }
        /// ```
        pub fn set_kiln_ssr(&mut self, on: bool) {
            self.kiln_ssr = on;
        }

        /// kiln patch m17: trace the rays that glass refracts, without the traced reflections of `set_kiln_ssr` (which
        /// includes this). Only pixels that show glass pay for it. Off by default.
        pub fn set_kiln_refraction(&mut self, on: bool) {
            self.kiln_refraction = on;
        }

        /// kiln patch k43: Blender Line Art as a screen-space line pass in the fast step (`None` = off). Each
        /// sample marks the edges between neighbouring pixels (object or background change: contour /
        /// intersection; a jump off the surface's plane: contour; normals bent past the crease threshold: crease),
        /// then draws them `2 * radius * f / z` pixels wide over the HDR beauty, before final-quality
        /// accumulation, so the sample jitter antialiases them as Blender's Grease Pencil strokes.
        pub fn set_kiln_lineart(&mut self, la: Option<jolteon_ir::KilnLineArt>) {
            self.kiln_lineart = la;
        }

        /// kiln patch k23: film filter radius in pixels for final quality (`set_kiln_samples` > 1): the samples'
        /// sub-pixel offsets follow Blender EEVEE's Gaussian film filter of this radius (`render.filter_size`,
        /// 1.5 by default) instead of a box over the pixel. `0` = box (the default).
        ///
        /// ```no_run
        /// fn eevee_like(rt: &mut jolteon_gpu::GpuRealtimeSession) {
        ///     rt.set_kiln_film_filter(1.5);
        /// }
        /// ```
        pub fn set_kiln_film_filter(&mut self, radius_px: f32) {
            self.kiln_film_filter = radius_px.clamp(0.0, 4.0);
        }

        /// kiln patch k34: reconstruction filter for the one-sample preview (`set_kiln_samples(1)`): a normalised
        /// Gaussian of this sigma in pixels (5x5 taps) over the final RGBA8 frame, after tonemap and FXAA. EEVEE's
        /// film accumulation gathers neighbouring pixels with its film filter even at one sample, so an unfiltered
        /// one-sample frame is sharper and more aliased than EEVEE's. `0` = off (the default). Final quality
        /// (`set_kiln_samples` > 1) is filtered by its sample jitter instead (k23) and ignores this.
        ///
        /// ```no_run
        /// fn eevee_like_preview(rt: &mut jolteon_gpu::GpuRealtimeSession) {
        ///     rt.set_kiln_preview_filter(0.6);
        /// }
        /// ```
        pub fn set_kiln_preview_filter(&mut self, sigma_px: f32) {
            self.kiln_preview_filter = sigma_px.clamp(0.0, 1.0);
        }

        /// kiln patch k10: create (or resize) the accumulation resources for `n` samples of `w` x `h`.
        fn ensure_kiln_accum(&mut self, ctx: &GpuContext, w: u32, h: u32, n: u32) -> Result<(), String> {
            if self.kiln_accum.as_ref().is_some_and(|a| a.w == w && a.h == h && a.fps.len() == n as usize) {
                return Ok(());
            }
            let pso = match self.kiln_accum.take() {
                Some(a) => a.pso,
                None => ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_accum")?,
            };
            let acc = ctx.device.new_device_buffer(w as usize * h as usize * 16)?;
            let mut fps = Vec::with_capacity(n as usize);
            let mut params = Vec::with_capacity(n as usize);
            for _ in 0..n {
                fps.push(ctx.device.new_buffer_empty(std::mem::size_of::<GpuFrameParams>())?);
                params.push(ctx.device.new_buffer_empty(32)?);
            }
            self.kiln_accum = Some(KilnAccum { pso, acc, fps, params, w, h });
            Ok(())
        }

        /// kiln patch k140: create (or resize) what finds the tiles that need only a few samples.
        fn ensure_kiln_few(&mut self, ctx: &GpuContext, w: u32, h: u32) -> Result<(), String> {
            if self.kiln_few.as_ref().is_some_and(|f| f.w == w && f.h == h) {
                return Ok(());
            }
            let (measure, decide) = match self.kiln_few.take() {
                Some(f) => (f.measure, f.decide),
                None => (
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_tiles_measure")?,
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_tiles_decide")?,
                ),
            };
            let sd = |step: u32, bits: u32| {
                ctx.device.new_buffer_from_slice(&[GpuNeuralParams { dims: [w, h, step, bits], jit_flags: [0.0; 4] }])
            };
            let sd = [[sd(1, 2)?, sd(2, 3 | 8)?], [sd(1, 6)?, sd(2, 7 | 8)?], [sd(1, 2)?, sd(2, 3)?]];
            let (params, coc) = (ctx.device.new_buffer_empty(48)?, ctx.device.new_buffer_empty(48)?);
            let look = ctx.device.new_buffer_empty(std::mem::size_of::<GpuFrameParams>())?;
            self.kiln_few = Some(KilnFew { measure, decide, params, look, coc, sd, w, h });
            Ok(())
        }

        /// kiln patch k81: create (or resize) the motion-blur passes for `w` x `h`.
        fn ensure_kiln_mb(&mut self, ctx: &GpuContext, w: u32, h: u32) -> Result<(), String> {
            if self.kiln_mb.as_ref().is_some_and(|m| m.w == w && m.h == h) {
                return Ok(());
            }
            let (velocity, tile, accum, resolve) = match self.kiln_mb.take() {
                Some(m) => (m.velocity, m.tile, m.accum, m.resolve),
                None => (
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_mb_velocity")?,
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_mb_tile")?,
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_mb_accum")?,
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_mb_resolve")?,
                ),
            };
            let n_tiles = w.div_ceil(16) as usize * h.div_ceil(16) as usize;
            let vel = ctx.device.new_device_buffer((w as usize * h as usize + n_tiles) * 16)?; // k140: a row per tile
            let tiles = ctx.device.new_device_buffer(n_tiles * 16)?;
            let hdr = ctx.device.new_device_buffer(w as usize * h as usize * 16)?;
            self.kiln_mb = Some(KilnMb { velocity, tile, accum, resolve, vel, tiles, hdr, w, h });
            Ok(())
        }

        /// kiln patch k08: create (or resize) the GPU bloom chain for a `w` x `h` beauty and Glare `size`.
        fn ensure_kiln_bloom(&mut self, ctx: &GpuContext, w: u32, h: u32, size: f32) -> Result<(), String> {
            let chain = kiln_bloom_chain(w, h, size).max(1);
            if self.kiln_bloom.as_ref().is_some_and(|b| b.w == w && b.h == h && b.levels.len() == chain) {
                return Ok(());
            }
            let (pre, down, up, apply) = match self.kiln_bloom.take() {
                Some(b) => (b.pre, b.down, b.up, b.apply),
                None => (
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_bloom_prefilter")?,
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_bloom_down")?,
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_bloom_up")?,
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_bloom_apply")?,
                ),
            };
            let mut levels: Vec<(Buffer, u32, u32)> = Vec::with_capacity(chain);
            let (mut lw, mut lh) = (w, h);
            for i in 0..chain {
                if i > 0 {
                    lw = (lw / 2).max(1);
                    lh = (lh / 2).max(1);
                }
                levels.push((ctx.device.new_device_buffer(lw as usize * lh as usize * 16)?, lw, lh));
            }
            let mut down_params = Vec::with_capacity(chain);
            for i in 1..chain {
                let (s, d) = (&levels[i - 1], &levels[i]);
                down_params.push(ctx.device.new_buffer_from_slice(&[s.1, s.2, d.1, d.2, u32::from(i == 1), 0, 0, 0])?);
            }
            let mut up_params = Vec::with_capacity(chain);
            for i in 0..chain - 1 {
                let (b, s) = (&levels[i], &levels[i + 1]);
                up_params.push(ctx.device.new_buffer_from_slice(&[s.1, s.2, b.1, b.2])?);
            }
            let pre_params = ctx.device.new_buffer_from_slice(&[w, h, 0u32, 0, 0, 0, 0, 0])?;
            // The apply pass fuses the last up-add (level 1 onto level 0); without level 1 its size is 0.
            let (l1w, l1h) = levels.get(1).map_or((0, 0), |l| (l.1, l.2));
            let apply_params = ctx.device.new_buffer_from_slice(&[w, h, l1w, l1h, 0, 0, 0, 0, 0, 0, 0, 0])?;
            self.kiln_bloom =
                Some(KilnBloom { pre, down, up, apply, levels, down_params, up_params, pre_params, apply_params, w, h });
            Ok(())
        }

        /// kiln patch k06: create (or resize) the GPU FXAA pass for a `w` x `h` output.
        fn ensure_kiln_fxaa(&mut self, ctx: &GpuContext, w: u32, h: u32) -> Result<(), String> {
            if self.kiln_fxaa.as_ref().is_some_and(|f| f.w == w && f.h == h) {
                return Ok(());
            }
            let pso = match self.kiln_fxaa.take() {
                Some(f) => f.pso,
                None => ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_fxaa")?,
            };
            let src = ctx.device.new_device_buffer(w as usize * h as usize * 4)?;
            let params = ctx.device.new_buffer_from_slice(&[w, h, 0u32, 0u32])?;
            self.kiln_fxaa = Some(KilnFxaa { pso, src, params, w, h });
            Ok(())
        }

        /// kiln patch k34: create (or resize / re-weight) the preview filter pass for a `w` x `h` output.
        fn ensure_kiln_film(&mut self, ctx: &GpuContext, w: u32, h: u32) -> Result<(), String> {
            let sigma = self.kiln_preview_filter;
            if self.kiln_film.as_ref().is_some_and(|f| f.w == w && f.h == h && f.sigma == sigma) {
                return Ok(());
            }
            let (pso, src) = match self.kiln_film.take() {
                Some(f) if f.w == w && f.h == h => (f.pso, f.src),
                Some(f) => (f.pso, ctx.device.new_device_buffer(w as usize * h as usize * 4)?),
                None => (
                    ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_film")?,
                    ctx.device.new_device_buffer(w as usize * h as usize * 4)?,
                ),
            };
            let [w1, w2] = kiln_film_weights(sigma);
            let params = ctx.device.new_buffer_from_slice(&[w, h, w1.to_bits(), w2.to_bits()])?;
            self.kiln_film = Some(KilnFilm { pso, src, params, w, h, sigma });
            Ok(())
        }

        /// kiln patch k05: `(gpu_ms, readback_ms)` of the last realtime step (passes submit-to-idle, RGBA8 copy).
        pub fn last_timings(&self) -> (f64, f64) {
            (self.last_gpu_ms, self.last_readback_ms)
        }

        /// kiln patch k02: the scene changed (not just the camera); the next step renders without history.
        pub fn mark_scene_changed(&mut self) {
            self.scene_changed = true;
        }

        /// kiln patch k02: forget all history (e.g. at a cut to another shot).
        pub fn reset_history(&mut self) {
            self.prev_cam = None;
            self.frame_idx = 0;
            self.scene_changed = true;
            self.kiln_ssr_valid = false;
        }

        fn ensure_size(&mut self, ctx: &GpuContext, rw: u32, rh: u32, ow: u32, oh: u32) -> Result<(), String> {
            if self.render_w == rw && self.render_h == rh && self.out_w == ow && self.out_h == oh {
                return Ok(());
            }
            *self = Self::new_with_out(ctx, rw, rh, ow, oh, false)?;
            Ok(())
        }
    }

    impl GpuContext {
        /// kiln patch s02: the colour table of the frames to come (`Scene::kiln_lut`) with their AgX look.
        pub fn set_kiln_lut(&mut self, lut: Option<&std::sync::Arc<jolteon_ir::KilnLut>>, look: Option<u8>) -> Result<(), String> {
            let Some(l) = lut else {
                self.kiln_lut = None;
                return Ok(());
            };
            if !self.kiln_lut.as_ref().is_some_and(|k| std::sync::Arc::ptr_eq(&k.0, l) && k.1 == look) {
                let t = crate::kiln_agx::tonemap_table_lut(&postfx::FILMIC_LUT, look, l)?;
                self.kiln_lut = Some((l.clone(), look, self.device.new_buffer_from_slice(&t)?));
            }
            Ok(())
        }

        /// kiln patch k47: the tonemap table for `cfg` (the base one, or the AgX look's).
        fn tonemap_lut(&self, cfg: &RenderConfig) -> Result<&Buffer, String> {
            if let Some(k) = &self.kiln_lut {
                return Ok(&k.2);
            }
            let Some(i) = cfg.kiln_look.filter(|_| cfg.tonemap == ToneMapper::Agx).map(usize::from) else {
                return Ok(&self.filmic_lut);
            };
            let Some(cell) = self.kiln_look_luts.get(i) else {
                return Ok(&self.filmic_lut);
            };
            if cell.get().is_none() {
                let t = crate::kiln_agx::tonemap_table_look(&postfx::FILMIC_LUT, Some(i as u8))?;
                let _ = cell.set(self.device.new_buffer_from_slice(&t)?);
            }
            Ok(cell.get().unwrap_or(&self.filmic_lut))
        }
    }

    fn tonemap_to_u32(t: ToneMapper) -> f32 {
        match t {
            ToneMapper::Agx => 0.0,
            ToneMapper::AgxPunchy => 1.0,
            ToneMapper::AgxHighContrast => 2.0,
            ToneMapper::PbrNeutral => 3.0,
            ToneMapper::AcesFitted => 4.0,
            ToneMapper::Standard => 5.0,
            ToneMapper::Filmic => 6.0,
        }
    }

    fn unpack_gpu_pixels(raw: &[GpuPixelOut], buf: &mut RenderBuffers, width: u32, height: u32, num_lights: usize) {
        let w = width as usize;
        let h = height as usize;
        let n = w * h;
        if buf.width != width || buf.height != height || buf.beauty.len() != n {
            *buf = RenderBuffers::new(width, height, num_lights);
        }

        let beauty_ptr = buf.beauty.as_mut_ptr() as usize;
        let alpha_ptr = buf.alpha.as_mut_ptr() as usize;
        let albedo_ptr = buf.albedo.as_mut_ptr() as usize;
        let rough_ptr = buf.roughness.as_mut_ptr() as usize;
        let normal_ptr = buf.normal.as_mut_ptr() as usize;
        let depth_ptr = buf.depth.as_mut_ptr() as usize;
        let var_ptr = buf.variance.as_mut_ptr() as usize;
        let oid_ptr = buf.obj_id.as_mut_ptr() as usize;
        let bypass_ptr = buf.bypass_denoise.as_mut_ptr() as usize;

        let mut row_stats: Vec<(u64, u64, usize)> = vec![(0, 0, 0); h];
        let stats_ptr = row_stats.as_mut_ptr() as usize;
        let mut vars: Vec<f32> = vec![0.0; (n + 3) / 4];
        let vars_ptr = vars.as_mut_ptr() as usize;

        parallel_for_chunks(h, |y| {
            let row_off = y * w;
            let mut sh_hits = 0u64;
            let mut sh_tests = 0u64;
            let mut conv_cnt = 0usize;

            // SAFETY: Each row `y` accesses disjoint pixel ranges `[y*w .. (y+1)*w)`, `row_stats[y]`,
            // and disjoint `vars[i / 4]` indices (`i & 3 == 0` maps uniquely across all rows).
            unsafe {
                let beauty = std::slice::from_raw_parts_mut((beauty_ptr as *mut Vec3).add(row_off), w);
                let alpha = std::slice::from_raw_parts_mut((alpha_ptr as *mut f32).add(row_off), w);
                let albedo = std::slice::from_raw_parts_mut((albedo_ptr as *mut Vec3).add(row_off), w);
                let rough = std::slice::from_raw_parts_mut((rough_ptr as *mut f32).add(row_off), w);
                let normal = std::slice::from_raw_parts_mut((normal_ptr as *mut Vec3).add(row_off), w);
                let depth = std::slice::from_raw_parts_mut((depth_ptr as *mut f32).add(row_off), w);
                let variance = std::slice::from_raw_parts_mut((var_ptr as *mut f32).add(row_off), w);
                let obj_id = std::slice::from_raw_parts_mut((oid_ptr as *mut u32).add(row_off), w);
                let bypass = std::slice::from_raw_parts_mut((bypass_ptr as *mut bool).add(row_off), w);

                for x in 0..w {
                    let i = row_off + x;
                    let p = &raw[i];
                    beauty[x] = Vec3::new(p.beauty_alpha[0], p.beauty_alpha[1], p.beauty_alpha[2]);
                    alpha[x] = p.beauty_alpha[3];
                    albedo[x] = Vec3::new(p.albedo_rough[0], p.albedo_rough[1], p.albedo_rough[2]);
                    rough[x] = p.albedo_rough[3];
                    normal[x] = Vec3::new(p.normal_depth[0], p.normal_depth[1], p.normal_depth[2]);
                    let d = if p.normal_depth[3] >= 1e20 { f32::INFINITY } else { p.normal_depth[3] };
                    depth[x] = d;
                    variance[x] = p.meta[0];
                    obj_id[x] = p.meta[1].to_bits();
                    bypass[x] = p.meta[2].to_bits() != 0;

                    if d.is_finite() {
                        sh_tests += 1;
                        if p.meta[3] > 0.25 {
                            sh_hits += 1;
                        }
                    }
                    if i & 3 == 0 {
                        let sd = p.meta[0].max(0.0).sqrt();
                        *(vars_ptr as *mut f32).add(i >> 2) = sd;
                        if sd < 0.03 {
                            conv_cnt += 1;
                        }
                    }
                }
                *(stats_ptr as *mut (u64, u64, usize)).add(y) = (sh_hits, sh_tests, conv_cnt);
            }
        });

        let mut sh_hits = 0u64;
        let mut sh_tests = 0u64;
        let mut conv_cnt = 0usize;
        for (h_cnt, t_cnt, c_cnt) in row_stats {
            sh_hits += h_cnt;
            sh_tests += t_cnt;
            conv_cnt += c_cnt;
        }
        buf.shadow_hits = sh_hits;
        buf.shadow_tests = sh_tests;
        if !vars.is_empty() {
            let p95_idx = ((vars.len() - 1) as f32 * 0.95) as usize;
            let (_, &mut p95, _) = vars.select_nth_unstable_by(p95_idx, |a, b| a.total_cmp(b));
            buf.noise_p95 = p95;
            buf.converged_pct = 100.0 * conv_cnt as f32 / vars.len() as f32;
        }
    }

    fn cameras_match(a: &Camera, b: &Camera) -> bool {
        (a.pos - b.pos).len_sq() < 1e-8
            && (a.target - b.target).len_sq() < 1e-8
            && (a.fov_y_deg - b.fov_y_deg).abs() < 1e-4
    }

    /// Render a path-traced, fast, or realtime frame on the selected native GPU.
    pub fn render_scene_gpu(
        ctx: &GpuContext,
        scene: &Scene,
        cfg: &RenderConfig,
    ) -> Result<RenderOutput, String> {
        let pixel_count = pixel_count(cfg.width, cfg.height)?;
        let prof = std::env::var_os("JOLTEON_PROFILE").is_some();
        let t0 = Instant::now();
        let baked_env = BakedEnv::build(&scene.env);
        let t_env = t0.elapsed().as_secs_f64() * 1000.0;
        let t_up0 = Instant::now();
        let gpu_scene = GpuUploadedScene::upload_scene(
            ctx,
            scene,
            &baked_env,
            cfg.include_collision_hulls,
            cfg.lod_level,
        )?;
        let t_upload = t_up0.elapsed().as_secs_f64() * 1000.0;
        render_scene_gpu_inner(ctx, &gpu_scene, scene, cfg, pixel_count, prof, t0, t_env, t_upload, None, None)
    }

    /// kiln patch k03: render an already uploaded (e.g. resident) scene through the one-shot path: path tracing,
    /// or realtime with CPU post-processing and the audit. Nothing is re-uploaded.
    pub fn render_scene_gpu_uploaded(
        ctx: &GpuContext,
        gpu_scene: &GpuUploadedScene,
        scene: &Scene,
        cfg: &RenderConfig,
    ) -> Result<RenderOutput, String> {
        let pixel_count = pixel_count(cfg.width, cfg.height)?;
        let prof = std::env::var_os("JOLTEON_PROFILE").is_some();
        render_scene_gpu_inner(ctx, gpu_scene, scene, cfg, pixel_count, prof, Instant::now(), 0.0, 0.0, None, None)
    }

    /// kiln patch k54: [`render_scene_gpu_uploaded`] with the scene's Glare Bloom (`scene.glare`) applied by `glare`
    /// to the scene-linear beauty (`width` x `height`, rows top-down) instead of jolteon's CPU port (e.g. kiln-comp on
    /// the GPU). `glare` returning `Err` falls back to the CPU port.
    pub fn render_scene_gpu_uploaded_glare(
        ctx: &GpuContext,
        gpu_scene: &GpuUploadedScene,
        scene: &Scene,
        cfg: &RenderConfig,
        glare: &mut dyn FnMut(&mut [Vec3], u32, u32, &jolteon_ir::GlareBloom) -> Result<(), String>,
    ) -> Result<RenderOutput, String> {
        let pixel_count = pixel_count(cfg.width, cfg.height)?;
        let prof = std::env::var_os("JOLTEON_PROFILE").is_some();
        render_scene_gpu_inner(ctx, gpu_scene, scene, cfg, pixel_count, prof, Instant::now(), 0.0, 0.0, Some(glare), None)
    }

    /// The caller's Glare Bloom ([`render_scene_gpu_uploaded_glare`]).
    pub type GlareHook<'a> = &'a mut dyn FnMut(&mut [Vec3], u32, u32, &jolteon_ir::GlareBloom) -> Result<(), String>;

    /// kiln patch k80: a scene that can be posed at the times of one frame's shutter interval.
    pub trait KilnMotion {
        /// Number of poses, in time order, spread evenly over the shutter.
        fn poses(&self) -> u32;
        /// Put the resident scene (and its camera, lights, ...) at pose `i` and finish the GPU updates. `-1` is the
        /// pose one step before the first.
        fn pose(&mut self, ctx: &GpuContext, i: i32) -> Result<(), String>;
        /// Keep the present pose as the previous one of the next [`KilnMotion::pose`]
        /// ([`ResidentScene::remember_pose`]).
        fn remember(&mut self, ctx: &GpuContext) -> Result<(), String>;
        /// The scene as last posed.
        fn view(&self) -> (&GpuUploadedScene, &Scene);
        /// kiln patch k140: the longest way (px) anything goes on screen while the shutter is open, when nothing but the
        /// camera moves. `None`: something else does or changes, so every part of the picture gets every pose.
        fn travel(&self) -> Option<f32> {
            None
        }
        /// kiln patch k179: the last sample of the picture is traced. A scene that is not needed any more can give back its
        /// memory here ([`ResidentScene::let_go`]), before the denoiser takes its own.
        fn traced(&mut self, _ctx: &GpuContext) -> Result<(), String> {
            Ok(())
        }
    }

    /// kiln patch k80: how `poses` poses share `spp` samples of a pixel: the poses really used and the interleave
    /// (1 = every pose traces every pixel, `R` = one pixel of every `R`-pixel tile). With at least as many poses as
    /// samples the count becomes `spp x R` with `R` a power of two (at most 256), else it stays.
    ///
    /// ```
    /// use jolteon_gpu::kiln_motion_split;
    /// assert_eq!(kiln_motion_split(16, 64), (64, 4));
    /// assert_eq!(kiln_motion_split(48, 64), (96, 2));
    /// assert_eq!(kiln_motion_split(128, 32), (32, 1));
    /// assert_eq!(kiln_motion_split(1, 32), (32, 32));
    /// ```
    pub fn kiln_motion_split(spp: u32, poses: u32) -> (u32, u32) {
        let (spp, poses) = (spp.max(1), poses.max(1));
        if poses <= spp {
            return (poses, 1);
        }
        let r = poses.div_ceil(spp).next_power_of_two().min(256);
        (spp * r, r)
    }

    /// kiln patch k80: path-trace one motion-blurred frame: every pose of the shutter traces its share of the frame's
    /// samples into one set of buffers, then the frame is denoised, glared and tone-mapped once. Costs a frame of
    /// `cfg.spp` samples plus the pose updates. `motion.poses()` must come from [`kiln_motion_split`]. Returns the
    /// output and `(pose updates, tracing)` in ms. The scene is left at the last pose.
    pub fn render_scene_gpu_motion(
        ctx: &GpuContext,
        motion: &mut dyn KilnMotion,
        cfg: &RenderConfig,
        glare: Option<GlareHook<'_>>,
    ) -> Result<(RenderOutput, (f64, f64)), String> {
        if cfg.engine != RenderEngineKind::Path {
            return Err("render_scene_gpu_motion path-traces".into());
        }
        ctx.want_oidn(cfg)?;
        let n = pixel_count(cfg.width, cfg.height)?;
        let (w, h) = (cfg.width as usize, cfg.height as usize);
        let t0 = Instant::now();
        let bufs = match ctx.lean(cfg) {
            true => PtBuffers::lean(ctx, n)?,
            false => match ctx.take_pt_buffers(n, false) {
                Some(b) => b,
                None => PtBuffers::new(ctx, n, false)?,
            },
        };
        let spp = cfg.spp.max(1);
        let (poses, r) = kiln_motion_split(spp, motion.poses());
        if poses != motion.poses() {
            return Err(format!("{} poses do not split {spp} samples (use {poses})", motion.poses()));
        }
        let lr = r.trailing_zeros();
        let (tx, ty) = (1usize << lr.div_ceil(2), 1usize << (lr / 2));
        let (first, first_scene) = motion.view();
        let pso = ctx.path_tracer(first, first_scene)?;
        let fp_buf = ctx.device.new_buffer_empty(std::mem::size_of::<GpuFrameParams>())?;
        let mut fp_buf = fp_buf;
        // kiln patch k135: few poses, each smeared over its slice of the shutter
        let mut smear = None;
        if kiln_smear::smear_asked().is_some_and(|n| n > 1) && r == 1 && poses > 1 {
            if ctx.smear.get().is_none() {
                let _ = ctx.smear.set(kiln_smear::Kernels::new(ctx)?);
            }
            let k = ctx.smear.get().expect("just set");
            smear = Some(kiln_smear::Smear::new(ctx, k, cfg.width, cfg.height, poses)?);
        }
        // every pose reads and writes all pixels: in card memory (if there is room), the processor gets
        // them once at the end; not for a few rectangles (k143), the rest of the picture has to stay
        #[cfg(not(target_os = "macos"))]
        let near = ctx.device.new_device_buffer(n * std::mem::size_of::<GpuPixelOut>()).ok().filter(|_| poses > 1 && !ctx.tiles_on());
        #[cfg(target_os = "macos")]
        let near: Option<Buffer> = None;
        let mut t_smear = 0.0f64;
        let (mut t_pose, mut t_trace) = (0.0f64, 0.0f64);
        let (card0, mut c_pose) = (ctx.queue.card_ms(), 0.0f64);
        for p in 0..poses {
            let t = Instant::now();
            if smear.is_some() {
                if p == 0 {
                    motion.pose(ctx, -1)?;
                }
                let t = Instant::now();
                motion.remember(ctx)?;
                ctx.stage("remember", t.elapsed().as_secs_f64() * 1000.0);
            }
            let prev_cam = motion.view().1.camera;
            let c = ctx.queue.card_ms();
            motion.pose(ctx, p as i32)?;
            c_pose += ctx.queue.card_ms() - c;
            t_pose += t.elapsed().as_secs_f64() * 1000.0;
            let t = Instant::now();
            let (gpu_scene, scene) = motion.view();
            let mut fp = pt_frame_params(gpu_scene, scene, cfg);
            fp.path_clamp[3] = 0.0; // samples come in time order: no early stop
            let (s0, s1) = if r > 1 { (p / r, p / r + 1) } else { (p * spp / poses, (p + 1) * spp / poses) };
            fp.kiln_mb = [s0, s1, r | ((p % r) << 16), 1 | (u32::from(s1 == spp) << 1)];
            let pix = near.as_ref().unwrap_or(&bufs.out_buf);
            let out = bufs.outs(pix);
            ctx.tile_step(Some((tx, ty)));
            let traced = ctx.trace_bands(pso, scene, (gpu_scene, &mut fp_buf, fp), &out, w.div_ceil(tx), h.div_ceil(ty));
            ctx.tile_step(None);
            traced?;
            let args = pt_args(gpu_scene, &fp_buf, &out);
            t_trace += t.elapsed().as_secs_f64() * 1000.0;
            if let Some(s) = smear.as_mut() {
                let t = Instant::now();
                let prev = gpu_scene.kiln_prev.as_ref().ok_or("smear: no pose to compare with")?;
                let fp = pt_frame_params(gpu_scene, scene, cfg);
                s.add(ctx, args.first_chunk().expect("23 arguments"), prev, (fp, &prev_cam), pix, p, (s0, s1))?;
                t_smear += t.elapsed().as_secs_f64() * 1000.0;
            }
        }
        if let Some(s) = smear {
            let t = Instant::now();
            s.finish(ctx, near.as_ref().unwrap_or(&bufs.out_buf))?;
            t_smear += t.elapsed().as_secs_f64() * 1000.0;
            ctx.stage("smear", t_smear);
        }
        #[cfg(not(target_os = "macos"))]
        if let Some(b) = &near {
            let t = Instant::now();
            ctx.queue.copy_buffer_sync(b, &bufs.out_buf, n * std::mem::size_of::<GpuPixelOut>())?;
            t_trace += t.elapsed().as_secs_f64() * 1000.0;
        }
        drop(near);
        // `KILN_PT_DUMP=<prefix>`: every blurred frame's pixels (GpuPixelOut) before the denoiser, for experiments
        if let Some(p) = std::env::var_os("KILN_PT_DUMP") {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let i = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = format!("{}_{i:04}.px", p.to_string_lossy());
            std::fs::write(&path, bufs.out_buf.as_slice::<u8>(n * std::mem::size_of::<GpuPixelOut>())).map_err(|e| format!("write {path}: {e}"))?;
        }
        let prof = std::env::var_os("JOLTEON_PROFILE").is_some();
        if prof {
            let c_all = ctx.queue.card_ms() - card0;
            eprintln!("PROFILE[gpu_motion]: poses={poses} interleave={r} pose={t_pose:.1}ms trace={t_trace:.1}ms smear={t_smear:.1}ms (card: poses={c_pose:.1} all={c_all:.1})");
        }
        ctx.stage("trace", t_trace);
        motion.traced(ctx)?;
        let (gpu_scene, scene) = motion.view();
        let out = render_scene_gpu_inner(ctx, gpu_scene, scene, cfg, n, prof, t0, 0.0, 0.0, glare, Some(bufs))?;
        Ok((out, (t_pose, t_trace)))
    }

    /// Frame parameters of the path tracer (kiln patch k80: shared by still and motion-blurred frames).
    fn pt_frame_params(gpu_scene: &GpuUploadedScene, scene: &Scene, cfg: &RenderConfig) -> GpuFrameParams {
        let mut fp = build_frame_params(
            &scene.camera,
            cfg,
            gpu_scene.num_decals,
            gpu_scene.num_lights,
            gpu_scene.has_transmissive,
            gpu_scene.has_alpha_mask,
            gpu_scene.has_area_lights,
            0,
            (0.0, 0.0),
            None,
            0.0,
            true,
        );
        if let Some(s) = scene.cycles_sampling {
            // kiln patch k50: total + Cycles' per-type limits.
            fp.dims_spp_bounces[3] = s.packed_bounces();
            fp.path_clamp = [s.direct_clamp, s.indirect_clamp, 1.0, fp.path_clamp[3]];
            // kiln patch k56: Cycles' shadow rays stop at glass (only Transparent BSDF / alpha pass light); light
            // through glass comes from BSDF paths that hit the light, which this tracer already weights fully
            // after a smooth refraction. Without this, light reached a surface under glass twice (filtered
            // shadow ray + caustic path) and the glass cast no shadow.
            fp.opts[0] &= !frame::TRANSMISSIVE;
        }
        if scene.materials.iter().any(|m| m.textures.kiln_sss[3] < 0.0) {
            fp.opts[0] |= frame::WATER; // kiln patch k110
        }
        if crate::upload::kiln_clear_glass(scene) {
            fp.opts[0] |= frame::CLEAR_GLASS;
        }
        // kiln patch k95: `KILN_PT_ADAPT` = the adaptive stop's relative error (0 = every pixel takes every sample).
        if let Some(v) = std::env::var("KILN_PT_ADAPT").ok().and_then(|v| v.parse::<f32>().ok()) {
            fp.path_clamp[3] = v;
        }
        // kiln patches k97, k98: off until the slow test round has shown the same picture with less noise.
        let on = |name: &str, want: &str| std::env::var(name).is_ok_and(|v| v == want);
        if on("KILN_PT_QMC", "1") {
            fp.opts[0] |= frame::QMC;
        }
        if on("KILN_PT_AUX", "avg") {
            fp.opts[0] |= frame::AUX_MEAN;
        }
        fp
    }

    /// kiln patch k96: the error of a render that asked for OIDN and cannot have it.
    fn no_oidn(why: &str) -> String {
        let free = if crate::oidn::is_out_of_memory(why) { crate::kiln_card_free() } else { String::new() };
        format!("the denoiser failed: {why}{free}. Free GPU memory, render smaller, or ask for Kiln's own denoiser (denoise=kiln)")
    }

    /// `kernel_pathtrace` arguments; `out` = pixel output, RR diffuse, specular, diffuse / specular albedo, world
    /// position, emission.
    fn pt_args<'a>(gpu_scene: &'a GpuUploadedScene, fp_buf: &'a Buffer, out: &[&'a Buffer; 7]) -> [Arg<'a>; 23] {
        [
            Arg::Accel(&gpu_scene.accel),
            Arg::Buffer(&gpu_scene.verts),
            Arg::Buffer(&gpu_scene.tri_indices),
            Arg::Buffer(&gpu_scene.tri_mats),
            Arg::Buffer(&gpu_scene.instances),
            Arg::Buffer(&gpu_scene.materials),
            Arg::Buffer(&gpu_scene.tex_descs),
            Arg::Buffer(&gpu_scene.tex_pixels),
            Arg::Buffer(&gpu_scene.lights),
            Arg::Buffer(&gpu_scene.env_header),
            Arg::Buffer(&gpu_scene.env_pixels),
            Arg::Buffer(&gpu_scene.env_row_cdf),
            Arg::Buffer(&gpu_scene.env_cond_cdf),
            Arg::Buffer(fp_buf),
            Arg::Buffer(out[0]),
            Arg::Buffer(out[1]),
            Arg::Buffer(out[2]),
            Arg::Buffer(out[3]),
            Arg::Buffer(out[4]),
            Arg::Buffer(out[5]),
            Arg::Buffer(out[6]),
            Arg::Buffer(&gpu_scene.shader_ops),
            Arg::Buffer(&gpu_scene.decals),
        ]
    }

    #[allow(clippy::too_many_arguments)]
    fn render_scene_gpu_inner(
        ctx: &GpuContext,
        gpu_scene: &GpuUploadedScene,
        scene: &Scene,
        cfg: &RenderConfig,
        pixel_count: usize,
        prof: bool,
        t0: Instant,
        t_env: f64,
        t_upload: f64,
        glare_hook: Option<GlareHook<'_>>,
        pretraced: Option<PtBuffers>,
    ) -> Result<RenderOutput, String> {
        let pretraced_in = pretraced.is_some(); // kiln patch k95
        let t_kern0 = Instant::now();
        // kiln patch k40: split of the path-tracing fixed cost for JOLTEON_PROFILE (buffer setup, CPU unpack).
        let mut t_alloc = 0.0f64;
        let mut t_gpu = 0.0f64;
        let mut t_card = 0.0f64; // kiln patch k165: `t_gpu` is the processor waiting, this the card working
        let mut t_unpack = 0.0f64;

        let mut gpu_rr_applied = false;
        let mut gpu_sr_applied = false;
        let mut buffers = match cfg.engine {
            RenderEngineKind::Path => {
                ctx.want_oidn(cfg)?;
                let n = pixel_count;
                let w = cfg.width as usize;
                let h = cfg.height as usize;
                let dump_aov_dir = std::env::var("JOLTEON_DUMP_AOV")
                    .ok()
                    .filter(|s| !s.is_empty())
                    .map(std::path::PathBuf::from);
                // kiln patch k57: last call's buffers when the resolution matches (not with JOLTEON_DUMP_AOV).
                // kiln patch k80: a motion-blurred frame arrives already traced into them.
                let traced = pretraced.is_some();
                let bufs = match pretraced {
                    Some(b) => b,
                    None if ctx.lean(cfg) => PtBuffers::lean(ctx, n)?,
                    None => match if dump_aov_dir.is_none() { ctx.take_pt_buffers(n, false) } else { None } {
                        Some(b) => b,
                        None => PtBuffers::new(ctx, n, dump_aov_dir.is_some())?,
                    },
                };
                let PtBuffers {
                    n: _,
                    lean,
                    out_buf,
                    rr_diff_a,
                    rr_diff_b,
                    rr_spec_a,
                    rr_spec_b,
                    rr_diff_alb,
                    rr_spec_alb,
                    rr_wpos,
                    rr_emit,
                    mut sharc_buf,
                    one,
                } = bufs;
                sharc_buf.as_mut_slice::<u64>(SHARC_SLOTS).fill(0);

                let fp = pt_frame_params(gpu_scene, scene, cfg);
                let fp_buf = ctx.device.new_buffer_from_slice(&[fp])?;
                t_alloc = t_kern0.elapsed().as_secs_f64() * 1000.0;
                t_card = ctx.queue.card_ms();
                let mut pt_out = [
                    &out_buf, &rr_diff_a, &rr_spec_a, &rr_diff_alb, &rr_spec_alb, &rr_wpos, &rr_emit,
                ];
                if let Some(o) = &one {
                    pt_out[1..].fill(o);
                }
                let pt_args = pt_args(gpu_scene, &fp_buf, &pt_out);

                let dump_raw_aovs = |dir: &std::path::Path| -> Result<(), String> {
                    std::fs::create_dir_all(dir)
                        .map_err(|e| format!("create dump dir '{}': {e}", dir.display()))?;
                    let write_buf = |name: &str, buf: &Buffer, bytes: usize| -> Result<(), String> {
                        std::fs::write(dir.join(name), buf.as_slice::<u8>(bytes))
                            .map_err(|e| format!("write {name}: {e}"))
                    };
                    write_buf("pixel_out.f32", &out_buf, n * std::mem::size_of::<GpuPixelOut>())?;
                    write_buf("rr_diff.f16", &rr_diff_a, n * 8)?;
                    write_buf("rr_spec.f16", &rr_spec_a, n * 8)?;
                    write_buf("rr_diff_alb.f16", &rr_diff_alb, n * 8)?;
                    write_buf("rr_spec_alb.f16", &rr_spec_alb, n * 8)?;
                    write_buf("rr_wpos.f32", &rr_wpos, n * 16)?;
                    write_buf("rr_emit.f16", &rr_emit, n * 8)?;
                    let meta = format!(
                        "{{\"width\":{},\"height\":{},\"spp\":{},\"seed\":{},\"exposure_ev\":{},\"max_bounces\":{},\"denoise\":\"{:?}\"}}\n",
                        cfg.width, cfg.height, cfg.spp, cfg.seed, cfg.exposure_ev, cfg.max_bounces, cfg.denoise
                    );
                    std::fs::write(dir.join("meta.json"), meta)
                        .map_err(|e| format!("write meta.json: {e}"))?;
                    Ok(())
                };

                let pso_pt = ctx.path_tracer(gpu_scene, scene)?;
                // Limit work per command buffer for high-sample stills or `JOLTEON_GPU_LOAD` (0.1..1.0)
                // duty-cycle throttling so the host GPU stays responsive and never trips macOS's 2s Metal watchdog.
                let gpu_load = std::env::var("JOLTEON_GPU_LOAD")
                    .ok()
                    .and_then(|v| v.trim().parse::<f32>().ok())
                    .map(|v| v.clamp(0.1, 1.0))
                    .unwrap_or(1.0);
                let total_spp = cfg.spp.max(1);
                let max_chunk_spp: u32 = if gpu_load < 0.99 { 64 } else { 128 };
                // kiln patch k85: the built-in denoiser needs its own inputs (lobes, albedos, emission) over all samples.
                // They are gathered slice by slice into running means as for motion blur (k80). Before, a frame of more
                // than 128 samples kept only its colour and went to jolteon's CPU filter, which splits a pixel by what
                // its first sample hit: dark dots along outlines.
                let own_denoiser = cfg.denoise != DenoiseMode::Off && !(cfg.oidn && ctx.oidn().is_some());
                let sliced = total_spp > max_chunk_spp && !traced && own_denoiser;
                let multi_pass = total_spp > max_chunk_spp && !traced && !sliced;
                // kiln patch k40: a pass is one full-frame dispatch, as a single <= 128 spp render always was.
                // Row tiles of 1.2 M sample-pixels made 256 spp ~5x the 128 spp cost (~230 synchronous 9-row
                // dispatches at 1024 px). Metal keeps a watchdog-safe path: the first tile has that size and
                // later tiles are sized to PT_TILE_BUDGET_S from the measured rate. `JOLTEON_GPU_LOAD`
                // throttling keeps its tiles of at most 64 rows.
                let mut worst_s_per_row = 0.0f64; // 128-spp equivalent, Metal only
                let mut next_rows = 0usize; // 0 = probe tile
                let mut trace_pass = |pass_fp: &GpuFrameParams, chunk: u32| -> Result<(), String> {
                    let probe_rows = (1_200_000 / w.max(1) / chunk as usize).clamp(1, h);
                    let mut y = 0usize;
                    while y < h {
                        let rows = if ctx.tiles_on() {
                            h
                        } else if gpu_load < 0.99 {
                            probe_rows.min(64)
                        } else if PT_TILE_BUDGET_S.is_none() || pso_pt.is_none() {
                            h
                        } else if next_rows == 0 {
                            probe_rows
                        } else {
                            next_rows
                        };
                        let rows = rows.min(h - y);
                        let t_tile = Instant::now();
                        let mut tile = *pass_fp;
                        tile.flags_seed[3] = y as u32;
                        let uniforms = ctx.device.new_buffer_from_slice(&[tile])?;
                        let mut args = pt_args;
                        args[13] = Arg::Buffer(&uniforms);
                        ctx.trace(pso_pt, scene, &args, w, rows)?;
                        y += rows;
                        if let Some(budget) = PT_TILE_BUDGET_S {
                            // Size the next tile from the slowest rows so far (as a full 128-spp pass; a shorter
                            // last pass only gets smaller tiles), growing at most 4x per tile so a cheap sky
                            // strip cannot size one huge tile over heavy geometry.
                            let r = t_tile.elapsed().as_secs_f64() / rows as f64
                                * (max_chunk_spp as f64 / chunk as f64);
                            worst_s_per_row = worst_s_per_row.max(r);
                            next_rows = ((budget / worst_s_per_row.max(1e-9)) as usize).min(rows * 4).clamp(1, h);
                        }
                        if gpu_load < 0.99 {
                            let busy = t_tile.elapsed();
                            let rest_secs = busy.as_secs_f64() * ((1.0 / gpu_load as f64) - 1.0);
                            if rest_secs > 0.001 {
                                std::thread::sleep(std::time::Duration::from_secs_f64(rest_secs.min(0.4)));
                            }
                        }
                    }
                    Ok(())
                };

                if multi_pass {
                    let mut acc_beauty: Vec<[f32; 4]> = vec![[0.0; 4]; n];
                    let mut acc_var: Vec<f32> = vec![0.0; n];
                    let mut acc_sh: Vec<f32> = vec![0.0; n];
                    let mut first_meta: Vec<GpuPixelOut> = Vec::new();
                    let mut remaining = total_spp;
                    let mut pass_idx = 0u32;
                    let mut total_w = 0.0f32;
                    while remaining > 0 {
                        let chunk = remaining.min(max_chunk_spp);
                        let mut pass_fp = fp;
                        pass_fp.dims_spp_bounces[2] = chunk;
                        pass_fp.flags_seed[2] = cfg.seed.wrapping_add(pass_idx.wrapping_mul(0x9E37_79B9));
                        trace_pass(&pass_fp, chunk)?;
                        let slice = out_buf.as_slice::<GpuPixelOut>(n);
                        if pass_idx == 0 {
                            first_meta = slice.to_vec();
                        }
                        let w_c = chunk as f32;
                        for i in 0..n {
                            let b = slice[i].beauty_alpha;
                            acc_beauty[i][0] += b[0] * w_c;
                            acc_beauty[i][1] += b[1] * w_c;
                            acc_beauty[i][2] += b[2] * w_c;
                            acc_beauty[i][3] += b[3] * w_c;
                            acc_var[i] += slice[i].meta[0] * w_c;
                            acc_sh[i] += slice[i].meta[3] * w_c;
                            if slice[i].meta[2].to_bits() != 0 {
                                first_meta[i].meta[2] = slice[i].meta[2];
                            }
                        }
                        total_w += w_c;
                        remaining -= chunk;
                        pass_idx += 1;
                    }
                    let inv_w = 1.0 / total_w.max(1.0);
                    let pass_scale = 1.0 / (pass_idx.max(1) as f32);
                    for i in 0..n {
                        first_meta[i].beauty_alpha = [
                            acc_beauty[i][0] * inv_w,
                            acc_beauty[i][1] * inv_w,
                            acc_beauty[i][2] * inv_w,
                            acc_beauty[i][3] * inv_w,
                        ];
                        first_meta[i].meta[0] = acc_var[i] * inv_w * pass_scale;
                        first_meta[i].meta[3] = acc_sh[i] * inv_w;
                    }
                    let mut rb = RenderBuffers::new(cfg.width, cfg.height, scene.lights.len());
                    unpack_gpu_pixels(&first_meta, &mut rb, cfg.width, cfg.height, scene.lights.len());
                    rb
                } else {
                let mut from = 0;
                while sliced && from < total_spp {
                    let to = (from + max_chunk_spp).min(total_spp);
                    let mut pass_fp = fp;
                    pass_fp.kiln_mb = [from, to, 1, 1 | (u32::from(to == total_spp) << 1)];
                    trace_pass(&pass_fp, to - from)?;
                    from = to;
                }
                let traced = traced || sliced;
                let safe_rows = (1_200_000 / w.max(1) / total_spp as usize).clamp(1, h);
                let rows = if ctx.tiles_on() { h } else if gpu_load < 0.99 { safe_rows.min(64) } else if pso_pt.is_none() { h } else { safe_rows };
                // kiln patch k80: `tiled` = the path-tracing dispatches ran before the denoiser chain.
                let tiled = traced || ctx.tiles_on() || pso_pt.is_none() || (rows < h && total_spp > 128) || (gpu_load < 0.99 && rows < h);
                if tiled && !traced {
                    for y in (0..h).step_by(rows) {
                        let t_tile = Instant::now();
                        let mut tile = fp;
                        tile.flags_seed[3] = y as u32;
                        let uniforms = ctx.device.new_buffer_from_slice(&[tile])?;
                        let mut args = pt_args;
                        args[13] = Arg::Buffer(&uniforms);
                        ctx.trace(pso_pt, scene, &args, w, rows.min(h - y))?;
                        if gpu_load < 0.99 && y + rows < h {
                            let busy = t_tile.elapsed();
                            let rest_secs = busy.as_secs_f64() * ((1.0 / gpu_load as f64) - 1.0);
                            if rest_secs > 0.001 {
                                std::thread::sleep(std::time::Duration::from_secs_f64(rest_secs.min(0.4)));
                            }
                        }
                    }
                }
                // kiln patch k41: with OIDN the raw path-traced AOVs are denoised after the unpack instead.
                let use_oidn = cfg.denoise != DenoiseMode::Off && cfg.oidn && ctx.oidn().is_some();
                if cfg.denoise != DenoiseMode::Off && !use_oidn {
                    let pso_rr_sharc_pre = ctx.pso_rr_sharc_pre()?;
                    let pso_rr_kpcn_diffuse = ctx.pso_rr_kpcn_diffuse()?;
                    let pso_rr_spec_filter = ctx.pso_rr_spec_filter()?;
                    let pso_rr_remod = ctx.pso_rr_remod()?;
                    // Run Path Trace + full 7-pass MetalRR v6 (SHaRC + 1,416 B KPCN 1->2->4 + Specular 1->2 + Remod)
                    let np1 = ctx.device.new_buffer_from_slice(&[GpuNeuralParams {
                        dims: [cfg.width, cfg.height, cfg.width, cfg.height],
                        jit_flags: [0.0, 0.0, 1.0, 1.0], // reset=1 for single-still-frame (avoids concurrent SHaRC race)
                    }])?;
                    let np2 = ctx.device.new_buffer_from_slice(&[GpuNeuralParams {
                        dims: [cfg.width, cfg.height, cfg.width, cfg.height],
                        jit_flags: [0.0, 0.0, 0.0, 2.0],
                    }])?;
                    let np4 = ctx.device.new_buffer_from_slice(&[GpuNeuralParams {
                        dims: [cfg.width, cfg.height, cfg.width, cfg.height],
                        jit_flags: [0.0, 0.0, 0.0, 4.0],
                    }])?;

                    let pre_args: [Arg<'_>; 8] = [
                        Arg::Buffer(&np1),
                        Arg::Buffer(&sharc_buf),
                        Arg::Buffer(&out_buf),
                        Arg::Buffer(&rr_diff_a),
                        Arg::Buffer(&rr_spec_a),
                        Arg::Buffer(&rr_wpos),
                        Arg::Buffer(&rr_diff_b),
                        Arg::Buffer(&rr_spec_b),
                    ];
                    let d1_args: [Arg<'_>; 5] = [
                        Arg::Buffer(&np1),
                        Arg::Buffer(&ctx.rr_weights),
                        Arg::Buffer(&out_buf),
                        Arg::Buffer(&rr_diff_b),
                        Arg::Buffer(&rr_diff_a),
                    ];
                    let d2_args: [Arg<'_>; 5] = [
                        Arg::Buffer(&np2),
                        Arg::Buffer(&ctx.rr_weights),
                        Arg::Buffer(&out_buf),
                        Arg::Buffer(&rr_diff_a),
                        Arg::Buffer(&rr_diff_b),
                    ];
                    let d4_args: [Arg<'_>; 5] = [
                        Arg::Buffer(&np4),
                        Arg::Buffer(&ctx.rr_weights),
                        Arg::Buffer(&out_buf),
                        Arg::Buffer(&rr_diff_b),
                        Arg::Buffer(&rr_diff_a),
                    ];
                    let s1_args: [Arg<'_>; 5] = [
                        Arg::Buffer(&np1),
                        Arg::Buffer(&ctx.rr_weights),
                        Arg::Buffer(&out_buf),
                        Arg::Buffer(&rr_spec_b),
                        Arg::Buffer(&rr_spec_a),
                    ];
                    let s2_args: [Arg<'_>; 5] = [
                        Arg::Buffer(&np2),
                        Arg::Buffer(&ctx.rr_weights),
                        Arg::Buffer(&out_buf),
                        Arg::Buffer(&rr_spec_a),
                        Arg::Buffer(&rr_spec_b),
                    ];
                    let rem_args: [Arg<'_>; 7] = [
                        Arg::Buffer(&np1),
                        Arg::Buffer(&rr_diff_a),
                        Arg::Buffer(&rr_spec_b),
                        Arg::Buffer(&rr_diff_alb),
                        Arg::Buffer(&rr_spec_alb),
                        Arg::Buffer(&rr_emit),
                        Arg::Buffer(&out_buf),
                    ];
                    let fast_rem_args: [Arg<'_>; 7] = [
                        Arg::Buffer(&np1),
                        Arg::Buffer(&rr_diff_a),
                        Arg::Buffer(&rr_spec_a),
                        Arg::Buffer(&rr_diff_alb),
                        Arg::Buffer(&rr_spec_alb),
                        Arg::Buffer(&rr_emit),
                        Arg::Buffer(&out_buf),
                    ];

                    if tiled || dump_aov_dir.is_some() {
                        if !tiled {
                            ctx.trace(pso_pt, scene, &pt_args, w, h)?;
                        }
                        if let Some(ref dir) = dump_aov_dir { dump_raw_aovs(dir)?; }
                        if cfg.denoise == DenoiseMode::Fast3x3 {
                            ctx.queue.dispatch_2d_chain_sync(&[
                                (pso_rr_sharc_pre, &pre_args, w, h),
                                (pso_rr_kpcn_diffuse, &d1_args, w, h),
                                (pso_rr_spec_filter, &s1_args, w, h),
                                (pso_rr_remod, &fast_rem_args, w, h),
                            ])?;
                        } else {
                            ctx.queue.dispatch_2d_chain_sync(&[
                                (pso_rr_sharc_pre, &pre_args, w, h),
                                (pso_rr_kpcn_diffuse, &d1_args, w, h),
                                (pso_rr_kpcn_diffuse, &d2_args, w, h),
                                (pso_rr_kpcn_diffuse, &d4_args, w, h),
                                (pso_rr_spec_filter, &s1_args, w, h),
                                (pso_rr_spec_filter, &s2_args, w, h),
                                (pso_rr_remod, &rem_args, w, h),
                            ])?;
                        }
                        if let Some(ref dir) = dump_aov_dir {
                            std::fs::write(
                                dir.join("gpu_denoised_pixel_out.f32"),
                                out_buf.as_slice::<u8>(n * std::mem::size_of::<GpuPixelOut>()),
                            ).map_err(|e| format!("write gpu_denoised_pixel_out.f32: {e}"))?;
                        }
                    } else if cfg.denoise == DenoiseMode::Fast3x3 {
                        ctx.queue.dispatch_2d_chain_sync(&[
                            (pso_pt.expect("graphs are tiled"), &pt_args, w, h),
                            (pso_rr_sharc_pre, &pre_args, w, h),
                            (pso_rr_kpcn_diffuse, &d1_args, w, h),
                            (pso_rr_spec_filter, &s1_args, w, h),
                            (pso_rr_remod, &fast_rem_args, w, h),
                        ])?;
                    } else {
                        ctx.queue.dispatch_2d_chain_sync(&[
                            (pso_pt.expect("graphs are tiled"), &pt_args, w, h),
                            (pso_rr_sharc_pre, &pre_args, w, h),
                            (pso_rr_kpcn_diffuse, &d1_args, w, h),
                            (pso_rr_kpcn_diffuse, &d2_args, w, h),
                            (pso_rr_kpcn_diffuse, &d4_args, w, h),
                            (pso_rr_spec_filter, &s1_args, w, h),
                            (pso_rr_spec_filter, &s2_args, w, h),
                            (pso_rr_remod, &rem_args, w, h),
                        ])?;
                    }
                    gpu_rr_applied = true;
                } else {
                    if !tiled && lean {
                        // kiln patch k184: a large still too (Metal stops a command buffer that runs for seconds)
                        trace_pass(&fp, total_spp)?;
                    } else if !tiled {
                        ctx.trace(pso_pt, scene, &pt_args, w, h)?;
                    }
                    if let Some(ref dir) = dump_aov_dir {
                        dump_raw_aovs(dir)?;
                    }
                }

                let t_up0 = Instant::now();
                t_gpu = t_kern0.elapsed().as_secs_f64() * 1000.0 - t_alloc;
                t_card = ctx.queue.card_ms() - t_card;
                let mut rb = kiln_parts::unwritten(cfg.width, cfg.height, scene.lights.len());
                unpack_gpu_pixels(out_buf.as_slice::<GpuPixelOut>(n), &mut rb, cfg.width, cfg.height, scene.lights.len());
                t_unpack = t_up0.elapsed().as_secs_f64() * 1000.0;
                // kiln patch k184: the denoiser and the compositor get this memory (Metal: also the picture's)
                drop(one);
                if dump_aov_dir.is_none() && !(lean && cfg!(target_os = "macos")) {
                    ctx.pt_buffers.borrow_mut().push(PtBuffers {
                        n,
                        lean,
                        out_buf,
                        rr_diff_a,
                        rr_diff_b,
                        rr_spec_a,
                        rr_spec_b,
                        rr_diff_alb,
                        rr_spec_alb,
                        rr_wpos,
                        rr_emit,
                        sharc_buf,
                        one: None,
                    });
                }
                rb
                }
            }
            RenderEngineKind::Realtime | RenderEngineKind::Fast => {
                let scale = if cfg.engine == RenderEngineKind::Realtime {
                    cfg.rt_render_scale.clamp(0.5, 1.0)
                } else {
                    1.0
                };
                let rw = scaled_extent(cfg.width, scale);
                let rh = scaled_extent(cfg.height, scale);
                let mut rt_cfg = *cfg;
                rt_cfg.width = rw;
                rt_cfg.height = rh;

                let frames = if cfg.engine == RenderEngineKind::Fast {
                    cfg.taa_frames.max(4)
                } else {
                    cfg.taa_frames.max(1)
                };
                let n = (rw * rh) as usize;
                // kiln-phase0 patch 10: shaders write/re-read the 64 B/px G-buffer in VRAM for every TAA sub-frame;
                // the CPU gets it with one DMA copy at the end instead of every pass crossing PCIe (Vulkan only).
                #[cfg(not(target_os = "macos"))]
                let out_buf = ctx.device.new_device_buffer(n * std::mem::size_of::<GpuPixelOut>())?;
                #[cfg(target_os = "macos")]
                let out_buf = ctx.device.new_readback_buffer(n * std::mem::size_of::<GpuPixelOut>())?;
                let history_buf = ctx.device.new_buffer_empty(n * std::mem::size_of::<[f32; 4]>())?;
                let mv_buf = ctx.device.new_buffer_empty(n * std::mem::size_of::<[f32; 2]>())?;

                let pso_rt = ctx.pso_fast(scene, (rw * rh) as usize)?;
                let run_shadow_denoise = gpu_scene.num_lights > 0 && cfg.denoise != DenoiseMode::Off;
                let pso_sd = if run_shadow_denoise { Some(ctx.pso_shadow_denoise()?) } else { None };
                let use_metal_sr = cfg.engine == RenderEngineKind::Realtime && (rw != cfg.width || rh != cfg.height);
                if use_metal_sr {
                    let pso_sr_analysis = ctx.pso_sr_analysis()?;
                    let pso_sr_resolve = ctx.pso_sr_resolve()?;
                    let pso_copy_prev_nd = ctx.pso_copy_prev_nd()?;
                    let pso_tonemap_cas_sr = ctx.pso_tonemap_cas_sr()?;
                    let mut sess = GpuRealtimeSession::new_with_out(ctx, rw, rh, cfg.width, cfg.height, true)?;
                    for f in 0..frames {
                        let jit = if frames > 1 {
                            let phase = (f % 16) + 1;
                            (halton(phase, 2) - 0.5, halton(phase, 3) - 0.5)
                        } else {
                            (0.0, 0.0)
                        };
                        let fp = build_frame_params(
                            &scene.camera, &rt_cfg, gpu_scene.root_node, gpu_scene.num_lights,
                            gpu_scene.has_transmissive, gpu_scene.has_alpha_mask, gpu_scene.has_area_lights,
                            f, jit, Some(&scene.camera), 0.0, true,
                        );
                        sess.fp_buf.as_mut_slice::<GpuFrameParams>(1)[0] = fp;
                        sess.np_buf.as_mut_slice::<GpuNeuralParams>(1)[0] = GpuNeuralParams {
                            dims: [rw, rh, cfg.width, cfg.height],
                            jit_flags: [jit.0, jit.1, if f == 0 { 1.0 } else { 0.0 }, 0.0],
                        };
                        let (prev_h, curr_h) = if sess.ping_pong {
                            (&sess.sr_hist_b, &sess.sr_hist_a)
                        } else {
                            (&sess.sr_hist_a, &sess.sr_hist_b)
                        };
                        let rt_args: [Arg<'_>; 19] = [
                            Arg::Accel(&gpu_scene.accel),
                            Arg::Buffer(&gpu_scene.verts),
                            Arg::Buffer(&gpu_scene.tri_indices),
                            Arg::Buffer(&gpu_scene.tri_mats),
                            Arg::Buffer(&gpu_scene.instances),
                            Arg::Buffer(&gpu_scene.materials),
                            Arg::Buffer(&gpu_scene.tex_descs),
                            Arg::Buffer(&gpu_scene.tex_pixels),
                            Arg::Buffer(&gpu_scene.lights),
                            Arg::Buffer(&gpu_scene.env_header),
                            Arg::Buffer(&gpu_scene.env_pixels),
                            Arg::Buffer(&sess.fp_buf),
                            Arg::Buffer(&sess.out_buf),
                            Arg::Buffer(&sess.history_buf),
                            Arg::Buffer(&sess.mv_buf),
                            Arg::Buffer(&gpu_scene.shader_ops),
                            Arg::Buffer(&sess.shadow_vis_a),
                            Arg::Buffer(&sess.direct_unocc),
                            // kiln patch k39: traced-reflection feedback (unused here: opts.x bit 8 is off).
                            Arg::Buffer(&sess.history_buf),
                        ];
                        let sd1_args: [Arg<'_>; 7] = [
                            Arg::Buffer(&sess.sd_np1),
                            Arg::Buffer(&sess.out_buf),
                            Arg::Buffer(&sess.shadow_vis_a),
                            Arg::Buffer(&sess.shadow_vis_b),
                            Arg::Buffer(&sess.direct_unocc),
                            Arg::Buffer(&sess.shadow_vis_a),
                            Arg::Buffer(&sess.history_buf),
                        ];
                        let sd2_args: [Arg<'_>; 7] = [
                            Arg::Buffer(&sess.sd_np2),
                            Arg::Buffer(&sess.out_buf),
                            Arg::Buffer(&sess.shadow_vis_b),
                            Arg::Buffer(&sess.shadow_vis_a),
                            Arg::Buffer(&sess.direct_unocc),
                            Arg::Buffer(&sess.shadow_vis_a),
                            Arg::Buffer(&sess.history_buf),
                        ];
                        let sr1_args: [Arg<'_>; 10] = [
                            Arg::Buffer(&sess.np_buf),
                            Arg::Buffer(&ctx.sr_weights),
                            Arg::Buffer(&sess.out_buf),
                            Arg::Buffer(&sess.mv_buf),
                            Arg::Buffer(prev_h),
                            Arg::Buffer(&sess.prev_nd_buf),
                            Arg::Buffer(&sess.sr_ctrl0),
                            Arg::Buffer(&sess.sr_ctrl1),
                            Arg::Buffer(&sess.sr_ycc_m1),
                            Arg::Buffer(&sess.sr_ycc_sig),
                        ];
                        let sr2_args: [Arg<'_>; 10] = [
                            Arg::Buffer(&sess.np_buf),
                            Arg::Buffer(&sess.out_buf),
                            Arg::Buffer(&sess.mv_buf),
                            Arg::Buffer(&sess.sr_ctrl0),
                            Arg::Buffer(&sess.sr_ctrl1),
                            Arg::Buffer(&sess.sr_ycc_m1),
                            Arg::Buffer(&sess.sr_ycc_sig),
                            Arg::Buffer(prev_h),
                            Arg::Buffer(&sess.prev_nd_buf),
                            Arg::Buffer(curr_h),
                        ];
                        let cp_args: [Arg<'_>; 3] = [
                            Arg::Buffer(&sess.np_buf),
                            Arg::Buffer(&sess.out_buf),
                            Arg::Buffer(&sess.prev_nd_buf),
                        ];
                        if let Some(sd) = pso_sd {
                            ctx.queue.dispatch_2d_chain_sync(&[
                                (pso_rt, &rt_args, rw as usize, rh as usize),
                                (sd, &sd1_args, rw as usize, rh as usize),
                                (sd, &sd2_args, rw as usize, rh as usize),
                                (pso_sr_analysis, &sr1_args, rw as usize, rh as usize),
                                (pso_sr_resolve, &sr2_args, cfg.width as usize, cfg.height as usize),
                                (pso_copy_prev_nd, &cp_args, rw as usize, rh as usize),
                            ])?;
                        } else {
                            ctx.queue.dispatch_2d_chain_sync(&[
                                (pso_rt, &rt_args, rw as usize, rh as usize),
                                (pso_sr_analysis, &sr1_args, rw as usize, rh as usize),
                                (pso_sr_resolve, &sr2_args, cfg.width as usize, cfg.height as usize),
                                (pso_copy_prev_nd, &cp_args, rw as usize, rh as usize),
                            ])?;
                        }
                        sess.ping_pong = !sess.ping_pong;
                    }
                    // Unpack low-res AOVs for audit, and overwrite beauty with MetalSR output!
                    let mut rb = RenderBuffers::new(rw, rh, scene.lights.len());
                    unpack_gpu_pixels(sess.out_buf.as_slice::<GpuPixelOut>(n), &mut rb, rw, rh, scene.lights.len());
                    // Also resolve full-res SR RGBA8 directly via GPU MetalSR tonemap!
                    let final_h = if sess.ping_pong { &sess.sr_hist_b } else { &sess.sr_hist_a };
                    sess.pp_buf.as_mut_slice::<GpuPostParams>(1)[0] = GpuPostParams {
                        dims: [rw, rh, cfg.width, cfg.height],
                        tone_opts: [
                            2.0f32.powf(cfg.exposure_ev),
                            cfg.rt_sharpen,
                            if cfg.transparent_bg { 1.0 } else { 0.0 },
                            tonemap_to_u32(cfg.tonemap),
                        ],
                    };
                    ctx.queue.dispatch_2d_args_sync(
                        pso_tonemap_cas_sr,
                        &[
                            Arg::Buffer(final_h),
                            Arg::Buffer(&sess.pp_buf),
                            Arg::Buffer(&sess.rgba8_buf),
                            Arg::Buffer(ctx.tonemap_lut(cfg)?),
                        ],
                        cfg.width as usize,
                        cfg.height as usize,
                    )?;
                    let sr_rgba8 = sess.rgba8_buf.as_slice::<u8>((cfg.width * cfg.height * 4) as usize).to_vec();
                    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    let mut audit_cfg = *cfg;
                    audit_cfg.width = rw;
                    audit_cfg.height = rh;
                    let t_aud0 = Instant::now();
                    let audit_rgba = postfx::resolve_to_rgba8_lut(&rb, cfg.tonemap, cfg.kiln_look, scene.kiln_lut.as_deref(), cfg.exposure_ev, cfg.auto_exposure, cfg.transparent_bg);
                    let audit = oracle::audit_render_no_bvh(scene, &rb, &audit_rgba, &audit_cfg, elapsed_ms);
                    if prof {
                        eprintln!(
                            "PROFILE[gpu_sr]: env={t_env:.1}ms upload={t_upload:.1}ms kern+sr={:.1}ms audit={:.1}ms total={elapsed_ms:.1}ms",
                            t_aud0.duration_since(t_kern0).as_secs_f64() * 1000.0,
                            t_aud0.elapsed().as_secs_f64() * 1000.0
                        );
                    }
                    let mut summary = audit.format_summary(scene, cfg);
                    let backend_tag = format!(" {BACKEND_NAME}({}+sr):", ctx.device_name());
                    summary = summary.replacen(" cpu:", &backend_tag, 1);
                    return Ok(RenderOutput { buffers: rb, rgba8: sr_rgba8, audit, summary });
                }

                // Chain all TAA/Fast + penumbra-adaptive shadow-denoise passes into ONE GPU command buffer.
                let shadow_vis_a = ctx.device.new_buffer_empty(n * 8)?;
                let shadow_vis_b = ctx.device.new_buffer_empty(n * 8)?;
                let direct_unocc = ctx.device.new_buffer_empty(n * 8)?;
                let sd_np1 = ctx.device.new_buffer_from_slice(&[GpuNeuralParams {
                    dims: [rw, rh, 1, 0],
                    jit_flags: [0.0; 4],
                }])?;
                let sd_np2 = ctx.device.new_buffer_from_slice(&[GpuNeuralParams {
                    dims: [rw, rh, 2, 1],
                    jit_flags: [0.0; 4],
                }])?;
                let mut fp_bufs: Vec<Buffer> = Vec::with_capacity(frames as usize);
                for f in 0..frames {
                    let jit = if frames > 1 {
                        let phase = (f % 16) + 1;
                        (halton(phase, 2) - 0.5, halton(phase, 3) - 0.5)
                    } else {
                        (0.0, 0.0)
                    };
                    let taa_alpha = if f == 0 { 0.0 } else { 1.0 / (f + 1) as f32 };
                    let fp = build_frame_params(
                        &scene.camera,
                        &rt_cfg,
                        gpu_scene.root_node,
                        gpu_scene.num_lights,
                        gpu_scene.has_transmissive,
                        gpu_scene.has_alpha_mask,
                        gpu_scene.has_area_lights,
                        f,
                        jit,
                        Some(&scene.camera),
                        taa_alpha,
                        true,
                    );
                    fp_bufs.push(ctx.device.new_buffer_from_slice(&[fp])?);
                }
                let arg_sets: Vec<[Arg<'_>; 19]> = fp_bufs
                    .iter()
                    .map(|fb| {
                        [
                            Arg::Accel(&gpu_scene.accel),
                            Arg::Buffer(&gpu_scene.verts),
                            Arg::Buffer(&gpu_scene.tri_indices),
                            Arg::Buffer(&gpu_scene.tri_mats),
                            Arg::Buffer(&gpu_scene.instances),
                            Arg::Buffer(&gpu_scene.materials),
                            Arg::Buffer(&gpu_scene.tex_descs),
                            Arg::Buffer(&gpu_scene.tex_pixels),
                            Arg::Buffer(&gpu_scene.lights),
                            Arg::Buffer(&gpu_scene.env_header),
                            Arg::Buffer(&gpu_scene.env_pixels),
                            Arg::Buffer(fb),
                            Arg::Buffer(&out_buf),
                            Arg::Buffer(&history_buf),
                            Arg::Buffer(&mv_buf),
                            Arg::Buffer(&gpu_scene.shader_ops),
                            Arg::Buffer(&shadow_vis_a),
                            Arg::Buffer(&direct_unocc),
                            // kiln patch k39: traced-reflection feedback (unused here: opts.x bit 8 is off).
                            Arg::Buffer(&history_buf),
                        ]
                    })
                    .collect();
                let sd1_args: [Arg<'_>; 7] = [
                    Arg::Buffer(&sd_np1),
                    Arg::Buffer(&out_buf),
                    Arg::Buffer(&shadow_vis_a),
                    Arg::Buffer(&shadow_vis_b),
                    Arg::Buffer(&direct_unocc),
                    Arg::Buffer(&shadow_vis_a),
                    Arg::Buffer(&history_buf),
                ];
                let sd2_args: [Arg<'_>; 7] = [
                    Arg::Buffer(&sd_np2),
                    Arg::Buffer(&out_buf),
                    Arg::Buffer(&shadow_vis_b),
                    Arg::Buffer(&shadow_vis_a),
                    Arg::Buffer(&direct_unocc),
                    Arg::Buffer(&shadow_vis_a),
                    Arg::Buffer(&history_buf),
                ];
                let mut passes: Vec<(&ComputePipeline, &[Arg<'_>], usize, usize)> =
                    Vec::with_capacity(arg_sets.len() * if pso_sd.is_some() { 3 } else { 1 });
                for a in &arg_sets {
                    passes.push((pso_rt, a.as_slice(), rw as usize, rh as usize));
                    if let Some(sd) = pso_sd {
                        passes.push((sd, &sd1_args, rw as usize, rh as usize));
                        passes.push((sd, &sd2_args, rw as usize, rh as usize));
                    }
                }
                ctx.queue.dispatch_2d_chain_sync(&passes)?;
                #[cfg(not(target_os = "macos"))]
                let out_buf = {
                    let host = ctx.device.new_readback_buffer(n * std::mem::size_of::<GpuPixelOut>())?;
                    ctx.queue.copy_buffer_sync(&out_buf, &host, n * std::mem::size_of::<GpuPixelOut>())?;
                    host
                };
                let mut rb = RenderBuffers::new(rw, rh, scene.lights.len());
                unpack_gpu_pixels(out_buf.as_slice::<GpuPixelOut>(n), &mut rb, rw, rh, scene.lights.len());
                let _ = &mut gpu_sr_applied;
                rb
            }
        };

        let t_kern = t_kern0.elapsed().as_secs_f64() * 1000.0;
        // kiln patch k41: OIDN (GPU) on the path-traced beauty with first-hit albedo and normal; high quality unless
        // the request asked for the fast denoiser.
        if cfg.engine == RenderEngineKind::Path && !gpu_rr_applied {
            // kiln patch k143
            let t = Instant::now();
            ctx.raw_done(&mut buffers);
            ctx.stage("raw_hook", t.elapsed().as_secs_f64() * 1000.0);
        }
        let t_den0 = Instant::now();
        let mut oidn_applied: Option<&'static str> = None;
        if cfg.engine == RenderEngineKind::Path && cfg.denoise != DenoiseMode::Off && cfg.oidn && !gpu_rr_applied {
            if let Some(o) = ctx.oidn() {
                let (bw, bh) = (buffers.width as usize, buffers.height as usize);
                let high = cfg.denoise != DenoiseMode::Fast3x3;
                // kiln patch k96: no worse picture than the one asked for: a failure ends the render.
                let parts = ctx.oidn_parts(); // kiln patch k184
                let clean = |px: &mut Vec<Vec3>| match parts {
                    Some(p) => o.denoise_parts((bw, bh), px, &buffers.albedo, &buffers.normal, high, p, &|| ctx.free_memory_mb()),
                    None => o.denoise(bw, bh, px, &buffers.albedo, &buffers.normal, high, &|| ctx.free_memory_mb()),
                };
                clean(&mut buffers.beauty).map_err(|e| no_oidn(&e))?;
                oidn_applied = Some(o.kind_name());
                // kiln patch k117: the shadow on a catcher is alpha, with the grain of its shadow rays
                if cfg.transparent_bg && scene.objects.iter().any(|o| o.is_shadow_catcher && o.visible) {
                    let mut a: Vec<Vec3> = buffers.alpha.iter().map(|a| Vec3::new(*a, *a, *a)).collect();
                    clean(&mut a).map_err(|e| no_oidn(&e))?;
                    buffers.alpha.iter_mut().zip(&a).filter(|(o, _)| **o > 0.0 && **o < 1.0).for_each(|(o, n)| *o = n.x.clamp(0.0, 1.0));
                }
                ctx.make_room(o, bw * bh); // kiln patch k184
            }
        }
        let t_den = t_den0.elapsed().as_secs_f64() * 1000.0;
        // kiln patch k95: `KILN_PT_LINEAR=<prefix>` writes the scene-linear beauty before glare and view transform
        // (f32 RGB, rows top-down) of every path-traced frame to `<prefix>_NNNN.f32`.
        if cfg.engine == RenderEngineKind::Path {
            if let Some(p) = std::env::var_os("KILN_PT_LINEAR") {
                static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
                let i = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let raw: Vec<u8> = buffers.beauty.iter().flat_map(|v| [v.x, v.y, v.z]).flat_map(f32::to_le_bytes).collect();
                let path = format!("{}_{i:04}.f32", p.to_string_lossy());
                std::fs::write(&path, raw).map_err(|e| format!("write {path}: {e}"))?;
            }
        }
        let t_post0 = Instant::now();
        if cfg.engine == RenderEngineKind::Path && cfg.dark_field {
            let denoise_atten = match cfg.denoise {
                DenoiseMode::Atrous5x5 => 0.32,
                DenoiseMode::Fast3x3 => 0.55,
                DenoiseMode::Off => 1.0,
            };
            buffers.noise_p95 *= denoise_atten;
        }
        let t_atrous0 = Instant::now();
        if cfg.engine == RenderEngineKind::Path && !gpu_rr_applied && oidn_applied.is_none() {
            postfx::denoise_atrous(&mut buffers, cfg.denoise);
        }
        // kiln patch k63: which denoiser ran and its ms (the built-in GPU one runs with the kernels: not timed here).
        if cfg.engine == RenderEngineKind::Path {
            let name: &'static str = match oidn_applied {
                Some("cuda") => "oidn-cuda",
                Some("metal") => "oidn-metal",
                Some("cpu") => "oidn-cpu",
                Some("hip") => "oidn-hip",
                Some("sycl") => "oidn-sycl",
                Some(_) => "oidn",
                None if cfg.denoise == DenoiseMode::Off => "off",
                None => "kiln",
            };
            ctx.last_denoise.set((name, t_den + t_atrous0.elapsed().as_secs_f64() * 1000.0));
        }
        if (cfg.bloom_strength > 1e-4 || cfg.lens_dispersion > 1e-4)
            && cfg.engine != RenderEngineKind::Realtime
        {
            postfx::apply_optical_glare_and_dispersion(
                &mut buffers.beauty,
                buffers.width as usize,
                buffers.height as usize,
                cfg.bloom_strength,
                cfg.lens_dirt,
                cfg.lens_dispersion,
            );
        }

        let t_glare0 = Instant::now();
        if let Some(g) = scene.glare.as_ref() {
            // kiln patch k54: the caller's glare (kiln-comp) when it gives one, else the CPU port.
            let external = match glare_hook {
                Some(f) => match f(&mut buffers.beauty, buffers.width, buffers.height, g) {
                    Ok(()) => true,
                    Err(e) => {
                        eprintln!("jolteon: external glare failed ({e}); using the CPU glare");
                        false
                    }
                },
                None => false,
            };
            if !external {
                postfx::apply_blender_glare_bloom(&mut buffers.beauty, buffers.width as usize, buffers.height as usize, g);
            }
        }
        let t_glare = t_glare0.elapsed().as_secs_f64() * 1000.0;

        let t_res0 = Instant::now();
        let mut rgba8 = postfx::resolve_to_rgba8_lut(
            &buffers,
            cfg.tonemap,
            cfg.kiln_look,
            scene.kiln_lut.as_deref(),
            cfg.exposure_ev,
            cfg.auto_exposure,
            cfg.transparent_bg,
        );

        if cfg.engine == RenderEngineKind::Realtime {
            if cfg.fxaa_enabled && cfg.taa_frames <= 1 {
                realtime::apply_fxaa_rgba8(&mut rgba8, buffers.width, buffers.height);
            }
            if buffers.width != cfg.width || buffers.height != cfg.height {
                rgba8 = realtime::upscale_rgba8(&rgba8, buffers.width, buffers.height, cfg.width, cfg.height);
            }
            if cfg.rt_sharpen > 1e-3 {
                realtime::apply_cas_rgba8(&mut rgba8, cfg.width, cfg.height, cfg.rt_sharpen);
            }
        }

        let t_resolve = t_res0.elapsed().as_secs_f64() * 1000.0;
        let t_post = t_post0.elapsed().as_secs_f64() * 1000.0;
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let t_aud0 = Instant::now();
        let no_audit = ctx.no_audit.get();
        let mut audit_cfg = *cfg;
        let resized_audit: Option<Vec<u8>> = if !no_audit && (buffers.width != cfg.width || buffers.height != cfg.height) {
            audit_cfg.width = buffers.width;
            audit_cfg.height = buffers.height;
            Some(postfx::resolve_to_rgba8_lut(&buffers, cfg.tonemap, cfg.kiln_look, scene.kiln_lut.as_deref(), cfg.exposure_ev, cfg.auto_exposure, cfg.transparent_bg))
        } else {
            None
        };
        let audit_slice = resized_audit.as_deref().unwrap_or(&rgba8);
        let audit = if no_audit {
            oracle::RenderAudit::skipped(elapsed_ms)
        } else {
            oracle::audit_render_no_bvh(scene, &buffers, audit_slice, &audit_cfg, elapsed_ms)
        };
        // kiln patch k95: where the frame's time went.
        if cfg.engine == RenderEngineKind::Path {
            ctx.stage("alloc", t_alloc);
            ctx.stage(if pretraced_in { "trace_rest" } else { "trace" }, t_gpu);
            ctx.stage("unpack", t_unpack);
            if oidn_applied.is_some() {
                let o = ctx.oidn().map_or([0.0; 4], |o| o.last.get());
                for (n, ms) in ["oidn_in", "oidn_aux", "oidn_beauty", "oidn_out"].into_iter().zip(o) {
                    ctx.stage(n, ms);
                }
                ctx.stage("oidn_other", t_den - o.iter().sum::<f64>());
            }
            ctx.stage("glare", t_glare);
            ctx.stage("resolve", t_resolve);
            ctx.stage("audit", t_aud0.elapsed().as_secs_f64() * 1000.0);
        }
        if prof {
            eprintln!(
                "PROFILE[gpu]: env={t_env:.1}ms upload={t_upload:.1}ms kern+unpack={t_kern:.1}ms (alloc={t_alloc:.1} gpu={t_gpu:.1} card={t_card:.1} unpack={t_unpack:.1}) oidn={t_den:.1}ms postfx={t_post:.1}ms (glare={t_glare:.1} resolve={t_resolve:.1}) audit={:.1}ms total={:.1}ms",
                t_aud0.elapsed().as_secs_f64() * 1000.0,
                t0.elapsed().as_secs_f64() * 1000.0
            );
        }
        if no_audit {
            return Ok(RenderOutput { buffers, rgba8, audit, summary: String::new() });
        }
        let mut summary = audit.format_summary(scene, cfg);
        let suffix = match (gpu_rr_applied, oidn_applied) {
            (true, _) => "+rr".to_string(),
            (false, Some(k)) => format!("+oidn-{k}"),
            _ => String::new(),
        };
        let backend_tag = format!(" {BACKEND_NAME}({}{suffix}):", ctx.device_name());
        summary = summary.replacen(" cpu:", &backend_tag, 1);

        Ok(RenderOutput { buffers, rgba8, audit, summary })
    }

    /// Render one realtime GPU frame using the resident scene and temporal history.
    pub fn render_realtime_step_gpu(
        ctx: &GpuContext,
        gpu_scene: &GpuUploadedScene,
        scene: &Scene,
        cfg: &RenderConfig,
        session: &mut GpuRealtimeSession,
    ) -> Result<Vec<u8>, String> {
        realtime_step(ctx, gpu_scene, scene, cfg, session, None)
    }

    /// kiln patch k80: one motion-blurred fast frame: each accumulated sample (`set_kiln_samples`, at least 2) has its own
    /// pose, averaged in HDR before DOF, bloom and the view transform. `motion.poses()` must equal the sample count.
    /// Poses run from just after the middle of the shutter to its end, then from its start to the middle, so the last
    /// sample (the G-buffer DOF and the compositor passes read) shows the middle. Returns the image and the time spent on
    /// pose updates (ms); the scene is left at the middle pose.
    pub fn render_realtime_motion_gpu(
        ctx: &GpuContext,
        motion: &mut dyn KilnMotion,
        cfg: &RenderConfig,
        session: &mut GpuRealtimeSession,
    ) -> Result<(Vec<u8>, f64), String> {
        let n = motion.poses();
        if n < 2 || n != session.kiln_samples || cfg.taa_frames > 1 || cfg.rt_render_scale < 1.0 {
            return Err(format!("motion blur needs one pose per accumulated sample ({n} poses, {} samples)", session.kiln_samples));
        }
        session.kiln_travel = motion.travel();
        let (mut t_pose, mut t_gpu) = (0.0f64, 0.0f64);
        let mut out = Vec::new();
        let mut at: Option<i32> = None;
        for i in 0..n {
            let t = Instant::now();
            // kiln patch k81: the pose one step earlier gives this sample's motion.
            let k = ((i + n / 2 + 1) % n) as i32;
            if at != Some(k - 1) {
                motion.pose(ctx, k - 1)?;
            }
            let prev_cam = motion.view().1.camera;
            motion.remember(ctx)?;
            motion.pose(ctx, k)?;
            at = Some(k);
            t_pose += t.elapsed().as_secs_f64() * 1000.0;
            let (gpu_scene, scene) = motion.view();
            out = realtime_step(ctx, gpu_scene, scene, cfg, session, Some((i, prev_cam)))?;
            t_gpu += session.last_gpu_ms;
        }
        session.last_gpu_ms = t_gpu;
        Ok((out, t_pose))
    }

    /// The realtime step. `part` (kiln patch k80): run only that accumulated sample; the last one also runs the post
    /// passes and reads the image back (the others return an empty one).
    fn realtime_step(
        ctx: &GpuContext,
        gpu_scene: &GpuUploadedScene,
        scene: &Scene,
        cfg: &RenderConfig,
        session: &mut GpuRealtimeSession,
        part: Option<(u32, Camera)>,
    ) -> Result<Vec<u8>, String> {
        let part_cam = part.map(|p| p.1); // kiln patch k81: the camera one shutter slice earlier
        let part = part.map(|p| p.0);
        let scale = cfg.rt_render_scale.clamp(0.5, 1.0);
        let rw = scaled_extent(cfg.width, scale);
        let rh = scaled_extent(cfg.height, scale);
        let ow = cfg.width;
        let oh = cfg.height;
        session.ensure_size(ctx, rw, rh, ow, oh)?;

        let mut rt_cfg = *cfg;
        rt_cfg.width = rw;
        rt_cfg.height = rh;

        let use_metal_sr = rw != ow || rh != oh || cfg.taa_frames > 1;
        // kiln patch k06: the one-shot realtime path applies FXAA on the CPU (`fxaa_enabled`, single frame); the
        // resident step does the same on the GPU so its frames match without a CPU round trip.
        let use_kiln_fxaa = cfg.fxaa_enabled && !use_metal_sr;
        if use_kiln_fxaa {
            session.ensure_kiln_fxaa(ctx, ow, oh)?;
        }
        // kiln patch k07: BLEND materials are alpha-blended by a compositing pass after the shadow denoise (opts.x
        // bit 3 tells kernel_realtime to skip their translucent texels). Off on the MetalSR path.
        let kiln_blend =
            !use_metal_sr && scene.materials.iter().any(|m| (m.pbr.flags & jolteon_ir::LOBE_ALPHA_BLEND) != 0);
        let mat_graphs = kiln_mat::has_graphs(scene) as u8 + kiln_mat::has_alpha(scene) as u8; // 2 = graphs drive alpha
        // kiln patch k227: 3 = spray over a sea, which light reaches through the water and through more spray; k233: or clouds,
        // whose shadow falls on layers too
        let sea = scene.materials.iter().any(|m| m.textures.kiln_sss[3] < 0.0);
        let layers = if (sea || scene.kiln_fog.clouds.is_some()) && mat_graphs == 0 { 3 } else { mat_graphs };
        if kiln_blend && session.kiln_transparent.as_ref().is_none_or(|t| t.0 != layers) {
            let n = "kernel_kiln_transparent";
            let p = match layers {
                0 => ctx.device.new_compute_pipeline(&ctx.lib, n)?,
                3 => ctx.rich_pipeline(n)?,
                _ => ctx.mat_pipeline(n, layers == 2)?,
            };
            session.kiln_transparent = Some((layers, p));
        }
        if let Some((1..=2, p)) = &session.kiln_transparent {
            p.load.set(kiln_mat::load(scene, 4, 8));
        }
        // kiln patch k08: Blender bloom on the HDR beauty before exposure + view transform (non-SR path).
        let kiln_glare = if !use_metal_sr && session.kiln_linear.is_none() { scene.glare.filter(|g| g.strength > 0.0) } else { None };
        if let Some(g) = kiln_glare {
            session.ensure_kiln_bloom(ctx, rw, rh, g.size)?;
            if let Some(b) = session.kiln_bloom.as_mut() {
                let n = b.levels.len();
                let inv = if n >= 2 { 1.0 / n as f32 } else { 1.0 };
                b.pre_params.as_mut_slice::<u32>(8)[4..7].copy_from_slice(&[
                    g.threshold.to_bits(),
                    g.smoothness.to_bits(),
                    g.maximum.to_bits(),
                ]);
                b.apply_params.as_mut_slice::<u32>(12)[4..11].copy_from_slice(&[
                    g.strength.to_bits(),
                    g.saturation.to_bits(),
                    inv.to_bits(),
                    0,
                    g.tint[0].to_bits(),
                    g.tint[1].to_bits(),
                    g.tint[2].to_bits(),
                ]);
            }
        }
        let is_still = !session.scene_changed
            && session.prev_cam.as_ref().map(|pc| cameras_match(pc, &scene.camera)).unwrap_or(false);
        session.scene_changed = false;
        let jit = if use_metal_sr {
            let phase = (session.frame_idx % 16) + 1;
            (halton(phase, 2) - 0.5, halton(phase, 3) - 0.5)
        } else {
            (0.0, 0.0)
        };
        let taa_alpha = if !use_metal_sr && is_still && session.frame_idx > 0 { 0.12 } else { 0.0 };
        let mut fp = build_frame_params(
            &scene.camera,
            &rt_cfg,
            gpu_scene.root_node,
            gpu_scene.num_lights,
            gpu_scene.has_transmissive,
            gpu_scene.has_alpha_mask,
            gpu_scene.has_area_lights,
            session.frame_idx,
            jit,
            session.prev_cam.as_ref(),
            taa_alpha,
            is_still,
        );
        if kiln_blend {
            fp.opts[0] |= frame::BLEND;
        }
        if sea {
            fp.opts[0] |= frame::WATER; // kiln patch k227
        }
        if crate::upload::kiln_clear_glass(scene) {
            fp.opts[0] |= frame::CLEAR_GLASS;
        }
        // kiln patch k15: ray-cone texture LOD on the mip chains.
        if session.kiln_tex_lod {
            fp.opts[0] |= frame::TEX_LOD;
        }
        // kiln patch k16: L1 world irradiance.
        if session.kiln_sh_l1 {
            fp.opts[0] |= frame::WORLD_SH_L1;
        }
        // kiln patch k20: EEVEE draw order for BLEND materials.
        if session.kiln_blend_overlap {
            fp.opts[0] |= frame::BLEND_OVERLAP;
            if kiln_blend && gpu_scene.kiln_blend_only && !gpu_scene.kiln_particles {
                fp.opts[0] |= frame::BLEND_ONLY;
            }
        }
        // kiln patch k90: particles.
        if session.kiln_particles {
            fp.opts[0] |= frame::PARTICLES;
        }
        // kiln patch k38: isotropic specular.
        if session.kiln_isotropic {
            fp.opts[0] |= frame::ISOTROPIC;
        }
        // kiln patch k52: light-centre shadow maps.
        if session.kiln_centre_shadows {
            fp.opts[0] |= frame::CENTRE_SHADOWS;
        }
        // kiln patch k53: compositor passes (not on the MetalSR path).
        session.kiln_passes_out = None;
        let kiln_passes = session.kiln_passes && !use_metal_sr;
        if kiln_passes {
            let n = (rw as usize) * (rh as usize);
            if session.kiln_passes_res.as_ref().is_none_or(|(_, _, m)| *m != n) {
                let pso = match session.kiln_passes_res.take() {
                    Some((p, _, _)) => p,
                    None => ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_passes")?,
                };
                let buf = ctx.device.new_buffer_empty(n * std::mem::size_of::<[f32; 4]>())?;
                session.kiln_passes_res = Some((pso, buf, n));
            }
        }
        // kiln patch k39: traced reflections (not on the MetalSR path).
        let kiln_ssr = session.kiln_ssr && !use_metal_sr;
        if kiln_ssr || (session.kiln_refraction && !use_metal_sr) {
            fp.opts[0] |= frame::REFRACTION;
        }
        if kiln_ssr {
            let n = (rw as usize) * (rh as usize);
            if session.kiln_ssr_buf.as_ref().is_none_or(|(_, m)| *m != n) {
                session.kiln_ssr_buf = Some((ctx.device.new_buffer_empty(n * std::mem::size_of::<[f32; 4]>())?, n));
                session.kiln_ssr_valid = false;
            }
            if session.kiln_ssr_copy.is_none() {
                session.kiln_ssr_copy = Some(ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_ssr_copy")?);
            }
            fp.opts[0] |= frame::SSR;
            // Screen hits read the feedback only once it holds this history's previous frame (bit 9), so the first
            // frame after `reset_history` is deterministic (probe only) and later frames / samples use feedback.
            if session.kiln_ssr_valid {
                fp.opts[0] |= frame::SSR_HISTORY;
            }
        }
        // kiln patch k43: Line Art pass resources and parameters (render resolution, this frame's camera).
        let kiln_la_on = session.kiln_lineart.is_some();
        if let Some(la) = session.kiln_lineart {
            let n = (rw as usize) * (rh as usize);
            if session.kiln_la.as_ref().is_none_or(|r| r.n != n) {
                let (edges_pso, draw_pso) = match session.kiln_la.take() {
                    Some(r) => (r.edges_pso, r.draw_pso),
                    None => (
                        ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_lineart_edges")?,
                        ctx.device.new_compute_pipeline(&ctx.lib, "kernel_kiln_lineart_draw")?,
                    ),
                };
                session.kiln_la = Some(KilnLineArtRes {
                    edges_pso,
                    draw_pso,
                    edges: ctx.device.new_device_buffer(n * 8)?,
                    params: ctx.device.new_buffer_empty(48)?,
                    n,
                });
            }
            let ortho = fp.opts[2] != 0;
            let px_per_unit = if ortho {
                rw as f32 / f32::from_bits(fp.opts[3]).max(1e-6)
            } else {
                0.5 * rh as f32 / fp.cam_up_hh[3].max(1e-6)
            };
            let p = kiln_lineart_params(&la, rw, rh, px_per_unit, ortho);
            if let Some(r) = session.kiln_la.as_mut() {
                r.params.as_mut_slice::<u32>(12).copy_from_slice(&p);
            }
        }
        // kiln patch k12: AO reach / floor (0 reach = upstream 1.8 m / 0.32).
        fp.aperture_scale[2] = session.kiln_ao[0];
        fp.aperture_scale[3] = session.kiln_ao[1];
        session.fp_buf.as_mut_slice::<GpuFrameParams>(1)[0] = fp;
        // kiln patch k10: final quality = n jittered samples averaged in HDR (one submission, no FXAA).
        let kiln_n = if !use_metal_sr { session.kiln_samples } else { 1 };
        // kiln patch k53: the compositor passes come from the sample nearest the pixel centre.
        let near_i = (0..kiln_n.max(1))
            .min_by(|&a, &b| {
                let r2 = |i: u32| {
                    let (x, y) = kiln_film_jitter(i + 1, session.kiln_film_filter);
                    x * x + y * y
                };
                r2(a).total_cmp(&r2(b))
            })
            .unwrap_or(0);
        // kiln patch k80: with motion blur that is the last sample (the middle of the shutter): it swaps jitters.
        let last_i = kiln_n.max(1) - 1;
        let jitter_index = move |i: u32| match part {
            Some(_) if i == last_i => near_i,
            Some(_) if i == near_i => last_i,
            _ => i,
        };
        let use_kiln_fxaa = use_kiln_fxaa && kiln_n == 1;
        // kiln patch k34: the one-sample preview gets EEVEE's film reconstruction as a spatial filter.
        let use_kiln_film = kiln_n == 1 && !use_metal_sr && session.kiln_preview_filter > 1e-3;
        if use_kiln_film {
            session.ensure_kiln_film(ctx, ow, oh)?;
        }
        // kiln patch k140: with motion blur, flat or blurred tiles get the first of every `few_stride` samples and the last
        // one; each then stands for up to that many poses and is smeared over them, 32 px at most: nothing may go farther.
        // Only for a moving camera, whose motion the tiles tell (`kiln_mb_px` knows none for rays from a table), and not
        // where samples read the one before (traced reflections) or other kernels write the G-buffer first.
        let steady = session.kiln_travel.filter(|_| part.is_some() && fp.opts[2] != 3 && !kiln_ssr && !kiln_la_on && mat_graphs == 0);
        let few_stride = kiln_few_stride(kiln_n);
        let few = steady.filter(|px| few_stride > 1 && px * few_stride as f32 <= 32.0 * kiln_n as f32).and(kiln_few_limits());
        let few_on = few.is_some();
        let every_tile = move |i: u32| !few_on || i % few_stride == 0 || i == last_i;
        // How many poses a sample stands for in a tile that gets only a few: those nearer to it than to the others.
        let slices: Vec<f32> = if few_on && part.unwrap_or(0) == 0 {
            let pose = |i: u32| ((i + kiln_n / 2 + 1) % kiln_n.max(1)) as i32;
            let some: Vec<u32> = (0..kiln_n).filter(|&i| every_tile(i)).collect();
            let mut s = vec![0.0f32; kiln_n as usize];
            for i in 0..kiln_n {
                let far = |&&j: &&u32| (pose(j) - pose(i)).abs();
                let d = some.iter().map(|j| far(&j)).min().unwrap_or(0);
                let near: Vec<&u32> = some.iter().filter(|j| far(j) == d).collect();
                for &&j in &near {
                    s[j as usize] += 1.0 / near.len() as f32;
                }
            }
            s
        } else {
            vec![1.0; kiln_n as usize]
        };
        if let Some([step, radius]) = few {
            session.ensure_kiln_few(ctx, rw, rh)?;
            let dof = !use_metal_sr && fp.lens[0] > 0.0 && fp.lens[1] > 0.0;
            if let Some(f) = session.kiln_few.as_mut().filter(|_| part.unwrap_or(0) == 0) {
                f.params.as_mut_slice::<u32>(12).copy_from_slice(&[
                    rw,
                    rh,
                    kiln_n,
                    0,
                    0,
                    dof as u32,
                    (0.02 / 2.0f32.powf(cfg.exposure_ev)).to_bits(),
                    slices.iter().fold(1.0f32, |a, &b| a.max(b)).to_bits(),
                    step.to_bits(),
                    radius.to_bits(),
                    steady.unwrap_or(0.0).to_bits(),
                    0,
                ]);
            }
        }
        // kiln patch k142: the see-through pass meets all that the velocity ray does (one traversal) and writes the velocity too
        let vel_too = kiln_blend
            && !scene.kiln_splats
            && mat_graphs == 0
            && !kiln_la_on
            && gpu_scene.has_alpha_mask
            && fp.opts[0] & (frame::BLEND_OVERLAP | frame::PARTICLES) == frame::BLEND_OVERLAP;
        if kiln_n > 1 {
            session.ensure_kiln_accum(ctx, rw, rh, kiln_n)?;
            if let Some(acc) = session.kiln_accum.as_mut().filter(|_| part.unwrap_or(0) == 0) {
                for (i, buf) in (0..kiln_n).zip(acc.params.iter_mut()) {
                    buf.as_mut_slice::<u32>(8).copy_from_slice(&[
                        rw,
                        rh,
                        i,
                        kiln_n,
                        few_on as u32,
                        !every_tile(i) as u32,
                        slices[i as usize].to_bits(),
                        0,
                    ]);
                }
            }
            if let Some(acc) = session.kiln_accum.as_mut() {
                for (i, buf) in acc.fps.iter_mut().enumerate() {
                    if part.is_some_and(|p| p as usize != i) {
                        continue;
                    }
                    let k = jitter_index(i as u32) + 1;
                    let mut fpi = build_frame_params(
                        &scene.camera,
                        &rt_cfg,
                        gpu_scene.root_node,
                        gpu_scene.num_lights,
                        gpu_scene.has_transmissive,
                        gpu_scene.has_alpha_mask,
                        gpu_scene.has_area_lights,
                        session.frame_idx.wrapping_add(i as _),
                        kiln_film_jitter(k, session.kiln_film_filter),
                        part_cam.as_ref().or(session.prev_cam.as_ref()),
                        0.0,
                        false,
                    );
                    fpi.dims_spp_bounces[2] = kiln_n; // kiln patch k121
                    // DOF comes from the k11 post filter (EEVEE's default), so samples keep a pinhole camera.
                    let scene_bits = frame::TRANSMISSIVE | frame::ALPHA_MASK | frame::AREA_LIGHTS;
                    fpi.opts[0] |= fp.opts[0] & !scene_bits;
                    if i > 0 && kiln_ssr {
                        fpi.opts[0] |= frame::SSR_HISTORY; // feedback from this render's previous sample
                    }
                    if !every_tile(i as u32) {
                        fpi.opts[0] |= frame::FEW;
                    }
                    // kiln patch k142: only the last sample leaves a history, and with motion blur each keeps its hits.
                    if i as u32 != last_i && !kiln_ssr {
                        fpi.opts[0] |= frame::NO_HISTORY;
                    }
                    // (splats in front of a surface change its distance)
                    if part.is_some() && mat_graphs == 0 && !kiln_la_on && !scene.kiln_splats {
                        fpi.opts[0] |= frame::KEEP_HIT;
                        if vel_too {
                            fpi.opts[0] |= frame::VEL_TOO;
                        }
                    }
                    fpi.aperture_scale[2] = fp.aperture_scale[2];
                    fpi.aperture_scale[3] = fp.aperture_scale[3];
                    // kiln patch k140: the first pose is drawn to see what the tiles need, then as the others where they need all
                    if let Some(f) = session.kiln_few.as_mut().filter(|_| few_on && i == 0) {
                        let mut look = fpi;
                        look.opts[0] |= frame::SPREAD;
                        look.shift_jit[2..].fill(0.0);
                        f.look.as_mut_slice::<GpuFrameParams>(1)[0] = look;
                        fpi.opts[0] |= frame::FEW;
                    }
                    buf.as_mut_slice::<GpuFrameParams>(1)[0] = fpi;
                }
            }
        }
        // kiln patch k81: smear each pose's sample over its slice of the shutter.
        if part.is_some() {
            session.ensure_kiln_mb(ctx, rw, rh)?;
        }
        // kiln patch k11: post-process DOF when the camera has an aperture (after accumulation, before bloom).
        let kiln_dof = !use_metal_sr && fp.lens[0] > 0.0 && fp.lens[1] > 0.0;
        if kiln_dof {
            session.ensure_kiln_dof(ctx, rw, rh)?;
            if let Some(d) = session.kiln_dof.as_mut() {
                // kiln patch k93: orthographic cameras, panoramas and shifted frames too
                let half = match scene.camera.projection {
                    jolteon_ir::CameraProjection::Orthographic { ortho_scale } => 0.5 * ortho_scale,
                    _ => fp.cam_right_hw[3],
                };
                d.coc_params.as_mut_slice::<u32>(12)[4..12].copy_from_slice(&[
                    fp.lens[0].to_bits(),
                    fp.lens[1].to_bits(),
                    half.to_bits(),
                    fp.cam_up_hh[3].to_bits(),
                    32.0f32.to_bits(),
                    fp.opts[2],
                    scene.camera.shift_x.to_bits(),
                    scene.camera.shift_y.to_bits(),
                ]);
                if let Some(f) = session.kiln_few.as_mut().filter(|_| few_on && part.unwrap_or(0) == 0) {
                    f.coc.as_mut_slice::<u32>(12).copy_from_slice(d.coc_params.as_slice::<u32>(12));
                }
                d.tile_params.as_mut_slice::<u32>(8)[4..7].copy_from_slice(&[
                    scene.camera.aperture_blades,
                    scene.camera.aperture_rotation.to_bits(),
                    fp.aperture_scale[0].to_bits(),
                ]);
            }
        }

        let pp = GpuPostParams {
            dims: [rw, rh, ow, oh],
            tone_opts: [
                2.0f32.powf(cfg.exposure_ev),
                cfg.rt_sharpen,
                if cfg.transparent_bg { 1.0 } else { 0.0 },
                tonemap_to_u32(cfg.tonemap),
            ],
        };
        session.pp_buf.as_mut_slice::<GpuPostParams>(1)[0] = pp;

        // kiln patch k39: the traced-reflection feedback buffer (history as a stand-in when k39 is off).
        let ssr_buf = match (kiln_ssr, session.kiln_ssr_buf.as_ref()) {
            (true, Some((b, _))) => b,
            _ => &session.history_buf,
        };
        let args1: [Arg<'_>; 19] = [
            Arg::Accel(&gpu_scene.accel),
            Arg::Buffer(&gpu_scene.verts),
            Arg::Buffer(&gpu_scene.tri_indices),
            Arg::Buffer(&gpu_scene.tri_mats),
            Arg::Buffer(&gpu_scene.instances),
            Arg::Buffer(&gpu_scene.materials),
            Arg::Buffer(&gpu_scene.tex_descs),
            Arg::Buffer(&gpu_scene.tex_pixels),
            Arg::Buffer(&gpu_scene.lights),
            Arg::Buffer(&gpu_scene.env_header),
            Arg::Buffer(&gpu_scene.env_pixels),
            Arg::Buffer(&session.fp_buf),
            Arg::Buffer(&session.out_buf),
            Arg::Buffer(&session.history_buf),
            Arg::Buffer(&session.mv_buf),
            Arg::Buffer(&gpu_scene.shader_ops),
            Arg::Buffer(&session.shadow_vis_a),
            Arg::Buffer(&session.direct_unocc),
            Arg::Buffer(ssr_buf),
        ];
        let ssr_copy_args: [Arg<'_>; 3] =
            [Arg::Buffer(&session.fp_buf), Arg::Buffer(&session.out_buf), Arg::Buffer(ssr_buf)];
        let ssr_copy = if kiln_ssr { session.kiln_ssr_copy.as_ref() } else { None };
        let sd1_args: [Arg<'_>; 7] = [
            Arg::Buffer(&session.sd_np1),
            Arg::Buffer(&session.out_buf),
            Arg::Buffer(&session.shadow_vis_a),
            Arg::Buffer(&session.shadow_vis_b),
            Arg::Buffer(&session.direct_unocc),
            Arg::Buffer(&session.shadow_vis_a),
            Arg::Buffer(&session.history_buf),
        ];
        let sd2_args: [Arg<'_>; 7] = [
            Arg::Buffer(&session.sd_np2),
            Arg::Buffer(&session.out_buf),
            Arg::Buffer(&session.shadow_vis_b),
            Arg::Buffer(&session.shadow_vis_a),
            Arg::Buffer(&session.direct_unocc),
            Arg::Buffer(&session.shadow_vis_a),
            Arg::Buffer(&session.history_buf),
        ];

        let mut sd_mid_args = sd2_args;
        sd_mid_args[0] = Arg::Buffer(&session.sd_mid);

        let pso_rt = ctx.pso_fast(scene, (rw * rh) as usize)?;
        let pso_sd = if gpu_scene.num_lights > 0 && cfg.denoise != DenoiseMode::Off {
            Some(ctx.pso_shadow_denoise()?)
        } else {
            None
        };
        let mut kiln_linear = session.kiln_linear.take(); // kiln patch e01 (put back below)
        let t_gpu0 = Instant::now();
        if use_metal_sr {
            let pso_sr_analysis = ctx.pso_sr_analysis()?;
            let pso_sr_resolve = ctx.pso_sr_resolve()?;
            let pso_copy_prev_nd = ctx.pso_copy_prev_nd()?;
            let pso_tonemap_cas_sr = ctx.pso_tonemap_cas_sr()?;
            session.np_buf.as_mut_slice::<GpuNeuralParams>(1)[0] = GpuNeuralParams {
                dims: [rw, rh, ow, oh],
                jit_flags: [jit.0, jit.1, if session.frame_idx == 0 { 1.0 } else { 0.0 }, 0.0],
            };
            let (prev_h, curr_h) = if session.ping_pong {
                (&session.sr_hist_b, &session.sr_hist_a)
            } else {
                (&session.sr_hist_a, &session.sr_hist_b)
            };
            let sr1: [Arg<'_>; 10] = [
                Arg::Buffer(&session.np_buf),
                Arg::Buffer(&ctx.sr_weights),
                Arg::Buffer(&session.out_buf),
                Arg::Buffer(&session.mv_buf),
                Arg::Buffer(prev_h),
                Arg::Buffer(&session.prev_nd_buf),
                Arg::Buffer(&session.sr_ctrl0),
                Arg::Buffer(&session.sr_ctrl1),
                Arg::Buffer(&session.sr_ycc_m1),
                Arg::Buffer(&session.sr_ycc_sig),
            ];
            let sr2: [Arg<'_>; 10] = [
                Arg::Buffer(&session.np_buf),
                Arg::Buffer(&session.out_buf),
                Arg::Buffer(&session.mv_buf),
                Arg::Buffer(&session.sr_ctrl0),
                Arg::Buffer(&session.sr_ctrl1),
                Arg::Buffer(&session.sr_ycc_m1),
                Arg::Buffer(&session.sr_ycc_sig),
                Arg::Buffer(prev_h),
                Arg::Buffer(&session.prev_nd_buf),
                Arg::Buffer(curr_h),
            ];
            let cp: [Arg<'_>; 3] = [
                Arg::Buffer(&session.np_buf),
                Arg::Buffer(&session.out_buf),
                Arg::Buffer(&session.prev_nd_buf),
            ];
            let tm: [Arg<'_>; 4] = [
                Arg::Buffer(curr_h),
                Arg::Buffer(&session.pp_buf),
                Arg::Buffer(&session.rgba8_buf),
                Arg::Buffer(ctx.tonemap_lut(cfg)?),
            ];
            if let Some(sd) = pso_sd {
                ctx.queue.dispatch_2d_chain_sync(&[
                    (pso_rt, &args1, rw as usize, rh as usize),
                    (sd, &sd1_args, rw as usize, rh as usize),
                    (sd, &sd2_args, rw as usize, rh as usize),
                    (pso_sr_analysis, &sr1, rw as usize, rh as usize),
                    (pso_sr_resolve, &sr2, ow as usize, oh as usize),
                    (pso_copy_prev_nd, &cp, rw as usize, rh as usize),
                    (pso_tonemap_cas_sr, &tm, ow as usize, oh as usize),
                ])?;
            } else {
                ctx.queue.dispatch_2d_chain_sync(&[
                    (pso_rt, &args1, rw as usize, rh as usize),
                    (pso_sr_analysis, &sr1, rw as usize, rh as usize),
                    (pso_sr_resolve, &sr2, ow as usize, oh as usize),
                    (pso_copy_prev_nd, &cp, rw as usize, rh as usize),
                    (pso_tonemap_cas_sr, &tm, ow as usize, oh as usize),
                ])?;
            }
            session.ping_pong = !session.ping_pong;
        } else {
            let pso_tonemap_cas = ctx.pso_tonemap_cas()?;
            let fx = if use_kiln_fxaa { session.kiln_fxaa.as_ref() } else { None };
            // kiln patch k34: tonemap -> [FXAA] -> [preview filter] -> rgba8_buf.
            let film = if use_kiln_film { session.kiln_film.as_ref() } else { None };
            let post_out = film.map(|f| &f.src).unwrap_or(&session.rgba8_buf);
            let args2: [Arg<'_>; 4] = [
                Arg::Buffer(&session.out_buf),
                Arg::Buffer(&session.pp_buf),
                Arg::Buffer(fx.map(|f| &f.src).unwrap_or(post_out)),
                Arg::Buffer(ctx.tonemap_lut(cfg)?),
            ];
            let fx_args: Option<[Arg<'_>; 3]> =
                fx.map(|f| [Arg::Buffer(&f.src), Arg::Buffer(&f.params), Arg::Buffer(post_out)]);
            let film_args: Option<[Arg<'_>; 3]> =
                film.map(|f| [Arg::Buffer(&f.src), Arg::Buffer(&f.params), Arg::Buffer(&session.rgba8_buf)]);
            let tr_pso = if kiln_blend { session.kiln_transparent.as_ref().map(|t| &t.1) } else { None };
            // kiln patch k142: with motion blur the see-through pass also writes the velocity
            let vel_too = part.is_some() && vel_too;
            let none = Arg::Buffer(&session.fp_buf);
            let (prev_inst, prev_pos) = gpu_scene.kiln_prev.as_ref().map_or((none, none), |(i, p)| (Arg::Buffer(i), Arg::Buffer(p)));
            let (vel, hdr) = session.kiln_mb.as_ref().map_or((none, none), |m| (Arg::Buffer(&m.vel), Arg::Buffer(&m.hdr)));
            let tr_args: [Arg<'_>; 18] = [
                Arg::Accel(&gpu_scene.accel),
                Arg::Buffer(&gpu_scene.verts),
                Arg::Buffer(&gpu_scene.tri_indices),
                Arg::Buffer(&gpu_scene.tri_mats),
                Arg::Buffer(&gpu_scene.instances),
                Arg::Buffer(&gpu_scene.materials),
                Arg::Buffer(&gpu_scene.tex_descs),
                Arg::Buffer(&gpu_scene.tex_pixels),
                Arg::Buffer(&gpu_scene.lights),
                Arg::Buffer(&gpu_scene.env_header),
                Arg::Buffer(&gpu_scene.env_pixels),
                Arg::Buffer(&session.fp_buf),
                Arg::Buffer(&session.out_buf),
                Arg::Buffer(&gpu_scene.shader_ops),
                prev_inst,
                prev_pos,
                vel,
                hdr,
            ];
            // kiln patch k11: CoC -> tile max -> gather, on the (accumulated) HDR beauty.
            let mut dof_steps: Vec<(&ComputePipeline, [Arg<'_>; 3], usize, usize)> = Vec::new();
            let mut dof_gather: Option<(&ComputePipeline, [Arg<'_>; 4], usize, usize)> = None;
            if let Some(d) = if kiln_dof { session.kiln_dof.as_ref() } else { None } {
                let (tw, th) = (d.w.div_ceil(16) as usize, d.h.div_ceil(16) as usize);
                dof_steps.push((
                    &d.coc,
                    [Arg::Buffer(&session.out_buf), Arg::Buffer(&d.coc_params), Arg::Buffer(&d.prep)],
                    d.w as usize,
                    d.h as usize,
                ));
                dof_steps.push((
                    &d.tile,
                    [Arg::Buffer(&d.prep), Arg::Buffer(&d.tile_params), Arg::Buffer(&d.tiles)],
                    tw,
                    th,
                ));
                dof_gather = Some((
                    &d.gather,
                    [
                        Arg::Buffer(&d.prep),
                        Arg::Buffer(&d.tile_params),
                        Arg::Buffer(&session.out_buf),
                        Arg::Buffer(&d.tiles),
                    ],
                    d.w as usize,
                    d.h as usize,
                ));
            }
            let mut bloom_steps: Vec<(&ComputePipeline, [Arg<'_>; 3], usize, usize)> = Vec::new();
            let mut bloom_apply: Option<(&ComputePipeline, [Arg<'_>; 4], usize, usize)> = None;
            if let Some(b) = if kiln_glare.is_some() { session.kiln_bloom.as_ref() } else { None } {
                let lv = &b.levels;
                let dims = |i: usize| (lv[i].1 as usize, lv[i].2 as usize);
                let (w0, h0) = dims(0);
                bloom_steps.push((
                    &b.pre,
                    [Arg::Buffer(&session.out_buf), Arg::Buffer(&b.pre_params), Arg::Buffer(&lv[0].0)],
                    w0,
                    h0,
                ));
                for i in 1..lv.len() {
                    let (dw, dh) = dims(i);
                    bloom_steps.push((
                        &b.down,
                        [Arg::Buffer(&lv[i - 1].0), Arg::Buffer(&b.down_params[i - 1]), Arg::Buffer(&lv[i].0)],
                        dw,
                        dh,
                    ));
                }
                for i in (1..lv.len() - 1).rev() {
                    let (bw, bh) = dims(i);
                    bloom_steps.push((
                        &b.up,
                        [Arg::Buffer(&lv[i + 1].0), Arg::Buffer(&b.up_params[i]), Arg::Buffer(&lv[i].0)],
                        bw,
                        bh,
                    ));
                }
                bloom_apply = Some((
                    &b.apply,
                    [
                        Arg::Buffer(&lv[0].0),
                        Arg::Buffer(&b.apply_params),
                        Arg::Buffer(&session.out_buf),
                        Arg::Buffer(&lv[lv.len().min(2) - 1].0),
                    ],
                    w0,
                    h0,
                ));
            }
            // kiln patch k43: Line Art edges -> draw, after the transparent pass of each sample.
            let la_res = if kiln_la_on { session.kiln_la.as_ref() } else { None };
            let la_args: Option<([Arg<'_>; 4], [Arg<'_>; 3])> = la_res.map(|r| {
                (
                    [
                        Arg::Buffer(&session.fp_buf),
                        Arg::Buffer(&session.out_buf),
                        Arg::Buffer(&r.params),
                        Arg::Buffer(&r.edges),
                    ],
                    [Arg::Buffer(&r.params), Arg::Buffer(&r.edges), Arg::Buffer(&session.out_buf)],
                )
            });
            // kiln patch k10: final quality runs realtime -> shadow denoise -> transparent -> accumulate per
            // sample, each sample with its own frame params; the last accumulate writes the mean beauty.
            let acc = if kiln_n > 1 { session.kiln_accum.as_ref() } else { None };
            let mut acc_rt: Vec<[Arg<'_>; 19]> = Vec::new();
            let mut acc_tr: Vec<[Arg<'_>; 18]> = Vec::new();
            let mut acc_sum: Vec<[Arg<'_>; 3]> = Vec::new();
            if let Some(a) = acc {
                for (fpb, prm) in a.fps.iter().zip(&a.params) {
                    let mut r = args1;
                    r[11] = Arg::Buffer(fpb);
                    acc_rt.push(r);
                    let mut t = tr_args;
                    t[11] = Arg::Buffer(fpb);
                    acc_tr.push(t);
                    acc_sum.push([Arg::Buffer(&session.out_buf), Arg::Buffer(prm), Arg::Buffer(&a.acc)]);
                }
            }
            let (rwu, rhu) = (rw as usize, rh as usize);
            // kiln patch k53: the passes kernel runs after the realtime pass of the sample nearest the pixel centre.
            let pass_res = if kiln_passes { session.kiln_passes_res.as_ref() } else { None };
            let pass_i = (if part.is_some() { last_i } else { near_i }) as usize;
            let pass_args: Option<[Arg<'_>; 3]> = pass_res.map(|(_, b, _)| {
                let fpb = acc.map(|a| &a.fps[pass_i]).unwrap_or(&session.fp_buf);
                [Arg::Buffer(fpb), Arg::Buffer(&session.out_buf), Arg::Buffer(b)]
            });
            let kiln_lin_back; // kiln patch e01
            // kiln patch k81: velocity -> tile maximum -> smear + accumulate [-> resolve] of this pose's sample.
            type MbArgs<'a> = ([Arg<'a>; 14], [Arg<'a>; 3], [Arg<'a>; 6], [Arg<'a>; 3]);
            let mb_args: Option<MbArgs<'_>> = match (part, acc, session.kiln_mb.as_ref(), gpu_scene.kiln_prev.as_ref()) {
                (Some(p), Some(a), Some(m), Some((inst, pos))) => {
                    let prm = Arg::Buffer(&a.params[p as usize]);
                    Some((
                        [
                            Arg::Accel(&gpu_scene.accel),
                            Arg::Buffer(&gpu_scene.verts),
                            Arg::Buffer(&gpu_scene.tri_indices),
                            Arg::Buffer(&gpu_scene.tri_mats),
                            Arg::Buffer(&gpu_scene.instances),
                            Arg::Buffer(&gpu_scene.materials),
                            Arg::Buffer(&gpu_scene.tex_descs),
                            Arg::Buffer(&gpu_scene.tex_pixels),
                            Arg::Buffer(&a.fps[p as usize]),
                            Arg::Buffer(inst),
                            Arg::Buffer(pos),
                            Arg::Buffer(&m.vel),
                            Arg::Buffer(&session.out_buf),
                            Arg::Buffer(&m.hdr),
                        ],
                        [prm, Arg::Buffer(&m.vel), Arg::Buffer(&m.tiles)],
                        [
                            prm,
                            Arg::Buffer(&session.out_buf),
                            Arg::Buffer(&m.vel),
                            Arg::Buffer(&m.tiles),
                            Arg::Buffer(&a.acc),
                            Arg::Buffer(&m.hdr),
                        ],
                        [prm, Arg::Buffer(&a.acc), Arg::Buffer(&session.out_buf)],
                    ))
                }
                _ => None,
            };
            // kiln patch k140: the first pose shows which tiles need every sample.
            type FewArgs<'a> = ([Arg<'a>; 5], [Arg<'a>; 4], [[[Arg<'a>; 7]; 2]; 3]);
            let few_res = if few_on { session.kiln_few.as_ref() } else { None };
            let few_args: Option<FewArgs<'_>> = few_res.zip(session.kiln_mb.as_ref()).map(|(f, m)| {
                let prm = Arg::Buffer(&f.params);
                let tiles = Arg::Buffer(&m.tiles);
                let dof = if kiln_dof { session.kiln_dof.as_ref() } else { None };
                let sd = |k: usize| {
                    let (mut one, mut two) = (sd1_args, sd2_args);
                    one[0] = Arg::Buffer(&f.sd[k][0]);
                    two[0] = Arg::Buffer(&f.sd[k][1]);
                    [one, two]
                };
                (
                    [
                        prm,
                        Arg::Buffer(&session.out_buf),
                        Arg::Buffer(&session.shadow_vis_a),
                        tiles,
                        dof.map_or(prm, |_| Arg::Buffer(&f.coc)),
                    ],
                    [prm, Arg::Buffer(&session.out_buf), tiles, Arg::Buffer(&m.vel)],
                    [sd(0), sd(1), sd(2)],
                )
            });
            // The first pose twice: as `KilnFew::look` for all tiles, then as every other sample for those that need them all.
            let look_args = few_res.zip(mb_args.as_ref()).map(|(f, (v, ..))| {
                let (mut rt, mut tr, mut v) = (args1, tr_args, *v);
                rt[11] = Arg::Buffer(&f.look);
                tr[11] = Arg::Buffer(&f.look);
                v[8] = Arg::Buffer(&f.look);
                (rt, tr, v)
            });
            let few_passes = few_res.zip(few_args.as_ref()).map(|(f, (m, d, _))| {
                let (tw, th) = (rwu.div_ceil(16), rhu.div_ceil(16));
                [(&f.measure, &m[..], tw, th), (&f.decide, &d[..], tw, th)]
            });
            let mut passes: Vec<(&ComputePipeline, &[Arg<'_>], usize, usize)> = Vec::new();
            if let Some(a) = acc {
                for i in 0..acc_rt.len() {
                    if part.is_some_and(|p| p as usize != i) {
                        continue;
                    }
                    if let (0, Some((rt, tr, v)), Some((_, t, ..)), Some(m)) = (i, look_args.as_ref(), mb_args.as_ref(), session.kiln_mb.as_ref()) {
                        passes.push((pso_rt, &rt[..], rwu, rhu));
                        if let Some(sd) = pso_sd {
                            passes.push((sd, &sd1_args[..], rwu, rhu));
                            passes.push((sd, &sd_mid_args[..], rwu, rhu));
                        }
                        if let Some(p) = tr_pso {
                            passes.push((p, &tr[..], rwu, rhu));
                        }
                        if !vel_too {
                            passes.push((&m.velocity, &v[..], rwu, rhu));
                        }
                        passes.push((&m.tile, &t[..], rwu.div_ceil(16), rhu.div_ceil(16)));
                        passes.extend(few_passes.into_iter().flatten());
                    }
                    passes.push((pso_rt, &acc_rt[i][..], rwu, rhu));
                    if let (true, Some((pp, _, _)), Some(pa)) = (i == pass_i, pass_res, pass_args.as_ref()) {
                        passes.push((pp, &pa[..], rwu, rhu));
                    }
                    if let Some(sd) = pso_sd {
                        let last = i as u32 == last_i;
                        let (one, two) = match few_args.as_ref() {
                            Some((_, _, v)) => {
                                let v = &v[if last { 2 } else { (i == 0 || !every_tile(i as u32)) as usize }];
                                (&v[0], &v[1])
                            }
                            _ if last || kiln_ssr => (&sd1_args, &sd2_args),
                            _ => (&sd1_args, &sd_mid_args),
                        };
                        passes.push((sd, &one[..], rwu, rhu));
                        passes.push((sd, &two[..], rwu, rhu));
                    }
                    if let Some(c) = ssr_copy {
                        passes.push((c, &ssr_copy_args[..], rwu, rhu));
                    }
                    if let Some(tr) = tr_pso {
                        passes.push((tr, &acc_tr[i][..], rwu, rhu));
                    }
                    if let (Some(r), Some((ea, da))) = (la_res, la_args.as_ref()) {
                        passes.push((&r.edges_pso, &ea[..], rwu, rhu));
                        passes.push((&r.draw_pso, &da[..], rwu, rhu));
                    }
                    if let (Some((v, t, c, r)), Some(m)) = (mb_args.as_ref(), session.kiln_mb.as_ref()) {
                        if !vel_too {
                            passes.push((&m.velocity, &v[..], rwu, rhu));
                        }
                        passes.push((&m.tile, &t[..], rwu.div_ceil(16), rhu.div_ceil(16)));
                        passes.push((&m.accum, &c[..], rwu, rhu));
                        if i + 1 == acc_rt.len() {
                            passes.push((&m.resolve, &r[..], rwu, rhu));
                        }
                        continue;
                    }
                    passes.push((&a.pso, &acc_sum[i][..], rwu, rhu));
                }
            } else {
                passes.push((pso_rt, &args1[..], rwu, rhu));
                if let (Some((pp, _, _)), Some(pa)) = (pass_res, pass_args.as_ref()) {
                    passes.push((pp, &pa[..], rwu, rhu));
                }
                if let Some(sd) = pso_sd {
                    passes.push((sd, &sd1_args[..], rwu, rhu));
                    passes.push((sd, &sd2_args[..], rwu, rhu));
                }
                if let Some(c) = ssr_copy {
                    passes.push((c, &ssr_copy_args[..], rwu, rhu));
                }
                if let Some(tr) = tr_pso {
                    passes.push((tr, &tr_args[..], rwu, rhu));
                }
                if let (Some(r), Some((ea, da))) = (la_res, la_args.as_ref()) {
                    passes.push((&r.edges_pso, &ea[..], rwu, rhu));
                    passes.push((&r.draw_pso, &da[..], rwu, rhu));
                }
            }
            // kiln patch k80: a pose before the last one ends here.
            if part.is_some_and(|p| p != last_i) {
                // kiln patch k142: with nothing but the camera moving every sample has all it reads in its own buffers
                if steady.is_some() {
                    ctx.queue.dispatch_2d_chain_later(&passes)?;
                } else {
                    ctx.queue.dispatch_2d_chain_sync(&passes)?;
                }
                session.kiln_linear = kiln_linear; // e01: the last pose calls the hook
                session.last_gpu_ms = t_gpu0.elapsed().as_secs_f64() * 1000.0;
                session.kiln_ssr_valid = kiln_ssr;
                return Ok(Vec::new());
            }
            for (p, a, w, h) in &dof_steps {
                passes.push((p, &a[..], *w, *h));
            }
            if let Some((p, a, w, h)) = &dof_gather {
                passes.push((p, &a[..], *w, *h));
            }
            // kiln patch e01: the caller's compositor on the final linear beauty.
            if let Some(k) = kiln_linear.as_mut() {
                let r = k.prepare(ctx, rw, rh)?;
                let out = r.out_args(&session.out_buf);
                passes.push((&r.out, &out[..], rwu, rhu));
                ctx.queue.dispatch_2d_chain_sync(&passes)?;
                let r = k.run(pass_res.map(|(_, b, n)| b.as_slice::<[f32; 4]>(*n)))?;
                kiln_lin_back = r.back_args(&session.out_buf);
                passes = vec![(&r.back, &kiln_lin_back[..], rwu, rhu)];
            }
            for (p, a, w, h) in &bloom_steps {
                passes.push((p, &a[..], *w, *h));
            }
            if let Some((p, a, w, h)) = &bloom_apply {
                passes.push((p, &a[..], *w, *h));
            }
            passes.push((pso_tonemap_cas, &args2[..], ow as usize, oh as usize));
            if let (Some(f), Some(a)) = (fx, fx_args.as_ref()) {
                passes.push((&f.pso, &a[..], ow as usize, oh as usize));
            }
            if let (Some(f), Some(a)) = (film, film_args.as_ref()) {
                passes.push((&f.pso, &a[..], ow as usize, oh as usize));
            }
            ctx.queue.dispatch_2d_chain_sync(&passes)?;
            // kiln patch k53: read the passes back.
            if let Some((_, b, n)) = pass_res {
                session.kiln_passes_out = Some((rw, rh, b.as_slice::<[f32; 4]>(*n).to_vec()));
            }
        }

        session.kiln_linear = kiln_linear;
        session.last_gpu_ms = t_gpu0.elapsed().as_secs_f64() * 1000.0;
        let t_rb0 = Instant::now();
        let rgba8 = session.rgba8_buf.as_slice::<u8>((ow * oh * 4) as usize).to_vec();
        session.last_readback_ms = t_rb0.elapsed().as_secs_f64() * 1000.0;
        session.prev_cam = Some(scene.camera.clone());
        session.frame_idx = session.frame_idx.wrapping_add(1);
        session.kiln_ssr_valid = kiln_ssr;
        Ok(rgba8)
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
mod imp {
    use jolteon_bvh::SceneBvh;
    use jolteon_cpu::env::BakedEnv;
    use jolteon_cpu::RenderOutput;
    use jolteon_ir::{RenderConfig, Scene};

    pub const BACKEND_NAME: &str = "unavailable";
    pub struct GpuContext;
    impl GpuContext {
        pub fn new() -> Result<Self, String> {
            Err("No GPU backend for this operating system (falling back to Tier 1 CPU)".into())
        }
        pub fn new_with_weights(_sr: Option<&[u8]>, _rr: Option<&[u8]>) -> Result<Self, String> {
            Err("No GPU backend for this operating system (falling back to Tier 1 CPU)".into())
        }
        pub fn device_name(&self) -> &str { "none" }
    }

    pub struct GpuUploadedScene;
    impl GpuUploadedScene {
        pub fn upload_scene(
            _ctx: &GpuContext,
            _scene: &Scene,
            _env: &BakedEnv,
            _include_hulls: bool,
            _lod_level: u8,
        ) -> Result<Self, String> {
            Err("No GPU backend for this operating system".into())
        }

        pub fn upload(_ctx: &GpuContext, _scene: &Scene, _bvh: &SceneBvh, _env: &BakedEnv) -> Result<Self, String> {
            Err("No GPU backend for this operating system".into())
        }
    }

    pub struct GpuRealtimeSession;
    impl GpuRealtimeSession {
        pub fn new(_ctx: &GpuContext, _w: u32, _h: u32, _nl: usize) -> Result<Self, String> {
            Err("No GPU backend for this operating system".into())
        }
    }

    pub fn render_scene_gpu(_ctx: &GpuContext, _scene: &Scene, _cfg: &RenderConfig) -> Result<RenderOutput, String> {
        Err("No GPU backend for this operating system".into())
    }

    pub fn render_realtime_step_gpu(
        _ctx: &GpuContext,
        _gpu_scene: &GpuUploadedScene,
        _scene: &Scene,
        _cfg: &RenderConfig,
        _session: &mut GpuRealtimeSession,
    ) -> Result<Vec<u8>, String> {
        Err("No GPU backend for this operating system".into())
    }
}

pub use imp::{
    render_realtime_step_gpu, render_scene_gpu, GpuContext, GpuRealtimeSession, GpuUploadedScene, BACKEND_NAME,
};
// kiln patch k02/k03: resident scenes, GPU deformation and one-shot renders of an uploaded scene.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub use imp::{
    render_scene_gpu_uploaded, render_scene_gpu_uploaded_glare, DeformInput, DeformMesh, LinearFrame, LinearHook,
    KilnRoom, MeshCopy, ResidentScene, StrandView,
};
// kiln patch k80: motion blur.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub use imp::{smear_asked, smear_poses};
pub use imp::{kiln_motion_split, RawHook, render_realtime_motion_gpu, render_scene_gpu_motion, GlareHook, KilnMotion};
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub use imp::{CardFrame, CardHook};
// kiln patch m04: whether a render waits for its kernels.
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "windows"))]
pub use imp::kiln_warm;
#[cfg(any(target_os = "linux", target_os = "windows"))]
pub use vulkan::KilnVulkan;

// kiln patch k217
#[cfg(target_os = "macos")]
pub use metal_ffi::Sent;
/// kiln patch k217: what a library gave to the card, to ask how it ended. Only Metal has something to say that OIDN and wgpu keep to
/// themselves; on Vulkan and CUDA they tell.
#[cfg(not(target_os = "macos"))]
pub struct Sent;

#[cfg(not(target_os = "macos"))]
impl Sent {
    pub fn by<T>(f: impl FnOnce() -> T) -> (T, Sent) {
        (f(), Sent)
    }

    pub fn ended(self) -> Result<(), String> {
        Ok(())
    }

    #[doc(hidden)]
    pub fn runs(&self) -> usize {
        0
    }
}

/// kiln patch k111: hand freed memory back to the system. macOS leaves it with the process until it is asked for; elsewhere
/// this does nothing.
pub fn give_back_memory() {
    #[cfg(target_os = "macos")]
    {
        extern "C" {
            fn malloc_zone_pressure_relief(zone: *mut std::ffi::c_void, goal: usize) -> usize;
        }
        // SAFETY: a null zone means all zones and a goal of 0 as much as can be; only free pages are given back
        unsafe { malloc_zone_pressure_relief(std::ptr::null_mut(), 0) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jolteon_bvh::{Bvh4Node, SceneBvh, Tri4SoA};
    use jolteon_cpu::env::BakedEnv;
    use jolteon_cpu::fixtures::{make_sphere, make_studio_cyclorama};
    use jolteon_ir::{kelvin_to_rgb, Light, Material, OpenPbrParams, RenderConfig, RenderEngineKind, Scene, SceneObject, Vec3};

    fn make_test_scene() -> Scene {
        let mut scene = Scene::default();
        let mat_cyc = scene.materials.len() as u32;
        let mut p_cyc = OpenPbrParams::default();
        p_cyc.base_color = [0.22, 0.23, 0.25];
        p_cyc.specular_roughness = 0.85;
        scene.materials.push(Material::from_pbr("cyc", p_cyc));

        let mat_gold = scene.materials.len() as u32;
        let mut p_gold = OpenPbrParams::default();
        p_gold.base_color = [0.95, 0.72, 0.25];
        p_gold.base_metalness = 1.0;
        p_gold.specular_roughness = 0.22;
        scene.materials.push(Material::from_pbr("gold", p_gold));

        let m_cyc = scene.add_mesh(make_studio_cyclorama("cyc", 16.0));
        let mut cyc = SceneObject::new(1, "cyc", m_cyc);
        cyc.material_override = Some(mat_cyc);
        cyc.is_hero = false;
        scene.objects.push(cyc);

        let m_sph = scene.add_mesh(make_sphere("hero_sphere", 0.6, 24, 16));
        let mut sph = SceneObject::new(2, "hero_sphere", m_sph);
        sph.material_override = Some(mat_gold);
        scene.objects.push(sph);

        let b = scene.hero_bounds(false, 0);
        scene.camera.frame_aabb(b, 0.72, 32.0, 22.0, 1.0);
        scene.lights.push(Light::area_rect(
            "key", Vec3::new(2.5, -2.0, 3.0), Vec3::new(0.0, 0.0, 0.6), 1.8, 1.4, kelvin_to_rgb(5600.0), 120.0,
        ));
        scene
    }

    #[test]
    fn embedded_vulkan_kernels_match_shader_inputs() {
        let preamble = crate::shader_preamble::generate();
        let inputs = [include_str!("shaders.metal"), include_str!("../vulkan/ray_query.slang"),
            include_str!("../vulkan/compile.py"), &preamble, include_str!("kiln_mat.metal"),
            include_str!("kiln_mat_shade.metal"), include_str!("kiln_mat_eval.metal"), include_str!("kiln_mat_hits.metal"),
            include_str!("kiln_mat_path.metal")];
        let mut hash = 0xcbf29ce484222325u64;
        for input in inputs {
            for byte in input.replace("\r\n", "\n").bytes() {
                hash = (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3);
            }
        }
        assert_eq!(format!("{hash:016x}"), include_str!("../vulkan/spv/inputs.fnv").trim(),
            "shader inputs changed; rebuild the Vulkan modules with vulkan/compile.py");
    }

    #[test]
    fn alpha_mask_controls_gpu_primary_visibility() {
        let Some(ctx) = test_gpu_context() else { return };
        let mut scene = make_test_scene();
        let sphere = scene.objects[1].id;
        let mat = scene.objects[1].material_override.unwrap() as usize;
        let cfg = RenderConfig { width: 37, height: 45, engine: RenderEngineKind::Path,
            spp: 1, denoise: jolteon_ir::DenoiseMode::Off, ..RenderConfig::default() };
        scene.materials[mat].pbr.flags |= jolteon_ir::LOBE_ALPHA_MASK;
        scene.materials[mat].pbr.alpha_cutoff = 0.5;
        let render = |s: &Scene| render_scene_gpu(&ctx, s, &cfg).unwrap().buffers.obj_id;
        assert!(render(&scene).contains(&sphere));
        scene.materials[mat].pbr.opacity = 0.0;
        let ids = render(&scene);
        assert!(!ids.contains(&sphere));
        assert!(ids.contains(&scene.objects[0].id));
    }

    #[test]
    fn scaled_realtime_resolves_filmic_and_preserves_output_size() {
        let Some(ctx) = test_gpu_context() else { return };
        let scene = make_test_scene();
        let bvh = SceneBvh::build(&scene, false, 0);
        let env = BakedEnv::build(&scene.env);
        let uploaded = GpuUploadedScene::upload(&ctx, &scene, &bvh, &env).unwrap();
        let mut session = GpuRealtimeSession::new(&ctx, 32, 32, scene.lights.len()).unwrap();
        let cfg = RenderConfig {
            engine: RenderEngineKind::Realtime, width: 65, height: 53, rt_render_scale: 0.5,
            tonemap: jolteon_ir::ToneMapper::Filmic, ..RenderConfig::default()
        };
        for _ in 0..2 {
            let rgba = render_realtime_step_gpu(&ctx, &uploaded, &scene, &cfg, &mut session).unwrap();
            assert_eq!(rgba.len(), 65 * 53 * 4);
            assert!(rgba.chunks_exact(4).any(|pixel| pixel[0] > 10 && pixel[0] < 245));
        }
        let fast = RenderConfig { engine: RenderEngineKind::Fast, ..cfg };
        let frame = render_scene_gpu(&ctx, &scene, &fast).unwrap();
        assert_eq!((frame.buffers.width, frame.buffers.height), (65, 53));
        assert_eq!(frame.rgba8.len(), 65 * 53 * 4);
    }

    #[test]
    fn gpu_struct_layouts_match_shaders() {
        assert_eq!(std::mem::size_of::<Bvh4Node>(), 128);
        assert_eq!(std::mem::size_of::<Tri4SoA>(), 160);
        assert_eq!(std::mem::size_of::<upload::GpuVertex>(), 32);
        assert_eq!(std::mem::size_of::<upload::GpuInstance>(), 112);
        assert_eq!(std::mem::size_of::<upload::GpuMaterial>(), 416);
        assert_eq!(std::mem::size_of::<upload::GpuDecal>(), 96);
        assert_eq!(std::mem::size_of::<upload::GpuTexDesc>(), 16);
        assert_eq!(std::mem::size_of::<upload::GpuLight>(), 128);
        assert_eq!(std::mem::size_of::<upload::GpuEnvHeader>(), 1904);
        assert_eq!(std::mem::size_of::<upload::GpuFrameParams>(), 304);
        assert_eq!(std::mem::size_of::<upload::GpuNeuralParams>(), 32);
        assert_eq!(std::mem::size_of::<upload::GpuPostParams>(), 32);
        assert_eq!(std::mem::size_of::<upload::GpuPixelOut>(), 64);
    }

    #[test]
    fn gpu_phases_2_to_4_parity_bevel_decal_flag_and_collimated_speckle() {
        let Some(ctx) = test_gpu_context() else { return };
        let mut scene = make_test_scene();
        scene.env.preset = jolteon_ir::EnvPreset::Solid(Vec3::ZERO);
        // Enable Phase 2-4 surface detail on the sphere
        let sm = scene.objects[1].material_override.unwrap() as usize;
        scene.materials[sm].detail.bevel_radius = 0.015;
        scene.materials[sm].detail.grain_kind = jolteon_ir::GrainKind::CastStipple;
        scene.materials[sm].detail.grain_scale = 800.0;
        scene.materials[sm].detail.bump_amplitude = 0.0001;
        scene.materials[sm].detail.edge_wear = 0.6;
        scene.materials[sm].detail.wear_bias = [0.0, -0.8, 0.6];
        scene.materials[sm].detail.scratches = 0.5;

        // Add a feathered area light
        let mut key = Light::area_rect(
            "key",
            Vec3::new(1.5, -2.0, 2.0),
            Vec3::new(0.0, 0.0, 0.6),
            1.2,
            1.2,
            Vec3::ONE,
            60.0,
        );
        key.feather = 0.6;
        scene.lights = vec![key];

        // Add a camera-invisible negative-fill flag card right in front of the camera!
        let flag_mi = scene.add_mesh(make_sphere("neg_flag_mesh", 0.35, 12, 8));
        let mut p_flag = OpenPbrParams::default();
        p_flag.base_color = [0.0, 0.0, 0.0];
        p_flag.specular_weight = 0.0;
        let flag_mat = scene.materials.len() as u32;
        scene.materials.push(Material::from_pbr("flag", p_flag));
        let mut flag_obj = SceneObject::new(99, "neg_flag", flag_mi);
        flag_obj.set_transform(jolteon_ir::Mat4::from_translation(Vec3::new(0.0, -1.2, 0.6)));
        flag_obj.material_override = Some(flag_mat);
        flag_obj.visible_camera = false;
        flag_obj.casts_shadow = true;
        scene.objects.push(flag_obj);

        // Add a collimated holographic quad facing -Y with laser speckle
        let holo_mi = scene.add_mesh(make_sphere("holo_mesh", 0.16, 12, 8));
        let mut p_holo = OpenPbrParams::default();
        p_holo.base_color = [0.0, 0.0, 0.0];
        p_holo.emission_color = [1.0, 0.08, 0.02];
        p_holo.emission_luminance = 14.0;
        p_holo.recompute_flags();
        let mut holo_mat = Material::from_pbr("holo", p_holo);
        holo_mat.detail.collimated_axis = [0.0, -1.0, 0.0];
        holo_mat.detail.eyebox_cos = 18.0f32.to_radians().cos();
        holo_mat.detail.laser_speckle = 0.75;
        holo_mat.detail.speckle_scale = 180.0;
        let holo_mat_id = scene.materials.len() as u32;
        scene.materials.push(holo_mat);
        let mut holo_obj = SceneObject::new(100, "holo_reticle", holo_mi);
        holo_obj.set_transform(jolteon_ir::Mat4::from_translation(Vec3::new(0.0, -0.85, 0.65)));
        holo_obj.material_override = Some(holo_mat_id);
        scene.objects.push(holo_obj);

        let cfg = RenderConfig {
            width: 96,
            height: 96,
            engine: RenderEngineKind::Path,
            spp: 16,
            denoise: jolteon_ir::DenoiseMode::Off,
            dark_field: true,
            ..RenderConfig::default()
        };

        // On-axis (-Y) view: flag card MUST be camera-invisible (sphere still visible!), holo MUST glow red
        scene.camera.pos = Vec3::new(0.0, -2.5, 0.65);
        scene.camera.target = Vec3::new(0.0, 0.0, 0.65);
        scene.camera.fov_y_deg = 38.0;
        let on_axis = render_scene_gpu(&ctx, &scene, &cfg).unwrap();
        assert!(!on_axis.buffers.obj_id.contains(&99), "flag card must be invisible to GPU camera rays");
        assert!(on_axis.buffers.obj_id.contains(&scene.objects[1].id), "sphere behind flag must be visible");
        let red_px = on_axis
            .rgba8
            .chunks_exact(4)
            .filter(|px| {
                u16::from(px[0]) > 160
                    && u16::from(px[0]) > u16::from(px[1]) + 25
                    && u16::from(px[0]) > u16::from(px[2]) + 40
            })
            .count();
        assert!(red_px > 10, "on-axis GPU collimated hologram should emit visible red reticle (got {red_px} px)");

        // Off-axis (+Z top) view: collimated hologram MUST be transparent directly to camera rays
        scene.camera.pos = Vec3::new(0.0, -0.85, 3.2);
        scene.camera.target = Vec3::new(0.0, -0.85, 0.65);
        scene.camera.fov_y_deg = 38.0;
        let off_axis = render_scene_gpu(&ctx, &scene, &cfg).unwrap();
        let center_idx = (48 * 96 + 48) * 4;
        let cpx = &off_axis.rgba8[center_idx..center_idx + 4];
        assert!(
            !(u16::from(cpx[0]) > 140 && u16::from(cpx[0]) > u16::from(cpx[1]) + 60),
            "off-axis center pixel over collimated hologram must not emit red directly (got {cpx:?})"
        );
        assert!(
            !off_axis.buffers.obj_id.contains(&100),
            "collimated hologram must pass through without registering as opaque primary hit"
        );
    }

    /// kiln patch e03: past the runner's capture, so skipped tests can be counted (as crates/kiln-skip).
    pub(crate) fn test_skipped(reason: &str) {
        use std::io::Write;
        let t = std::thread::current();
        let line = format!("\nSKIPPED {}: {}\n", t.name().unwrap_or("?"), reason.replace('\n', " "));
        let _ = std::io::stderr().write_all(line.as_bytes());
    }

    fn test_gpu_context() -> Option<GpuContext> {
        // If JOLTEON_REQUIRE_GPU=1 is set (host GPU gate), a GPU must be available (never silently skip!).
        let require_gpu = std::env::var("JOLTEON_REQUIRE_GPU")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        match GpuContext::new() {
            Ok(c) => Some(c),
            Err(e) => {
                if require_gpu {
                    panic!("JOLTEON_REQUIRE_GPU=1 set, but GpuContext::new() failed: {e}");
                }
                test_skipped(&e); // kiln patch e03
                None
            }
        }
    }

    /// A matte floor under a studio HDRI, path traced on the GPU, must match the CPU path tracer
    /// using BSDF sampling only, which evaluates the environment along traced rays and never uses
    /// its importance-sampling pdf. A wrong pdf in `sample_env`/`env_pdf_dir` once made this 18%
    /// too dark.
    #[test]
    fn gpu_environment_sampling_matches_cpu_bsdf_sampling() {
        use jolteon_cpu::fixtures::make_plane;
        use jolteon_cpu::path_cycles::{render_path_cycles_with_mode, MisMode};
        use jolteon_ir::{DenoiseMode, EnvPreset};
        let Some(ctx) = test_gpu_context() else { return };
        let mut scene = Scene::default();
        scene.env.preset = EnvPreset::StudioSoft;
        let m = scene.add_mesh(make_plane("floor", 6.0));
        let mut p = OpenPbrParams::default();
        p.base_color = [0.6; 3];
        p.specular_weight = 0.0;
        p.base_diffuse_roughness = 0.0;
        p.recompute_flags();
        let mat = scene.add_material(Material::from_pbr("floor", p));
        let mut obj = SceneObject::new(0, "floor", m);
        obj.material_override = Some(mat);
        scene.add_object(obj);
        scene.camera.pos = Vec3::new(0.0, -0.4, 1.6);
        scene.camera.target = Vec3::ZERO;
        scene.camera.fov_y_deg = 25.0;

        let mut cfg = RenderConfig::default();
        cfg.width = 16;
        cfg.height = 16;
        cfg.engine = RenderEngineKind::Path;
        cfg.spp = 1024;
        cfg.max_bounces = 1;
        cfg.adaptive_threshold = 0.0;
        cfg.denoise = DenoiseMode::Off;
        cfg.indirect_clamp = 0.0;
        cfg.filter_glossy = false;
        cfg.seed = 5;
        let bvh = SceneBvh::build(&scene, false, 0);
        let env = BakedEnv::build(&scene.env);
        let cpu = render_path_cycles_with_mode(&scene, &bvh, &env, &cfg, MisMode::BsdfOnly);
        let gpu = render_scene_gpu(&ctx, &scene, &cfg).expect("GPU path trace");
        let mean = |b: &[Vec3]| b.iter().map(|c| ((c.x + c.y + c.z) / 3.0) as f64).sum::<f64>() / b.len() as f64;
        let (m_cpu, m_gpu) = (mean(&cpu.beauty), mean(&gpu.buffers.beauty));
        let rel = m_gpu / m_cpu - 1.0;
        assert!(rel.abs() < 0.01, "GPU environment lighting {m_gpu:.5} vs CPU BSDF-only {m_cpu:.5} ({:+.2}%)", rel * 100.0);
    }

    /// Near-mirror reflection (`roughness < 0.04`) uses the same continuous GGX lobe as
    /// `roughness >= 0.04` (`a = max(r*r, 0.004)`), so `roughness = 0.039` and `0.041` must produce
    /// identical radiance. Flagging `< 0.04` as delta double-counts small reflected area lights.
    #[test]
    fn gpu_near_mirror_reflection_has_no_mis_double_counting() {
        use jolteon_cpu::fixtures::make_plane;
        use jolteon_ir::{DenoiseMode, EnvPreset, Light};
        let Some(ctx) = test_gpu_context() else { return };
        let render_at = |roughness: f32| {
            let mut scene = Scene::default();
            scene.env.preset = EnvPreset::Solid(Vec3::ZERO);
            let m = scene.add_mesh(make_plane("mirror", 6.0));
            let mut p = OpenPbrParams::default();
            p.base_color = [0.9; 3];
            p.base_metalness = 1.0;
            p.specular_roughness = roughness;
            p.recompute_flags();
            let mat = scene.add_material(Material::from_pbr("mirror", p));
            let mut obj = SceneObject::new(0, "mirror", m);
            obj.material_override = Some(mat);
            scene.add_object(obj);
            scene.lights.push(Light::area_rect(
                "small_lamp",
                Vec3::new(0.0, 5.0, 5.0),
                Vec3::ZERO,
                0.06,
                0.06,
                Vec3::ONE,
                2000.0,
            ));
            scene.camera.pos = Vec3::new(0.0, -1.5, 1.5);
            scene.camera.target = Vec3::ZERO;
            scene.camera.fov_y_deg = 0.25;
            let mut cfg = RenderConfig::default();
            cfg.width = 16;
            cfg.height = 16;
            cfg.engine = RenderEngineKind::Path;
            cfg.spp = 512;
            cfg.max_bounces = 2;
            cfg.adaptive_threshold = 0.0;
            cfg.denoise = DenoiseMode::Off;
            cfg.bloom_strength = 0.0;
            cfg.indirect_clamp = 0.0;
            cfg.filter_glossy = false;
            cfg.seed = 9;
            let out = render_scene_gpu(&ctx, &scene, &cfg).expect("GPU path trace");
            out.buffers.beauty.iter().map(|c| ((c.x + c.y + c.z) / 3.0) as f64).sum::<f64>()
                / out.buffers.beauty.len() as f64
        };
        let m_below = render_at(0.039);
        let m_above = render_at(0.041);
        assert!(m_above > 1.0, "expected visible reflection of area light, got {m_above:.4}");
        let rel = (m_below - m_above) / m_above;
        println!("GPU near-mirror (r=0.039 vs 0.041): {m_below:.3} vs {m_above:.3} ({:+.2}%)", rel * 100.0);
        assert!(
            rel.abs() < 0.01,
            "GPU near-mirror double-counting across 0.04 boundary: r=0.039 ({m_below:.3}) vs r=0.041 ({m_above:.3}) ({:+.2}%)",
            rel * 100.0
        );
    }

    /// Light behind rough glass (both thin-walled sheet and solid slab) must match the CPU MIS
    /// path tracer and benefit from GPU rough-transmission NEE/MIS.
    #[test]
    fn gpu_rough_glass_transmission_matches_cpu() {
        use jolteon_cpu::fixtures::{make_box, make_plane};
        use jolteon_cpu::path_cycles::{render_path_cycles_with_mode, MisMode};
        use jolteon_ir::{DenoiseMode, EnvPreset, Light};
        let Some(ctx) = test_gpu_context() else { return };
        for &(name, thin_walled) in &[("thin_sheet", true), ("solid_slab", false)] {
            let mut scene = Scene::default();
            scene.env.preset = EnvPreset::Solid(Vec3::ZERO);
            let mut p = OpenPbrParams::default();
            p.base_color = [1.0; 3];
            p.specular_roughness = 0.5;
            p.specular_ior = 1.5;
            p.transmission_weight = 1.0;
            p.transmission_color = [1.0; 3];
            if thin_walled {
                p.flags |= jolteon_ir::LOBE_THIN_WALLED;
            }
            p.recompute_flags();
            let mesh = if thin_walled { make_plane("glass", 6.0) } else { make_box("glass", 6.0, 6.0, 0.3) };
            let m = scene.add_mesh(mesh);
            let mat = scene.add_material(Material::from_pbr("rough_glass", p));
            let mut obj = SceneObject::new(0, "glass", m);
            obj.material_override = Some(mat);
            scene.add_object(obj);
            scene.lights.push(Light::area_rect(
                "under",
                Vec3::new(0.0, 0.0, -1.0),
                Vec3::ZERO,
                1.5,
                1.5,
                Vec3::ONE,
                60.0,
            ));
            scene.camera.pos = Vec3::new(0.0, -0.4, 1.6);
            scene.camera.target = Vec3::ZERO;
            scene.camera.fov_y_deg = 25.0;

            let mut cfg = RenderConfig::default();
            cfg.width = 16;
            cfg.height = 16;
            cfg.engine = RenderEngineKind::Path;
            cfg.spp = 512;
            cfg.max_bounces = 8;
            cfg.adaptive_threshold = 0.0;
            cfg.denoise = DenoiseMode::Off;
            cfg.bloom_strength = 0.0;
            cfg.indirect_clamp = 0.0;
            cfg.filter_glossy = false;
            cfg.seed = 17;
            let bvh = SceneBvh::build(&scene, false, 0);
            let env = BakedEnv::build(&scene.env);
            let cpu = render_path_cycles_with_mode(&scene, &bvh, &env, &cfg, MisMode::FullMis);
            let gpu = render_scene_gpu(&ctx, &scene, &cfg).expect("GPU path trace");
            let stats = |b: &[Vec3]| {
                let vals: Vec<f64> = b.iter().map(|c| ((c.x + c.y + c.z) / 3.0) as f64).collect();
                let mean = vals.iter().sum::<f64>() / vals.len() as f64;
                let var = vals.iter().map(|v| (v - mean) * (v - mean)).sum::<f64>() / (vals.len() - 1) as f64;
                (mean, var.sqrt())
            };
            let (m_cpu, s_cpu) = stats(&cpu.beauty);
            let (m_gpu, s_gpu) = stats(&gpu.buffers.beauty);
            let rel = (m_gpu - m_cpu) / m_cpu;
            println!(
                "GPU rough glass [{name}]: gpu={m_gpu:.4} (sd={s_gpu:.4}) vs cpu={m_cpu:.4} (sd={s_cpu:.4}) ({:+.2}%)",
                rel * 100.0
            );
            assert!(
                rel.abs() < 0.015,
                "GPU rough glass [{name}] {m_gpu:.4} disagrees with CPU {m_cpu:.4} ({:+.2}%)",
                rel * 100.0
            );
        }
    }

    #[test]
    fn gpu_surface_program_and_path_optics_affect_rendered_hits() {
        use jolteon_ir::{shader::op, DenoiseMode, SvmOp};
        let Some(ctx) = test_gpu_context() else { return };
        let mut scene = make_test_scene();
        let material = scene.objects[1].material_override.unwrap() as usize;
        scene.materials[material] = Material::preset("glass");
        scene.materials[material].svm = vec![
            SvmOp { op: op::CONSTANT, a: 0.25f32.to_bits(), b: 0, c: 0 },
            SvmOp { op: op::SET_BASE, a: 0, b: 0, c: 0 },
        ];
        let cfg = RenderConfig { width: 64, height: 64, engine: RenderEngineKind::Path,
            spp: 16, denoise: DenoiseMode::Off, ..RenderConfig::default() };
        let render = |scene: &Scene| render_scene_gpu(&ctx, scene, &cfg).unwrap().buffers;
        let pinhole = render(&scene);
        let id = scene.objects[1].id;
        let hit = pinhole.obj_id.iter().position(|oid| *oid == id).unwrap();
        assert_eq!(pinhole.albedo[hit], Vec3::splat(0.25));
        // Keep the RNG consumption identical on either side of each comparison.
        scene.camera.f_stop = 0.5;
        scene.camera.focus_distance = 0.2;
        let near_focus = render(&scene);
        scene.camera.aperture_blades = 3;
        let triangular = render(&scene);
        assert_ne!(near_focus.beauty, triangular.beauty, "blade count must affect defocus");
        scene.camera.aperture_rotation = 0.5;
        assert_ne!(triangular.beauty, render(&scene).beauty, "blade rotation must rotate bokeh");
        scene.camera.aperture_blades = 0;
        scene.camera.focus_distance = 3.0;
        let far_focus = render(&scene);
        assert_ne!(near_focus.obj_id, far_focus.obj_id, "focus must move primary rays");
        scene.camera.f_stop = 0.0;
        assert_eq!(pinhole.beauty, render(&scene).beauty, "pinhole ignores focus");
        scene.materials[material].pbr.transmission_dispersion = 1e-8;
        let weak = render(&scene);
        assert_eq!(pinhole.beauty, weak.beauty, "equal RGB indices reproduce ordinary glass");
        scene.materials[material].pbr.transmission_dispersion = 4.0;
        let strong = render(&scene);
        assert_eq!(strong.obj_id, weak.obj_id, "dispersion preserves primary visibility");
        assert!(weak.beauty.iter().zip(strong.beauty).any(|(a, b)| (*a - b).abs().max_elem() > 0.02),
            "dispersion strength must affect refracted radiance");
    }

    #[test]
    fn gpu_surface_program_matches_cpu_veined_ceramic() {
        use jolteon_ir::DenoiseMode;
        let Some(ctx) = test_gpu_context() else {
            return;
        };
        let veined_src = include_str!("../../../examples/veined_ceramic.surface");
        let checker_src = "\
            cell = floor(x(uv) * 4) + floor(y(uv) * 4);\n\
            checker = abs(fract(cell * 0.5) * 2);\n\
            base = mix(rgb(0.18, 0.20, 0.24), rgb(0.72, 0.68, 0.60), checker);\n\
            metallic = 0.1 + 0.6 * checker;\n\
            emission = rgb(0.02, 0.04, 0.06) * checker;\n";

        let mut scene = make_test_scene();
        let floor_mat = scene.objects[0].material_override.unwrap() as usize;
        let ceramic_mat = scene.objects[1].material_override.unwrap() as usize;
        let ceramic_id = scene.objects[1].id;
        scene.materials[ceramic_mat] = Material::preset("ceramic");
        scene.materials[floor_mat].svm =
            jolteon_ir::shader::compile(checker_src).expect("compile checker surface");
        scene.materials[ceramic_mat].svm =
            jolteon_ir::shader::compile(veined_src).expect("compile veined_ceramic.surface");

        let cfg = RenderConfig {
            width: 128,
            height: 128,
            engine: RenderEngineKind::Path,
            spp: 32,
            max_bounces: 6,
            denoise: DenoiseMode::Off,
            bloom_strength: 0.0,
            adaptive_threshold: 0.0,
            ..RenderConfig::default()
        };
        let gpu_pt = render_scene_gpu(&ctx, &scene, &cfg).expect("GPU path render");
        assert!(
            gpu_pt.audit.strict_pass,
            "GPU path strict failed: {:?}",
            gpu_pt.audit.failures
        );
        let cpu_pt = jolteon_cpu::render_scene(&scene, &cfg);

        // Compare GPU vs CPU over pixels hitting the procedural ceramic sphere.
        let mut count = 0usize;
        let mut gpu_alb_sum = Vec3::ZERO;
        let mut cpu_alb_sum = Vec3::ZERO;
        let mut alb_l1_sum = 0.0f64;
        let mut gpu_lum_sum = 0.0f64;
        let mut cpu_lum_sum = 0.0f64;
        let mut gpu_alb_min = f32::INFINITY;
        let mut gpu_alb_max = f32::NEG_INFINITY;
        for i in 0..gpu_pt.buffers.obj_id.len() {
            if gpu_pt.buffers.obj_id[i] == ceramic_id && cpu_pt.buffers.obj_id[i] == ceramic_id {
                count += 1;
                let ga = gpu_pt.buffers.albedo[i];
                let ca = cpu_pt.buffers.albedo[i];
                gpu_alb_sum += ga;
                cpu_alb_sum += ca;
                let d = (ga - ca).abs();
                alb_l1_sum += (d.x + d.y + d.z) as f64 / 3.0;
                gpu_alb_min = gpu_alb_min.min(ga.x);
                gpu_alb_max = gpu_alb_max.max(ga.x);
                gpu_lum_sum += gpu_pt.buffers.beauty[i].luminance() as f64;
                cpu_lum_sum += cpu_pt.buffers.beauty[i].luminance() as f64;
            }
        }
        assert!(
            count > 500,
            "ceramic sphere must cover >500 px, got {count}"
        );
        let n = count as f32;
        let gpu_alb_mean = gpu_alb_sum * (1.0 / n);
        let cpu_alb_mean = cpu_alb_sum * (1.0 / n);
        let alb_diff = (gpu_alb_mean - cpu_alb_mean).abs().max_elem();
        let alb_px_l1 = alb_l1_sum / count as f64;
        let gpu_lum = gpu_lum_sum / count as f64;
        let cpu_lum = cpu_lum_sum / count as f64;
        let lum_rel = (gpu_lum - cpu_lum).abs() / cpu_lum.max(1e-6);

        let mut l1_sum = 0.0f64;
        let px_n = (cfg.width * cfg.height) as usize;
        for i in 0..px_n {
            for c in 0..3 {
                let a = gpu_pt.rgba8[i * 4 + c] as f64 / 255.0;
                let b = cpu_pt.rgba8[i * 4 + c] as f64 / 255.0;
                l1_sum += (a - b).abs();
            }
        }
        let mean_l1 = l1_sum / (px_n * 3) as f64;
        eprintln!(
            "GPU surface program [{}]: ceramic px={count}, alb_range=[{gpu_alb_min:.3},{gpu_alb_max:.3}], \
             alb_diff={alb_diff:.5}, alb_px_L1={alb_px_l1:.5}, lum gpu={gpu_lum:.4} vs cpu={cpu_lum:.4} ({:.2}%), mean_L1={mean_l1:.4}",
            ctx.device_name(),
            lum_rel * 100.0
        );
        assert!(
            gpu_alb_max - gpu_alb_min > 0.4,
            "veined ceramic program must produce strong procedural contrast, got [{gpu_alb_min:.3}, {gpu_alb_max:.3}]"
        );
        assert!(
            alb_diff < 0.002 && alb_px_l1 < 0.002,
            "GPU ceramic albedo disagrees with CPU (mean diff={alb_diff:.5}, px_L1={alb_px_l1:.5})"
        );
        assert!(
            mean_l1 < 0.06,
            "GPU vs CPU surface-program frame mean_L1={mean_l1:.4} exceeds 0.06"
        );

        // Also confirm a coat-free dielectric procedural program (noise + rough + emission)
        // matches CPU beauty luminance tightly (< 5%), proving non-albedo outputs drive GPU BSDF.
        let mut no_coat = scene.clone();
        no_coat.materials[floor_mat].svm.clear();
        no_coat.materials[ceramic_mat] = Material::from_pbr("dielectric", OpenPbrParams::default());
        no_coat.materials[ceramic_mat].svm = jolteon_ir::shader::compile(
            "g = noise(pos * 6);\n\
             v = abs(sin(x(pos) * 20 + g * 8));\n\
             base = mix(rgb(0.08, 0.14, 0.20), rgb(0.75, 0.80, 0.70), v * v);\n\
             rough = 0.25 + g * 0.45;\n\
             emission = rgb(0.05, 0.03, 0.01) * v;\n",
        )
        .expect("compile coat-free surface");
        let gpu_nc = render_scene_gpu(&ctx, &no_coat, &cfg).expect("GPU no-coat path render");
        let cpu_nc = jolteon_cpu::render_scene(&no_coat, &cfg);
        let (mut nc_g, mut nc_c, mut nc_n) = (0.0f64, 0.0f64, 0usize);
        for i in 0..gpu_nc.buffers.obj_id.len() {
            if gpu_nc.buffers.obj_id[i] == ceramic_id && cpu_nc.buffers.obj_id[i] == ceramic_id {
                nc_g += gpu_nc.buffers.beauty[i].luminance() as f64;
                nc_c += cpu_nc.buffers.beauty[i].luminance() as f64;
                nc_n += 1;
            }
        }
        assert!(nc_n > 500);
        let nc_rel = ((nc_g - nc_c) / nc_c.max(1e-6)).abs();
        eprintln!(
            "GPU coat-free surface program [{}]: lum gpu={:.4} vs cpu={:.4} ({:.2}%)",
            ctx.device_name(),
            nc_g / nc_n as f64,
            nc_c / nc_n as f64,
            nc_rel * 100.0
        );
        assert!(
            nc_rel < 0.05,
            "GPU coat-free procedural luminance disagrees with CPU by {:.2}%",
            nc_rel * 100.0
        );

        // Also confirm kernel_realtime executes shade_program identically per pixel
        // (compare against spp=1 CPU which shoots the same (0.5, 0.5) pixel-center ray).
        let rt_cfg = RenderConfig {
            engine: RenderEngineKind::Realtime,
            spp: 1,
            ..cfg
        };
        let cpu_1spp = jolteon_cpu::render_scene(&scene, &RenderConfig { spp: 1, ..cfg });
        let gpu_rt = render_scene_gpu(&ctx, &scene, &rt_cfg).expect("GPU realtime render");
        let mut rt_count = 0usize;
        let mut rt_alb_l1 = 0.0f64;
        let mut rt_min = f32::INFINITY;
        let mut rt_max = f32::NEG_INFINITY;
        for i in 0..gpu_rt.buffers.obj_id.len() {
            if gpu_rt.buffers.obj_id[i] == ceramic_id && cpu_1spp.buffers.obj_id[i] == ceramic_id {
                rt_count += 1;
                let a = gpu_rt.buffers.albedo[i];
                let d = (a - cpu_1spp.buffers.albedo[i]).abs();
                rt_alb_l1 += (d.x + d.y + d.z) as f64 / 3.0;
                rt_min = rt_min.min(a.x);
                rt_max = rt_max.max(a.x);
            }
        }
        assert!(rt_count > 500);
        rt_alb_l1 /= rt_count as f64;
        eprintln!(
            "GPU realtime surface program [{}]: ceramic px={rt_count}, alb_range=[{rt_min:.3},{rt_max:.3}], alb_px_L1={rt_alb_l1:.5}",
            ctx.device_name()
        );
        assert!(
            rt_max - rt_min > 0.4,
            "realtime veined ceramic must show procedural contrast, got [{rt_min:.3}, {rt_max:.3}]"
        );
        assert!(
            rt_alb_l1 < 0.002,
            "realtime ceramic albedo px_L1={rt_alb_l1:.5} disagrees with CPU"
        );
    }

    #[test]
    fn gpu_scene_packing_and_render_parity() {
        let scene = make_test_scene();
        let env = BakedEnv::build(&scene.env);
        let plan = upload::plan_instanced_scene(&scene, false, 0);
        assert_eq!(plan.meshes.len(), scene.meshes.len());
        assert_eq!(plan.gpu_instances.len(), scene.objects.len());
        let packed = upload::pack_scene_non_geometry_only(
            &scene,
            &env,
            plan.has_transmissive,
            plan.has_alpha_mask,
        );
        assert_eq!(packed.materials.len(), scene.materials.len());
        assert!(!packed.env_pixels.is_empty());

        let Some(ctx) = test_gpu_context() else { return };

        let mut cfg = RenderConfig::default();
        cfg.width = 128;
        cfg.height = 128;
        cfg.engine = RenderEngineKind::Realtime;
        let rt_out = render_scene_gpu(&ctx, &scene, &cfg).expect("GPU realtime render");
        assert!(rt_out.audit.strict_pass, "GPU realtime strict failed: {:?}", rt_out.audit.failures);

        cfg.engine = RenderEngineKind::Path;
        cfg.spp = 16;
        let pt_out = render_scene_gpu(&ctx, &scene, &cfg).expect("GPU path render");
        assert!(pt_out.audit.strict_pass, "GPU path strict failed: {:?}", pt_out.audit.failures);

        // CPU <-> GPU GPU pixel parity measurement (mean sRGB L1)
        let cpu_pt = jolteon_cpu::render_scene(&scene, &cfg);
        let mut l1_sum = 0.0f64;
        let px_n = (cfg.width * cfg.height) as usize;
        for i in 0..px_n {
            for c in 0..3 {
                let a = pt_out.rgba8[i * 4 + c] as f64 / 255.0;
                let b = cpu_pt.rgba8[i * 4 + c] as f64 / 255.0;
                l1_sum += (a - b).abs();
            }
        }
        let mean_l1 = l1_sum / (px_n * 3) as f64;
        eprintln!("CPU <-> GPU PT parity (128x128, 16spp): mean_L1={mean_l1:.4}");
        assert!(
            mean_l1 < 0.12,
            "CPU vs GPU PT diverged severely: mean_L1={mean_l1:.4}"
        );
    }

    #[test]
    fn gpu_two_level_instancing_shares_blas_with_distinct_transforms_and_materials() {
        use jolteon_ir::{Mat4, OpenPbrParams};
        let mut scene = make_test_scene();
        let red = scene.materials.len() as u32;
        scene.materials.push(Material::from_pbr(
            "red",
            OpenPbrParams { base_color: [0.85, 0.12, 0.10], specular_roughness: 0.35, ..OpenPbrParams::default() },
        ));
        let blue = scene.materials.len() as u32;
        scene.materials.push(Material::from_pbr(
            "blue",
            OpenPbrParams { base_color: [0.10, 0.20, 0.85], specular_roughness: 0.35, ..OpenPbrParams::default() },
        ));

        // Reuse sphere mesh (mesh_idx = 1) for two distinct transformed instances with different materials.
        let mut left = scene.objects[1].clone();
        left.id = 101;
        left.name = "sphere_left".into();
        left.set_transform(Mat4::from_translation(Vec3::new(-0.9, 0.0, 0.7)));
        left.material_override = Some(red);

        let mut right = scene.objects[1].clone();
        right.id = 102;
        right.name = "sphere_right".into();
        right.set_transform(Mat4::from_translation(Vec3::new(0.9, 0.0, 0.7)));
        right.material_override = Some(blue);

        scene.objects.truncate(1); // keep floor (mesh 0)
        scene.objects.push(left);
        scene.objects.push(right);
        let b = scene.hero_bounds(false, 0);
        scene.camera.frame_aabb(b, 0.72, 32.0, 22.0, 1.0);

        let plan = upload::plan_instanced_scene(&scene, false, 0);
        assert_eq!(plan.meshes.len(), 2, "2 unique meshes (floor + 1 shared sphere BLAS)");
        assert_eq!(plan.tlas_instances.len(), 3, "3 TLAS instances (floor + 2 spheres)");
        assert_eq!(plan.tlas_instances[1].blas_index, plan.tlas_instances[2].blas_index);

        let Some(ctx) = test_gpu_context() else { return };
        for engine in [RenderEngineKind::Realtime, RenderEngineKind::Path] {
            let cfg = RenderConfig {
                width: 96,
                height: 96,
                engine,
                spp: 4,
                denoise: jolteon_ir::DenoiseMode::Off,
                ..RenderConfig::default()
            };
            let out = render_scene_gpu(&ctx, &scene, &cfg).expect("instanced GPU render");
            let left_px = out.buffers.obj_id.iter().position(|&id| id == 101).expect("left instance visible");
            let right_px = out.buffers.obj_id.iter().position(|&id| id == 102).expect("right instance visible");
            let left_alb = out.buffers.albedo[left_px];
            let right_alb = out.buffers.albedo[right_px];
            assert!(left_alb.x > 0.7 && left_alb.z < 0.2, "left instance must be red, got {left_alb:?}");
            assert!(right_alb.z > 0.7 && right_alb.x < 0.2, "right instance must be blue, got {right_alb:?}");
        }
    }

    #[test]
    fn gpu_custom_env_spec_mips_and_bg_blur_affect_render() {
        let Some(ctx) = test_gpu_context() else { return };
        // Build a synthetic high-contrast HDRI (bright warm hotspot in +Y, dark cool sky elsewhere)
        let (ew, eh) = (128u32, 64u32);
        let mut rgba32f = vec![0.0f32; (ew * eh * 4) as usize];
        for y in 0..eh {
            for x in 0..ew {
                let i = ((y * ew + x) * 4) as usize;
                // Place bright sun spot around u=0.25 (+Y), v=0.5 (equator)
                let dx = (x as i32 - 32).abs();
                let dy = (y as i32 - 32).abs();
                let hot = dx <= 3 && dy <= 3;
                rgba32f[i] = if hot { 24.0 } else { 0.08 };
                rgba32f[i + 1] = if hot { 18.0 } else { 0.12 };
                rgba32f[i + 2] = if hot { 8.0 } else { 0.22 };
                rgba32f[i + 3] = 1.0;
            }
        }
        let tex = jolteon_ir::Texture2D::from_rgba32f("custom_hdr", ew, eh, rgba32f);

        let mut scene = make_test_scene();
        scene.lights.clear();
        let mat_idx = scene.add_material(Material::from_pbr(
            "brushed_metal",
            jolteon_ir::OpenPbrParams {
                base_color: [0.9, 0.85, 0.8],
                base_metalness: 1.0,
                specular_roughness: 0.45,
                ..jolteon_ir::OpenPbrParams::default()
            },
        ));
        // Keep only the sphere (objects[1]) centered at origin so the sky surrounds it
        let mut sphere = scene.objects[1].clone();
        sphere.id = 1;
        sphere.set_transform(jolteon_ir::Mat4::from_translation(Vec3::ZERO));
        sphere.material_override = Some(mat_idx);
        scene.objects = vec![sphere];
        // Camera looks along +Y straight toward the sphere & the +Y sky hotspot behind/around it
        scene.camera.pos = Vec3::new(0.0, -3.2, 0.0);
        scene.camera.target = Vec3::ZERO;
        scene.camera.fov_y_deg = 45.0;

        let cfg = RenderConfig {
            width: 64,
            height: 64,
            engine: RenderEngineKind::Realtime,
            denoise: jolteon_ir::DenoiseMode::Off,
            strict: false,
            ..RenderConfig::default()
        };

        scene.env = jolteon_ir::EnvConfig {
            preset: jolteon_ir::EnvPreset::Hdri(tex.clone()),
            exposure_ev: 0.0,
            rotation_deg: 0.0,
            bg_blur: 0.0,
            bg_exposure_ev: 0.0,
        };
        let sharp = render_scene_gpu(&ctx, &scene, &cfg).expect("sharp custom env GPU render");

        scene.env.bg_blur = 1.0;
        scene.env.bg_exposure_ev = -2.0;
        let blurred_dim = render_scene_gpu(&ctx, &scene, &cfg).expect("blurred/dimmed custom env GPU render");

        // Compare mean sky luminance (obj_id == 0) vs hero sphere luminance (obj_id == 1)
        let mut sky_sharp = 0.0f64;
        let mut sky_blur = 0.0f64;
        let mut sky_cnt = 0usize;
        let mut obj_sharp = 0.0f64;
        let mut obj_blur = 0.0f64;
        let mut obj_cnt = 0usize;
        for i in 0..sharp.buffers.obj_id.len() {
            if sharp.buffers.obj_id[i] == 0 {
                sky_sharp += sharp.buffers.beauty[i].luminance() as f64;
                sky_blur += blurred_dim.buffers.beauty[i].luminance() as f64;
                sky_cnt += 1;
            } else {
                obj_sharp += sharp.buffers.beauty[i].luminance() as f64;
                obj_blur += blurred_dim.buffers.beauty[i].luminance() as f64;
                obj_cnt += 1;
            }
        }
        assert!(sky_cnt > 100 && obj_cnt > 100);
        let obj_mean_sharp = obj_sharp / obj_cnt as f64;
        let obj_mean_blur = obj_blur / obj_cnt as f64;
        assert!(obj_mean_sharp > 0.05 && obj_mean_sharp.is_finite());
        // Hero sphere lighting must be invariant to bg_blur / bg_exposure_ev!
        assert!(
            (obj_mean_sharp - obj_mean_blur).abs() / obj_mean_sharp < 0.05,
            "bg_blur/bg_ev must not alter object lighting: sharp={obj_mean_sharp:.4} blur={obj_mean_blur:.4}"
        );
        // Sky background must be significantly dimmed (~4x at -2 EV)
        assert!(
            sky_blur < sky_sharp * 0.4,
            "expected dimmed/blurred sky ({sky_blur:.3}) << sharp sky ({sky_sharp:.3})"
        );
    }

    #[test]
    fn gpu_realtime_soft_shadows_and_denoiser_reduce_penumbra_noise() {
        let Some(ctx) = test_gpu_context() else { return };
        let mut scene = make_test_scene();
        scene.env.preset = jolteon_ir::EnvPreset::Solid(Vec3::splat(0.02));
        // Raise sphere above floor so a wide overhead area light casts a soft penumbra
        scene.objects[1].set_transform(jolteon_ir::Mat4::from_translation(Vec3::new(0.0, 0.0, 1.35)));
        scene.lights = vec![jolteon_ir::Light::area_rect(
            "soft_overhead",
            Vec3::new(0.5, -0.5, 3.6),
            Vec3::new(0.0, 0.0, 0.0),
            2.4,
            2.4,
            Vec3::ONE,
            90.0,
        )];
        scene.camera.pos = Vec3::new(0.0, -4.5, 2.8);
        scene.camera.target = Vec3::new(0.0, 0.0, 0.35);
        scene.camera.fov_y_deg = 42.0;

        let base_cfg = RenderConfig {
            width: 96,
            height: 96,
            engine: RenderEngineKind::Realtime,
            strict: false,
            ..RenderConfig::default()
        };
        let noisy_1 = render_scene_gpu(
            &ctx,
            &scene,
            &RenderConfig { denoise: jolteon_ir::DenoiseMode::Off, shadow_samples: 1, ..base_cfg },
        )
        .expect("1spp noisy soft shadow render");
        let denoised_1 = render_scene_gpu(
            &ctx,
            &scene,
            &RenderConfig { denoise: jolteon_ir::DenoiseMode::Atrous5x5, shadow_samples: 1, ..base_cfg },
        )
        .expect("1spp denoised soft shadow render");
        let ref_16 = render_scene_gpu(
            &ctx,
            &scene,
            &RenderConfig { denoise: jolteon_ir::DenoiseMode::Off, shadow_samples: 16, ..base_cfg },
        )
        .expect("16spp stratified soft shadow ref");

        // Compare floor pixel error (obj_id == floor) against 16-tap ground truth
        let floor_id = scene.objects[0].id;
        let mut err_noisy = 0.0f64;
        let mut err_denoised = 0.0f64;
        let mut n_floor = 0usize;
        for i in 0..ref_16.buffers.obj_id.len() {
            if ref_16.buffers.obj_id[i] == floor_id {
                let r = ref_16.buffers.beauty[i].luminance() as f64;
                let a = noisy_1.buffers.beauty[i].luminance() as f64;
                let b = denoised_1.buffers.beauty[i].luminance() as f64;
                err_noisy += (a - r).abs();
                err_denoised += (b - r).abs();
                n_floor += 1;
            }
        }
        assert!(n_floor > 500);
        let mae_noisy = err_noisy / n_floor as f64;
        let mae_denoised = err_denoised / n_floor as f64;
        eprintln!("Soft shadow floor MAE vs 16-tap ref: raw_1spp={mae_noisy:.4} denoised_1spp={mae_denoised:.4}");
        assert!(
            mae_denoised < mae_noisy * 0.75,
            "penumbra-adaptive shadow denoiser should cut floor MAE by >25%: raw={mae_noisy:.4} denoised={mae_denoised:.4}"
        );
    }

    #[test]
    fn gpu_volumetric_fog_creates_god_rays_and_distance_haze() {
        let Some(ctx) = test_gpu_context() else { return };
        let mut scene = Scene::default();
        scene.env.preset = jolteon_ir::EnvPreset::Solid(Vec3::ZERO);

        // Dark matte occluder blocking the left half of a strong directional beam so the right half
        // produces a crisp volumetric shaft (god ray) in empty air across both RT and PT engines.
        let mut p_wall = OpenPbrParams::default();
        p_wall.base_color = [0.04, 0.04, 0.05];
        p_wall.specular_roughness = 0.9;
        let mat_wall = scene.add_material(Material::from_pbr("wall", p_wall));
        let m_wall = scene.add_mesh(jolteon_cpu::fixtures::make_box("blocker", 3.0, 0.25, 4.0));
        let mut wall = SceneObject::new(1, "blocker", m_wall);
        wall.material_override = Some(mat_wall);
        // Blocker sits between light (at +Y) and camera ray on the left half (x in [-3.0, 0.0])
        wall.set_transform(jolteon_ir::Mat4::from_translation(Vec3::new(-1.5, 1.8, 0.0)));
        scene.objects.push(wall);

        // Strong directional sun in +Y/+Z shining down toward the camera (-Y/-Z)
        let sun = jolteon_ir::Light::sun("sun", Vec3::new(0.0, 0.95, 0.3).normalize(), Vec3::new(1.0, 0.92, 0.8), 16.0, 1.0);
        scene.lights.push(sun);

        scene.camera.pos = Vec3::new(0.0, -5.0, 0.0);
        scene.camera.target = Vec3::new(0.0, 0.0, 0.0);
        scene.camera.fov_y_deg = 45.0;

        let rt_cfg = RenderConfig {
            width: 64,
            height: 64,
            engine: RenderEngineKind::Realtime,
            denoise: jolteon_ir::DenoiseMode::Off,
            strict: false,
            ..RenderConfig::default()
        };
        let pt_cfg = RenderConfig {
            width: 64,
            height: 64,
            engine: RenderEngineKind::Path,
            spp: 16,
            denoise: jolteon_ir::DenoiseMode::Off,
            strict: false,
            ..RenderConfig::default()
        };

        // 1. With density == 0.0, right-side sky rays have zero radiance
        let clear_rt = render_scene_gpu(&ctx, &scene, &rt_cfg).expect("clear RT");
        let mid_y = 32usize;
        let clear_right = clear_rt.buffers.beauty[mid_y * 64 + 50].luminance();
        assert!(clear_right < 1e-4, "expected zero sky without fog, got {clear_right}");

        // 2. Enable volumetric fog with forward-scattering Henyey-Greenstein anisotropy
        scene.volume = jolteon_ir::WorldVolume {
            density: 0.08,
            color: Vec3::new(0.9, 0.92, 0.96),
            anisotropy: 0.72,
            height_falloff: 0.0,
            height_base: 0.0,
            max_distance: 14.0,
            emission: Vec3::ZERO,
            bounds: None,
        };

        let fog_rt = render_scene_gpu(&ctx, &scene, &rt_cfg).expect("fog RT");
        let fog_pt = render_scene_gpu(&ctx, &scene, &pt_cfg).expect("fog PT");

        let avg_band = |buf: &[Vec3], x0: usize, x1: usize| -> f32 {
            let mut sum = 0.0f32;
            let mut n = 0usize;
            for y in 24..40 {
                for x in x0..x1 {
                    sum += buf[y * 64 + x].luminance();
                    n += 1;
                }
            }
            sum / n.max(1) as f32
        };

        let rt_shadowed = avg_band(&fog_rt.buffers.beauty, 8, 22);
        let rt_shaft = avg_band(&fog_rt.buffers.beauty, 42, 56);
        let pt_shadowed = avg_band(&fog_pt.buffers.beauty, 8, 22);
        let pt_shaft = avg_band(&fog_pt.buffers.beauty, 42, 56);
        eprintln!(
            "Volumetric god-ray contrast: RT shaft={rt_shaft:.3} shadowed={rt_shadowed:.3} | PT shaft={pt_shaft:.3} shadowed={pt_shadowed:.3}"
        );
        assert!(
            rt_shaft > 0.15 && rt_shaft > rt_shadowed * 2.0,
            "RT volumetric shaft ({rt_shaft:.3}) should shine clearly above shadowed fog ({rt_shadowed:.3})"
        );
        assert!(
            pt_shaft > 0.15 && pt_shaft > pt_shadowed * 2.0,
            "PT volumetric shaft ({pt_shaft:.3}) should shine clearly above shadowed fog ({pt_shadowed:.3})"
        );
    }
}

//! kiln patch k02/k04/k06: the Metal side of Kiln's resident scenes.
//!
//! Mirrors the Vulkan backend's kiln additions (`vulkan/acceleration.rs`, `vulkan/compute.rs`, `vulkan/buffer.rs`,
//! `vulkan/mod.rs`) under the same method names, so the backend-generic `imp/kiln.rs` and the realtime step's GPU
//! FXAA run on Metal unchanged:
//! - BLASes of deformable meshes are built with refit usage and keep their descriptors;
//! - the TLAS instance descriptors stay in a shared buffer, are edited in place and the TLAS is rebuilt per update;
//! - one command buffer per update: deform compute passes, BLAS refits, TLAS rebuild;
//! - memory accounting per device wrapper like Vulkan's (bytes of live buffers / acceleration structures and the
//!   peak; `MTLCreateSystemDefaultDevice` is one shared device, so its `currentAllocatedSize` is process-wide);
//! - the `kernel_kiln_*` kernels, compiled from `kiln.metal` into their own library on first use.

use super::{
    bind_metal_args, msg0_id, msg0_usize, msg0_void, msg1_id, msg1_void, nserror_to_string, nsstring, objc_getClass,
    objc_msgSend, sel, AutoreleasePool, Id, MTLAccelerationStructureSizes, MTLSize, MetalAccelerationStructure,
    MetalArg, MetalBuffer, MetalCommandQueue, MetalComputePipeline, MetalDevice, MetalInstanceDescriptor, MetalLibrary,
    Sel,
};
use crate::upload::{BlasMeshDesc, TlasInstanceDesc};
use jolteon_ir::Mat4;
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::ptr;
use std::rc::Rc;
use std::sync::{Once, OnceLock};

/// MSL source of Kiln's kernels (deform, FXAA, accumulation, bloom, DOF), ports of `vulkan/kiln/*.slang`.
const KILN_MSL: &str = include_str!("kiln.metal");

extern "C" {
    fn object_getClass(object: Id) -> Id;
    fn class_getInstanceMethod(class: Id, name: Sel) -> *mut c_void;
    fn method_getImplementation(method: *mut c_void) -> *const c_void;
    fn method_setImplementation(method: *mut c_void, code: *const c_void) -> *const c_void;
}

/// kiln patch k184: the buffers that Metal Performance Shaders work in when they run OIDN's network. By themselves they take new ones for
/// every run, 466 bytes a pixel, and the system has the old ones back up to a second later: the 16 pieces of a picture piled up to 4 GB.
/// Here a buffer that nobody holds any more serves the next run, which also saves a third of its time.
#[cfg(feature = "oidn")]
pub(crate) mod mps_buffers {
    use super::*;
    use std::sync::Mutex;

    type Make = extern "C" fn(Id, Sel, usize, usize) -> Id;

    /// `-[MTLDevice newBufferWithLength:options:]` as it was.
    static MAKE: OnceLock<Make> = OnceLock::new();
    /// Length, options and the buffer, of which the pool holds one count.
    static POOL: Mutex<Vec<(usize, usize, usize)>> = Mutex::new(Vec::new());
    thread_local! {
        /// This thread runs the network now.
        static ON: Cell<bool> = const { Cell::new(false) };
    }

    extern "C" fn make(device: Id, name: Sel, len: usize, options: usize) -> Id {
        let old = MAKE.get().expect("set before this function is in use");
        if len < 1 << 20 || !ON.get() {
            return old(device, name, len, options);
        }
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the pool's count keeps its buffers alive. A count of 1 is that one: no array and no command buffer holds it any more.
        unsafe {
            if let Some(b) = pool.iter().find(|b| (b.0, b.1) == (len, options) && msg0_usize(b.2 as Id, sel("retainCount")) == 1) {
                return msg0_id(b.2 as Id, sel("retain"));
            }
            let b = old(device, name, len, options);
            if !b.is_null() {
                pool.push((len, options, msg0_id(b, sel("retain")) as usize));
            }
            b
        }
    }

    type Encode = extern "C" fn(Id, Sel, Id, Id, Id, Id, Id);

    /// `-[MPSGraph encodeToCommandBuffer:feeds:targetOperations:resultsDictionary:executionDescriptor:]` as it was.
    static ENCODE: OnceLock<Encode> = OnceLock::new();

    /// kiln patch k230: OIDN does not say where its network runs, and then the system also takes the Neural Engine, when that has room.
    /// It rounds in another way than the card: with other programs beside it, a picture came out one step of brightness off. So: on the card.
    extern "C" fn encode(graph: Id, name: Sel, cmd: Id, feeds: Id, ops: Id, results: Id, how: Id) {
        /// An `MPSGraphExecutionDescriptor`, kept for good.
        static CARD: OnceLock<usize> = OnceLock::new();
        let how = if how.is_null() && ON.get() {
            // SAFETY: two new objects of the framework whose method this is; the second is copied into the first.
            *CARD.get_or_init(|| unsafe {
                let how = msg0_id(objc_getClass(c"MPSGraphExecutionDescriptor".as_ptr()), sel("new"));
                let made = msg0_id(objc_getClass(c"MPSGraphCompilationDescriptor".as_ptr()), sel("new"));
                let level: extern "C" fn(Id, Sel, u64) = std::mem::transmute(objc_msgSend as *const c_void);
                level(made, sel("setOptimizationLevel:"), 0); // 1, the default, also takes "HW blocks like the NeuralEngine and CPU"
                msg1_void(how, sel("setCompilationDescriptor:"), made);
                msg0_void(made, sel("release"));
                how as usize
            }) as Id
        } else {
            how
        };
        ENCODE.get().expect("set before this function is in use")(graph, name, cmd, feeds, ops, results, how)
    }

    /// `f` runs the network; the buffers it asks for on this thread come from the pool.
    pub(crate) fn again<T>(f: impl FnOnce() -> T) -> T {
        static HOOK: Once = Once::new();
        HOOK.call_once(|| {
            // SAFETY: runtime calls on the class of the one Metal device and on MPSGraph; `make` and `encode` have the types of the methods they
            // stand for.
            unsafe {
                let m = class_getInstanceMethod(object_getClass(super::super::MTLCreateSystemDefaultDevice()), sel("newBufferWithLength:options:"));
                if !m.is_null() {
                    let _ = MAKE.set(std::mem::transmute::<*const c_void, Make>(method_getImplementation(m)));
                    method_setImplementation(m, make as *const c_void);
                }
                // not there when OIDN runs on the processor
                let graph = objc_getClass(c"MPSGraph".as_ptr());
                let name = sel("encodeToCommandBuffer:feeds:targetOperations:resultsDictionary:executionDescriptor:");
                let m = if graph.is_null() || std::env::var_os("KILN_OIDN_ANE").is_some() { ptr::null_mut() } else { class_getInstanceMethod(graph, name) };
                if !m.is_null() {
                    let _ = ENCODE.set(std::mem::transmute::<*const c_void, Encode>(method_getImplementation(m)));
                    method_setImplementation(m, encode as *const c_void);
                }
            }
        });
        // what the run leaves to the pool of this thread goes with it: a picture in parts makes nine runs, and a server's thread never ends
        let _pool = AutoreleasePool::new();
        ON.set(true);
        let r = f();
        ON.set(false);
        r
    }

    /// Bytes in the pool.
    pub(crate) fn held() -> u64 {
        POOL.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|b| b.0 as u64).sum()
    }

    /// Give back the buffers.
    pub(crate) fn let_go() {
        for (_, _, b) in POOL.lock().unwrap_or_else(|e| e.into_inner()).drain(..) {
            // SAFETY: the count of the pool.
            unsafe { msg0_void(b as Id, sel("release")) };
        }
    }
}

/// kiln patch k217: what a library gave to the card, to ask how it ended. When another program crashes the card, or its memory runs
/// out, macOS throws away work that was on it. Metal notes that on the command buffer, but OIDN and wgpu do not look there, and the
/// buffers keep what was in them: a piece of a film's picture showed the piece that was cleaned before it.
pub struct Sent(Vec<Id>);

thread_local! {
    /// What this thread commits while [`Sent::by`] runs, each with a count of ours.
    static SENT: RefCell<Option<Vec<Id>>> = const { RefCell::new(None) };
}

/// `-[MTLCommandBuffer commit]` as it was.
static COMMIT: OnceLock<extern "C" fn(Id, Sel)> = OnceLock::new();

extern "C" fn commit(cmd: Id, name: Sel) {
    // a thread that ends has no list any more
    let _ = SENT.try_with(|s| {
        if let Some(s) = s.borrow_mut().as_mut() {
            // SAFETY: a live command buffer; `Sent` gives the count back
            s.push(unsafe { msg0_id(cmd, sel("retain")) });
        }
    });
    COMMIT.get().expect("set before this function is in use")(cmd, name)
}

impl Sent {
    /// `f`, and what it gave to the card on this thread.
    pub fn by<T>(f: impl FnOnce() -> T) -> (T, Sent) {
        static HOOK: Once = Once::new();
        HOOK.call_once(|| {
            let _pool = AutoreleasePool::new();
            // SAFETY: runtime calls on the class of the device's command buffers; `commit` has the types of the method it stands for.
            // Without a device all of them are about nil, and nothing is changed.
            unsafe {
                let queue = msg0_id(super::MTLCreateSystemDefaultDevice(), sel("newCommandQueue"));
                let m = class_getInstanceMethod(object_getClass(msg0_id(queue, sel("commandBuffer"))), sel("commit"));
                if !m.is_null() {
                    let _ = COMMIT.set(std::mem::transmute::<*const c_void, extern "C" fn(Id, Sel)>(method_getImplementation(m)));
                    method_setImplementation(m, commit as *const c_void);
                }
                msg0_void(queue, sel("release"));
            }
        });
        let outer = SENT.replace(Some(Vec::new()));
        let r = f();
        (r, Sent(SENT.replace(outer).unwrap_or_default()))
    }

    /// Wait for it. The first of it that came to nothing.
    pub fn ended(self) -> Result<(), String> {
        let _pool = AutoreleasePool::new();
        for &cmd in &self.0 {
            // SAFETY: a command buffer that was committed, alive by our count
            unsafe {
                msg0_void(cmd, sel("waitUntilCompleted"));
                let e = msg0_id(cmd, sel("error"));
                if !e.is_null() {
                    return Err(format!("the graphics card threw work away: {}", nserror_to_string(e)));
                }
            }
        }
        Ok(())
    }

    /// How many command buffers it is.
    #[doc(hidden)]
    pub fn runs(&self) -> usize {
        self.0.len()
    }
}

impl Drop for Sent {
    fn drop(&mut self) {
        for &cmd in &self.0 {
            // SAFETY: the count of `commit`
            unsafe { msg0_void(cmd, sel("release")) };
        }
    }
}

/// `MTLAccelerationStructureUsageRefit`.
const USAGE_REFIT: usize = 1;
/// `MTLAccelerationStructureUsagePreferFastBuild`.
const USAGE_PREFER_FAST_BUILD: usize = 1 << 1;
/// Upper bound of the temporary BLAS build scratch (same budget as the one-shot build).
const SCRATCH_BUDGET: usize = 64 * 1024 * 1024;
/// kiln patch k178: the same for the updates of a resident scene. It stays with the scene: room for every tree at once was
/// 580 MB for a furred one.
const UPDATE_BUDGET: usize = 128 * 1024 * 1024;

fn align256(n: usize) -> usize {
    (n.max(256) + 255) & !255
}

/// kiln patch k04: bytes held by the live buffers / acceleration structures of one [`MetalDevice`], and the peak.
#[derive(Default)]
pub(super) struct MemCounter {
    allocated: Cell<u64>,
    peak: Cell<u64>,
}

/// One resource's `allocatedSize`, counted in its device's [`MemCounter`] until dropped.
pub(super) struct MemTicket {
    counter: Rc<MemCounter>,
    bytes: u64,
}

impl Drop for MemTicket {
    fn drop(&mut self) {
        self.counter.allocated.set(self.counter.allocated.get().saturating_sub(self.bytes));
    }
}

/// Kiln's kernel library (`newLibraryWithSource:` result, +1 retained).
pub(super) struct KilnLibrary(Id);

impl Drop for KilnLibrary {
    fn drop(&mut self) {
        unsafe { msg0_void(self.0, sel("release")) }
    }
}

/// What per-frame BLAS refits and TLAS rebuilds need.
pub(super) struct Resident {
    /// Retained primitive descriptor of each BLAS built with refit usage (null for static BLASes).
    blas_descs: Vec<Id>,
    /// Scratch memory for a refit and for a new build of each refittable BLAS, out of `refit_scratch`.
    update_need: Vec<[usize; 2]>,
    refit_scratch: Option<MetalBuffer>,
    /// Retained instance descriptor of the TLAS (references `inst_buf` and every BLAS).
    tlas_desc: Id,
    inst_buf: MetalBuffer,
    inst_count: usize,
    /// Ray mask of each instance as uploaded (hidden instances get mask 0).
    masks: Vec<u32>,
    tlas_scratch: MetalBuffer,
    /// kiln patch k90: the last `pool` instances are written in place, `pool_live` of them are drawn.
    pool: usize,
    pool_live: usize,
    /// kiln patch k90: BLASes built anew instead of refit.
    rebuilt: Vec<bool>,
    dirty: bool,
}

impl Drop for Resident {
    fn drop(&mut self) {
        unsafe {
            msg0_void(self.tlas_desc, sel("release"));
            for &d in &self.blas_descs {
                if !d.is_null() {
                    msg0_void(d, sel("release"));
                }
            }
        }
    }
}

/// Releases retained descriptors if the resident build fails part way.
struct Retained(Vec<Id>);

impl Drop for Retained {
    fn drop(&mut self) {
        for &d in &self.0 {
            if !d.is_null() {
                unsafe { msg0_void(d, sel("release")) }
            }
        }
    }
}

/// kiln patch k90: a TLAS instance record of the mesh-copy pool.
pub(crate) type PoolRecord = MetalInstanceDescriptor;

fn instance_columns(m: &Mat4) -> [[f32; 3]; 4] {
    let c = m.cols;
    [
        [c[0][0], c[0][1], c[0][2]],
        [c[1][0], c[1][1], c[1][2]],
        [c[2][0], c[2][1], c[2][2]],
        [c[3][0], c[3][1], c[3][2]],
    ]
}

/// Same instance record as the one-shot build (`build_instanced_acceleration_structure_with_overlap`).
fn metal_instance(inst: &TlasInstanceDesc) -> MetalInstanceDescriptor {
    // MTLAccelerationStructureInstanceOptionDisableTriangleCulling = 1, Opaque = 4, NonOpaque = 8
    let opts = 1u32 | if inst.opaque { 4u32 } else { 8u32 };
    MetalInstanceDescriptor {
        columns: instance_columns(&inst.transform),
        options: opts,
        mask: inst.mask,
        intersection_function_table_offset: 0,
        acceleration_structure_index: inst.blas_index,
    }
}

/// Encode 2D compute passes into an open compute encoder (same threadgroup shape as `dispatch_2d_chain_sync`).
unsafe fn encode_passes(enc: Id, passes: &[(&MetalComputePipeline, &[MetalArg<'_>], usize, usize)]) {
    let dispatch: extern "C" fn(Id, Sel, MTLSize, MTLSize) = std::mem::transmute(objc_msgSend as *const c_void);
    for &(pso, args, w, h) in passes {
        msg1_void(enc, sel("setComputePipelineState:"), pso.raw);
        bind_metal_args(enc, args);
        let tg_w = 8usize.min(pso.max_threads.max(1));
        let tg_h = 8usize.min((pso.max_threads / tg_w).max(1));
        dispatch(
            enc,
            sel("dispatchThreads:threadsPerThreadgroup:"),
            MTLSize { width: w, height: h, depth: 1 },
            MTLSize { width: tg_w, height: tg_h, depth: 1 },
        );
    }
}

impl MetalBuffer {
    /// kiln patch k02: usable size in bytes.
    pub(crate) fn byte_len(&self) -> usize {
        self.len
    }
}

impl MetalDevice {
    /// kiln patch k02: buffer the acceleration-structure builds read in place (unified memory: a shared buffer).
    pub(crate) fn new_as_input_buffer_from_slice<T: Copy>(&self, slice: &[T]) -> Result<MetalBuffer, String> {
        self.new_buffer_from_slice(slice)
    }

    /// kiln patch k04: count `raw` (a live `MTLResource`) in this device's memory stats until the ticket drops.
    pub(super) fn ticket(&self, raw: Id) -> MemTicket {
        // SAFETY: `raw` is a live MTLBuffer / MTLAccelerationStructure (both are MTLResource).
        let bytes = unsafe { msg0_usize(raw, sel("allocatedSize")) } as u64;
        let m = &self.mem;
        m.allocated.set(m.allocated.get() + bytes);
        m.peak.set(m.peak.get().max(m.allocated.get()));
        MemTicket { counter: Rc::clone(m), bytes }
    }

    /// kiln patch k04: tickets for a TLAS and its BLASes.
    pub(super) fn tickets(&self, tlas: Id, blases: &[Id]) -> Vec<MemTicket> {
        std::iter::once(tlas).chain(blases.iter().copied()).map(|r| self.ticket(r)).collect()
    }

    /// kiln patch k04: `(current, peak)` bytes of device memory allocated through this device.
    pub(crate) fn memory_stats(&self) -> (u64, u64) {
        (self.mem.allocated.get(), self.mem.peak.get())
    }

    /// kiln patch k04: restart peak tracking from the current allocation.
    pub(crate) fn reset_peak(&self) {
        self.mem.peak.set(self.mem.allocated.get());
    }

    /// kiln patch k02/k06: Kiln's kernel library, compiled on first use with fast math off so the kernels round
    /// like their Vulkan (Slang) and CPU references.
    pub(super) fn kiln_library(&self, lib: &MetalLibrary) -> Result<Id, String> {
        if let Some(k) = lib.kiln.get() {
            return Ok(k.0);
        }
        let _pool = AutoreleasePool::new();
        // SAFETY: valid Metal device; `MTLCompileOptions` is created and released here.
        let raw = unsafe {
            let opts_cls = objc_getClass(c"MTLCompileOptions".as_ptr());
            let opts = if opts_cls.is_null() { ptr::null_mut() } else { msg0_id(msg0_id(opts_cls, sel("alloc")), sel("init")) };
            if !opts.is_null() {
                let set_bool: extern "C" fn(Id, Sel, u8) = std::mem::transmute(objc_msgSend as *const c_void);
                set_bool(opts, sel("setFastMathEnabled:"), 0);
            }
            let mut err: Id = ptr::null_mut();
            let f: extern "C" fn(Id, Sel, Id, Id, *mut Id) -> Id = std::mem::transmute(objc_msgSend as *const c_void);
            let raw = f(self.raw, sel("newLibraryWithSource:options:error:"), nsstring(KILN_MSL), opts, &mut err);
            if !opts.is_null() {
                msg0_void(opts, sel("release"));
            }
            if raw.is_null() {
                return Err(format!("Metal: Kiln kernel compile failed: {}", nserror_to_string(err)));
            }
            raw
        };
        Ok(lib.kiln.get_or_init(|| KilnLibrary(raw)).0)
    }

    /// kiln patch k02: build the BLASes straight from the resident vertex / index buffers and keep everything
    /// per-frame refits need. BLASes with `allow_update` can be refit after their vertices change; the TLAS is
    /// rebuilt in place per update.
    pub(crate) fn build_resident_acceleration_structure(
        &self,
        queue: &MetalCommandQueue,
        vbuf: &MetalBuffer,
        ibuf: &MetalBuffer,
        meshes: &[BlasMeshDesc],
        instances: &[TlasInstanceDesc],
    ) -> Result<MetalAccelerationStructure, String> {
        let _pool = AutoreleasePool::new();
        if meshes.is_empty() || instances.is_empty() {
            return Err("Metal HW-BVH: empty mesh or instance list".into());
        }
        if let Some(bad) = instances.iter().find(|i| i.blas_index as usize >= meshes.len()) {
            return Err(format!("Metal HW-BVH: instance references BLAS {} of {}", bad.blas_index, meshes.len()));
        }
        // SAFETY: every object below is created from this live device; descriptors are autoreleased into `_pool`
        // unless retained (and then released by `Retained` / `Resident`).
        unsafe {
            let tri_cls = objc_getClass(c"MTLAccelerationStructureTriangleGeometryDescriptor".as_ptr());
            let prim_cls = objc_getClass(c"MTLPrimitiveAccelerationStructureDescriptor".as_ptr());
            let inst_cls = objc_getClass(c"MTLInstanceAccelerationStructureDescriptor".as_ptr());
            let nsarray_cls = objc_getClass(c"NSArray".as_ptr());
            if tri_cls.is_null() || prim_cls.is_null() || inst_cls.is_null() || nsarray_cls.is_null() {
                return Err("Metal HW-BVH: acceleration structure classes unavailable".into());
            }
            let set_usize: extern "C" fn(Id, Sel, usize) = std::mem::transmute(objc_msgSend as *const c_void);
            let set_bool: extern "C" fn(Id, Sel, u8) = std::mem::transmute(objc_msgSend as *const c_void);
            let get_sizes: extern "C" fn(Id, Sel, Id) -> MTLAccelerationStructureSizes =
                std::mem::transmute(objc_msgSend as *const c_void);
            let new_accel: extern "C" fn(Id, Sel, usize) -> Id = std::mem::transmute(objc_msgSend as *const c_void);
            let build_fn: extern "C" fn(Id, Sel, Id, Id, Id, usize) =
                std::mem::transmute(objc_msgSend as *const c_void);

            // Owns the TLAS and BLASes from here on, so an early return releases them.
            let mut accel =
                MetalAccelerationStructure { raw: ptr::null_mut(), blases: Vec::with_capacity(meshes.len()), resident: None, _mem: Vec::new() };
            let mut keep = Retained(Vec::with_capacity(meshes.len() + 1));
            let mut build_descs: Vec<(Id, usize)> = Vec::with_capacity(meshes.len());
            let mut update_need = Vec::with_capacity(meshes.len());
            let (mut refit_total, mut refit_most) = (0usize, 0usize);
            let mut max_single_scratch = 256usize;

            // 1. One BLAS per unique mesh; refittable ones keep their descriptor.
            for m in meshes {
                let geom_desc = msg0_id(tri_cls, sel("descriptor"));
                msg1_void(geom_desc, sel("setVertexBuffer:"), vbuf.raw);
                set_usize(geom_desc, sel("setVertexBufferOffset:"), m.vert_offset * 32);
                set_usize(geom_desc, sel("setVertexFormat:"), 30); // MTLAttributeFormatFloat3 = 30
                set_usize(geom_desc, sel("setVertexStride:"), 32); // sizeof(GpuVertex)
                msg1_void(geom_desc, sel("setIndexBuffer:"), ibuf.raw);
                set_usize(geom_desc, sel("setIndexBufferOffset:"), m.tri_offset * 12);
                set_usize(geom_desc, sel("setIndexType:"), 1); // MTLIndexTypeUInt32 = 1
                set_usize(geom_desc, sel("setTriangleCount:"), m.tri_count);
                set_bool(geom_desc, sel("setOpaque:"), u8::from(m.opaque));

                let geom_arr = msg1_id(nsarray_cls, sel("arrayWithObject:"), geom_desc);
                let accel_desc = msg0_id(prim_cls, sel("descriptor"));
                msg1_void(accel_desc, sel("setGeometryDescriptors:"), geom_arr);
                let mut usage = 0usize;
                if m.allow_update {
                    usage |= USAGE_REFIT;
                }
                if m.tri_count >= 100_000 {
                    usage |= USAGE_PREFER_FAST_BUILD;
                }
                set_usize(accel_desc, sel("setUsage:"), usage);

                let sizes = get_sizes(self.raw, sel("accelerationStructureSizesWithDescriptor:"), accel_desc);
                let blas = new_accel(
                    self.raw,
                    sel("newAccelerationStructureWithSize:"),
                    sizes.acceleration_structure_size.max(256),
                );
                if blas.is_null() {
                    return Err("Metal HW-BVH: BLAS allocation failed".into());
                }
                accel.blases.push(blas);
                let scratch = align256(sizes.build_scratch_buffer_size);
                max_single_scratch = max_single_scratch.max(scratch);
                build_descs.push((accel_desc, scratch));
                if m.allow_update {
                    keep.0.push(msg0_id(accel_desc, sel("retain")));
                    // kiln patch k90: enough to build it anew too
                    let need = [sizes.refit_scratch_buffer_size, sizes.build_scratch_buffer_size].map(align256);
                    update_need.push(need);
                    let most = need[0].max(need[1]);
                    refit_total += most;
                    refit_most = refit_most.max(most);
                } else {
                    keep.0.push(ptr::null_mut());
                    update_need.push([0; 2]);
                }
            }

            // 2. TLAS over a shared instance-descriptor buffer that updates edit in place.
            let metal_insts: Vec<MetalInstanceDescriptor> = instances.iter().map(metal_instance).collect();
            let inst_buf = self.new_buffer_from_slice(&metal_insts)?;
            let array_with_objs: extern "C" fn(Id, Sel, *const Id, usize) -> Id =
                std::mem::transmute(objc_msgSend as *const c_void);
            let blas_array =
                array_with_objs(nsarray_cls, sel("arrayWithObjects:count:"), accel.blases.as_ptr(), accel.blases.len());
            let tlas_desc = msg0_id(inst_cls, sel("descriptor"));
            msg1_void(tlas_desc, sel("setInstanceDescriptorBuffer:"), inst_buf.raw);
            set_usize(tlas_desc, sel("setInstanceDescriptorBufferOffset:"), 0);
            set_usize(tlas_desc, sel("setInstanceDescriptorStride:"), 64);
            set_usize(tlas_desc, sel("setInstanceCount:"), metal_insts.len());
            msg1_void(tlas_desc, sel("setInstancedAccelerationStructures:"), blas_array);
            let tlas_desc = msg0_id(tlas_desc, sel("retain"));
            let mut tlas_keep = Retained(vec![tlas_desc]);

            let tlas_sizes = get_sizes(self.raw, sel("accelerationStructureSizesWithDescriptor:"), tlas_desc);
            accel.raw =
                new_accel(self.raw, sel("newAccelerationStructureWithSize:"), tlas_sizes.acceleration_structure_size.max(256));
            if accel.raw.is_null() {
                return Err("Metal HW-BVH: TLAS allocation failed".into());
            }
            let tlas_scratch = self.new_buffer_empty(align256(tlas_sizes.build_scratch_buffer_size))?;
            let refit_scratch = if refit_total > 0 { Some(self.new_buffer_empty(refit_total.min(UPDATE_BUDGET.max(refit_most)))?) } else { None };
            let total_scratch: usize = build_descs.iter().map(|&(_, s)| s).sum();
            let scratch_cap = total_scratch.min(SCRATCH_BUDGET.max(max_single_scratch));
            let scratch = self.new_buffer_empty(scratch_cap)?;

            // 3. All BLAS builds (batched by scratch budget) + the TLAS build in one command buffer.
            let cmd = msg0_id(queue.raw, sel("commandBuffer"));
            if cmd.is_null() {
                return Err("Metal: commandBuffer returned nil".into());
            }
            let mut cursor = 0usize;
            while cursor < accel.blases.len() {
                let enc = msg0_id(cmd, sel("accelerationStructureCommandEncoder"));
                let mut offset = 0usize;
                while cursor < accel.blases.len() {
                    let (desc, sz) = build_descs[cursor];
                    if offset > 0 && offset + sz > scratch_cap {
                        break;
                    }
                    build_fn(
                        enc,
                        sel("buildAccelerationStructure:descriptor:scratchBuffer:scratchBufferOffset:"),
                        accel.blases[cursor],
                        desc,
                        scratch.raw,
                        offset,
                    );
                    offset += sz;
                    cursor += 1;
                }
                msg0_void(enc, sel("endEncoding"));
            }
            let enc = msg0_id(cmd, sel("accelerationStructureCommandEncoder"));
            build_fn(
                enc,
                sel("buildAccelerationStructure:descriptor:scratchBuffer:scratchBufferOffset:"),
                accel.raw,
                tlas_desc,
                tlas_scratch.raw,
                0,
            );
            msg0_void(enc, sel("endEncoding"));
            msg0_void(cmd, sel("commit"));
            msg0_void(cmd, sel("waitUntilCompleted"));
            queue.count(cmd, true); // kiln patch k165
            let err = msg0_id(cmd, sel("error"));
            if !err.is_null() {
                return Err(format!("Metal HW-BVH resident BLAS/TLAS build failed: {}", nserror_to_string(err)));
            }
            accel._mem = self.tickets(accel.raw, &accel.blases);

            tlas_keep.0.clear(); // owned by `Resident` from here on
            accel.resident = Some(Resident {
                blas_descs: std::mem::take(&mut keep.0),
                update_need,
                refit_scratch,
                tlas_desc,
                inst_buf,
                inst_count: metal_insts.len(),
                masks: instances.iter().map(|i| i.mask).collect(),
                tlas_scratch,
                pool: 0,
                pool_live: 0,
                rebuilt: vec![false; meshes.len()],
                dirty: false,
            });
            Ok(accel)
        }
    }
}

impl MetalAccelerationStructure {
    /// kiln patch k179: every tree and what renews them. The descriptors own the trees and the vertices as well.
    pub(crate) fn let_go(&mut self) {
        self.resident = None;
        for t in self.blases.drain(..).chain([std::mem::replace(&mut self.raw, ptr::null_mut())]) {
            // SAFETY: owned (+1), and not reachable from here any more; a message to nil does nothing.
            unsafe { msg0_void(t, sel("release")) }
        }
        self._mem.clear();
    }

    fn resident_mut(&mut self) -> Result<&mut Resident, String> {
        self.resident.as_mut().ok_or_else(|| "acceleration structure was not built resident".to_string())
    }

    /// Change TLAS instance `idx`; one that stays as it was needs no new tree (kiln patch k142).
    fn edit_instance(&mut self, idx: usize, edit: impl FnOnce(&mut MetalInstanceDescriptor) -> bool) -> Result<(), String> {
        let r = self.resident_mut()?;
        let n = r.inst_count;
        let inst = r.inst_buf.as_mut_slice::<MetalInstanceDescriptor>(n).get_mut(idx).ok_or("TLAS instance index out of range")?;
        r.dirty |= edit(inst);
        Ok(())
    }

    /// kiln patch k02: new object-to-world transform of TLAS instance `idx` (applied by the next update).
    pub(crate) fn set_instance_transform(&mut self, idx: usize, m: &Mat4) -> Result<(), String> {
        let columns = instance_columns(m);
        self.edit_instance(idx, |i| std::mem::replace(&mut i.columns, columns) != columns)
    }

    /// kiln patch k02: show or hide TLAS instance `idx` (hidden = mask 0; applied by the next update).
    pub(crate) fn set_instance_visible(&mut self, idx: usize, visible: bool) -> Result<(), String> {
        let mask = if visible { *self.resident_mut()?.masks.get(idx).ok_or("TLAS instance index out of range")? } else { 0 };
        self.edit_instance(idx, |i| std::mem::replace(&mut i.mask, mask) != mask)
    }

    /// kiln patch k90: the last `n` instances become a pool, written by `kernel_kiln_copies`.
    pub(crate) fn make_pool(&mut self, n: usize) -> Result<(), String> {
        let r = self.resident_mut()?;
        r.inst_count = r.inst_count.checked_sub(n).ok_or("pool larger than the TLAS")?;
        (r.pool, r.pool_live, r.dirty) = (n, 0, true);
        Ok(())
    }

    /// kiln patch k90: the records of `protos` (as uploaded, visible); the first `live` slots of the pool are drawn.
    pub(crate) fn pool_protos(&mut self, protos: &[usize], live: usize) -> Result<Vec<PoolRecord>, String> {
        let r = self.resident_mut()?;
        if live > r.pool {
            return Err(format!("{live} mesh copies do not fit {} slots", r.pool));
        }
        let fixed = r.inst_count;
        let mut recs = Vec::with_capacity(protos.len());
        for &t in protos {
            let mut rec = *r.inst_buf.as_mut_slice::<PoolRecord>(fixed).get(t).ok_or("TLAS instance index out of range")?;
            rec.mask = r.masks[t];
            recs.push(rec);
        }
        (r.pool_live, r.dirty) = (live, true);
        Ok(recs)
    }

    /// kiln patch k91: the instance records, for a kernel that moves the pool, and the first of its slots.
    pub(crate) fn pool_records(&mut self) -> Result<(&MetalBuffer, usize), String> {
        let r = self.resident_mut()?;
        r.dirty = true;
        Ok((&r.inst_buf, r.inst_count))
    }

    /// kiln patch k136: the next `commit` has work.
    pub(crate) fn touch(&mut self) {
        self.resident.iter_mut().for_each(|r| r.dirty = true);
    }

    /// kiln patch k136: on Metal hidden bodies keep their structure (they are not bent either).
    pub(crate) fn drop_blas(&mut self, _: u32) -> Result<bool, String> {
        Ok(false)
    }

    pub(crate) fn restore_blas(&mut self, _: u32) -> Result<(), String> {
        Ok(())
    }

    /// kiln patch k90: build BLAS `b` anew from its first `tris` triangles whenever it is updated.
    pub(crate) fn set_blas_triangles(&mut self, b: u32, tris: u32) -> Result<(), String> {
        let r = self.resident_mut()?;
        let d = *r.blas_descs.get(b as usize).ok_or("BLAS index out of range")?;
        if d.is_null() {
            return Err(format!("BLAS {b} was not built with refit usage"));
        }
        // SAFETY: a retained primitive descriptor with one triangle geometry.
        unsafe {
            let set_usize: extern "C" fn(Id, Sel, usize) = std::mem::transmute(objc_msgSend as *const c_void);
            let geo = msg0_id(msg0_id(d, sel("geometryDescriptors")), sel("firstObject"));
            set_usize(geo, sel("setTriangleCount:"), tris as usize);
        }
        r.rebuilt[b as usize] = true;
        Ok(())
    }

    /// kiln patch k02: whether the next update has TLAS work even without BLAS refits.
    pub(crate) fn needs_tlas_rebuild(&self) -> bool {
        self.resident.as_ref().is_some_and(|r| r.dirty)
    }
}

impl MetalCommandQueue {
    /// kiln patch k02: one command buffer for a resident-scene update: `passes` (GPU skinning / morph targets
    /// rewriting vertices), then refits of the `refit` BLASes (new builds of those that are also in `anew`) and a rebuild of `accel`'s TLAS.
    pub(crate) fn update_resident_sync(
        &self,
        passes: &[(&MetalComputePipeline, &[MetalArg<'_>], usize, usize)],
        accel: &mut MetalAccelerationStructure,
        refit: &[u32],
        anew: &[u32],
    ) -> Result<(), String> {
        let _pool = AutoreleasePool::new();
        let MetalAccelerationStructure { raw: tlas, blases, resident, .. } = accel;
        let r = resident.as_mut().ok_or("acceleration structure was not built resident")?;
        for &b in refit {
            match r.blas_descs.get(b as usize) {
                None => return Err("BLAS index out of range".into()),
                Some(d) if d.is_null() => return Err(format!("BLAS {b} was not built with refit usage")),
                Some(_) => {}
            }
        }
        // SAFETY: every handle belongs to this queue's device; all buffers are tracked (hazard tracking default),
        // so the refits see the compute passes' vertex writes and the TLAS build sees the refits.
        unsafe {
            let cmd = msg0_id(self.raw, sel("commandBuffer"));
            if cmd.is_null() {
                return Err("Metal: commandBuffer returned nil".into());
            }
            if !passes.is_empty() {
                let enc = msg0_id(cmd, sel("computeCommandEncoder"));
                if enc.is_null() {
                    return Err("Metal: computeCommandEncoder returned nil".into());
                }
                encode_passes(enc, passes);
                msg0_void(enc, sel("endEncoding"));
            }
            if !refit.is_empty() {
                let scratch = r.refit_scratch.as_ref().ok_or("no BLAS was built with refit usage")?;
                let refit_fn: extern "C" fn(Id, Sel, Id, Id, Id, Id, usize) =
                    std::mem::transmute(objc_msgSend as *const c_void);
                let build_fn: extern "C" fn(Id, Sel, Id, Id, Id, usize) =
                    std::mem::transmute(objc_msgSend as *const c_void);
                let mut enc = msg0_id(cmd, sel("accelerationStructureCommandEncoder"));
                let mut at = 0;
                for &b in refit {
                    let b = b as usize;
                    let new = r.rebuilt[b] || anew.contains(&(b as u32));
                    let need = r.update_need[b][usize::from(new)];
                    if at + need > scratch.byte_len() {
                        // kiln patch k178: the next ones wait for these, in the same memory
                        msg0_void(enc, sel("endEncoding"));
                        enc = msg0_id(cmd, sel("accelerationStructureCommandEncoder"));
                        at = 0;
                    }
                    let offset = at;
                    at += need;
                    if new {
                        build_fn(
                            enc,
                            sel("buildAccelerationStructure:descriptor:scratchBuffer:scratchBufferOffset:"),
                            blases[b],
                            r.blas_descs[b],
                            scratch.raw,
                            offset,
                        );
                        continue;
                    }
                    refit_fn(
                        enc,
                        sel("refitAccelerationStructure:descriptor:destination:scratchBuffer:scratchBufferOffset:"),
                        blases[b],
                        r.blas_descs[b],
                        ptr::null_mut(), // nil destination = refit in place
                        scratch.raw,
                        offset,
                    );
                }
                msg0_void(enc, sel("endEncoding"));
            }
            if r.pool > 0 {
                let set_usize: extern "C" fn(Id, Sel, usize) = std::mem::transmute(objc_msgSend as *const c_void);
                set_usize(r.tlas_desc, sel("setInstanceCount:"), r.inst_count + r.pool_live);
            }
            let build_fn: extern "C" fn(Id, Sel, Id, Id, Id, usize) =
                std::mem::transmute(objc_msgSend as *const c_void);
            let enc = msg0_id(cmd, sel("accelerationStructureCommandEncoder"));
            build_fn(
                enc,
                sel("buildAccelerationStructure:descriptor:scratchBuffer:scratchBufferOffset:"),
                *tlas,
                r.tlas_desc,
                r.tlas_scratch.raw,
                0,
            );
            msg0_void(enc, sel("endEncoding"));
            msg0_void(cmd, sel("commit"));
            msg0_void(cmd, sel("waitUntilCompleted"));
            self.count(cmd, true);
            let err = msg0_id(cmd, sel("error"));
            if !err.is_null() {
                return Err(format!("Metal resident update failed: {}", nserror_to_string(err)));
            }
        }
        r.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// kiln patch k217: the driver refuses work on a buffer that is gone (it never reaches the card), and only the command buffer says so.
    #[test]
    fn work_that_came_to_nothing_is_told() {
        let Ok(d) = MetalDevice::system_default() else { return crate::tests::test_skipped("no Metal device") };
        let q = d.new_command_queue().unwrap();
        let fill = |gone: bool| {
            let _pool = AutoreleasePool::new();
            // SAFETY: Metal calls with their own types; the command buffer keeps no count of the buffer
            unsafe {
                let make: extern "C" fn(Id, Sel, usize, usize) -> Id = std::mem::transmute(objc_msgSend as *const c_void);
                let fill: extern "C" fn(Id, Sel, Id, [usize; 2], u8) = std::mem::transmute(objc_msgSend as *const c_void);
                let b = make(d.raw, sel("newBufferWithLength:options:"), 1 << 20, 0);
                let cmd = msg0_id(q.raw, sel("commandBufferWithUnretainedReferences"));
                let enc = msg0_id(cmd, sel("blitCommandEncoder"));
                fill(enc, sel("fillBuffer:range:value:"), b, [0, 1 << 20], 7);
                msg0_void(enc, sel("endEncoding"));
                if gone {
                    msg0_void(b, sel("release"));
                }
                let ((), sent) = Sent::by(|| msg0_void(cmd, sel("commit")));
                let r = (sent.runs(), sent.ended());
                if !gone {
                    msg0_void(b, sel("release"));
                }
                r
            }
        };
        assert_eq!(fill(false), (1, Ok(())));
        let (runs, r) = fill(true);
        eprintln!("{r:?}");
        assert!(runs == 1 && r.unwrap_err().contains("threw work away"));
        // what is committed at another time is not kept
        assert!(SENT.with_borrow(|s| s.is_none()));
    }
}

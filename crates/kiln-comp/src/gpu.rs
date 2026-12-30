// SPDX-License-Identifier: GPL-2.0-or-later
// Node parameter set-up ported from Blender's compositor (source/blender/nodes/composite,
// source/blender/compositor), Copyright Blender Authors, GPL-2.0-or-later.
// Kiln as a whole is GPL-3.0-or-later.

//! The GPU runner: wgpu device, one compute pipeline per kernel, a buffer pool, and the node encoders.

use crate::curves;
use crate::ir::*;
use crate::look::{self, Shot};
use crate::{Error, Result};
use bytemuck::{Pod, Zeroable};
use std::collections::HashMap;
use std::num::NonZeroU64;
use std::time::Instant;

const WGSL: &str = concat!(include_str!("comp.wgsl"), include_str!("look.wgsl"));
const ENTRIES: &[&str] = &[
    "copy",
    "fill",
    "highlights",
    "bloom_down",
    "bloom_up",
    "glare_mix",
    "streak_filter",
    "accumulate",
    "ghost_base",
    "ghost_acc",
    "simple_star",
    "blur_pass",
    "blur_half",
    "blur_full",
    "filter3",
    "color",
    "mix_node",
    "alpha_over",
    "lens",
    "mask",
    "math",
    "vector_math",
    "map_range",
    "vignette",
    "grain",
    "flare",
];
const STRIDE: u64 = 256;
const MAX_GLARE_ITERATIONS: i32 = 5;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct P {
    sa: [i32; 2],
    sb: [i32; 2],
    sc: [i32; 2],
    so: [i32; 2],
    mode: i32,
    flag: i32,
    n: i32,
    k: i32,
    f: [[f32; 4]; 7],
    ka: [f32; 4],
    kb: [f32; 4],
    kc: [f32; 4],
}

const FLAG_KA: i32 = 1;
const FLAG_KB: i32 = 2;
const FLAG_KC: i32 = 4;
const FLAG_X: i32 = 8;
const FLAG_Y: i32 = 16;
/// Float-socket read mode of input a (bits 5-6), b (7-8), c (9-10); see `fl` in comp.wgsl.
const SHIFT_A: i32 = 5;
const SHIFT_B: i32 = 7;
const SHIFT_C: i32 = 9;

/// An RGBA f32 image on the GPU (rows top-down).
#[derive(Clone, Debug)]
pub struct Image {
    pub buf: wgpu::Buffer,
    pub w: u32,
    pub h: u32,
}

impl Image {
    fn size(&self) -> [i32; 2] {
        [self.w as i32, self.h as i32]
    }
}

/// An input to a kernel: an image or a constant, with its socket type.
#[derive(Clone)]
enum In {
    /// A colour image.
    Img(Image),
    /// A node output of the given socket type.
    Node(Image, Kind),
    K([f32; 4], Kind),
}

/// How a float socket reads a source of this type (see `fl` in comp.wgsl).
fn float_mode(k: Kind) -> i32 {
    match k {
        Kind::Color => 0,
        Kind::Float => 1,
        Kind::Vector => 2,
    }
}

struct Cmd {
    entry: &'static str,
    p: P,
    a: Option<wgpu::Buffer>,
    b: Option<wgpu::Buffer>,
    c: Option<wgpu::Buffer>,
    o: wgpu::Buffer,
    groups: [u32; 3],
}

/// Per-node timing from [`Comp::run_timed`].
#[derive(Clone, Debug)]
pub struct NodeTime {
    pub name: String,
    pub op: &'static str,
    pub ms: f64,
}

/// The compositor: a wgpu device and its kernels.
pub struct Comp {
    device: wgpu::Device,
    queue: wgpu::Queue,
    bgl: wgpu::BindGroupLayout,
    pipes: HashMap<&'static str, wgpu::ComputePipeline>,
    ubuf: wgpu::Buffer,
    ucap: u64,
    dummy: wgpu::Buffer,
    free: Vec<wgpu::Buffer>,
    cmds: Vec<Cmd>,
    /// The buffer the card had no room for: the work it was for ends with that ([`Comp::guarded`]).
    refused: Option<Error>,
    adapter: String,
    shot: Shot,
}

/// The least the compositor takes from the card at a time; an image is more and is taken by itself. wgpu's own choice, 128
/// to 256 MB at a time, is what a card does not have beside a large scene and the denoiser.
const BLOCK: u64 = 8 << 20;

/// How Kiln's compositors take memory from the card: little at a time.
pub fn memory_hints() -> wgpu::MemoryHints {
    wgpu::MemoryHints::Manual {
        suballocated_device_memory_block_size: BLOCK..BLOCK,
    }
}

/// `, 12 MB of the card free`, where the renderer can tell.
fn card_free() -> String {
    #[cfg(feature = "jolteon")]
    return jolteon_gpu::kiln_card_free();
    #[cfg(not(feature = "jolteon"))]
    String::new()
}

/// What a card says that has no room for `bytes`.
fn card_full(bytes: u64) -> Error {
    let mb = bytes.max(BLOCK).div_ceil(1 << 20);
    gpu_err(format!(
        "out of memory: {mb} MB wanted{}. Free GPU memory or render smaller",
        card_free()
    ))
}

/// What the card said, in Kiln's words: with the free megabytes when it is about memory. For `Device::on_uncaptured_error`, where
/// wgpu ends the thread if nobody listens.
pub fn card_error(e: &wgpu::Error) -> Error {
    match e {
        wgpu::Error::OutOfMemory { .. } => card_full(BLOCK),
        e => gpu_err(e.to_string()),
    }
}

/// `f`, and what the card refused of it. wgpu reports that beside the call, and a report nobody takes ends the thread.
fn asked<T>(device: &wgpu::Device, f: impl FnOnce() -> T) -> (T, Option<Error>) {
    use wgpu::ErrorFilter as F;
    let scopes = [F::Internal, F::Validation, F::OutOfMemory].map(|k| device.push_error_scope(k));
    let r = f();
    let mut said = None;
    for s in scopes.into_iter().rev() {
        // memory first: the others follow from a buffer that is not there
        said = said.or(pollster::block_on(s.pop()));
    }
    (r, said.map(|e| card_error(&e)))
}

pub(crate) fn gpu_err(msg: impl Into<String>) -> Error {
    Error::new("E_GPU", msg, "")
}

/// Whether an adapter is a software rasterizer (refused: Kiln composites on the GPU only).
pub fn is_cpu_adapter(info: &wgpu::AdapterInfo) -> bool {
    info.device_type == wgpu::DeviceType::Cpu
        || ["llvmpipe", "lavapipe", "swiftshader", "softpipe", "warp"]
            .iter()
            .any(|s| info.name.to_lowercase().contains(s))
}

fn div_ceil(a: i32, b: i32) -> i32 {
    (a + b - 1) / b
}

fn kind_of(s: &Src) -> Kind {
    match s {
        Src::Value(_) => Kind::Float,
        _ => Kind::Color,
    }
}

fn k4(s: &Src) -> Option<[f32; 4]> {
    match s {
        Src::Value(v) => Some([*v, *v, *v, 1.0]),
        Src::Color(c) => Some(*c),
        _ => None,
    }
}

/// The limits the compositor asks for: wgpu's defaults with the adapter's buffer sizes.
pub(crate) fn comp_limits(adapter: &wgpu::Limits) -> wgpu::Limits {
    wgpu::Limits {
        max_storage_buffer_binding_size: adapter.max_storage_buffer_binding_size,
        max_buffer_size: adapter.max_buffer_size,
        ..wgpu::Limits::default()
    }
}

/// Vulkan or Metal, like the renderer: on Windows wgpu would also offer DirectX 12.
pub const BACKENDS: wgpu::Backends = wgpu::Backends::VULKAN.union(wgpu::Backends::METAL);

impl Comp {
    /// Open the default high-performance GPU (Vulkan or Metal). CPU rasterizers are refused.
    pub fn new() -> Result<Comp> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: BACKENDS,
            // As in a release build. A debug build also names every object on the card, and in that call the Vulkan loader (1.4.341)
            // crashes while another thread opens or closes a device.
            flags: wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| {
            Error::new(
                "E_NO_GPU",
                format!("no GPU adapter: {e}"),
                "Kiln composites on the GPU only (Vulkan or Metal)",
            )
        })?;
        let info = adapter.get_info();
        if is_cpu_adapter(&info) {
            return Err(Error::new(
                "E_NO_GPU",
                format!("adapter '{}' is a CPU rasterizer", info.name),
                "Kiln composites on the GPU only (Vulkan or Metal)",
            ));
        }
        let lim = adapter.limits();
        let limits = comp_limits(&lim);
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("kiln-comp"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: memory_hints(),
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| gpu_err(format!("request device: {e}{}", card_free())))?;
        let mut c = Comp::on(device, queue)?;
        c.adapter = format!("{} ({:?})", info.name, info.backend);
        Ok(c)
    }

    /// [`Comp::from_device`], or why the card cannot have it.
    pub(crate) fn on(device: wgpu::Device, queue: wgpu::Queue) -> Result<Comp> {
        let (c, refused) = asked(&device.clone(), || Comp::from_device(device, queue));
        refused.map_or(Ok(c), Err)
    }

    /// Use an existing device (e.g. the renderer's), so frames stay on the GPU.
    pub fn from_device(device: wgpu::Device, queue: wgpu::Queue) -> Comp {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("kiln-comp"),
            source: wgpu::ShaderSource::Wgsl(WGSL.into()),
        });
        let st = |binding: u32, read_only: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("kiln-comp"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: NonZeroU64::new(std::mem::size_of::<P>() as u64),
                    },
                    count: None,
                },
                st(1, true),
                st(2, true),
                st(3, true),
                st(4, false),
            ],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("kiln-comp"),
            bind_group_layouts: &[Some(&bgl)],
            immediate_size: 0,
        });
        let pipes = ENTRIES
            .iter()
            .map(|e| {
                (
                    *e,
                    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                        label: Some(e),
                        layout: Some(&layout),
                        module: &module,
                        entry_point: Some(e),
                        compilation_options: Default::default(),
                        cache: None,
                    }),
                )
            })
            .collect();
        let ucap = 256;
        let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kiln-comp uniforms"),
            size: ucap * STRIDE,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let dummy = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kiln-comp dummy"),
            size: 16 * curves::LUT_LEN as u64,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        });
        Comp {
            device,
            queue,
            bgl,
            pipes,
            ubuf,
            ucap,
            dummy,
            free: Vec::new(),
            cmds: Vec::new(),
            refused: None,
            adapter: String::new(),
            shot: Shot::default(),
        }
    }

    /// The frame the next graphs run on: film grain and lens flares need it.
    pub fn set_shot(&mut self, shot: Shot) {
        self.shot = shot;
    }

    /// Adapter name and backend.
    pub fn adapter(&self) -> &str {
        &self.adapter
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    // ------------------------------------------------------------------ buffers

    /// `f`, or what the card refused of it. Nothing of a work that failed is left for the next one.
    fn guarded<T>(&mut self, f: impl FnOnce(&mut Comp) -> Result<T>) -> Result<T> {
        let device = self.device.clone();
        let (r, other) = asked(&device, || f(self));
        let r = self.refused.take().or(other).map_or(r, Err);
        if r.is_err() {
            self.cmds.clear();
            self.trim();
        }
        r
    }

    fn buffer(&mut self, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        let scope = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage,
            mapped_at_creation: false,
        });
        if pollster::block_on(scope.pop()).is_some() {
            self.refused.get_or_insert_with(|| card_full(size));
        }
        buf
    }

    fn alloc(&mut self, w: i32, h: i32) -> Image {
        let size = (w.max(1) as u64) * (h.max(1) as u64) * 16;
        let buf = match self.free.iter().position(|b| b.size() == size) {
            Some(i) => self.free.swap_remove(i),
            None => self.buffer(
                "kiln-comp image",
                size,
                wgpu::BufferUsages::STORAGE
                    | wgpu::BufferUsages::COPY_SRC
                    | wgpu::BufferUsages::COPY_DST,
            ),
        };
        Image {
            buf,
            w: w as u32,
            h: h as u32,
        }
    }

    fn release(&mut self, img: Image) {
        self.free.push(img.buf);
    }

    /// Give an image back to the pool for reuse.
    pub fn recycle(&mut self, img: Image) {
        self.release(img);
    }

    /// Drop pooled intermediate buffers (VRAM).
    pub fn trim(&mut self) {
        self.free.clear();
    }

    /// Upload top-down RGBA f32 pixels.
    pub fn upload(&mut self, rgba: &[f32], w: u32, h: u32) -> Result<Image> {
        if rgba.len() != (w * h * 4) as usize {
            return Err(Error::new(
                "E_COMP_SIZE",
                format!(
                    "{} floats for a {w}x{h} RGBA image (need {})",
                    rgba.len(),
                    w * h * 4
                ),
                "",
            ));
        }
        self.guarded(|c| {
            let img = c.alloc(w as i32, h as i32);
            c.queue
                .write_buffer(&img.buf, 0, bytemuck::cast_slice(rgba));
            Ok(img)
        })
    }

    /// Read an image back (top-down RGBA f32). Submits pending work first.
    pub fn download(&mut self, img: &Image) -> Result<Vec<f32>> {
        self.guarded(|c| c.read_back(img))
    }

    fn read_back(&mut self, img: &Image) -> Result<Vec<f32>> {
        let size = img.buf.size();
        let rb = self.buffer(
            "kiln-comp readback",
            size,
            wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
        );
        let mut enc = self.encode()?;
        enc.copy_buffer_to_buffer(&img.buf, 0, &rb, 0, size);
        self.submit(enc)?;
        let slice = rb.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| gpu_err(format!("poll: {e}")))?;
        let data = slice
            .get_mapped_range()
            .map_err(|e| gpu_err(format!("map: {e:?}")))?;
        let out: Vec<f32> = bytemuck::cast_slice(&data).to_vec();
        drop(data);
        rb.unmap();
        Ok(out)
    }

    // ------------------------------------------------------------------ command recording

    fn push(
        &mut self,
        entry: &'static str,
        mut p: P,
        a: Option<&In>,
        b: Option<&In>,
        c: Option<&In>,
        o: &Image,
    ) {
        let mut bind = |x: Option<&In>,
                        flag: i32,
                        shift: i32,
                        size: &mut [i32; 2],
                        k: &mut [f32; 4]|
         -> Option<wgpu::Buffer> {
            match x {
                Some(In::Img(i)) => {
                    *size = i.size();
                    Some(i.buf.clone())
                }
                Some(In::Node(i, kind)) => {
                    p.flag |= float_mode(*kind) << shift;
                    *size = i.size();
                    Some(i.buf.clone())
                }
                Some(In::K(v, kind)) => {
                    p.flag |= flag | float_mode(*kind) << shift;
                    *k = *v;
                    None
                }
                None => None,
            }
        };
        let (mut sa, mut sb, mut sc) = (p.sa, p.sb, p.sc);
        let (mut ka, mut kb, mut kc) = (p.ka, p.kb, p.kc);
        let ba = bind(a, FLAG_KA, SHIFT_A, &mut sa, &mut ka);
        let bb = bind(b, FLAG_KB, SHIFT_B, &mut sb, &mut kb);
        let bc = bind(c, FLAG_KC, SHIFT_C, &mut sc, &mut kc);
        p.sa = sa;
        p.sb = sb;
        p.sc = sc;
        p.ka = ka;
        p.kb = kb;
        p.kc = kc;
        if p.so == [0, 0] {
            p.so = o.size();
        }
        let groups = [
            (p.so[0] as u32).div_ceil(16),
            (p.so[1] as u32).div_ceil(16),
            1,
        ];
        self.cmds.push(Cmd {
            entry,
            p,
            a: ba,
            b: bb,
            c: bc,
            o: o.buf.clone(),
            groups,
        });
    }

    /// The recorded work, or the refusal of a buffer it needs.
    fn encode(&mut self) -> Result<wgpu::CommandEncoder> {
        let cmds = std::mem::take(&mut self.cmds);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("kiln-comp"),
            });
        if cmds.len() as u64 > self.ucap {
            let cap = (cmds.len() as u64).next_power_of_two();
            self.ubuf = self.buffer(
                "kiln-comp uniforms",
                cap * STRIDE,
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            );
            self.ucap = if self.refused.is_some() { 0 } else { cap };
        }
        // left in place for `guarded`: what follows from a refusal is an error too, and says nothing of the megabytes
        if let Some(e) = self.refused.clone() {
            return Err(e);
        }
        if cmds.is_empty() {
            return Ok(enc);
        }
        let mut bytes = vec![0u8; cmds.len() * STRIDE as usize];
        for (i, c) in cmds.iter().enumerate() {
            let b = bytemuck::bytes_of(&c.p);
            bytes[i * STRIDE as usize..i * STRIDE as usize + b.len()].copy_from_slice(b);
        }
        self.queue.write_buffer(&self.ubuf, 0, &bytes);
        for (i, c) in cmds.iter().enumerate() {
            let dummy = &self.dummy;
            let buf = |x: &'_ Option<wgpu::Buffer>| -> wgpu::Buffer {
                x.clone().unwrap_or_else(|| dummy.clone())
            };
            let (ba, bb, bc) = (buf(&c.a), buf(&c.b), buf(&c.c));
            let bg = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &self.bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                            buffer: &self.ubuf,
                            offset: 0,
                            size: NonZeroU64::new(std::mem::size_of::<P>() as u64),
                        }),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: ba.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: bb.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: bc.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: c.o.as_entire_binding(),
                    },
                ],
            });
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(c.entry),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipes[c.entry]);
            pass.set_bind_group(0, &bg, &[(i as u64 * STRIDE) as u32]);
            pass.dispatch_workgroups(c.groups[0], c.groups[1], c.groups[2]);
        }
        Ok(enc)
    }

    /// Submit recorded work and wait for it.
    fn flush(&mut self) -> Result<()> {
        let enc = self.encode()?;
        self.submit(enc)
    }

    fn submit(&self, enc: wgpu::CommandEncoder) -> Result<()> {
        let (idx, sent) = crate::Sent::by(|| self.queue.submit([enc.finish()]));
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(idx),
                timeout: None,
            })
            .map_err(|e| gpu_err(format!("poll: {e}")))?;
        sent.ended().map_err(gpu_err)
    }

    fn copy_of(&mut self, src: &Image) -> Image {
        let o = self.alloc(src.w as i32, src.h as i32);
        self.push(
            "copy",
            P::default(),
            Some(&In::Img(src.clone())),
            None,
            None,
            &o,
        );
        o
    }

    fn zeros(&mut self, w: i32, h: i32) -> Image {
        let o = self.alloc(w, h);
        self.push("fill", P::default(), None, None, None, &o);
        o
    }

    // ------------------------------------------------------------------ graph

    /// Run a graph on a top-down RGBA f32 frame; returns the output frame.
    pub fn run(&mut self, graph: &Graph, rgba: &[f32], w: u32, h: u32) -> Result<Vec<f32>> {
        let input = self.upload(rgba, w, h)?;
        let out = self.run_image(graph, &input)?;
        let px = self.download(&out)?;
        self.release(out);
        self.release(input);
        Ok(px)
    }

    /// Run a graph on a GPU image; the input stays owned by the caller. Records and submits the work.
    pub fn run_image(&mut self, graph: &Graph, input: &Image) -> Result<Image> {
        self.guarded(|c| {
            let (out, _) = c.run_inner(graph, input, false)?;
            c.flush()?;
            Ok(out)
        })
    }

    /// Run a graph and copy its output over `img`, in one submission. Returns when the GPU is done.
    #[cfg(feature = "jolteon")]
    pub(crate) fn run_in_place(&mut self, graph: &Graph, img: &Image) -> Result<()> {
        self.guarded(|c| {
            let (out, _) = c.run_inner(graph, img, false)?;
            let mut enc = c.encode()?;
            let size = u64::from(img.w) * u64::from(img.h) * 16;
            enc.copy_buffer_to_buffer(&out.buf, 0, &img.buf, 0, size);
            c.submit(enc)?;
            c.release(out);
            Ok(())
        })
    }

    /// Like [`Comp::run`] but submits and waits after every node, returning per-node GPU wall times.
    pub fn run_timed(
        &mut self,
        graph: &Graph,
        rgba: &[f32],
        w: u32,
        h: u32,
    ) -> Result<(Vec<f32>, Vec<NodeTime>)> {
        self.guarded(|c| {
            let input = c.upload(rgba, w, h)?;
            c.flush()?;
            let (out, times) = c.run_inner(graph, &input, true)?;
            let px = c.download(&out)?;
            c.release(out);
            c.release(input);
            Ok((px, times))
        })
    }

    fn run_inner(
        &mut self,
        graph: &Graph,
        input: &Image,
        timed: bool,
    ) -> Result<(Image, Vec<NodeTime>)> {
        graph.validate()?;
        if graph.nodes.is_empty() {
            return Ok((self.copy_of(input), Vec::new()));
        }
        // Last use of each node's output, so buffers go back to the pool early.
        let mut last_use: HashMap<&str, usize> = HashMap::new();
        for (i, n) in graph.nodes.iter().enumerate() {
            for s in n.op.sources() {
                if let Src::Node(r) = s {
                    last_use.insert(r.as_str(), i);
                }
            }
        }
        let mut layers: HashMap<String, Image> = HashMap::new();
        for n in graph.layers() {
            let Some(px) = self.shot.layers.iter().find(|l| l.0 == n).map(|l| l.1.clone()) else {
                return Err(Error::new(
                    "E_COMP_LAYER",
                    format!("no picture layer '{n}' here"),
                    "layers come with a scene that kiln renders itself: render mode=fast or mode=pt",
                ));
            };
            let img = self.upload(px.as_flattened(), input.w, input.h)?;
            layers.insert(n, img);
        }
        let mut outs: HashMap<&str, Image> = HashMap::new();
        let kinds: HashMap<&str, Kind> = graph
            .nodes
            .iter()
            .map(|n| (n.name.as_str(), n.op.kind()))
            .collect();
        let mut times = Vec::new();
        let last = graph.nodes.len() - 1;
        for (i, n) in graph.nodes.iter().enumerate() {
            let t0 = Instant::now();
            let resolve = |s: &Src| -> In {
                match s {
                    Src::Render => In::Img(input.clone()),
                    Src::Node(r) => In::Node(outs[r.as_str()].clone(), kinds[r.as_str()]),
                    Src::Layer(l) => In::Node(layers[l].clone(), crate::ir::layer_kind(l)),
                    k => In::K(k4(k).unwrap_or([0.0; 4]), kind_of(k)),
                }
            };
            let srcs: Vec<In> = n.op.sources().into_iter().map(resolve).collect();
            let out = self.node(n, &srcs, input.w as i32, input.h as i32)?;
            if timed {
                self.flush()?;
                times.push(NodeTime {
                    name: n.name.clone(),
                    op: n.op.keyword(),
                    ms: t0.elapsed().as_secs_f64() * 1e3,
                });
            }
            outs.insert(n.name.as_str(), out);
            for s in n.op.sources() {
                if let Src::Node(r) = s {
                    if last_use.get(r.as_str()) == Some(&i) {
                        if let Some(img) = outs.remove(r.as_str()) {
                            self.release(img);
                        }
                    }
                }
            }
            if i != last && !last_use.contains_key(n.name.as_str()) {
                if let Some(img) = outs.remove(n.name.as_str()) {
                    self.release(img);
                }
            }
        }
        let out = outs
            .remove(graph.nodes[last].name.as_str())
            .ok_or_else(|| gpu_err("graph output missing"))?;
        for img in layers.into_values() {
            self.release(img);
        }
        for (_, img) in outs.drain() {
            self.free.push(img.buf);
        }
        Ok((out, times))
    }

    /// Record one node; `srcs` follows [`Op::sources`].
    fn node(&mut self, n: &Node, srcs: &[In], w: i32, h: i32) -> Result<Image> {
        let img = |i: usize| -> Result<Image> {
            match &srcs[i] {
                In::Img(x) | In::Node(x, _) => Ok(x.clone()),
                In::K(..) => Err(Error::new(
                    "E_COMP_INPUT",
                    format!(
                        "{}: the image input must be an image, not a constant",
                        n.op.keyword()
                    ),
                    "use in=render or a node name",
                )),
            }
        };
        let op = &n.op;
        let mut p = P::default();
        match op {
            Op::Glare { glare, .. } => {
                let inp = img(0)?;
                return self.glare(&inp, glare);
            }
            Op::Dirt { dirt, .. } => {
                let inp = img(0)?;
                return self.glare_on(&inp, &dirt.glare(), Some(dirt.noise()));
            }
            Op::Vignette { vignette: v, .. } => {
                // distances from the centre: a corner is at sqrt(2)
                let c = std::f32::consts::SQRT_2;
                p.f[0] = [v.amount, v.size * c, (v.size + v.soft.max(1e-3)) * c, 0.0];
                return self.look("vignette", p, &img(0)?, None);
            }
            Op::Grain { grain: g, .. } => {
                let z = g.depth() + 2.0 * self.shot.frame;
                p.f[0] = [g.amount, g.scale(), z, g.color.clamp(0.0, 1.0)];
                p.f[1] = [165.445_28, 162.768_2, 193.408_4, 0.0];
                p.f[2] = [155.580_92, 177.154_63, 138.140_03, 0.0];
                return self.look("grain", p, &img(0)?, None);
            }
            Op::Flare { flare, .. } => {
                let rows = self.flare_rows(&n.name, flare, w, h)?;
                p.n = rows.len() as i32 / 2;
                let rows = self.table(&rows);
                return self.look("flare", p, &img(0)?, Some(rows));
            }
            Op::Blur {
                size,
                kernel,
                extend,
                ..
            } => {
                let inp = img(0)?;
                return Ok(self.blur(&inp, *size, *kernel, *extend));
            }
            Op::Filter { kind, .. } => {
                let (k, edge) = filter_kernel(*kind);
                p.mode = edge as i32;
                for (j, row) in k.iter().enumerate() {
                    p.f[j] = [row[0], row[1], row[2], 0.0];
                }
                let o = self.alloc(w, h);
                self.push(
                    "filter3",
                    p,
                    Some(&In::Img(img(0)?)),
                    None,
                    Some(&srcs[1]),
                    &o,
                );
                return Ok(o);
            }
            Op::Mix {
                blend,
                clamp_fac,
                clamp_result,
                ..
            } => {
                p.mode = *blend as i32;
                if *clamp_fac {
                    p.flag |= FLAG_X;
                }
                if *clamp_result {
                    p.flag |= FLAG_Y;
                }
                p.so = [w, h];
                let o = self.alloc(w, h);
                self.push(
                    "mix_node",
                    p,
                    Some(&srcs[0]),
                    Some(&srcs[1]),
                    Some(&srcs[2]),
                    &o,
                );
                return Ok(o);
            }
            Op::AlphaOver { mode, straight, .. } => {
                p.mode = *mode as i32;
                if *straight {
                    p.flag |= FLAG_X;
                }
                p.so = [w, h];
                let o = self.alloc(w, h);
                self.push(
                    "alpha_over",
                    p,
                    Some(&srcs[0]),
                    Some(&srcs[1]),
                    Some(&srcs[2]),
                    &o,
                );
                return Ok(o);
            }
            Op::Lens {
                kind,
                distortion,
                dispersion,
                fit,
                ..
            } => {
                let inp = img(0)?;
                let disp = dispersion.clamp(0.0, 1.0);
                match kind {
                    LensKind::Horizontal => {
                        if disp == 0.0 {
                            return Ok(self.copy_of(&inp));
                        }
                        p.mode = 1;
                        p.f[0][0] = disp * 5.0 / w as f32;
                    }
                    LensKind::Radial => {
                        let d = distortion.clamp(-0.999, 1.0);
                        if d == 0.0 && disp == 0.0 {
                            return Ok(self.copy_of(&inp));
                        }
                        let cd = [
                            (d + disp / 4.0).clamp(-0.999, 1.0),
                            d,
                            (d - disp / 4.0).clamp(-0.999, 1.0),
                        ];
                        let mx = cd[0].max(cd[1]).max(cd[2]);
                        let scale = if *fit && mx > 0.0 {
                            1.0 / (1.0 + 2.0 * mx)
                        } else {
                            1.0 / (1.0 + mx)
                        };
                        p.f[0] = [cd[0] * 4.0, cd[1] * 4.0, cd[2] * 4.0, scale];
                    }
                }
                let o = self.alloc(w, h);
                self.push("lens", p, Some(&In::Img(inp)), None, None, &o);
                return Ok(o);
            }
            Op::Mask {
                shape,
                op: mop,
                pos,
                size,
                rot,
                ..
            } => {
                p.mode = (*shape == MaskShape::Box) as i32;
                p.k = *mop as i32;
                let s = [size[0].max(0.0), size[1].max(0.0)];
                p.f[0] = [pos[0], pos[1], s[0] / 2.0, s[1] / 2.0];
                p.f[1] = [rot.cos(), rot.sin(), 0.0, 0.0];
                p.so = [w, h];
                let o = self.alloc(w, h);
                self.push("mask", p, Some(&srcs[0]), None, Some(&srcs[1]), &o);
                return Ok(o);
            }
            Op::Math { op: mop, clamp, .. } => {
                p.mode = *mop as i32;
                if *clamp {
                    p.flag |= FLAG_X;
                }
                p.so = [w, h];
                let o = self.alloc(w, h);
                self.push(
                    "math",
                    p,
                    Some(&srcs[0]),
                    Some(&srcs[1]),
                    Some(&srcs[2]),
                    &o,
                );
                return Ok(o);
            }
            Op::VectorMath { op: vop, .. } => {
                p.mode = *vop as i32;
                // Scale and Refract read the float Scale socket in slot c; the rest read Vector_002.
                let c = if matches!(vop, VecOp::Scale | VecOp::Refract) {
                    &srcs[3]
                } else {
                    &srcs[2]
                };
                p.so = [w, h];
                let o = self.alloc(w, h);
                self.push(
                    "vector_math",
                    p,
                    Some(&srcs[0]),
                    Some(&srcs[1]),
                    Some(c),
                    &o,
                );
                return Ok(o);
            }
            Op::MapRange { map, .. } => {
                p.mode = map.interp as i32;
                p.n = map.vector as i32;
                if map.clamp {
                    p.flag |= FLAG_X;
                }
                let v4 = |v: &[f32; 3]| [v[0], v[1], v[2], 0.0];
                p.f[0] = v4(&map.from_min);
                p.f[1] = v4(&map.from_max);
                p.f[2] = v4(&map.to_min);
                p.f[3] = v4(&map.to_max);
                p.f[4] = v4(&map.steps);
                p.so = [w, h];
                let o = self.alloc(w, h);
                self.push("map_range", p, Some(&srcs[0]), None, None, &o);
                return Ok(o);
            }
            Op::Exposure { ev, .. } => {
                p.mode = 0;
                p.f[0][0] = *ev;
            }
            Op::BrightContrast {
                bright, contrast, ..
            } => {
                p.mode = 1;
                p.f[0] = [*bright, *contrast, 0.0, 0.0];
            }
            Op::Hsv { hue, sat, val, .. } => {
                p.mode = 2;
                p.f[0] = [*hue, *sat, *val, 0.0];
            }
            Op::ColorBalance { balance, .. } => match &balance.clamped() {
                Balance::Lgg {
                    lift,
                    lift_color,
                    gamma,
                    gamma_color,
                    gain,
                    gain_color,
                } => {
                    p.mode = 3;
                    p.f[0] = [*lift, *gamma, *gain, 0.0];
                    p.f[1] = [lift_color[0], lift_color[1], lift_color[2], 0.0];
                    p.f[2] = [gamma_color[0], gamma_color[1], gamma_color[2], 0.0];
                    p.f[3] = [gain_color[0], gain_color[1], gain_color[2], 0.0];
                }
                Balance::Cdl {
                    offset,
                    offset_color,
                    power,
                    power_color,
                    slope,
                    slope_color,
                } => {
                    p.mode = 4;
                    p.f[0] = [*offset, *power, *slope, 0.0];
                    p.f[1] = [offset_color[0], offset_color[1], offset_color[2], 0.0];
                    p.f[2] = [power_color[0], power_color[1], power_color[2], 0.0];
                    p.f[3] = [slope_color[0], slope_color[1], slope_color[2], 0.0];
                }
                Balance::WhitePoint {
                    in_temp,
                    in_tint,
                    out_temp,
                    out_tint,
                } => {
                    p.mode = 5;
                    let m =
                        crate::color::white_point_matrix(*in_temp, *in_tint, *out_temp, *out_tint);
                    for (r, row) in m.iter().enumerate() {
                        p.f[r] = [row[0], row[1], row[2], 0.0];
                    }
                }
            },
            Op::Curves { curves: cv, .. } => {
                p.mode = 6;
                p.k = cv.film_like as i32;
                p.n = cv.extrapolate as i32;
                let (black, white) = (cv.black.map(|x| x.max(0.0)), cv.white.map(|x| x.max(0.0)));
                p.f[3] = [black[0], black[1], black[2], 0.0];
                for ch in 0..3 {
                    p.f[4][ch] = 1.0 / (white[ch] - black[ch]).max(1e-5);
                }
                let lut = curves::lut(cv);
                let l = self.table(&lut);
                p.so = [w, h];
                let o = self.alloc(w, h);
                self.push(
                    "color",
                    p,
                    Some(&srcs[0]),
                    Some(&In::Img(l)),
                    Some(&srcs[1]),
                    &o,
                );
                return Ok(o);
            }
        }
        // Per-pixel colour nodes: input a, factor c (if any).
        p.so = [w, h];
        let fac = srcs.get(1).cloned().unwrap_or(In::K([1.0; 4], Kind::Float));
        let o = self.alloc(w, h);
        self.push("color", p, Some(&srcs[0]), None, Some(&fac), &o);
        Ok(o)
    }

    // ------------------------------------------------------------------ blur

    fn weights_buf(&mut self, kernel: BlurKernel, radius: f32) -> (Image, i32) {
        let w = blur_weights(kernel, radius);
        let v: Vec<[f32; 4]> = w.iter().map(|x| [*x, 0.0, 0.0, 0.0]).collect();
        (self.table(&v), w.len() as i32)
    }

    /// A small constant table for a kernel.
    fn table(&mut self, v: &[[f32; 4]]) -> Image {
        let buf = self.buffer(
            "kiln-comp table",
            (v.len() * 16) as u64,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        );
        self.queue.write_buffer(&buf, 0, bytemuck::cast_slice(v));
        Image {
            buf,
            w: v.len() as u32,
            h: 1,
        }
    }

    /// One lens look kernel over the whole image.
    fn look(&mut self, entry: &'static str, p: P, a: &Image, b: Option<Image>) -> Result<Image> {
        let o = self.alloc(a.w as i32, a.h as i32);
        self.push(entry, p, Some(&In::Img(a.clone())), b.map(In::Img).as_ref(), None, &o);
        Ok(o)
    }

    /// The flare kernel's table: the glow, then the ghosts.
    fn flare_rows(&self, name: &str, f: &look::Flare, w: i32, h: i32) -> Result<Vec<[f32; 4]>> {
        let l = match f.at {
            Some(at) => look::FlareLight { at, seen: 1.0, color: [1.0; 3] },
            None => self.shot.flares.iter().find(|(n, _)| n == name).map(|(_, l)| *l).ok_or_else(|| {
                Error::new(
                    "E_COMP_LIGHT",
                    format!("comp {name}: no light for the flare"),
                    "name a light (light=Sun), or a fixed place (at=0.2,0.8)",
                )
            })?,
        };
        let (fw, fh) = (w as f32, h as f32);
        let m = fw.max(fh);
        let s = [(l.at[0] * 2.0 - 1.0) * fw / m, (l.at[1] * 2.0 - 1.0) * fh / m];
        let c = |k: f32, t: [f32; 3]| {
            let v: [f32; 3] = std::array::from_fn(|i| f.strength * l.seen * k * t[i] * f.tint[i] * l.color[i]);
            [v[0], v[1], v[2], 0.0]
        };
        let mut rows = vec![[s[0], s[1], look::GLOW * f.size, 0.0], c(1.0, [1.0; 3])];
        for (k, r, weight, tint) in look::GHOSTS {
            rows.push([s[0] * k, s[1] * k, r * f.size, 0.0]);
            rows.push(c(weight, tint));
        }
        Ok(rows)
    }

    /// Symmetric separable blur (Blender `symmetric_separable_blur`): horizontal pass written transposed,
    /// then the same pass again.
    fn blur(&mut self, input: &Image, size: [f32; 2], kernel: BlurKernel, extend: bool) -> Image {
        let r = [size[0].max(0.0), size[1].max(0.0)];
        if r == [0.0, 0.0] {
            return self.copy_of(input);
        }
        if kernel == BlurKernel::Fast && fast_halvings(r) > 0 {
            return self.fast_blur(input, r, extend);
        }
        let (w, h) = (input.w as i32, input.h as i32);
        let tmp = self.alloc(h, w);
        let mut p = P::default();
        if extend {
            p.flag |= FLAG_X;
        }
        let (wx, nx) = self.weights_buf(kernel, r[0]);
        p.n = nx;
        p.so = [h, w];
        self.push_blur(p, input, &wx, &tmp);
        let out = self.alloc(w, h);
        let (wy, ny) = self.weights_buf(kernel, r[1]);
        p.n = ny;
        p.so = [w, h];
        self.push_blur(p, &tmp, &wy, &out);
        self.release(tmp);
        out
    }

    /// A Gaussian of any size for about the same work: the picture is halved until the radius left is 8 to 16 pixels, blurred
    /// there and brought back. What halving and bringing back blur by themselves is taken off that radius. The small pictures have
    /// a rim of [`RIM`] pixels, so that the blur meets the same beyond the border as at full size.
    fn fast_blur(&mut self, input: &Image, r: [f32; 2], extend: bool) -> Image {
        let times = fast_halvings(r);
        let mut small = input.clone();
        for k in 0..times {
            // at the first halving, for both sides; it halves along with the rest
            let rim = if k == 0 { RIM << times } else { 0 };
            let half = self.alloc((small.w as i32 + 1) / 2 + rim, (small.h as i32 + 1) / 2 + rim);
            let p = P {
                flag: if extend { FLAG_X } else { 0 },
                n: rim,
                ..P::default()
            };
            self.push("blur_half", p, Some(&In::Img(small.clone())), None, None, &half);
            if k > 0 {
                self.release(small);
            }
            small = half;
        }
        let done = self.blur(&small, r.map(|r| fast_radius(r, times)), BlurKernel::Gauss, extend);
        self.release(small);
        let out = self.alloc(input.w as i32, input.h as i32);
        let p = P {
            n: 1 << times,
            k: RIM,
            ..P::default()
        };
        self.push("blur_full", p, Some(&In::Img(done.clone())), None, None, &out);
        self.release(done);
        out
    }

    fn push_blur(&mut self, p: P, input: &Image, weights: &Image, o: &Image) {
        self.push(
            "blur_pass",
            p,
            Some(&In::Img(input.clone())),
            Some(&In::Img(weights.clone())),
            None,
            o,
        );
        // The blur pass iterates over the input (sa), not the transposed output.
        let c = self.cmds.last_mut().expect("just pushed");
        c.groups = [(input.w).div_ceil(16), (input.h).div_ceil(16), 1];
    }

    // ------------------------------------------------------------------ glare

    /// Blender's Glare node on a GPU image (records the work; call [`Comp::run_image`] or download to submit).
    pub fn glare(&mut self, input: &Image, g: &Glare) -> Result<Image> {
        self.guarded(|c| c.glare_on(input, g, None))
    }

    /// `dirt`: the glare shows only where marks on the lens scatter it ([`look::Dirt::noise`]).
    fn glare_on(&mut self, input: &Image, g: &Glare, dirt: Option<[f32; 3]>) -> Result<Image> {
        let (w, h) = (input.w as i32, input.h as i32);
        let qf = g.quality.factor();
        let (gw, gh) = (div_ceil(w, qf), div_ceil(h, qf));
        let threshold = g.threshold.max(0.0);
        let smooth = g.smoothness.max(0.0);
        let maxb = if g.clamp {
            threshold + g.maximum.max(0.0)
        } else {
            f32::MAX
        };
        let hl = self.alloc(gw, gh);
        let mut p = P {
            mode: match g.quality {
                Quality::High => 0,
                Quality::Medium => 1,
                Quality::Low => 2,
            },
            ..P::default()
        };
        p.f[0] = [threshold, maxb, smooth, 0.0];
        self.push(
            "highlights",
            p,
            Some(&In::Img(input.clone())),
            None,
            None,
            &hl,
        );

        let iterations = g.iterations.clamp(2, MAX_GLARE_ITERATIONS);
        let fade = g.fade.clamp(0.75, 1.0);
        let colmod = g.color_modulation.clamp(0.0, 1.0);
        let mut norm = 1.0f32;
        let glare = match g.kind {
            GlareKind::Bloom => {
                let chain = ((gw.min(gh) as f32 * g.size.clamp(0.0, 1.0)).max(1.0)).log2() as i32;
                norm = chain.max(1) as f32;
                self.bloom(hl, chain)
            }
            GlareKind::Streaks => self.streaks(
                hl,
                g.streaks.clamp(1, 16),
                g.angle,
                iterations,
                fade,
                colmod,
            ),
            GlareKind::Ghosts => self.ghosts(hl, qf, iterations, colmod),
            GlareKind::SimpleStar => self.simple_star(hl, g.diagonal, iterations, fade),
            GlareKind::FogGlow => {
                self.release(hl);
                return Err(Error::new(
                    "E_COMP_UNSUPPORTED",
                    "glare type=fog_glow is not implemented in kiln-comp yet",
                    "use type=bloom (Blender's recommended replacement)",
                ));
            }
        };
        let s = g.strength.max(0.0) / norm;
        let mut p = P::default();
        let tint = g.tint.map(|x| x.max(0.0));
        p.f[0] = [tint[0] * s, tint[1] * s, tint[2] * s, g.saturation.max(0.0)];
        if let Some(d) = dirt {
            p.flag |= FLAG_X;
            p.f[1] = [d[0], d[1], d[2], 0.0];
        }
        let out = self.alloc(w, h);
        self.push(
            "glare_mix",
            p,
            Some(&In::Img(input.clone())),
            Some(&In::Img(glare.clone())),
            None,
            &out,
        );
        self.release(glare);
        Ok(out)
    }

    fn bloom(&mut self, hl: Image, chain_len: i32) -> Image {
        if chain_len < 2 {
            return hl;
        }
        let mut chain = vec![hl];
        for i in 1..chain_len as usize {
            let prev = chain[i - 1].clone();
            let next = self.alloc(prev.w as i32 / 2, prev.h as i32 / 2);
            let p = P {
                flag: if i == 1 { FLAG_X } else { 0 },
                ..P::default()
            };
            self.push("bloom_down", p, Some(&In::Img(prev)), None, None, &next);
            chain.push(next);
        }
        for i in (1..chain.len()).rev() {
            let small = chain[i].clone();
            let big = chain[i - 1].clone();
            self.push(
                "bloom_up",
                P::default(),
                Some(&In::Img(small)),
                None,
                None,
                &big,
            );
        }
        let mut it = chain.into_iter();
        let base = it.next().expect("chain[0]");
        for img in it {
            self.release(img);
        }
        base
    }

    fn streaks(
        &mut self,
        hl: Image,
        n: i32,
        angle: f32,
        iterations: i32,
        fade: f32,
        colmod: f32,
    ) -> Image {
        let (w, h) = (hl.w as i32, hl.h as i32);
        let acc = self.zeros(w, h);
        let attenuation = 1.0 / (MAX_GLARE_ITERATIONS + 1 - iterations) as f32;
        for s in 0..n {
            let a = angle + (s as f32 / n as f32) * (std::f32::consts::PI * 2.0);
            let dir = [a.cos(), a.sin()];
            let mut inp = self.copy_of(&hl);
            let mut out = self.alloc(w, h);
            for it in 0..iterations {
                let cm = 1.0 - colmod.powi(it + 1);
                let mag = 4f32.powi(it);
                let f = fade.powf(mag);
                let mut p = P::default();
                p.f[0] = [dir[0] * mag, dir[1] * mag, cm, 0.0];
                p.f[1] = [f, f.powf(2.0), f.powf(3.0), 0.0];
                self.push(
                    "streak_filter",
                    p,
                    Some(&In::Img(inp.clone())),
                    None,
                    None,
                    &out,
                );
                if it != iterations - 1 {
                    std::mem::swap(&mut inp, &mut out);
                }
            }
            let mut p = P::default();
            p.f[0][0] = attenuation;
            self.push(
                "accumulate",
                p,
                Some(&In::Img(out.clone())),
                None,
                None,
                &acc,
            );
            self.release(inp);
            self.release(out);
        }
        self.release(hl);
        acc
    }

    fn ghosts(&mut self, hl: Image, qf: i32, iterations: i32, colmod: f32) -> Image {
        let (w, h) = (hl.w as i32, hl.h as i32);
        let small = self.blur(&hl, [16.0 / qf as f32; 2], BlurKernel::Gauss, false);
        let big = self.blur(&hl, [32.0 / qf as f32; 2], BlurKernel::Gauss, false);
        self.release(hl);
        let base = self.alloc(w, h);
        self.push(
            "ghost_base",
            P::default(),
            Some(&In::Img(small.clone())),
            Some(&In::Img(big.clone())),
            None,
            &base,
        );
        self.release(small);
        self.release(big);
        let m = 1.0 - colmod;
        let mods = [
            [1.0, 1.0, 1.0, 1.0],
            [1.0, m, m, 1.0],
            [m, m, 1.0, 1.0],
            [m, 1.0, m, 1.0],
        ];
        let acc = self.zeros(w, h);
        let mut input = base;
        let offset = if iterations % 2 == 1 { 0.5 } else { 0.0 };
        for i in 1..iterations {
            let mut sc = [0.0f32; 4];
            for (j, s) in sc.iter_mut().enumerate() {
                let gi = i * 4 + j as i32;
                let prog = (gi as f32 + offset) / (iterations * 4) as f32;
                *s = 2.1 * (1.0 - prog);
                if j % 2 == 1 {
                    *s = -0.99 / *s;
                }
            }
            let mut p = P::default();
            p.f[0] = sc;
            p.f[1..5].copy_from_slice(&mods);
            self.push(
                "ghost_acc",
                p,
                Some(&In::Img(input.clone())),
                None,
                None,
                &acc,
            );
            if i != iterations - 1 {
                let next = self.copy_of(&acc);
                self.release(input);
                input = next;
            }
        }
        self.release(input);
        acc
    }

    fn simple_star(&mut self, hl: Image, diagonal: bool, iterations: i32, fade: f32) -> Image {
        let (w, h) = (hl.w as i32, hl.h as i32);
        let (m1, m2, n1, n2) = if diagonal {
            (2, 3, w + h - 1, w + h - 1)
        } else {
            (0, 1, h, w)
        };
        let first = self.copy_of(&hl);
        let second = self.copy_of(&hl);
        self.release(hl);
        for (mode, count, o, a) in [(m1, n1, &first, None), (m2, n2, &second, Some(&first))] {
            let mut p = P {
                mode,
                n: iterations,
                ..P::default()
            };
            p.f[0][0] = fade;
            p.so = [w, h];
            let ain = a.map(|x| In::Img(x.clone()));
            self.push("simple_star", p, ain.as_ref(), None, None, o);
            let c = self.cmds.last_mut().expect("just pushed");
            c.groups = [(count as u32).div_ceil(64), 1, 1];
        }
        self.release(first);
        second
    }

    /// Apply a Glare node to a top-down RGBA f32 buffer in place (the call kiln-render uses for `bloom`).
    pub fn glare_rgba(&mut self, rgba: &mut [f32], w: u32, h: u32, g: &Glare) -> Result<()> {
        let input = self.upload(rgba, w, h)?;
        let out = self.glare(&input, g)?;
        let px = self.download(&out)?;
        rgba.copy_from_slice(&px);
        self.release(out);
        self.release(input);
        Ok(())
    }

    /// Apply a Glare node to a top-down RGB f32 buffer in place (alpha 1), e.g. Jolteon's beauty buffer.
    pub fn glare_rgb(&mut self, rgb: &mut [[f32; 3]], w: u32, h: u32, g: &Glare) -> Result<()> {
        let mut rgba: Vec<f32> = Vec::with_capacity(rgb.len() * 4);
        for c in rgb.iter() {
            rgba.extend_from_slice(&[c[0], c[1], c[2], 1.0]);
        }
        self.glare_rgba(&mut rgba, w, h, g)?;
        for (c, o) in rgb.iter_mut().zip(rgba.as_chunks::<4>().0) {
            *c = [o[0], o[1], o[2]];
        }
        Ok(())
    }
}

/// Normalised symmetric blur weights (Blender `SymmetricSeparableBlurWeights`).
pub fn blur_weights(kernel: BlurKernel, radius: f32) -> Vec<f32> {
    let n = radius.ceil() as usize + 1;
    let scale = if radius > 0.0 { 1.0 / radius } else { 0.0 };
    let mut w: Vec<f32> = (0..n)
        .map(|i| filter_kernel_value(kernel, i as f32 * scale))
        .collect();
    let sum = w[0] + 2.0 * w[1..].iter().sum::<f32>();
    for x in w.iter_mut() {
        *x /= sum;
    }
    w
}

/// Pixels of the smallest picture of [`BlurKernel::Fast`] beyond each border: the outermost are made of nothing but what lies there.
const RIM: i32 = 2;

/// How often [`BlurKernel::Fast`] halves the picture for these radii.
fn fast_halvings(r: [f32; 2]) -> u32 {
    let least = r[0].min(r[1]);
    (0..8).take_while(|k| least >= 16.0 * (1 << k) as f32).count() as u32
}

/// The radius left after that many halvings. The deviation of the Gaussian is a third of its radius; one halving adds 3/4 of a
/// square pixel of its own size, the cubic spline 1/3 of one of the smallest size.
fn fast_radius(r: f32, times: u32) -> f32 {
    let scale = (1u32 << times) as f32;
    let had = 0.25 * (scale * scale - 1.0) + scale * scale / 3.0;
    3.0 * (r * r / 9.0 - had).max(0.0).sqrt() / scale
}

/// Blender's `math::filter_kernel_value`.
pub fn filter_kernel_value(kernel: BlurKernel, x: f32) -> f32 {
    const SCALE: f32 = 1.6;
    let x = x.abs();
    let quad = |x: f32| {
        if x < 0.5 {
            0.75 - x * x
        } else if x < 1.5 {
            0.5 * (x - 1.5) * (x - 1.5)
        } else {
            0.0
        }
    };
    let cubic = |x: f32| {
        let x2 = x * x;
        if x < 1.0 {
            0.5 * x * x2 - x2 + 2.0 / 3.0
        } else if x < 2.0 {
            (2.0 - x) * (2.0 - x) * (2.0 - x) / 6.0
        } else {
            0.0
        }
    };
    let catrom = |x: f32| {
        let x2 = x * x;
        if x < 1.0 {
            1.5 * x2 * x - 2.5 * x2 + 1.0
        } else if x < 2.0 {
            -0.5 * x2 * x + 2.5 * x2 - 4.0 * x + 2.0
        } else {
            0.0
        }
    };
    let mitch = |x: f32| {
        let (b, c) = (1.0f32 / 3.0, 1.0f32 / 3.0);
        let p0 = (6.0 - 2.0 * b) / 6.0;
        let p2 = (-18.0 + 12.0 * b + 6.0 * c) / 6.0;
        let p3 = (12.0 - 9.0 * b - 6.0 * c) / 6.0;
        let q0 = (8.0 * b + 24.0 * c) / 6.0;
        let q1 = (-12.0 * b - 48.0 * c) / 6.0;
        let q2 = (6.0 * b + 30.0 * c) / 6.0;
        let q3 = (-b - 6.0 * c) / 6.0;
        if x < 1.0 {
            p0 + x * x * (p2 + x * p3)
        } else if x < 2.0 {
            q0 + x * (q1 + x * (q2 + x * q3))
        } else {
            0.0
        }
    };
    match kernel {
        BlurKernel::Box => {
            if x > 1.0 {
                0.0
            } else {
                1.0
            }
        }
        BlurKernel::Tent => {
            if x > 1.0 {
                0.0
            } else {
                1.0 - x
            }
        }
        BlurKernel::Quad => quad(x * SCALE),
        BlurKernel::Cubic => cubic(x * SCALE),
        BlurKernel::Catrom => catrom(x * SCALE),
        BlurKernel::Gauss | BlurKernel::Fast => {
            let two_s2 = 2.0 * SCALE * SCALE;
            let x = x * 3.0 * SCALE;
            1.0 / (std::f32::consts::PI * two_s2).sqrt() * (-x * x / two_s2).exp()
        }
        BlurKernel::Mitch => mitch(x * SCALE),
    }
}

/// The Filter node's 3x3 kernel (rows top to bottom as in Blender, row j = y offset j - 1) and whether it
/// is an edge filter (X and transposed Y responses combined as a magnitude).
pub fn filter_kernel(kind: FilterKind) -> ([[f32; 3]; 3], bool) {
    match kind {
        FilterKind::Soften => (
            [
                [1.0 / 16.0, 2.0 / 16.0, 1.0 / 16.0],
                [2.0 / 16.0, 4.0 / 16.0, 2.0 / 16.0],
                [1.0 / 16.0, 2.0 / 16.0, 1.0 / 16.0],
            ],
            false,
        ),
        FilterKind::Sharpen => (
            [[-1.0, -1.0, -1.0], [-1.0, 9.0, -1.0], [-1.0, -1.0, -1.0]],
            false,
        ),
        FilterKind::Laplace => (
            [
                [-1.0 / 8.0, -1.0 / 8.0, -1.0 / 8.0],
                [-1.0 / 8.0, 1.0, -1.0 / 8.0],
                [-1.0 / 8.0, -1.0 / 8.0, -1.0 / 8.0],
            ],
            true,
        ),
        FilterKind::Sobel => ([[1.0, 0.0, -1.0], [2.0, 0.0, -2.0], [1.0, 0.0, -1.0]], true),
        FilterKind::Prewitt => ([[1.0, 0.0, -1.0], [1.0, 0.0, -1.0], [1.0, 0.0, -1.0]], true),
        FilterKind::Kirsch => (
            [[5.0, -3.0, -2.0], [5.0, -3.0, -2.0], [5.0, -3.0, -2.0]],
            true,
        ),
        FilterKind::Shadow => (
            [[1.0, 2.0, 1.0], [0.0, 1.0, 0.0], [-1.0, -2.0, -1.0]],
            false,
        ),
        FilterKind::SharpenDiamond => (
            [[0.0, -1.0, 0.0], [-1.0, 5.0, -1.0], [0.0, -1.0, 0.0]],
            false,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_normalised() {
        for k in [
            BlurKernel::Gauss,
            BlurKernel::Box,
            BlurKernel::Tent,
            BlurKernel::Mitch,
        ] {
            let w = blur_weights(k, 7.5);
            let s = w[0] + 2.0 * w[1..].iter().sum::<f32>();
            assert!((s - 1.0).abs() < 1e-5);
            assert_eq!(w.len(), 9);
        }
        assert_eq!(blur_weights(BlurKernel::Gauss, 0.0), vec![1.0]);
    }

    #[test]
    fn uniform_layout() {
        assert_eq!(std::mem::size_of::<P>(), 208);
    }
}

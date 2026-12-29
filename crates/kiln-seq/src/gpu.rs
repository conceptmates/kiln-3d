//! The GPU compositor (wgpu): strips drawn bottom to top into an `Rgba16Float` frame with
//! fixed-function blending (alpha over, add, multiply), adjustment layers as full-frame passes,
//! wipes and fades in the fragment shader, then a compute pass that writes the frame as BT.709
//! `yuv420p` straight into a buffer for the encoder (1.5 bytes/pixel over the pipe, no CPU
//! colour conversion). Readbacks go through a ring of mapped buffers so the CPU never waits on
//! the frame it just submitted. An optional finishing graph ([`Gpu::set_post`], kiln-comp on the
//! same device) runs on every composited frame before the conversion.
use crate::timeline::Wipe;
use crate::{Error, Result};
use kiln_ir::seq::{Blend, WipeDir};
use std::num::NonZeroU64;
use std::sync::{mpsc, Arc, Mutex};
use wgpu::util::DeviceExt;

const UNIFORM_SIZE: u64 = 96;
const UNIFORM_STRIDE: u64 = 256;
const MAX_OPS: u64 = 256;
const ACC_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// Readback ring depth.
pub const RING: usize = 3;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniform {
    rect: [f32; 4],
    tint: [f32; 4],
    /// dir, lo, hi, enabled
    wipe: [f32; 4],
    /// gain, lift, sat, -
    adj: [f32; 4],
    size: [f32; 2],
    alpha: f32,
    black: f32,
    mode: u32,
    blend: u32,
    _pad: [u32; 2],
}

const PRELUDE: &str = r#"
struct U {
    rect: vec4<f32>,
    tint: vec4<f32>,
    wipe: vec4<f32>,
    adj: vec4<f32>,
    size: vec2<f32>,
    alpha: f32,
    black: f32,
    mode: u32,
    blend: u32,
    pad: vec2<u32>,
};
@group(0) @binding(0) var<uniform> u: U;

fn wipe_ok(fp: vec2<f32>) -> bool {
    if (u.wipe.w < 0.5) { return true; }
    let x = fp.x / u.size.x;
    let y = fp.y / u.size.y;
    let d = u32(u.wipe.x + 0.5);
    var t = x;
    if (d == 1u) { t = 1.0 - x; } else if (d == 2u) { t = 1.0 - y; } else if (d == 3u) { t = y; }
    return t >= u.wipe.y && t < u.wipe.z;
}
"#;

const LAYER_WGSL: &str = r#"
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var t0: texture_2d<f32>;
@group(0) @binding(3) var t1: texture_2d<f32>;

struct VO { @builtin(position) pos: vec4<f32>, @location(0) uv: vec2<f32> };

@vertex fn vs(@builtin(vertex_index) i: u32) -> VO {
    var c = array<vec2<f32>, 6>(vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(0.0, 1.0),
                                vec2(0.0, 1.0), vec2(1.0, 0.0), vec2(1.0, 1.0));
    let k = c[i];
    let p = mix(u.rect.xy, u.rect.zw, k);
    let ndc = vec2(p.x / u.size.x * 2.0 - 1.0, 1.0 - p.y / u.size.y * 2.0);
    var o: VO;
    o.pos = vec4(ndc, 0.0, 1.0);
    o.uv = k;
    return o;
}

// BT.709 limited range (NV12 from the movie decoder)
fn yuv709(y: f32, c: vec2<f32>) -> vec3<f32> {
    let yy = (y - 16.0 / 255.0) * (255.0 / 219.0);
    let cb = (c.x - 128.0 / 255.0) * (255.0 / 224.0);
    let cr = (c.y - 128.0 / 255.0) * (255.0 / 224.0);
    return clamp(vec3(yy + 1.5748 * cr, yy - 0.18732 * cb - 0.46812 * cr, yy + 1.8556 * cb),
                 vec3(0.0), vec3(1.0));
}

@fragment fn fs(i: VO) -> @location(0) vec4<f32> {
    let a0 = textureSample(t0, samp, i.uv);
    let a1 = textureSample(t1, samp, i.uv);
    var c = a0;
    if (u.mode == 1u) { c = vec4(yuv709(a0.r, a1.rg), 1.0); }
    else if (u.mode == 2u) { c = vec4(1.0); }
    c = c * u.tint;
    var a = clamp(c.a * u.alpha, 0.0, 1.0);
    if (!wipe_ok(i.pos.xy)) { a = 0.0; }
    let rgb = c.rgb * u.black;
    if (u.blend == 2u) { return vec4(mix(vec3(1.0), rgb, a), a); }
    return vec4(rgb, a);
}
"#;

/// Finishing graph plumbing: frame texture -> kiln-comp image buffer and back.
const POST_WGSL: &str = r#"
@group(0) @binding(0) var src_t: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> img: array<vec4<f32>>;
@group(0) @binding(2) var dst_t: texture_storage_2d<rgba16float, write>;
/// The graph works on light instead of display values.
override linear: bool = false;

fn decode(c: vec3<f32>) -> vec3<f32> {
    let v = max(c, vec3(0.0));
    return select(pow((v + 0.055) / 1.055, vec3(2.4)), v / 12.92, v <= vec3(0.04045));
}

fn encode(c: vec3<f32>) -> vec3<f32> {
    let v = max(c, vec3(0.0));
    return select(1.055 * pow(v, vec3(1.0 / 2.4)) - 0.055, v * 12.92, v <= vec3(0.0031308));
}

@compute @workgroup_size(8, 8) fn to_buf(@builtin(global_invocation_id) g: vec3<u32>) {
    let d = textureDimensions(src_t);
    if (g.x >= d.x || g.y >= d.y) { return; }
    var c = textureLoad(src_t, vec2<i32>(g.xy), 0);
    if (linear) { c = vec4(decode(c.rgb), c.a); }
    img[g.y * d.x + g.x] = c;
}

@compute @workgroup_size(8, 8) fn to_tex(@builtin(global_invocation_id) g: vec3<u32>) {
    let d = textureDimensions(dst_t);
    if (g.x >= d.x || g.y >= d.y) { return; }
    var c = img[g.y * d.x + g.x];
    if (linear) { c = vec4(encode(c.rgb), c.a); }
    textureStore(dst_t, vec2<i32>(g.xy), c);
}
"#;

const ADJUST_WGSL: &str = r#"
@group(0) @binding(1) var src_t: texture_2d<f32>;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4(p * 2.0 - 1.0, 0.0, 1.0);
}

@fragment fn fs(@builtin(position) pos: vec4<f32>) -> @location(0) vec4<f32> {
    let d = textureLoad(src_t, vec2<i32>(pos.xy), 0);
    var g = d.rgb * u.adj.x + vec3(u.adj.y);
    let l = dot(g, vec3(0.2126, 0.7152, 0.0722));
    g = mix(vec3(l), g, u.adj.z) * u.black;
    var a = clamp(u.alpha, 0.0, 1.0);
    if (!wipe_ok(pos.xy)) { a = 0.0; }
    return vec4(mix(d.rgb, g, a), d.a);
}
"#;

const YUV_WGSL: &str = r#"
@group(0) @binding(0) var src_t: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> outb: array<u32>;
@group(0) @binding(2) var<uniform> dims: vec4<u32>;

const KR: vec3<f32> = vec3(0.2126, 0.7152, 0.0722);

fn px(x: u32, y: u32) -> vec3<f32> {
    return clamp(textureLoad(src_t, vec2<i32>(i32(x), i32(y)), 0).rgb, vec3(0.0), vec3(1.0));
}

fn ybyte(c: vec3<f32>) -> u32 {
    return u32(round(16.0 + 219.0 * dot(c, KR)));
}

// one invocation = an 8x2 pixel block: 4 Y words, 1 U word, 1 V word
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let w = dims.x;
    let h = dims.y;
    if (id.x >= w / 8u || id.y >= h / 2u) { return; }
    let x0 = id.x * 8u;
    let y0 = id.y * 2u;
    var cs: array<vec3<f32>, 4>;
    for (var k = 0u; k < 4u; k++) { cs[k] = vec3(0.0); }
    for (var r = 0u; r < 2u; r++) {
        for (var wd = 0u; wd < 2u; wd++) {
            var word = 0u;
            for (var b = 0u; b < 4u; b++) {
                let x = x0 + wd * 4u + b;
                let c = px(x, y0 + r);
                word = word | (ybyte(c) << (8u * b));
                let k = wd * 2u + b / 2u;
                cs[k] = cs[k] + c;
            }
            outb[((y0 + r) * w + x0) / 4u + wd] = word;
        }
    }
    var uw = 0u;
    var vw = 0u;
    for (var k = 0u; k < 4u; k++) {
        let c = cs[k] * 0.25;
        let yl = dot(c, KR);
        let cb = u32(round(128.0 + 224.0 * (c.b - yl) / 1.8556));
        let cr = u32(round(128.0 + 224.0 * (c.r - yl) / 1.5748));
        uw = uw | (clamp(cb, 16u, 240u) << (8u * k));
        vw = vw | (clamp(cr, 16u, 240u) << (8u * k));
    }
    let ybase = w * h / 4u;
    let cw = w / 8u;
    outb[ybase + id.y * cw + id.x] = uw;
    outb[ybase + w * h / 16u + id.y * cw + id.x] = vw;
}
"#;

/// Pixel layout of a source texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TexKind {
    /// RGBA8, straight alpha, sRGB values.
    Rgba,
    /// NV12 (BT.709 limited range), from the movie decoder.
    Nv12,
}

/// A source texture with its bind group.
pub struct Tex {
    pub kind: TexKind,
    pub w: u32,
    pub h: u32,
    t0: wgpu::Texture,
    t1: Option<wgpu::Texture>,
    bg: wgpu::BindGroup,
}

/// What a layer samples.
pub enum Src<'a> {
    Tex(&'a Tex),
    /// A flat colour (the tint).
    Solid,
}

/// One drawing operation.
pub enum Op<'a> {
    /// A strip image: `rect` in output pixels (x0, y0, x1, y1), y down.
    Draw {
        src: Src<'a>,
        rect: [f32; 4],
        tint: [f32; 4],
        alpha: f32,
        black: f32,
        wipe: Option<Wipe>,
        blend: Blend,
    },
    /// Grade everything below.
    Adjust {
        gain: f32,
        lift: f32,
        sat: f32,
        alpha: f32,
        black: f32,
        wipe: Option<Wipe>,
    },
}

/// A frame in flight.
pub struct Pending {
    slot: usize,
    idx: wgpu::SubmissionIndex,
    sent: kiln_comp::Sent,
    rx: mpsc::Receiver<std::result::Result<(), wgpu::BufferAsyncError>>,
}

/// The compositor: one wgpu device, output-size frame targets and the readback ring.
pub struct Gpu {
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
    /// Adapter name and backend.
    pub name: String,
    pub w: u32,
    pub h: u32,
    layer_bgl: wgpu::BindGroupLayout,
    layer_pipes: [wgpu::RenderPipeline; 3],
    adjust_pipe: wgpu::RenderPipeline,
    yuv_pipe: wgpu::ComputePipeline,
    sampler: wgpu::Sampler,
    ubuf: wgpu::Buffer,
    acc: [wgpu::Texture; 2],
    acc_views: [wgpu::TextureView; 2],
    /// adjust bind group reading acc[i]
    adjust_bg: [wgpu::BindGroup; 2],
    /// yuv bind group reading acc[i]
    yuv_bg: [wgpu::BindGroup; 2],
    yuv_buf: wgpu::Buffer,
    staging: Vec<wgpu::Buffer>,
    solid: Tex,
    uniforms: Vec<u8>,
    post: Option<Post>,
    refused: Refused,
}

/// The first thing the card refused that nobody was told yet, for example a texture on a full card.
type Refused = Arc<Mutex<Option<Error>>>;

/// That, as the error of the call it ends.
fn told(refused: &Refused) -> Result<()> {
    refused.lock().unwrap_or_else(|e| e.into_inner()).take().map_or(Ok(()), Err)
}

/// A finishing graph on the composited frame (display values, as the encoder gets them, or the light they stand for).
struct Post {
    comp: kiln_comp::Comp,
    graph: kiln_comp::Graph,
    input: kiln_comp::Image,
    to_buf: wgpu::ComputePipeline,
    to_tex: wgpu::ComputePipeline,
    bgl_in: wgpu::BindGroupLayout,
    bgl_out: wgpu::BindGroupLayout,
}

fn gpu_err(msg: impl Into<String>) -> Error {
    Error::new("E_GPU", msg, "")
}

/// `true` if a wgpu adapter is a CPU rasterizer.
pub fn is_cpu_adapter(info: &wgpu::AdapterInfo) -> bool {
    info.device_type == wgpu::DeviceType::Cpu
        || ["llvmpipe", "lavapipe", "swiftshader", "softpipe", "warp"]
            .iter()
            .any(|s| info.name.to_lowercase().contains(s))
}

impl Gpu {
    /// Open the GPU and size the targets for `w`×`h` (w % 8 == 0, h even). `E_NO_GPU` when the
    /// only adapter is a CPU rasterizer: Kiln composites on the GPU only.
    pub fn new(w: u32, h: u32) -> Result<Gpu> {
        if w == 0 || h == 0 || !w.is_multiple_of(8) || !h.is_multiple_of(2) {
            return Err(Error::new(
                "E_RES",
                format!("output {w}x{h}: width must be a multiple of 8 and height even"),
                "e.g. seq res=1920x1080",
            ));
        }
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            // no names for the objects on the card in a debug build: see `kiln_comp::Comp::new`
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
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("kiln-seq"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits {
                // finishing graphs hold f32 RGBA frames in storage buffers
                max_storage_buffer_binding_size: adapter.limits().max_storage_buffer_binding_size,
                max_buffer_size: adapter.limits().max_buffer_size,
                ..wgpu::Limits::default().using_resolution(adapter.limits())
            },
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: kiln_comp::memory_hints(),
            trace: wgpu::Trace::Off,
        }))
        .map_err(|e| gpu_err(format!("request device: {e}")))?;
        let refused = Refused::default();
        let first = refused.clone();
        device.on_uncaptured_error(Arc::new(move |e| {
            let mut first = first.lock().unwrap_or_else(|e| e.into_inner());
            first.get_or_insert_with(|| {
                let e = kiln_comp::card_error(&e);
                Error::new(e.code, e.msg, e.hint)
            });
        }));
        let name = format!("{} ({:?})", info.name, info.backend);

        let module = |label: &str, src: String| {
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some(label),
                source: wgpu::ShaderSource::Wgsl(src.into()),
            })
        };
        let layer_mod = module("layer", format!("{PRELUDE}{LAYER_WGSL}"));
        let adjust_mod = module("adjust", format!("{PRELUDE}{ADJUST_WGSL}"));
        let yuv_mod = module("yuv", YUV_WGSL.to_string());

        let ubo_entry = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: NonZeroU64::new(UNIFORM_SIZE),
            },
            count: None,
        };
        let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT | wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layer_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("layer"),
            entries: &[
                ubo_entry,
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                tex_entry(2),
                tex_entry(3),
            ],
        });
        let adjust_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("adjust"),
            entries: &[ubo_entry, tex_entry(1)],
        });
        let yuv_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("yuv"),
            entries: &[
                tex_entry(0),
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let layout = |bgl: &wgpu::BindGroupLayout| {
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(bgl)],
                immediate_size: 0,
            })
        };
        let layer_layout = layout(&layer_bgl);
        let adjust_layout = layout(&adjust_bgl);
        let yuv_layout = layout(&yuv_bgl);

        let comp = |src, dst| wgpu::BlendComponent {
            src_factor: src,
            dst_factor: dst,
            operation: wgpu::BlendOperation::Add,
        };
        use wgpu::BlendFactor as F;
        let blends = [
            // over
            wgpu::BlendState {
                color: comp(F::SrcAlpha, F::OneMinusSrcAlpha),
                alpha: comp(F::One, F::OneMinusSrcAlpha),
            },
            // add
            wgpu::BlendState {
                color: comp(F::SrcAlpha, F::One),
                alpha: comp(F::Zero, F::One),
            },
            // mul: the shader returns mix(1, rgb, a)
            wgpu::BlendState {
                color: comp(F::Dst, F::Zero),
                alpha: comp(F::Zero, F::One),
            },
        ];
        let render_pipe = |label: &str,
                           layout: &wgpu::PipelineLayout,
                           m: &wgpu::ShaderModule,
                           blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module: m,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: m,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: ACC_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let layer_pipes = [
            render_pipe("over", &layer_layout, &layer_mod, Some(blends[0])),
            render_pipe("add", &layer_layout, &layer_mod, Some(blends[1])),
            render_pipe("mul", &layer_layout, &layer_mod, Some(blends[2])),
        ];
        let adjust_pipe = render_pipe("adjust", &adjust_layout, &adjust_mod, None);
        let yuv_pipe = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("yuv"),
            layout: Some(&yuv_layout),
            module: &yuv_mod,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("bilinear"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let ubuf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("uniforms"),
            size: UNIFORM_STRIDE * MAX_OPS,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mk_acc = |i| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(if i == 0 { "acc0" } else { "acc1" }),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: ACC_FORMAT,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::STORAGE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        };
        let acc = [mk_acc(0), mk_acc(1)];
        let acc_views = [
            acc[0].create_view(&Default::default()),
            acc[1].create_view(&Default::default()),
        ];
        let yuv_size = w as u64 * h as u64 * 3 / 2;
        let yuv_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("yuv"),
            size: yuv_size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let dims = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("dims"),
            contents: bytemuck::cast_slice(&[w, h, 0u32, 0u32]),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let ubo_binding = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
            buffer: &ubuf,
            offset: 0,
            size: NonZeroU64::new(UNIFORM_SIZE),
        });
        let adjust_bg = [0, 1].map(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("adjust"),
                layout: &adjust_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: ubo_binding.clone(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&acc_views[i]),
                    },
                ],
            })
        });
        let yuv_bg = [0, 1].map(|i| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("yuv"),
                layout: &yuv_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&acc_views[i]),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: yuv_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: dims.as_entire_binding(),
                    },
                ],
            })
        });
        let staging = (0..RING)
            .map(|_| {
                device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("readback"),
                    size: yuv_size,
                    usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .collect();
        let solid = Self::make_tex(&device, &layer_bgl, &sampler, &ubuf, TexKind::Rgba, 1, 1);
        queue.write_texture(
            solid.t0.as_image_copy(),
            &[255, 255, 255, 255],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(4),
                rows_per_image: None,
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        told(&refused)?;
        Ok(Gpu {
            device,
            queue,
            name,
            w,
            h,
            layer_bgl,
            layer_pipes,
            adjust_pipe,
            yuv_pipe,
            sampler,
            ubuf,
            acc,
            acc_views,
            adjust_bg,
            yuv_bg,
            yuv_buf,
            staging,
            solid,
            uniforms: Vec::with_capacity((UNIFORM_STRIDE * MAX_OPS) as usize),
            post: None,
            refused,
        })
    }

    /// Run `graph` (kiln-comp, `render` = the composited frame) on every frame before encoding.
    /// Values are display-referred (sRGB-encoded 0..1), as image strips and the encoder see them.
    pub fn set_post(&mut self, graph: kiln_comp::Graph, linear: bool) -> Result<()> {
        graph
            .validate()
            .map_err(|e| Error::new("E_COMP", e.msg, e.hint))?;
        let mut comp = kiln_comp::Comp::from_device(self.device.clone(), self.queue.clone());
        let input = comp
            .upload(&vec![0.0; (self.w * self.h * 4) as usize], self.w, self.h)
            .map_err(|e| Error::new("E_COMP", e.msg, e.hint))?;
        let d = &self.device;
        let m = d.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("post"),
            source: wgpu::ShaderSource::Wgsl(POST_WGSL.into()),
        });
        let tex = wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let buf = wgpu::BindGroupLayoutEntry {
            binding: 1,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: false },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let store = wgpu::BindGroupLayoutEntry {
            binding: 2,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: ACC_FORMAT,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let bgl_in = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post in"),
            entries: &[tex, buf],
        });
        let bgl_out = d.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("post out"),
            entries: &[buf, store],
        });
        let pipe = |bgl: &wgpu::BindGroupLayout, entry: &str| {
            let layout = d.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("post"),
                bind_group_layouts: &[Some(bgl)],
                immediate_size: 0,
            });
            d.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&layout),
                module: &m,
                entry_point: Some(entry),
                compilation_options: wgpu::PipelineCompilationOptions {
                    constants: &[("linear", f64::from(u8::from(linear)))],
                    ..Default::default()
                },
                cache: None,
            })
        };
        self.post = Some(Post {
            to_buf: pipe(&bgl_in, "to_buf"),
            to_tex: pipe(&bgl_out, "to_tex"),
            comp,
            graph,
            input,
            bgl_in,
            bgl_out,
        });
        Ok(())
    }

    /// The frame the finishing graph runs on next: its number (film grain) and its flares' lights.
    pub fn set_post_shot(&mut self, shot: kiln_comp::Shot) {
        if let Some(p) = self.post.as_mut() {
            p.comp.set_shot(shot);
        }
    }

    /// The finishing graph on acc[cur], in place: `enc` is submitted first and replaced.
    fn run_post(&mut self, enc: &mut wgpu::CommandEncoder, cur: usize) -> Result<()> {
        let Some(p) = self.post.as_mut() else {
            return Ok(());
        };
        let groups = (self.w.div_ceil(8), self.h.div_ceil(8));
        let bg_in = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post in"),
            layout: &p.bgl_in,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&self.acc_views[cur]),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: p.input.buf.as_entire_binding(),
                },
            ],
        });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("post to_buf"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&p.to_buf);
            pass.set_bind_group(0, &bg_in, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        let done = std::mem::replace(
            enc,
            self.device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None }),
        );
        let (_, sent) = kiln_comp::Sent::by(|| self.queue.submit([done.finish()]));
        let out = p
            .comp
            .run_image(&p.graph, &p.input)
            .map_err(|e| Error::new("E_COMP", e.msg, e.hint))?;
        // the graph read what this made, so it is done
        sent.ended().map_err(gpu_err)?;
        let bg_out = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("post out"),
            layout: &p.bgl_out,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: out.buf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&self.acc_views[cur]),
                },
            ],
        });
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("post to_tex"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&p.to_tex);
            pass.set_bind_group(0, &bg_out, &[]);
            pass.dispatch_workgroups(groups.0, groups.1, 1);
        }
        // reused by the next frame's graph only after this encoder is submitted
        p.comp.recycle(out);
        Ok(())
    }

    /// Bytes of one encoded `yuv420p` frame.
    pub fn frame_bytes(&self) -> usize {
        self.w as usize * self.h as usize * 3 / 2
    }

    fn make_tex(
        device: &wgpu::Device,
        bgl: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        ubuf: &wgpu::Buffer,
        kind: TexKind,
        w: u32,
        h: u32,
    ) -> Tex {
        let mk = |fmt, w, h| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("strip"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: fmt,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            })
        };
        let (t0, t1) = match kind {
            TexKind::Rgba => (mk(wgpu::TextureFormat::Rgba8Unorm, w, h), None),
            TexKind::Nv12 => (
                mk(wgpu::TextureFormat::R8Unorm, w, h),
                Some(mk(
                    wgpu::TextureFormat::Rg8Unorm,
                    w.div_ceil(2),
                    h.div_ceil(2),
                )),
            ),
        };
        let v0 = t0.create_view(&Default::default());
        let v1 = t1.as_ref().unwrap_or(&t0).create_view(&Default::default());
        let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("strip"),
            layout: bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: ubuf,
                        offset: 0,
                        size: NonZeroU64::new(UNIFORM_SIZE),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&v0),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&v1),
                },
            ],
        });
        Tex {
            kind,
            w,
            h,
            t0,
            t1,
            bg,
        }
    }

    /// A new source texture.
    pub fn texture(&self, kind: TexKind, w: u32, h: u32) -> Tex {
        Self::make_tex(
            &self.device,
            &self.layer_bgl,
            &self.sampler,
            &self.ubuf,
            kind,
            w,
            h,
        )
    }

    /// Upload RGBA8 pixels (`w*h*4` bytes) into an RGBA texture.
    pub fn upload_rgba(&self, t: &Tex, rgba: &[u8]) {
        debug_assert_eq!(rgba.len(), t.w as usize * t.h as usize * 4);
        self.queue.write_texture(
            t.t0.as_image_copy(),
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(t.w * 4),
                rows_per_image: None,
            },
            t.t0.size(),
        );
    }

    /// Upload an NV12 frame (Y plane then interleaved UV plane).
    pub fn upload_nv12(&self, t: &Tex, data: &[u8]) {
        let ylen = t.w as usize * t.h as usize;
        let Some(t1) = &t.t1 else { return };
        self.queue.write_texture(
            t.t0.as_image_copy(),
            &data[..ylen],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(t.w),
                rows_per_image: None,
            },
            t.t0.size(),
        );
        let cw = t.w.div_ceil(2);
        self.queue.write_texture(
            t1.as_image_copy(),
            &data[ylen..],
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(cw * 2),
                rows_per_image: None,
            },
            t1.size(),
        );
    }

    fn uniform(&mut self, u: Uniform) -> u32 {
        let off = self.uniforms.len();
        self.uniforms.extend_from_slice(bytemuck::bytes_of(&u));
        self.uniforms.resize(off + UNIFORM_STRIDE as usize, 0);
        off as u32
    }

    fn wipe(w: Option<Wipe>) -> [f32; 4] {
        match w {
            None => [0.0, 0.0, 1.0, 0.0],
            Some(w) => {
                let d = match w.dir {
                    WipeDir::Right => 0.0,
                    WipeDir::Left => 1.0,
                    WipeDir::Up => 2.0,
                    WipeDir::Down => 3.0,
                };
                [d, w.lo, w.hi, 1.0]
            }
        }
    }

    /// Composite `ops` over `bg` and queue the `yuv420p` readback into ring slot `slot`.
    /// Collect it later with [`Gpu::fetch`].
    pub fn compose(&mut self, bg: [f32; 4], ops: &[Op], slot: usize) -> Result<Pending> {
        if ops.len() as u64 > MAX_OPS {
            return Err(gpu_err(format!(
                "{} layers on one frame (max {MAX_OPS})",
                ops.len()
            )));
        }
        let size = [self.w as f32, self.h as f32];
        self.uniforms.clear();
        let mut offs = Vec::with_capacity(ops.len());
        for op in ops {
            let u = match op {
                Op::Draw {
                    src,
                    rect,
                    tint,
                    alpha,
                    black,
                    wipe,
                    blend,
                } => Uniform {
                    rect: *rect,
                    tint: *tint,
                    wipe: Self::wipe(*wipe),
                    adj: [1.0, 0.0, 1.0, 0.0],
                    size,
                    alpha: *alpha,
                    black: *black,
                    mode: match src {
                        Src::Tex(t) if t.kind == TexKind::Nv12 => 1,
                        Src::Tex(_) => 0,
                        Src::Solid => 2,
                    },
                    blend: *blend as u32,
                    _pad: [0; 2],
                },
                Op::Adjust {
                    gain,
                    lift,
                    sat,
                    alpha,
                    black,
                    wipe,
                } => Uniform {
                    rect: [0.0, 0.0, size[0], size[1]],
                    tint: [1.0; 4],
                    wipe: Self::wipe(*wipe),
                    adj: [*gain, *lift, *sat, 0.0],
                    size,
                    alpha: *alpha,
                    black: *black,
                    mode: 0,
                    blend: 0,
                    _pad: [0; 2],
                },
            };
            offs.push(self.uniform(u));
        }
        if !self.uniforms.is_empty() {
            self.queue.write_buffer(&self.ubuf, 0, &self.uniforms);
        }
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        let mut cur = 0usize;
        let mut i = 0;
        let mut first = true;
        loop {
            // a run of draws into acc[cur]
            {
                let load = if first {
                    wgpu::LoadOp::Clear(wgpu::Color {
                        r: bg[0] as f64,
                        g: bg[1] as f64,
                        b: bg[2] as f64,
                        a: bg[3] as f64,
                    })
                } else {
                    wgpu::LoadOp::Load
                };
                first = false;
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("layers"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.acc_views[cur],
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                while i < ops.len() {
                    let Op::Draw { src, blend, .. } = &ops[i] else {
                        break;
                    };
                    let bgp = match src {
                        Src::Tex(t) => &t.bg,
                        Src::Solid => &self.solid.bg,
                    };
                    pass.set_pipeline(&self.layer_pipes[*blend as usize]);
                    pass.set_bind_group(0, bgp, &[offs[i]]);
                    pass.draw(0..6, 0..1);
                    i += 1;
                }
            }
            if i >= ops.len() {
                break;
            }
            // adjustment: acc[cur] -> acc[1 - cur]
            {
                let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("adjust"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &self.acc_views[1 - cur],
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                pass.set_pipeline(&self.adjust_pipe);
                pass.set_bind_group(0, &self.adjust_bg[cur], &[offs[i]]);
                pass.draw(0..3, 0..1);
            }
            cur = 1 - cur;
            i += 1;
        }
        self.run_post(&mut enc, cur)?;
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("yuv"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.yuv_pipe);
            pass.set_bind_group(0, &self.yuv_bg[cur], &[]);
            pass.dispatch_workgroups((self.w / 8).div_ceil(8), (self.h / 2).div_ceil(8), 1);
        }
        let n = self.frame_bytes() as u64;
        enc.copy_buffer_to_buffer(&self.yuv_buf, 0, &self.staging[slot], 0, n);
        let (idx, sent) = kiln_comp::Sent::by(|| self.queue.submit([enc.finish()]));
        told(&self.refused)?;
        let (tx, rx) = mpsc::channel();
        self.staging[slot]
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
        Ok(Pending { slot, idx, sent, rx })
    }

    /// Wait for a composed frame and copy its `yuv420p` bytes into `out`.
    pub fn fetch(&self, p: Pending, out: &mut Vec<u8>) -> Result<()> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: Some(p.idx),
                timeout: None,
            })
            .map_err(|e| gpu_err(format!("poll: {e}")))?;
        p.sent.ended().map_err(gpu_err)?;
        p.rx.recv()
            .map_err(|_| gpu_err("map callback dropped"))?
            .map_err(|e| gpu_err(format!("map: {e}")))?;
        let buf = &self.staging[p.slot];
        {
            let view = buf
                .slice(..)
                .get_mapped_range()
                .map_err(|e| gpu_err(format!("map range: {e}")))?;
            out.clear();
            out.extend_from_slice(&view);
        }
        buf.unmap();
        Ok(())
    }

    /// Composite and wait (tests, stills): the `yuv420p` bytes.
    pub fn compose_now(&mut self, bg: [f32; 4], ops: &[Op]) -> Result<Vec<u8>> {
        let p = self.compose(bg, ops, 0)?;
        let mut v = vec![];
        self.fetch(p, &mut v)?;
        Ok(v)
    }

    /// Composite only (no readback) and wait: for timing the composite itself.
    pub fn compose_wait(&mut self, bg: [f32; 4], ops: &[Op]) -> Result<()> {
        let p = self.compose(bg, ops, 0)?;
        let mut v = vec![];
        self.fetch(p, &mut v)
    }

    /// The accumulation textures (for debugging).
    pub fn targets(&self) -> &[wgpu::Texture; 2] {
        &self.acc
    }
}

/// RGB of a `yuv420p` frame at pixel (x, y), BT.709 limited range back to 0..255 sRGB.
pub fn yuv_pixel(yuv: &[u8], w: u32, h: u32, x: u32, y: u32) -> [f32; 3] {
    let (w, h, x, y) = (w as usize, h as usize, x as usize, y as usize);
    let yy = (yuv[y * w + x] as f32 - 16.0) * 255.0 / 219.0;
    let cw = w / 2;
    let ci = (y / 2) * cw + x / 2;
    let cb = (yuv[w * h + ci] as f32 - 128.0) * 255.0 / 224.0;
    let cr = (yuv[w * h + w * h / 4 + ci] as f32 - 128.0) * 255.0 / 224.0;
    [
        yy + 1.5748 * cr,
        yy - 0.18732 * cb - 0.46812 * cr,
        yy + 1.8556 * cb,
    ]
}

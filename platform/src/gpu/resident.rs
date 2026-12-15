// SPDX-License-Identifier: MIT
//! The render target kept on the GPU (the native renderer): draws go on top of what it holds,
//! nothing is read back while the game does not look at its pixels, and the frame shown is made
//! from it on the GPU (with the overlays) and handed to the window as a texture.
//!
//! What guest memory would hold is reproduced exactly by passes over the target: the rounding to
//! the surface's 16-bit format after each batch, the black margins after a flip, and with native
//! resolution the large picture brought down to the surface's pixels and up again (what the next
//! frame's first draws start from). So the pictures stay those of the CPU path, pixel for pixel.

use super::Renderer;
use crate::gpu::guest::{overlay_uniforms, strip, uniforms};
use crate::gpu::{GpuPicture, Guest, OverlayImage};

const PASSES: &str = r#"
struct P { a: vec4<u32>, b: vec4<u32>, c: vec4<u32>, d: vec4<u32> };
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var src: texture_2d<f32>;
@group(0) @binding(2) var lut: texture_2d<f32>;
@group(0) @binding(3) var img: texture_2d<f32>;

// a: target width, height; guest width, height
// b: margin, edge strip x, edge strip y, flags (1 scaled, 2 sixteen bits, 4 gamma, 8 rgb565)
// c: bits of red, green, blue, alpha
// d: the guest's zero pixel as RGBA8

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let q = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(q * 2.0 - 1.0, 0.0, 1.0);
}

fn px(c: vec4<f32>) -> vec4<u32> {
    return vec4<u32>(round(clamp(c, vec4<f32>(0.0), vec4<f32>(1.0)) * 255.0));
}

fn out(v: vec4<u32>) -> vec4<f32> {
    return vec4<f32>(v) / 255.0;
}

fn fetch(t: texture_2d<f32>, x: u32, y: u32) -> vec4<u32> {
    return px(textureLoad(t, vec2<i32>(i32(x), i32(y)), 0));
}

// `a / b` (b > 0, a below 2^25) without the GPU's integer division: on the Switch's GPU Mesa
// compiles that to a call of a routine of its own (`JCAL`), which not everything that runs such
// shaders knows. The float quotient is off by at most one there; corrected, exact.
fn udiv(a: u32, b: u32) -> u32 {
    var q = u32(f32(a) / f32(b));
    if (q * b > a) {
        q = q - 1u;
    } else if ((q + 1u) * b <= a) {
        q = q + 1u;
    }
    return q;
}

// A channel into `n` bits as the HLE packs it (rounded), and back as it reads it (truncated).
fn quant1(v: u32, n: u32) -> u32 {
    if (n == 0u) { return 255u; }
    let m = (1u << n) - 1u;
    let c = (v * m + 127u) / 255u;
    return udiv(c * 255u, m);
}

fn quant(v: vec4<u32>) -> vec4<u32> {
    return vec4<u32>(quant1(v.x, p.c.x), quant1(v.y, p.c.y), quant1(v.z, p.c.z), quant1(v.w, p.c.w));
}

// The guest pixel a target column or row shows (scaled: nearest), and the target pixel at the
// centre of a guest pixel.
fn low(x: u32, size: u32, gsize: u32) -> u32 {
    if ((p.b.w & 1u) == 0u) { return x; }
    return min(udiv(x * gsize, size), gsize - 1u);
}

fn centre(l: u32, size: u32, gsize: u32) -> u32 {
    if ((p.b.w & 1u) == 0u) { return l; }
    return min(udiv((2u * l + 1u) * size, 2u * gsize), size - 1u);
}

fn in_margin(lx: u32) -> bool {
    return p.b.x > 0u && (lx < p.b.x || lx >= p.a.z - p.b.x);
}

// As written into the guest surface and read again.
@fragment
fn quantize(@builtin(position) f: vec4<f32>) -> @location(0) vec4<f32> {
    return out(quant(fetch(src, u32(f.x), u32(f.y))));
}

// Scaled: what the guest holds (the centre pixel of each of its pixels, rounded), enlarged.
@fragment
fn reduce(@builtin(position) f: vec4<f32>) -> @location(0) vec4<f32> {
    let lx = low(u32(f.x), p.a.x, p.a.z);
    let ly = low(u32(f.y), p.a.y, p.a.w);
    if (in_margin(lx)) { return out(p.d); }
    return out(quant(fetch(src, centre(lx, p.a.x, p.a.z), centre(ly, p.a.y, p.a.w))));
}

// The guest surface's pixels (drawn at its size): the target's at their centres.
@fragment
fn guest(@builtin(position) f: vec4<f32>) -> @location(0) vec4<f32> {
    return out(fetch(src, centre(u32(f.x), p.a.x, p.a.z), centre(u32(f.y), p.a.y, p.a.w)));
}

fn gamma(v: vec4<u32>) -> vec4<u32> {
    if ((p.b.w & 4u) == 0u) { return v; }
    return vec4<u32>(fetch(lut, v.x, 0u).x, fetch(lut, v.y, 0u).y, fetch(lut, v.z, 0u).z, v.w);
}

// A target pixel as the window shows it: a 16-bit surface's RGB565 expanded by repeating its
// bits, every other one as it is; through the gamma ramp.
fn shown(x: u32, y: u32) -> vec4<u32> {
    var v = fetch(src, x, y);
    if ((p.b.w & 1u) == 0u) {
        if ((p.b.w & 8u) != 0u) {
            // (Rounded as the HLE packs it: in floats, which are exact here, as a GPU's integer
            // division is slow.)
            let c = vec3<u32>((vec3<f32>(v.xyz) * vec3<f32>(31.0, 63.0, 31.0) + 127.0) / 255.0);
            let r = c.x;
            let g = c.y;
            let b = c.z;
            v = vec4<u32>((r << 3u) | (r >> 2u), (g << 2u) | (g >> 4u), (b << 3u) | (b >> 2u), 255u);
        } else {
            v = vec4<u32>(v.xyz, 255u);
        }
    }
    return gamma(v);
}

// `v` as a fragment of an sRGB texture: what the GPU encodes to the very same bytes (the
// window's picture is one; rounded to bytes first, as a texture without sRGB would round it).
fn encoded(v: vec4<f32>) -> vec4<f32> {
    let c = out(px(v));
    let low = c.rgb / 12.92;
    let high = pow((c.rgb + 0.055) / 1.055, vec3<f32>(2.4));
    return vec4<f32>(select(high, low, c.rgb <= vec3<f32>(0.04045)), c.a);
}

@fragment
fn present(@builtin(position) f: vec4<f32>) -> @location(0) vec4<f32> {
    return encoded(out(shown(u32(f.x), u32(f.y))));
}

// An overlay picture (premultiplied, its alpha the coverage) over the frame.
// a: frame width, height; picture x, y (as i32 bits)
// b: picture width, height; 1 for a gradient; the present flags (as for `shown`)
// c: gradient: region x0, x1, y0, y1 (frame pixels); d: gradient: column left, right
@vertex
fn vs_quad(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let q = vec2<f32>(f32(i & 1u), f32((i >> 1u) & 1u));
    let at = vec2<f32>(f32(bitcast<i32>(p.a.z)), f32(bitcast<i32>(p.a.w))) + q * vec2<f32>(p.b.xy);
    let ndc = at / vec2<f32>(p.a.xy) * 2.0 - 1.0;
    return vec4<f32>(ndc.x, -ndc.y, 0.0, 1.0);
}

@fragment
fn overlay(@builtin(position) f: vec4<f32>) -> @location(0) vec4<f32> {
    let x = u32(f.x);
    let y = u32(f.y);
    var base = vec4<f32>(shown(x, y));
    if (p.b.z == 1u && x >= p.c.x && x < p.c.y && y >= p.c.z && y < p.c.w) {
        let l = vec4<f32>(shown(p.d.x, y));
        let r = vec4<f32>(shown(p.d.y, y));
        let t = f32(x - p.c.x) / f32(max(p.c.y - p.c.x, 1u));
        base = l * (1.0 - t) + r * t;
    }
    let ix = i32(x) - bitcast<i32>(p.a.z);
    let iy = i32(y) - bitcast<i32>(p.a.w);
    let c = textureLoad(img, vec2<i32>(ix, iy), 0);
    let o = base / 255.0 * (1.0 - c.a) + vec4<f32>(c.rgb, 0.0);
    return encoded(vec4<f32>(o.rgb, 1.0));
}
"#;

/// A draw of a pass: its pipeline, bindings and vertices.
#[derive(Clone)]
struct PassDraw {
    pipeline: wgpu::RenderPipeline,
    bind: wgpu::BindGroup,
    vertices: u32,
}

/// A pass's draw kept for the next frames: what it was made of, and the frame it was last used
/// in. The same few come again each frame.
struct KeptPass {
    pass: Pass,
    uniforms: [u32; 16],
    src: wgpu::Texture,
    quad: Option<wgpu::Texture>,
    draw: PassDraw,
    used: u64,
}

/// The passes' entry points.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Pass {
    Quantize,
    Reduce,
    Guest,
    Present,
    Overlay,
}

impl Pass {
    fn entry(self) -> &'static str {
        match self {
            Pass::Quantize => "quantize",
            Pass::Reduce => "reduce",
            Pass::Guest => "guest",
            Pass::Present => "present",
            Pass::Overlay => "overlay",
        }
    }
}

/// The resident state's GPU objects (made on first use).
pub(crate) struct Resident {
    module: wgpu::ShaderModule,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    pipelines: std::collections::HashMap<Pass, wgpu::RenderPipeline>,
    /// Scratch the passes draw into (then swapped with the target's colour), by size.
    scratch: Option<wgpu::Texture>,
    /// The gamma ramp as a 256 × 1 texture, and the ramp it holds.
    lut: wgpu::Texture,
    lut_of: Option<Vec<u16>>,
    /// The frame shown, by size; and the picture of the surface flipped to the front (guest
    /// view made on demand).
    present: Option<wgpu::Texture>,
    front: Option<wgpu::Texture>,
    /// The front's picture is the target itself, not drawn on since the flip (`settle`), and
    /// the texture it had before, for the target to go on in.
    front_is_target: bool,
    free: Option<wgpu::Texture>,
    /// The margins to be black in the target before anything is drawn or read there
    /// (`clear_margins`).
    margins_due: Option<Guest>,
    /// The target, and the front's picture, are still to be rounded to these surfaces' format
    /// (`Pass::Quantize`): done when somebody needs their pixels. A frame shown does not (`rounds`),
    /// and the next one mostly draws over all of it.
    unrounded: Option<Guest>,
    front_unrounded: Option<Guest>,
    /// Overlay pictures by key, and the frame each was last used in.
    images: std::collections::HashMap<u64, (wgpu::Texture, u64)>,
    frame: u64,
    /// The last frame shown's work: the next waits for it, so the game is at most a frame
    /// ahead of the GPU.
    last: Option<wgpu::SubmissionIndex>,
    /// Rows of the margins' colour to copy into them (`clear_margins`): the colour, the row
    /// pitch, the rows.
    margin_fill: Option<([u8; 4], u32, u32, wgpu::Buffer)>,
    /// The passes' draws of the last frames (`pass_draw`).
    passes: Vec<KeptPass>,
}

fn texture(
    device: &wgpu::Device,
    label: &str,
    size: (u32, u32),
    usage: wgpu::TextureUsages,
) -> wgpu::Texture {
    texture_of(device, label, size, usage, wgpu::TextureFormat::Rgba8Unorm)
}

fn texture_of(
    device: &wgpu::Device,
    label: &str,
    (width, height): (u32, u32),
    usage: wgpu::TextureUsages,
    format: wgpu::TextureFormat,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    })
}

const ALL: wgpu::TextureUsages = wgpu::TextureUsages::RENDER_ATTACHMENT
    .union(wgpu::TextureUsages::TEXTURE_BINDING)
    .union(wgpu::TextureUsages::COPY_SRC)
    .union(wgpu::TextureUsages::COPY_DST);

/// The format of the frames shown: the window's picture's, which they are drawn straight into.
const SHOWN: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

fn size_of(t: &wgpu::Texture) -> (u32, u32) {
    (t.width(), t.height())
}

impl Resident {
    pub(crate) fn new(device: &wgpu::Device) -> Resident {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("resident passes"),
            source: wgpu::ShaderSource::Wgsl(PASSES.into()),
        });
        let tex = |b: u32| wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("resident passes"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                tex(1),
                tex(2),
                tex(3),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("resident passes"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        Resident {
            module,
            layout,
            pipeline_layout,
            pipelines: std::collections::HashMap::new(),
            scratch: None,
            margin_fill: None,
            passes: Vec::new(),
            lut: texture(device, "gamma", (256, 1), ALL),
            lut_of: None,
            present: None,
            front: None,
            front_is_target: false,
            unrounded: None,
            front_unrounded: None,
            free: None,
            margins_due: None,
            images: std::collections::HashMap::new(),
            frame: 0,
            last: None,
        }
    }

    fn pipeline(&mut self, device: &wgpu::Device, pass: Pass) -> wgpu::RenderPipeline {
        let (module, layout) = (&self.module, &self.pipeline_layout);
        self.pipelines
            .entry(pass)
            .or_insert_with(|| {
                device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(pass.entry()),
                    layout: Some(layout),
                    vertex: wgpu::VertexState {
                        module,
                        entry_point: Some(if pass == Pass::Overlay {
                            "vs_quad"
                        } else {
                            "vs"
                        }),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: wgpu::PrimitiveState {
                        topology: if pass == Pass::Overlay {
                            wgpu::PrimitiveTopology::TriangleStrip
                        } else {
                            wgpu::PrimitiveTopology::TriangleList
                        },
                        ..Default::default()
                    },
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    fragment: Some(wgpu::FragmentState {
                        module,
                        entry_point: Some(pass.entry()),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format: match pass {
                                Pass::Present | Pass::Overlay => SHOWN,
                                _ => wgpu::TextureFormat::Rgba8Unorm,
                            },
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
            })
            .clone()
    }
}

impl Renderer {
    fn resident(&mut self) -> &mut Resident {
        if self.resident.is_none() {
            self.resident = Some(Resident::new(&self.device));
        }
        self.resident.as_mut().expect("resident")
    }

    /// Run `pass` from `src` into `dst` (at `dst`'s size).
    #[allow(clippy::too_many_arguments)]
    fn run_pass(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        pass: Pass,
        u: [u32; 16],
        src: &wgpu::Texture,
        dst: &wgpu::Texture,
        load: bool,
        quad: Option<&wgpu::Texture>,
    ) {
        let draw = self.pass_draw(pass, u, src, quad);
        self.run_draws(enc, dst, load, &[draw]);
    }

    /// The pipeline and bindings that draw `pass` from `src` (and an overlay's picture, `quad`).
    fn pass_draw(
        &mut self,
        pass: Pass,
        u: [u32; 16],
        src: &wgpu::Texture,
        quad: Option<&wgpu::Texture>,
    ) -> PassDraw {
        use wgpu::util::DeviceExt;
        let device = self.device.clone();
        let r = self.resident();
        let frame = r.frame;
        if let Some(k) = r
            .passes
            .iter_mut()
            .find(|k| k.pass == pass && k.uniforms == u && k.src == *src && k.quad.as_ref() == quad)
        {
            k.used = frame;
            return k.draw.clone();
        }
        let pipeline = r.pipeline(&device, pass);
        let ubuf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("pass"),
            contents: bytemuck::cast_slice(&u),
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let view = |t: &wgpu::Texture| t.create_view(&wgpu::TextureViewDescriptor::default());
        let (sv, lv) = (view(src), view(&r.lut));
        let iv = view(quad.unwrap_or(&r.lut));
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass"),
            layout: &r.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: ubuf.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&sv),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(&lv),
                },
                wgpu::BindGroupEntry {
                    binding: 3,
                    resource: wgpu::BindingResource::TextureView(&iv),
                },
            ],
        });
        let draw = PassDraw {
            pipeline,
            bind,
            vertices: if quad.is_some() { 4 } else { 3 },
        };
        // Those not used for some frames go, and the textures they hold with them.
        r.passes.retain(|k| frame - k.used < 4);
        r.passes.push(KeptPass {
            pass,
            uniforms: u,
            src: src.clone(),
            quad: quad.cloned(),
            draw: draw.clone(),
            used: frame,
        });
        draw
    }

    /// One render pass into `dst` (its pixels kept, `load`, or cleared) drawing `draws` in
    /// order: on a GPU that draws in tiles each pass loads and stores the whole picture.
    fn run_draws(
        &mut self,
        enc: &mut wgpu::CommandEncoder,
        dst: &wgpu::Texture,
        load: bool,
        draws: &[PassDraw],
    ) {
        let dv = dst.create_view(&wgpu::TextureViewDescriptor::default());
        let mut rp = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("passes"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &dv,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: if load {
                        wgpu::LoadOp::Load
                    } else {
                        wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                    },
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: self.timing.as_mut().and_then(|t| t.pass("the picture")),
            occlusion_query_set: None,
            multiview_mask: None,
        });
        for d in draws {
            rp.set_pipeline(&d.pipeline);
            rp.set_bind_group(0, &d.bind, &[]);
            rp.draw(0..d.vertices, 0..1);
        }
    }

    /// A pass over the target in place (into the scratch, which then becomes the target).
    fn target_pass(&mut self, enc: &mut wgpu::CommandEncoder, pass: Pass, u: [u32; 16]) {
        let Some(color) = self.target.as_ref().map(|t| t.color.clone()) else {
            return;
        };
        let size = size_of(&color);
        let scratch = match self.resident().scratch.take() {
            Some(s) if size_of(&s) == size => s,
            _ => texture(&self.device, "scratch", size, ALL),
        };
        self.run_pass(enc, pass, u, &color, &scratch, false, None);
        if let Some(t) = self.target.as_mut() {
            t.color = scratch;
        }
        self.resident().scratch = Some(color);
    }

    /// The submit that holds a frame shown: the next frame's `present` waits for it.
    pub(crate) fn shown_submitted(&mut self, index: wgpu::SubmissionIndex) {
        self.resident().last = Some(index);
    }

    /// Whether the target is `size` (it holds a picture to draw on).
    pub fn target_is(&self, size: (u32, u32)) -> bool {
        self.target
            .as_ref()
            .is_some_and(|t| (t.width, t.height) == size)
    }

    /// Draw `commands` on the target (uploading `background` first if given) and make it what
    /// guest memory would hold: rounded to the surface's format, or (drawn larger) its edge
    /// strips filled. Nothing is read back. `ends`: the frame is shown after them.
    pub fn draw_resident(
        &mut self,
        size: (u32, u32),
        view: (u32, u32),
        guest: &Guest,
        background: Option<&[u8]>,
        (commands, ends): (&[crate::gpu::Command], bool),
    ) {
        let how = (false, ends);
        let _ = self.render_inner(size.0, size.1, view, background, commands, how);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        if size == (guest.width, guest.height) {
            if guest.rgb565() {
                // (Shown, its colours are rounded in the same way again, which changes nothing.)
                self.resident().unrounded = Some(*guest);
            } else if guest.bits.iter().any(|&b| b != 8 && b != 0) {
                self.target_pass(&mut enc, Pass::Quantize, uniforms(size, guest, 0, (0, 0)));
            }
        } else {
            let samples = self.target.as_ref().map_or(1, |t| t.samples);
            let st = (
                strip(size.0, view.0, samples),
                strip(size.1, view.1, samples),
            );
            if st != (0, 0) {
                self.fill_edges(&mut enc, st);
            }
        }
        self.defer(enc);
    }

    /// The edge strips (`strip` columns and rows before the first screen pixel's centre) as
    /// the column and row after them, as the `edges` pass makes them, by copies: the pass went
    /// over the whole target for a pixel or two at its edges.
    fn fill_edges(&mut self, enc: &mut wgpu::CommandEncoder, (sx, sy): (u32, u32)) {
        let Some(color) = self.target.as_ref().map(|t| t.color.clone()) else {
            return;
        };
        let (w, h) = size_of(&color);
        let scratch = match self.resident().scratch.take() {
            Some(s) if size_of(&s) == (w, h) => s,
            _ => texture(&self.device, "scratch", (w, h), ALL),
        };
        fn at(t: &wgpu::Texture, x: u32, y: u32) -> wgpu::TexelCopyTextureInfo<'_> {
            wgpu::TexelCopyTextureInfo {
                texture: t,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            }
        }
        let extent = |width: u32, height: u32| wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        // The columns first, then the rows (with the columns' corner as it now is).
        if sx > 0 && sx < w {
            enc.copy_texture_to_texture(at(&color, sx, 0), at(&scratch, 0, 0), extent(1, h));
            for x in 0..sx {
                enc.copy_texture_to_texture(at(&scratch, 0, 0), at(&color, x, 0), extent(1, h));
            }
        }
        if sy > 0 && sy < h {
            enc.copy_texture_to_texture(at(&color, 0, sy), at(&scratch, 0, 0), extent(w, 1));
            for y in 0..sy {
                enc.copy_texture_to_texture(at(&scratch, 0, 0), at(&color, 0, y), extent(w, 1));
            }
        }
        self.resident().scratch = Some(scratch);
    }

    /// Before the target is drawn on or changed: the front's picture no longer the target's own
    /// texture (the target goes on in another one), and the margins black if they are due.
    /// What the target holds comes along if it is `kept`; a frame that draws over all of it
    /// first (`covers`) needs neither.
    pub(crate) fn settle(&mut self, kept: bool) {
        if kept {
            self.round();
        }
        let Some(color) = self.target.as_ref().map(|t| t.color.clone()) else {
            return;
        };
        let r = self.resident();
        let margins = r.margins_due.take();
        if std::mem::take(&mut r.front_is_target) {
            let size = size_of(&color);
            let next = match r.free.take() {
                Some(t) if size_of(&t) == size => t,
                _ => texture(&self.device, "target", size, ALL),
            };
            if kept {
                let mut enc = self
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                copy(&mut enc, &color, &next, size);
                self.defer(enc);
            }
            let r = self.resident();
            r.front = Some(color);
            r.front_unrounded = r.unrounded.take();
            if let Some(t) = self.target.as_mut() {
                t.color = next;
            }
        }
        if let Some(guest) = margins.filter(|_| kept) {
            self.black_margins(&guest);
        }
    }

    /// The target's pixels rounded as the surface holds them, if that is still to be done.
    fn round(&mut self) {
        if self.target.is_none() {
            return;
        }
        let Some(guest) = self.resident().unrounded.take() else {
            return;
        };
        let size = (guest.width, guest.height);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.target_pass(&mut enc, Pass::Quantize, uniforms(size, &guest, 0, (0, 0)));
        self.defer(enc);
    }

    /// After a flip: the margins black, as the HLE clears them in guest memory; done before the
    /// target is next used (`settle`).
    pub fn clear_margins(&mut self, guest: &Guest) {
        if guest.margin > 0 {
            self.resident().margins_due = Some(*guest);
        }
    }

    /// The margins black. Copied into their columns alone from rows of their colour: a pass
    /// went over the whole target.
    fn black_margins(&mut self, guest: &Guest) {
        let Some(color) = self.target.as_ref().map(|t| t.color.clone()) else {
            return;
        };
        let (size_w, size_h) = size_of(&color);
        let (m, gw) = (guest.margin, guest.width);
        if m == 0 || gw == 0 || 2 * m >= gw {
            return;
        }
        // The target's columns whose guest pixel is a margin's (as `low` and `in_margin` have
        // it): left of `left`, and from `right` on.
        let left = (m * size_w).div_ceil(gw).min(size_w);
        let right = ((gw - m) * size_w).div_ceil(gw).min(size_w);
        let widest = left.max(size_w - right);
        if widest == 0 {
            return;
        }
        // The guest's zero pixel: zero in its channels, full in those it has no bits for.
        let u = uniforms((size_w, size_h), guest, 0, (0, 0));
        let colour = [u[12] as u8, u[13] as u8, u[14] as u8, u[15] as u8];
        let pitch = (4 * widest).div_ceil(256) * 256;
        let fill = match self.resident().margin_fill.take() {
            Some(f) if f.0 == colour && f.1 >= pitch && f.2 >= size_h => f,
            _ => {
                let bytes: Vec<u8> = (0..pitch * size_h / 4).flat_map(|_| colour).collect();
                use wgpu::util::DeviceExt;
                let buffer = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("margins"),
                        contents: &bytes,
                        usage: wgpu::BufferUsages::COPY_SRC,
                    });
                (colour, pitch, size_h, buffer)
            }
        };
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        for (x, width) in [(0, left), (right, size_w - right)] {
            if width == 0 {
                continue;
            }
            enc.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: &fill.3,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(fill.1),
                        rows_per_image: Some(size_h),
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &color,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y: 0, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width,
                    height: size_h,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.resident().margin_fill = Some(fill);
        self.defer(enc);
    }

    /// Drawn larger, before a new frame's first draws: the target as guest memory holds it
    /// (each pixel's centre, rounded), enlarged again.
    pub fn reduce(&mut self, guest: &Guest) {
        let Some(size) = self.target.as_ref().map(|t| (t.width, t.height)) else {
            return;
        };
        self.settle(true);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.target_pass(&mut enc, Pass::Reduce, uniforms(size, guest, 0, (0, 0)));
        self.defer(enc);
    }

    /// Wait until the GPU has done all that was handed to it (for measuring).
    pub fn wait(&mut self) {
        self.submit();
        let _ = self.device.poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        });
    }

    /// The target read back whole (RGBA8 at its size).
    pub fn read_target(&mut self) -> Option<Vec<u8>> {
        self.margins_done();
        self.round();
        let color = self.target.as_ref()?.color.clone();
        Some(self.read_texture(&color))
    }

    /// Before the target's pixels are read: its margins black if they are due.
    fn margins_done(&mut self) {
        if self.resident().margins_due.is_some() {
            self.settle(true);
        }
    }

    /// What guest memory holds of the target (or of the picture flipped to the front, `front`):
    /// RGBA8 at the guest's size, each pixel the target's at its centre.
    pub fn read_guest(&mut self, guest: &Guest, front: bool) -> Option<Vec<u8>> {
        if !front {
            self.margins_done();
        }
        let (src, due) = match self.resident.as_mut()? {
            r if front && !r.front_is_target => (r.front.clone()?, r.front_unrounded.take()),
            _ => {
                self.round();
                (self.target.as_ref()?.color.clone(), None)
            }
        };
        let size = size_of(&src);
        let src = match due {
            Some(of) => {
                let rounded = texture(&self.device, "front", size, ALL);
                let mut enc = self
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
                let u = uniforms(size, &of, 0, (0, 0));
                self.run_pass(&mut enc, Pass::Quantize, u, &src, &rounded, false, None);
                self.defer(enc);
                self.resident().front = Some(rounded.clone());
                rounded
            }
            None => src,
        };
        if size == (guest.width, guest.height) {
            return Some(self.read_texture(&src));
        }
        let low = texture(&self.device, "guest", (guest.width, guest.height), ALL);
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        self.run_pass(
            &mut enc,
            Pass::Guest,
            uniforms(size, guest, 0, (0, 0)),
            &src,
            &low,
            false,
            None,
        );
        self.defer(enc);
        self.submit();
        Some(self.read_texture(&low))
    }

    /// At a flip: the target kept as the picture of the front surface (read on demand). Not
    /// copied: the next frame is drawn into another texture (`settle`).
    pub fn keep_front(&mut self) {
        if self.target.is_none() {
            return;
        }
        self.margins_done();
        let r = self.resident();
        if let Some(t) = r.front.take() {
            r.free = Some(t);
        }
        r.front_unrounded = None;
        r.front_is_target = true;
    }

    /// The frame shown: the target as the window shows it (through `gamma`, a 16-bit surface
    /// expanded as the HLE does) with the `overlays` over it, on the GPU.
    pub fn present(
        &mut self,
        guest: &Guest,
        gamma: Option<&[u16]>,
        overlays: &[OverlayImage],
        game: (u32, u32),
    ) -> Option<GpuPicture> {
        self.margins_done();
        let color = self.target.as_ref()?.color.clone();
        let size = size_of(&color);
        let device = self.device.clone();
        let queue = self.queue.clone();
        let r = self.resident();
        let waited = std::time::Instant::now();
        if let Some(last) = r.last.take() {
            let _ = device.poll(wgpu::PollType::Wait {
                submission_index: Some(last),
                timeout: None,
            });
        }
        crate::gpu::LAST_PRESENT_WAIT.store(
            waited.elapsed().as_nanos() as u64,
            std::sync::atomic::Ordering::Relaxed,
        );
        r.frame += 1;
        if r.lut_of.as_deref() != gamma {
            if let Some(g) = gamma {
                let mut bytes = vec![0u8; 256 * 4];
                for v in 0..256 {
                    for c in 0..3 {
                        bytes[4 * v + c] = (g[c * 256 + v] >> 8) as u8;
                    }
                }
                write(&queue, &r.lut, (256, 1), &bytes);
            }
            r.lut_of = gamma.map(<[u16]>::to_vec);
        }
        // Into the window's own picture where it has one this large, else into one the window
        // copies from.
        let window = crate::gpu::window_picture().filter(|t| size_of(t) == size);
        let present = match window.or_else(|| r.present.take()) {
            Some(p) if size_of(&p) == size => p,
            _ => texture_of(&device, "present", size, ALL, SHOWN),
        };
        // The overlay pictures, made once each.
        let frame = r.frame;
        for o in overlays {
            r.images
                .entry(o.key)
                .and_modify(|e| e.1 = frame)
                .or_insert_with(|| {
                    let t = texture(&device, "overlay", (o.width.max(1), o.height.max(1)), ALL);
                    write(&queue, &t, (o.width.max(1), o.height.max(1)), &o.premul);
                    (t, frame)
                });
        }
        r.images.retain(|_, e| frame - e.1 < 120);
        let flags = if gamma.is_some() { 4 } else { 0 } | if guest.rgb565() { 8 } else { 0 };
        let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        let u = uniforms(size, guest, flags, (0, 0));
        // The picture and the overlays over it in one pass (each reads the target, not what
        // is drawn before it, as passes of their own did).
        let mut draws = vec![self.pass_draw(Pass::Present, u, &color, None)];
        for o in overlays {
            let img = self.resident.as_ref()?.images.get(&o.key)?.0.clone();
            let q = overlay_uniforms(size, o, u[7]);
            draws.push(self.pass_draw(Pass::Overlay, q, &color, Some(&img)));
        }
        self.run_draws(&mut enc, &present, false, &draws);
        if let Some(t) = &mut self.timing {
            t.end(&mut enc);
        }
        self.defer(enc);
        self.pending_present = true;
        let r = self.resident();
        r.present = Some(present.clone());
        Some(GpuPicture {
            texture: present,
            width: size.0,
            height: size.1,
            game,
        })
    }

    /// A texture read back (RGBA8, rows unpadded).
    pub(crate) fn read_texture(&mut self, t: &wgpu::Texture) -> Vec<u8> {
        self.submit();
        read(&self.device, &self.queue, t)
    }
}

/// Copy `src` into `dst` (both `size`).
fn copy(
    enc: &mut wgpu::CommandEncoder,
    src: &wgpu::Texture,
    dst: &wgpu::Texture,
    size: (u32, u32),
) {
    enc.copy_texture_to_texture(
        src.as_image_copy(),
        dst.as_image_copy(),
        wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
    );
}

fn write(queue: &wgpu::Queue, t: &wgpu::Texture, size: (u32, u32), rgba: &[u8]) {
    queue.write_texture(
        t.as_image_copy(),
        rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * size.0),
            rows_per_image: Some(size.1),
        },
        wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
    );
}

/// A texture's bytes side by side, each a pixel of its own: four times as wide, one channel.
const BYTES: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;

@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let q = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(q * 2.0 - 1.0, 0.0, 1.0);
}

fn byte(f: vec4<f32>, encode: bool) -> vec4<f32> {
    let x = u32(f.x);
    let c = textureLoad(src, vec2<i32>(i32(x >> 2u), i32(f.y)), 0);
    let k = x & 3u;
    var v = c.a;
    if (k == 0u) { v = c.r; }
    if (k == 1u) { v = c.g; }
    if (k == 2u) { v = c.b; }
    if (encode && k < 3u) {
        // Read from an sRGB texture: back to what it holds.
        if (v <= 0.0031308) { v = v * 12.92; } else { v = 1.055 * pow(v, 1.0 / 2.4) - 0.055; }
    }
    return vec4<f32>(v, 0.0, 0.0, 1.0);
}

@fragment
fn plain(@builtin(position) f: vec4<f32>) -> @location(0) vec4<f32> { return byte(f, false); }

@fragment
fn srgb(@builtin(position) f: vec4<f32>) -> @location(0) vec4<f32> { return byte(f, true); }
"#;

/// Whether textures are read through [`as_bytes`]: on the Switch. Of a row of four bytes a pixel
/// only as many bytes arrive there as it has pixels (seen: the left quarter of the
/// picture only); with a byte a pixel the two are the same.
const READ_AS_BYTES: bool = cfg!(target_os = "horizon");

/// `t` (four bytes a pixel) as a texture of its single bytes, drawn by `enc`.
fn as_bytes(
    device: &wgpu::Device,
    enc: &mut wgpu::CommandEncoder,
    t: &wgpu::Texture,
) -> wgpu::Texture {
    let (width, height) = size_of(t);
    let format = wgpu::TextureFormat::R8Unorm;
    let usage = wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC;
    let out = texture_of(device, "bytes", (4 * width, height), usage, format);
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("bytes"),
        source: wgpu::ShaderSource::Wgsl(BYTES.into()),
    });
    let entry = if t.format().is_srgb() {
        "srgb"
    } else {
        "plain"
    };
    let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("bytes"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(format.into())],
        }),
        multiview_mask: None,
        cache: None,
    });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("bytes"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::TextureView(&t.create_view(&Default::default())),
        }],
    });
    let view = out.create_view(&Default::default());
    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("bytes"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view: &view,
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
    pass.set_pipeline(&pipeline);
    pass.set_bind_group(0, &bind, &[]);
    pass.draw(0..3, 0..1);
    drop(pass);
    out
}

/// A texture's pixels read back: RGBA8, rows without padding.
pub fn read(device: &wgpu::Device, queue: &wgpu::Queue, t: &wgpu::Texture) -> Vec<u8> {
    read_by(device, queue, t, READ_AS_BYTES)
}

fn read_by(device: &wgpu::Device, queue: &wgpu::Queue, t: &wgpu::Texture, bytes: bool) -> Vec<u8> {
    let (width, height) = size_of(t);
    let row = (4 * width).div_ceil(256) * 256;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("read"),
        size: u64::from(row * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    let single = bytes.then(|| as_bytes(device, &mut enc, t));
    enc.copy_texture_to_buffer(
        single.as_ref().unwrap_or(t).as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width: if bytes { 4 * width } else { width },
            height,
            depth_or_array_layers: 1,
        },
    );
    crate::gpu::gate::submit(|| queue.submit([enc.finish()]));
    let slice = buffer.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    let _ = device.poll(wgpu::PollType::Wait {
        submission_index: None,
        timeout: None,
    });
    let Ok(data) = slice.get_mapped_range() else {
        return vec![0; (4 * width * height) as usize];
    };
    let mut out = Vec::with_capacity((4 * width * height) as usize);
    for y in 0..height as usize {
        out.extend_from_slice(&data[y * row as usize..y * row as usize + 4 * width as usize]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The passes' shader compiles (where a GPU is at hand).
    /// A picture read byte by byte (the Switch's way) is the one read at once.
    #[test]
    fn read_as_bytes_is_the_same() {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
            return;
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&Default::default())).expect("device");
        let (w, h) = (70u32, 5u32);
        let rgba: Vec<u8> = (0..4 * w * h).map(|i| (i * 37 % 256) as u8).collect();
        for format in [
            wgpu::TextureFormat::Rgba8Unorm,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        ] {
            let t = texture_of(&device, "picture", (w, h), ALL, format);
            write(&queue, &t, (w, h), &rgba);
            assert_eq!(read_by(&device, &queue, &t, false), rgba);
            assert_eq!(read_by(&device, &queue, &t, true), rgba, "{format:?}");
        }
    }

    #[test]
    fn passes_compile() {
        let Some(r) = Renderer::new(false) else {
            return;
        };
        let scope = r.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let mut res = Resident::new(&r.device);
        for p in [
            Pass::Quantize,
            Pass::Reduce,
            Pass::Guest,
            Pass::Present,
            Pass::Overlay,
        ] {
            res.pipeline(&r.device, p);
        }
        let error = pollster::block_on(scope.pop());
        assert!(error.is_none(), "{error:?}");
    }
}

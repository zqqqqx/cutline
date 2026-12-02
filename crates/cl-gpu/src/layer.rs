//! Blend modes of layers in the preview: the player's meshes (egui's vertex format, positions already
//! in clip space) drawn with a fixed GPU blend state per mode. The shader fades the premultiplied layer
//! colour towards the mode's neutral colour, the blend state mixes it with the colour below – exactly
//! [`Blend::mix`], which the export reproduces with FFmpeg `blend` (both tested against it).
//! Modes that read the colour below cannot be a blend state: [`render_stack`] draws such a frame
//! offscreen. Like egui, in gamma-encoded RGB (sRGB textures, non-sRGB target).

use cl_core::Blend;

/// Vertex: position (clip space), uv, colour (premultiplied sRGBA bytes as `u32`) – 20 bytes like egui's.
pub const LAYER_WGSL: &str = "struct V { @builtin(position) pos: vec4f, @location(0) uv: vec2f, @location(1) color: vec4f };
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
fn unpack(c: u32) -> vec4f {
  return vec4f(f32(c & 255u), f32((c >> 8u) & 255u), f32((c >> 16u) & 255u), f32((c >> 24u) & 255u)) / 255.0;
}
fn gamma(rgb: vec3f) -> vec3f {
  return select(1.055 * pow(rgb, vec3f(1.0 / 2.4)) - 0.055, rgb * 12.92, rgb < vec3f(0.0031308));
}
@vertex fn vs(@location(0) pos: vec2f, @location(1) uv: vec2f, @location(2) color: u32) -> V {
  var o: V;
  o.pos = vec4f(pos, 0.0, 1.0);
  o.uv = uv;
  o.color = unpack(color);
  return o;
}
fn layer(v: V) -> vec4f {
  let t = textureSample(tex, samp, v.uv);
  return v.color * vec4f(gamma(t.rgb), t.a);
}
@fragment fn fs_black(v: V) -> @location(0) vec4f { return layer(v); }
@fragment fn fs_white(v: V) -> @location(0) vec4f { let c = layer(v); return vec4f(c.rgb + (1.0 - c.a), c.a); }
";

/// Colour blend state of mode `m` (output of the shader `src`, colour below `dst`).
pub fn blend_component(m: Blend) -> wgpu::BlendComponent {
    use wgpu::{BlendFactor as F, BlendOperation as O};
    let (src_factor, dst_factor, operation) = match m {
        Blend::Normal => (F::One, F::OneMinusSrcAlpha, O::Add),
        Blend::Multiply => (F::Dst, F::Zero, O::Add),
        Blend::Screen => (F::One, F::OneMinusSrc, O::Add),
        Blend::Add => (F::One, F::One, O::Add),
        Blend::Darken => (F::One, F::One, O::Min),
        Blend::Lighten => (F::One, F::One, O::Max),
        // these read the colour below: drawn by `render_stack`, plain over here
        Blend::Overlay | Blend::SoftLight | Blend::Difference => (F::One, F::OneMinusSrcAlpha, O::Add),
    };
    wgpu::BlendComponent { src_factor, dst_factor, operation }
}

/// Texture + sampler, entry for entry like egui's texture bind group layout (wgpu shares equal
/// layouts, so egui's bind groups fit).
pub fn texture_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("cl-gpu layer"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    multisampled: false,
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                count: None,
            },
        ],
    })
}

/// Pipeline drawing a layer mesh with mode `m` into a `format` target; the alpha below stays.
/// Only for modes without [`Blend::reads_backdrop`] (those go through [`render_stack`]).
pub fn layer_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat, m: Blend) -> wgpu::RenderPipeline {
    let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
    mesh_pipeline(device, format, if m.neutral() > 0.5 { "fs_white" } else { "fs_black" }, blend_component(m), keep)
}

fn mesh_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat, entry: &str, color: wgpu::BlendComponent, alpha: wgpu::BlendComponent) -> wgpu::RenderPipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("cl-gpu layer"),
        source: wgpu::ShaderSource::Wgsl(LAYER_WGSL.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("cl-gpu layer"),
        bind_group_layouts: &[&texture_layout(device)],
        push_constant_ranges: &[],
    });
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("cl-gpu layer"),
        layout: Some(&layout),
        vertex: wgpu::VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: 20,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Uint32],
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: &module,
            entry_point: Some(entry),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState { color, alpha }),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: Default::default(),
        depth_stencil: None,
        multisample: Default::default(),
        multiview: None,
        cache: None,
    })
}

/// Modes that read the colour below ([`Blend::reads_backdrop`]): `below` = the stack so far, `layer` =
/// the blended layer drawn on its own (premultiplied); one full-screen triangle mixes them per pixel
/// as [`Blend::mix`] (the layer faded to the mode's neutral colour by its alpha). `fs_present` copies
/// `below` unchanged.
pub const STACK_WGSL: &str = "@group(0) @binding(0) var below: texture_2d<f32>;
@group(0) @binding(1) var layer: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
  return vec4f(vec2f(f32((i << 1u) & 2u), f32(i & 2u)) * 2.0 - 1.0, 0.0, 1.0);
}
fn d_at(pos: vec4f) -> vec3f { return textureLoad(below, vec2i(pos.xy), 0).rgb; }
fn t_at(pos: vec4f, neutral: f32) -> vec3f {
  let l = textureLoad(layer, vec2i(pos.xy), 0);
  return l.rgb + neutral * (1.0 - l.a);
}
@fragment fn fs_overlay(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let d = d_at(pos);
  let t = t_at(pos, 0.5);
  return vec4f(select(1.0 - 2.0 * (1.0 - d) * (1.0 - t), 2.0 * d * t, d <= vec3f(0.5)), 1.0);
}
@fragment fn fs_softlight(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  let d = d_at(pos);
  let t = t_at(pos, 0.5);
  let dd = select(sqrt(d), ((16.0 * d - 12.0) * d + 4.0) * d, d <= vec3f(0.25));
  return vec4f(select(d + (2.0 * t - 1.0) * (dd - d), d - (1.0 - 2.0 * t) * d * (1.0 - d), t <= vec3f(0.5)), 1.0);
}
@fragment fn fs_difference(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  return vec4f(abs(d_at(pos) - t_at(pos, 0.0)), 1.0);
}
@fragment fn fs_present(@builtin(position) pos: vec4f) -> @location(0) vec4f {
  return vec4f(d_at(pos), 1.0);
}
";

/// A tessellated mesh in egui's vertex format (see [`LAYER_WGSL`]), its texture's bind group
/// ([`texture_layout`]) and its clip rectangle in pixels (x, y, w, h).
pub struct LayerMesh {
    pub vertices: wgpu::Buffer,
    pub indices: wgpu::Buffer,
    pub count: u32,
    pub texture: wgpu::BindGroup,
    pub scissor: [u32; 4],
}

/// Pipelines of [`render_stack`] for one target format.
pub struct StackPipes {
    /// per entry of `Blend::ALL`: [`layer_pipeline`] for modes without backdrop, the mixing pass otherwise
    modes: Vec<wgpu::RenderPipeline>,
    /// a layer drawn on its own (premultiplied over, alpha accumulates)
    over: wgpu::RenderPipeline,
    /// the finished stack onto the window, its alpha stays
    pub present: wgpu::RenderPipeline,
    pair: wgpu::BindGroupLayout,
}

impl StackPipes {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let pair = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cl-gpu stack"),
            entries: &[0, 1].map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture { multisampled: false, sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2 },
                count: None,
            }),
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("cl-gpu stack"), source: wgpu::ShaderSource::Wgsl(STACK_WGSL.into()) });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("cl-gpu stack"), bind_group_layouts: &[&pair], push_constant_ranges: &[] });
        let full = |entry: &str, blend: Option<wgpu::BlendState>| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cl-gpu stack"),
                layout: Some(&layout),
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState { format, blend, write_mask: wgpu::ColorWrites::ALL })],
                }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            })
        };
        let modes = Blend::ALL
            .iter()
            .map(|m| match m {
                Blend::Overlay => full("fs_overlay", None),
                Blend::SoftLight => full("fs_softlight", None),
                Blend::Difference => full("fs_difference", None),
                _ => layer_pipeline(device, format, *m),
            })
            .collect();
        let pm = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add };
        let keep = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add };
        let replace = wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::Zero, operation: wgpu::BlendOperation::Add };
        Self {
            modes,
            over: mesh_pipeline(device, format, "fs_black", pm, pm),
            present: full("fs_present", Some(wgpu::BlendState { color: replace, alpha: keep })),
            pair,
        }
    }
}

/// Offscreen textures of [`render_stack`] (window size, the window's format).
pub struct StackTargets {
    pub size: [u32; 2],
    stack: wgpu::Texture,
    below: wgpu::Texture,
    layer: wgpu::Texture,
    /// (below, layer) for the mixing pass
    mix: wgpu::BindGroup,
    /// (stack, stack) for [`StackPipes::present`]
    pub present: wgpu::BindGroup,
}

impl StackTargets {
    pub fn new(device: &wgpu::Device, pipes: &StackPipes, format: wgpu::TextureFormat, size: [u32; 2]) -> Self {
        let make = |usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("cl-gpu stack"),
                size: wgpu::Extent3d { width: size[0].max(1), height: size[1].max(1), depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: usage | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
        };
        let stack = make(wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
        let below = make(wgpu::TextureUsages::COPY_DST);
        let layer = make(wgpu::TextureUsages::RENDER_ATTACHMENT);
        let pair = |a: &wgpu::Texture, b: &wgpu::Texture| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("cl-gpu stack"),
                layout: &pipes.pair,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&a.create_view(&Default::default())) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&b.create_view(&Default::default())) },
                ],
            })
        };
        let (mix, present) = (pair(&below, &layer), pair(&stack, &stack));
        Self { size, stack, below, layer, mix, present }
    }

    /// The finished stack (for tests: read back after [`render_stack`]).
    pub fn texture(&self) -> &wgpu::Texture {
        &self.stack
    }
}

/// Draw the layer groups bottom to top onto opaque black in `t`'s stack texture. A mode without
/// backdrop draws its meshes straight onto it with its blend state; a mode that reads the backdrop
/// first draws its meshes on their own (so overlapping shapes of one layer – text and its shadow,
/// effect versions – blend once, as the export blends the finished sprite), copies the stack so far
/// and mixes both per pixel. Only frames with such a layer come here.
pub fn render_stack(enc: &mut wgpu::CommandEncoder, pipes: &StackPipes, t: &StackTargets, groups: &[(Blend, Vec<LayerMesh>)]) {
    let view = |tex: &wgpu::Texture| tex.create_view(&Default::default());
    let (stack, layer) = (view(&t.stack), view(&t.layer));
    let pass = |enc: &'_ mut wgpu::CommandEncoder, target: &wgpu::TextureView, clear: Option<wgpu::Color>| {
        let load = clear.map_or(wgpu::LoadOp::Load, wgpu::LoadOp::Clear);
        enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("cl-gpu stack"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment { view: target, resolve_target: None, ops: wgpu::Operations { load, store: wgpu::StoreOp::Store } })],
            ..Default::default()
        })
        .forget_lifetime()
    };
    let clip = |s: [u32; 4]| {
        let (x, y) = (s[0].min(t.size[0]), s[1].min(t.size[1]));
        [x, y, s[2].min(t.size[0] - x), s[3].min(t.size[1] - y)]
    };
    let draw = |p: &mut wgpu::RenderPass<'static>, pipe: &wgpu::RenderPipeline, meshes: &[LayerMesh]| {
        p.set_pipeline(pipe);
        for m in meshes {
            let [x, y, w, h] = clip(m.scissor);
            if w == 0 || h == 0 {
                continue;
            }
            p.set_scissor_rect(x, y, w, h);
            p.set_bind_group(0, &m.texture, &[]);
            p.set_vertex_buffer(0, m.vertices.slice(..));
            p.set_index_buffer(m.indices.slice(..), wgpu::IndexFormat::Uint32);
            p.draw_indexed(0..m.count, 0, 0..1);
        }
    };
    drop(pass(enc, &stack, Some(wgpu::Color::BLACK)));
    for (m, meshes) in groups {
        let pipe = &pipes.modes[Blend::ALL.iter().position(|x| x == m).unwrap_or(0)];
        if !m.reads_backdrop() {
            draw(&mut pass(enc, &stack, None), pipe, meshes);
            continue;
        }
        // the area the layer may touch: the union of its clip rectangles
        let Some([x0, y0, x1, y1]) = meshes.iter().map(|m| clip(m.scissor)).filter(|s| s[2] > 0 && s[3] > 0).map(|s| [s[0], s[1], s[0] + s[2], s[1] + s[3]]).reduce(|a, b| [a[0].min(b[0]), a[1].min(b[1]), a[2].max(b[2]), a[3].max(b[3])]) else {
            continue;
        };
        draw(&mut pass(enc, &layer, Some(wgpu::Color::TRANSPARENT)), &pipes.over, meshes);
        let origin = wgpu::Origin3d { x: x0, y: y0, z: 0 };
        enc.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo { texture: &t.stack, mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyTextureInfo { texture: &t.below, mip_level: 0, origin, aspect: wgpu::TextureAspect::All },
            wgpu::Extent3d { width: x1 - x0, height: y1 - y0, depth_or_array_layers: 1 },
        );
        let mut p = pass(enc, &stack, None);
        p.set_scissor_rect(x0, y0, x1 - x0, y1 - y0);
        p.set_pipeline(pipe);
        p.set_bind_group(0, &t.mix, &[]);
        p.draw(0..3, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_shader_is_valid_without_gpu() {
        for src in [LAYER_WGSL, STACK_WGSL] {
            let module = naga::front::wgsl::parse_str(src).unwrap_or_else(|e| panic!("{}", e.emit_to_string(src)));
            naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).unwrap();
        }
    }

    /// The backdrop-reading modes through `render_stack` on the GPU: a full-screen backdrop of colour
    /// `d`, then one blended layer (colour `s`, alpha `a`, as egui uploads it) – and two stacked, the
    /// second reading the first's result, the second made of two overlapping halves that must blend
    /// once – compared with `Blend::mix` within ±2.
    #[test]
    fn gpu_backdrop_modes_compute_the_export_formula() {
        let Some(g) = crate::gpu() else {
            eprintln!("no GPU, skipped");
            return;
        };
        let (dev, format) = (&g.device, wgpu::TextureFormat::Rgba8Unorm);
        let (w, h) = (64u32, 4u32);
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let pipes = StackPipes::new(dev, format);
        let targets = StackTargets::new(dev, &pipes, format, [w, h]);
        let sampler = dev.create_sampler(&Default::default());
        // a quad from clip-space x0 to x1 (full height) with texture colour `c` at alpha `a`
        let quad = |c: [u8; 3], a: u8, x0: f32, x1: f32| {
            let tex = dev.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let pm = |v: u8| ((v as u32 * a as u32 + 127) / 255) as u8;
            let data: Vec<u8> = [pm(c[0]), pm(c[1]), pm(c[2]), a].iter().copied().cycle().take((w * h * 4) as usize).collect();
            g.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &data,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
                size,
            );
            let texture = dev.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &texture_layout(dev),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tex.create_view(&Default::default())) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
                ],
            });
            let mut verts = Vec::new();
            for (x, y) in [(x0, -1.0f32), (x1, -1.0), (x1, 1.0), (x0, -1.0), (x1, 1.0), (x0, 1.0)] {
                for v in [x, y, 0.5, 0.5] {
                    verts.extend(v.to_le_bytes());
                }
                verts.extend(u32::MAX.to_le_bytes());
            }
            let idx: Vec<u8> = (0u32..6).flat_map(|i| i.to_le_bytes()).collect();
            let buf = |bytes: &[u8], usage| {
                let b = dev.create_buffer(&wgpu::BufferDescriptor { label: None, size: bytes.len() as u64, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
                g.queue.write_buffer(&b, 0, bytes);
                b
            };
            LayerMesh { vertices: buf(&verts, wgpu::BufferUsages::VERTEX), indices: buf(&idx, wgpu::BufferUsages::INDEX), count: 6, texture, scissor: [0, 0, w, h] }
        };
        let read = |groups: &[(Blend, Vec<LayerMesh>)]| {
            let buf = dev.create_buffer(&wgpu::BufferDescriptor { label: None, size: (w * h * 4) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
            let mut enc = dev.create_command_encoder(&Default::default());
            render_stack(&mut enc, &pipes, &targets, groups);
            enc.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { texture: targets.texture(), mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None } },
                size,
            );
            g.queue.submit([enc.finish()]);
            buf.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            dev.poll(wgpu::Maintain::Wait);
            let px = buf.slice(..).get_mapped_range()[(w * 2 + w / 2) as usize * 4..][..4].to_vec();
            px
        };
        let f = |v: u8| v as f32 / 255.0;
        let cases: [([u8; 3], [u8; 3], u8); 4] = [([200, 100, 50], [60, 150, 200], 255), ([200, 100, 50], [60, 150, 200], 128), ([30, 220, 128], [250, 10, 90], 77), ([40, 64, 250], [230, 128, 20], 255)];
        let mut bad = Vec::new();
        for m in Blend::ALL.into_iter().filter(|m| m.reads_backdrop()) {
            for (d, s, a) in cases {
                let out = read(&[(Blend::Normal, vec![quad(d, 255, -1.0, 1.0)]), (m, vec![quad(s, a, -1.0, 1.0)])]);
                for k in 0..3 {
                    let want = m.mix(f(d[k]), f(s[k]), f(a)) * 255.0;
                    if (out[k] as f32 - want).abs() > 2.0 {
                        bad.push(format!("{m:?} d {d:?} s {s:?} a {a}: channel {k} GPU {} want {want:.1}", out[k]));
                    }
                }
                assert_eq!(out[3], 255);
            }
        }
        // stacked: Overlay, then Difference (two overlapping halves at 50 %: once, not twice) over it,
        // between them a fixed-state Screen layer
        let (d, s1, s2, s3) = ([90u8, 160, 220], [200u8, 40, 128], [30u8, 30, 30], [120u8, 200, 60]);
        let out = read(&[
            (Blend::Normal, vec![quad(d, 255, -1.0, 1.0)]),
            (Blend::Overlay, vec![quad(s1, 255, -1.0, 1.0)]),
            (Blend::Screen, vec![quad(s2, 255, -1.0, 1.0)]),
            (Blend::Difference, vec![quad(s3, 128, -1.0, 0.5), quad(s3, 128, -0.5, 1.0)]),
        ]);
        for k in 0..3 {
            let b = Blend::Overlay.mix(f(d[k]), f(s1[k]), 1.0);
            let b = Blend::Screen.mix(b, f(s2[k]), 1.0);
            // the two halves overlap at the centre: premultiplied over gives alpha 0.75
            let a = 1.0 - (1.0 - f(128)) * (1.0 - f(128));
            let want = Blend::Difference.mix(b, f(s3[k]), a) * 255.0;
            if (out[k] as f32 - want).abs() > 2.0 {
                bad.push(format!("stacked: channel {k} GPU {} want {want:.1}", out[k]));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// Measurement, no check (`--ignored --nocapture`): GPU time of a stack frame in a 1920×1080 window
    /// with a 1100×620 player canvas – the video, then 0, 1 or 3 backdrop-reading layers of a quarter
    /// of the canvas.
    #[test]
    #[ignore]
    fn stack_frame_time() {
        let Some(g) = crate::gpu() else {
            return;
        };
        let (dev, format, size) = (&g.device, wgpu::TextureFormat::Bgra8Unorm, [1920u32, 1080]);
        let pipes = StackPipes::new(dev, format);
        let targets = StackTargets::new(dev, &pipes, format, size);
        let tex = dev.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size: wgpu::Extent3d { width: 1920, height: 1080, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let sampler = dev.create_sampler(&Default::default());
        let bind = dev.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &texture_layout(dev),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tex.create_view(&Default::default())) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });
        let canvas = [410u32, 230, 1100, 620];
        let quad = |x0: f32, y0: f32, x1: f32, y1: f32| {
            let mut v = Vec::new();
            for (x, y) in [(x0, y0), (x1, y0), (x1, y1), (x0, y0), (x1, y1), (x0, y1)] {
                for f in [x, y, 0.5, 0.5] {
                    v.extend(f.to_le_bytes());
                }
                v.extend(0x80ffffffu32.to_le_bytes());
            }
            let idx: Vec<u8> = (0u32..6).flat_map(|i| i.to_le_bytes()).collect();
            let buf = |b: &[u8], usage| {
                let out = dev.create_buffer(&wgpu::BufferDescriptor { label: None, size: b.len() as u64, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
                g.queue.write_buffer(&out, 0, b);
                out
            };
            LayerMesh { vertices: buf(&v, wgpu::BufferUsages::VERTEX), indices: buf(&idx, wgpu::BufferUsages::INDEX), count: 6, texture: bind.clone(), scissor: canvas }
        };
        for n in [0, 1, 3] {
            let mut groups = vec![(Blend::Normal, vec![quad(-0.57, -0.57, 0.57, 0.57)])];
            for k in 0..n {
                let o = k as f32 * 0.1;
                groups.push(([Blend::Overlay, Blend::SoftLight, Blend::Difference][k], vec![quad(-0.3 + o, -0.3 + o, 0.0 + o, 0.0 + o)]));
            }
            let frame = || {
                let mut enc = dev.create_command_encoder(&Default::default());
                render_stack(&mut enc, &pipes, &targets, &groups);
                g.queue.submit([enc.finish()]);
                dev.poll(wgpu::Maintain::Wait);
            };
            frame();
            let t = std::time::Instant::now();
            for _ in 0..100 {
                frame();
            }
            eprintln!("{} {n} backdrop layer(s): {:.3} ms per frame", g.adapter, t.elapsed().as_secs_f64() * 10.0);
        }
    }

    /// Renders a full-screen layer of colour `s` with alpha `a` over the colour `d` on the GPU
    /// (texture as egui uploads it: premultiplied sRGB bytes) and compares with `Blend::mix`.
    #[test]
    fn gpu_blend_states_compute_the_export_formula() {
        let Some(g) = crate::gpu() else {
            eprintln!("no GPU, skipped");
            return;
        };
        let dev = &g.device;
        let (w, h) = (64u32, 4u32);
        let size = wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 };
        let make = |format, usage| {
            dev.create_texture(&wgpu::TextureDescriptor {
                label: None,
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let sampler = dev.create_sampler(&Default::default());
        let cases: [([u8; 3], [u8; 3], u8); 3] = [([200, 100, 50], [60, 150, 200], 255), ([200, 100, 50], [60, 150, 200], 128), ([30, 220, 128], [250, 10, 90], 77)];
        let mut bad = Vec::new();
        for m in Blend::ALL.into_iter().filter(|m| !m.reads_backdrop()) {
            let pipe = layer_pipeline(dev, wgpu::TextureFormat::Rgba8Unorm, m);
            for (d, s, a) in cases {
                let tex = make(wgpu::TextureFormat::Rgba8UnormSrgb, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
                let pm = |v: u8| ((v as u32 * a as u32 + 127) / 255) as u8;
                let px = [pm(s[0]), pm(s[1]), pm(s[2]), a];
                let data: Vec<u8> = px.iter().copied().cycle().take((w * h * 4) as usize).collect();
                g.queue.write_texture(
                    wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                    &data,
                    wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None },
                    size,
                );
                let bind = dev.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &texture_layout(dev),
                    entries: &[
                        wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tex.create_view(&Default::default())) },
                        wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
                    ],
                });
                // full-screen quad, white vertex colour
                let mut verts = Vec::new();
                for (x, y) in [(-1.0f32, -1.0f32), (1.0, -1.0), (1.0, 1.0), (-1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
                    for v in [x, y, (x + 1.0) / 2.0, (1.0 - y) / 2.0] {
                        verts.extend(v.to_le_bytes());
                    }
                    verts.extend(u32::MAX.to_le_bytes());
                }
                let vb = dev.create_buffer(&wgpu::BufferDescriptor { label: None, size: verts.len() as u64, usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
                g.queue.write_buffer(&vb, 0, &verts);
                let target = make(wgpu::TextureFormat::Rgba8Unorm, wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC);
                let view = target.create_view(&Default::default());
                let read = dev.create_buffer(&wgpu::BufferDescriptor { label: None, size: (w * h * 4) as u64, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
                let mut enc = dev.create_command_encoder(&Default::default());
                {
                    let c = |v: u8| v as f64 / 255.0;
                    let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: None,
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &view,
                            resolve_target: None,
                            ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color { r: c(d[0]), g: c(d[1]), b: c(d[2]), a: 1.0 }), store: wgpu::StoreOp::Store },
                        })],
                        ..Default::default()
                    });
                    pass.set_pipeline(&pipe);
                    pass.set_bind_group(0, &bind, &[]);
                    pass.set_vertex_buffer(0, vb.slice(..));
                    pass.draw(0..6, 0..1);
                }
                enc.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo { texture: &target, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                    wgpu::TexelCopyBufferInfo { buffer: &read, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: None } },
                    size,
                );
                g.queue.submit([enc.finish()]);
                read.slice(..).map_async(wgpu::MapMode::Read, |_| {});
                dev.poll(wgpu::Maintain::Wait);
                let out = read.slice(..).get_mapped_range()[(w * 2 + w / 2) as usize * 4..][..4].to_vec();
                let af = a as f32 / 255.0;
                for k in 0..3 {
                    let want = m.mix(d[k] as f32 / 255.0, s[k] as f32 / 255.0, af) * 255.0;
                    if (out[k] as f32 - want).abs() > 1.5 {
                        bad.push(format!("{m:?} d {d:?} s {s:?} a {a}: channel {k} GPU {} want {want:.1}", out[k]));
                    }
                }
                assert_eq!(out[3], 255, "{m:?}: the alpha below stays");
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}

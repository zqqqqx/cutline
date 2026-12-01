//! Blend modes of layers in the preview: the player's meshes (egui's vertex format, positions already
//! in clip space) drawn with a fixed GPU blend state per mode. The shader fades the premultiplied layer
//! colour towards the mode's neutral colour, the blend state mixes it with the colour below – exactly
//! [`Blend::mix`], which the export reproduces with FFmpeg `blend` (both tested against it).
//! Like egui, in gamma-encoded RGB (sRGB textures, non-sRGB target).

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
pub fn layer_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat, m: Blend) -> wgpu::RenderPipeline {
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
            entry_point: Some(if m.neutral() > 0.5 { "fs_white" } else { "fs_black" }),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(wgpu::BlendState {
                    color: blend_component(m),
                    alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::Zero, dst_factor: wgpu::BlendFactor::One, operation: wgpu::BlendOperation::Add },
                }),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_shader_is_valid_without_gpu() {
        let module = naga::front::wgsl::parse_str(LAYER_WGSL).unwrap_or_else(|e| panic!("{}", e.emit_to_string(LAYER_WGSL)));
        naga::valid::Validator::new(naga::valid::ValidationFlags::all(), naga::valid::Capabilities::empty()).validate(&module).unwrap();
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
        for m in Blend::ALL {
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

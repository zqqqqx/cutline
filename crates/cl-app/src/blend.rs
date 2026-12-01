//! Blend modes in the player: the shapes of a layer with a mode other than Normal (clip quad, effect
//! versions on top, text) are tessellated and drawn again as paint callbacks with the mode's fixed
//! GPU blend state from `cl_gpu::layer_pipeline` – the formula the export reproduces with FFmpeg.

use std::sync::{Mutex, OnceLock};

use cl_core::Blend;
use eframe::egui;
use eframe::egui_wgpu::{self, wgpu, wgpu::util::DeviceExt};

static RENDER: OnceLock<egui_wgpu::RenderState> = OnceLock::new();
/// One pipeline per entry of `Blend::ALL`
static PIPES: OnceLock<Vec<wgpu::RenderPipeline>> = OnceLock::new();

/// Remember the window's GPU state (device, target format, egui's textures).
pub fn init(cc: &eframe::CreationContext<'_>) {
    if let Some(r) = &cc.wgpu_render_state {
        let _ = RENDER.set(r.clone());
    }
}

/// Index of the next shape on the painter's layer: a blended layer starts here.
pub fn mark(p: &egui::Painter) -> usize {
    p.ctx().graphics_mut(|g| g.entry(p.layer_id()).next_idx().0)
}

/// Draw the shapes added to the painter's layer since `from` with mode `m` instead.
pub fn apply(p: &egui::Painter, from: usize, m: Blend) {
    let Some(rs) = RENDER.get().filter(|_| !m.is_normal()) else {
        return;
    };
    let ctx = p.ctx();
    let shapes: Vec<egui::epaint::ClippedShape> = ctx.graphics_mut(|g| {
        let list = g.entry(p.layer_id());
        let taken: Vec<_> = list.all_entries().skip(from).cloned().collect();
        for i in from..from + taken.len() {
            list.reset_shape(egui::layers::ShapeIdx(i));
        }
        taken
    });
    if shapes.is_empty() {
        return;
    }
    let pipes = PIPES.get_or_init(|| Blend::ALL.iter().map(|m| cl_gpu::layer_pipeline(&rs.device, rs.target_format, *m)).collect());
    let pipe = &pipes[Blend::ALL.iter().position(|x| *x == m).unwrap_or(0)];
    let prims = ctx.tessellate(shapes, ctx.pixels_per_point());
    let renderer = rs.renderer.read();
    for prim in prims {
        let egui::epaint::Primitive::Mesh(mesh) = prim.primitive else {
            continue;
        };
        let shape = match renderer.texture(&mesh.texture_id) {
            Some(t) => egui::Shape::Callback(egui_wgpu::Callback::new_paint_callback(
                prim.clip_rect,
                Draw { mesh, bind: t.bind_group.clone(), pipe: pipe.clone(), buffers: Mutex::new(None) },
            )),
            // texture not on the GPU yet (first frame of a new one): normal this once
            None => egui::Shape::mesh(mesh),
        };
        p.with_clip_rect(prim.clip_rect).add(shape);
    }
}

struct Draw {
    mesh: egui::Mesh,
    bind: wgpu::BindGroup,
    pipe: wgpu::RenderPipeline,
    buffers: Mutex<Option<(wgpu::Buffer, wgpu::Buffer)>>,
}

impl egui_wgpu::CallbackTrait for Draw {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        screen: &egui_wgpu::ScreenDescriptor,
        _encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let ppp = screen.pixels_per_point;
        let (w, h) = (screen.size_in_pixels[0] as f32 / ppp, screen.size_in_pixels[1] as f32 / ppp);
        let mut v = Vec::with_capacity(self.mesh.vertices.len() * 20);
        for x in &self.mesh.vertices {
            for f in [2.0 * x.pos.x / w - 1.0, 1.0 - 2.0 * x.pos.y / h, x.uv.x, x.uv.y] {
                v.extend(f.to_le_bytes());
            }
            v.extend(x.color.to_array());
        }
        let idx: Vec<u8> = self.mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
        let init = |contents: &[u8], usage| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("blend layer"), contents, usage });
        *self.buffers.lock().unwrap_or_else(|e| e.into_inner()) = Some((init(&v, wgpu::BufferUsages::VERTEX), init(&idx, wgpu::BufferUsages::INDEX)));
        Vec::new()
    }

    fn paint(&self, info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, _resources: &egui_wgpu::CallbackResources) {
        let buffers = self.buffers.lock().unwrap_or_else(|e| e.into_inner());
        let Some((vb, ib)) = buffers.as_ref() else {
            return;
        };
        // positions are relative to the whole window, not the callback's rect
        pass.set_viewport(0.0, 0.0, info.screen_size_px[0] as f32, info.screen_size_px[1] as f32, 0.0, 1.0);
        pass.set_pipeline(&self.pipe);
        pass.set_bind_group(0, &self.bind, &[]);
        pass.set_vertex_buffer(0, vb.slice(..));
        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
        pass.draw_indexed(0..self.mesh.indices.len() as u32, 0, 0..1);
    }
}

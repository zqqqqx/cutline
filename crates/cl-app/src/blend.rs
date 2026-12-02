//! Blend modes in the player: the shapes of a layer with a mode other than Normal (clip quad, effect
//! versions on top, text) are tessellated and drawn again as paint callbacks with the mode's fixed
//! GPU blend state from `cl_gpu::layer_pipeline` – the formula the export reproduces with FFmpeg.
//! Modes that read the colours below (Overlay, Soft light, Difference) make the frame a [`Stack`].

use std::sync::{Arc, Mutex, OnceLock};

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

/// Take the shapes added to the painter's layer since `from` out of it (their places stay empty).
fn take(p: &egui::Painter, from: usize) -> Vec<egui::epaint::ClippedShape> {
    p.ctx().graphics_mut(|g| {
        let list = g.entry(p.layer_id());
        let taken: Vec<_> = list.all_entries().skip(from).cloned().collect();
        for i in from..from + taken.len() {
            list.reset_shape(egui::layers::ShapeIdx(i));
        }
        taken
    })
}

/// Draw the shapes added to the painter's layer since `from` with mode `m` instead – in a frame with a
/// [`Stack`] through it.
pub fn apply(p: &egui::Painter, from: usize, m: Blend, stack: Option<&mut Stack>) {
    if let Some(s) = stack {
        s.add(p, from, m);
        return;
    }
    let Some(rs) = RENDER.get().filter(|_| !m.is_normal()) else {
        return;
    };
    let ctx = p.ctx();
    let shapes = take(p, from);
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
        *self.buffers.lock().unwrap_or_else(|e| e.into_inner()) = Some(buffers(device, &self.mesh, screen));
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

/// Vertex and index buffer of `mesh` (positions in clip space of the whole window).
fn buffers(device: &wgpu::Device, mesh: &egui::Mesh, screen: &egui_wgpu::ScreenDescriptor) -> (wgpu::Buffer, wgpu::Buffer) {
    let ppp = screen.pixels_per_point;
    let (w, h) = (screen.size_in_pixels[0] as f32 / ppp, screen.size_in_pixels[1] as f32 / ppp);
    let mut v = Vec::with_capacity(mesh.vertices.len() * 20);
    for x in &mesh.vertices {
        for f in [2.0 * x.pos.x / w - 1.0, 1.0 - 2.0 * x.pos.y / h, x.uv.x, x.uv.y] {
            v.extend(f.to_le_bytes());
        }
        v.extend(x.color.to_array());
    }
    let idx: Vec<u8> = mesh.indices.iter().flat_map(|i| i.to_le_bytes()).collect();
    let init = |contents: &[u8], usage| device.create_buffer_init(&wgpu::util::BufferInitDescriptor { label: Some("blend layer"), contents, usage });
    (init(&v, wgpu::BufferUsages::VERTEX), init(&idx, wgpu::BufferUsages::INDEX))
}

static STACK_PIPES: OnceLock<cl_gpu::StackPipes> = OnceLock::new();
/// Offscreen textures per window size: the player and the external preview window draw a stack in the
/// same frame at different sizes; freed by the first frame without a stack
static STACK_TARGETS: Mutex<Vec<([u32; 2], Arc<cl_gpu::StackTargets>)>> = Mutex::new(Vec::new());
/// Window sizes kept at once (main window and external preview)
const STACK_SIZES: usize = 2;

/// Entry for `size` in `cache`, made by `make` only when missing; the oldest goes beyond [`STACK_SIZES`]
fn cached<T>(cache: &mut Vec<([u32; 2], Arc<T>)>, size: [u32; 2], make: impl FnOnce() -> T) -> Arc<T> {
    if let Some((_, t)) = cache.iter().find(|e| e.0 == size) {
        return t.clone();
    }
    if cache.len() >= STACK_SIZES {
        cache.remove(0);
    }
    let t = Arc::new(make());
    cache.push((size, t.clone()));
    t
}

/// A frame with a layer that reads the colours below (Overlay, Soft light, Difference): every shape of
/// the layer stack is taken out of egui's list in order, grouped by mode, and the whole stack is drawn
/// offscreen in one paint callback ([`cl_gpu::render_stack`]), so each such layer sees everything
/// below it, other blended layers included. Frames without one keep the direct path.
pub struct Stack {
    cursor: usize,
    groups: Vec<(Blend, Vec<egui::epaint::ClippedShape>)>,
}

/// A [`Stack`] for the layers drawn on `p` from now on, if one of them `needs` it (and wgpu runs).
pub fn stack(p: &egui::Painter, needs: bool) -> Option<Stack> {
    if !needs {
        // no backdrop mode under the playhead: give the window-sized textures back
        let mut t = STACK_TARGETS.lock().unwrap_or_else(|e| e.into_inner());
        if !t.is_empty() {
            t.clear();
        }
    }
    (needs && RENDER.get().is_some()).then(|| Stack { cursor: mark(p), groups: Vec::new() })
}

impl Stack {
    fn add(&mut self, p: &egui::Painter, from: usize, m: Blend) {
        let mut below = take(p, self.cursor);
        let layer = below.split_off(from.saturating_sub(self.cursor).min(below.len()));
        self.cursor += below.len() + layer.len();
        self.groups.push((Blend::Normal, below));
        self.groups.push((m, layer));
    }

    /// Draw the stack (after the last layer's `apply`).
    pub fn finish(mut self, p: &egui::Painter) {
        let rest = take(p, self.cursor);
        self.groups.push((Blend::Normal, rest));
        let Some(rs) = RENDER.get() else {
            return;
        };
        let ctx = p.ctx();
        let renderer = rs.renderer.read();
        let mut groups = Vec::new();
        for (m, shapes) in &self.groups {
            let mut meshes = Vec::new();
            for prim in ctx.tessellate(shapes.clone(), ctx.pixels_per_point()) {
                let egui::epaint::Primitive::Mesh(mesh) = prim.primitive else {
                    continue;
                };
                let Some(t) = renderer.texture(&mesh.texture_id) else {
                    // a texture not on the GPU yet (first frame of a new one): this frame without modes
                    drop(renderer);
                    for s in self.groups.into_iter().flat_map(|g| g.1) {
                        p.with_clip_rect(s.clip_rect).add(s.shape);
                    }
                    return;
                };
                meshes.push((mesh, t.bind_group.clone(), prim.clip_rect));
            }
            if !meshes.is_empty() {
                groups.push((*m, meshes));
            }
        }
        let draw = StackDraw { groups, format: rs.target_format, targets: Mutex::new(None) };
        p.add(egui::Shape::Callback(egui_wgpu::Callback::new_paint_callback(p.clip_rect(), draw)));
    }
}

type MeshGroup = (Blend, Vec<(egui::Mesh, wgpu::BindGroup, egui::Rect)>);

struct StackDraw {
    groups: Vec<MeshGroup>,
    format: wgpu::TextureFormat,
    targets: Mutex<Option<Arc<cl_gpu::StackTargets>>>,
}

impl egui_wgpu::CallbackTrait for StackDraw {
    fn prepare(
        &self,
        device: &wgpu::Device,
        _queue: &wgpu::Queue,
        screen: &egui_wgpu::ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        _resources: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        let pipes = STACK_PIPES.get_or_init(|| cl_gpu::StackPipes::new(device, self.format));
        let size = screen.size_in_pixels;
        let targets = cached(&mut STACK_TARGETS.lock().unwrap_or_else(|e| e.into_inner()), size, || cl_gpu::StackTargets::new(device, pipes, self.format, size));
        let ppp = screen.pixels_per_point;
        // clip rectangles in pixels, rounded as egui clips its meshes
        let px = |v: f32, max: u32| ((v * ppp).round().max(0.0) as u32).min(max);
        let groups: Vec<(Blend, Vec<cl_gpu::LayerMesh>)> = self
            .groups
            .iter()
            .map(|(m, meshes)| {
                let meshes = meshes
                    .iter()
                    .map(|(mesh, bind, clip)| {
                        let (x0, y0) = (px(clip.min.x, size[0]), px(clip.min.y, size[1]));
                        let (x1, y1) = (px(clip.max.x, size[0]).max(x0), px(clip.max.y, size[1]).max(y0));
                        let (vertices, indices) = buffers(device, mesh, screen);
                        cl_gpu::LayerMesh { vertices, indices, count: mesh.indices.len() as u32, texture: bind.clone(), scissor: [x0, y0, x1 - x0, y1 - y0] }
                    })
                    .collect();
                (*m, meshes)
            })
            .collect();
        cl_gpu::render_stack(encoder, pipes, &targets, &groups);
        *self.targets.lock().unwrap_or_else(|e| e.into_inner()) = Some(targets);
        Vec::new()
    }

    fn paint(&self, info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, _resources: &egui_wgpu::CallbackResources) {
        let (Some(t), Some(pipes)) = (self.targets.lock().unwrap_or_else(|e| e.into_inner()).clone(), STACK_PIPES.get()) else {
            return;
        };
        // the stack lies at window positions; egui's scissor keeps it inside the callback's clip rect
        pass.set_viewport(0.0, 0.0, info.screen_size_px[0] as f32, info.screen_size_px[1] as f32, 0.0, 1.0);
        pass.set_pipeline(&pipes.present);
        pass.set_bind_group(0, &t.present, &[]);
        pass.draw(0..3, 0..1);
    }
}

/// Two windows of different size drawing a stack in turn: each keeps its textures (none made anew per
/// frame); a third size replaces the oldest
#[test]
fn stack_targets_are_kept_per_window_size() {
    let (mut cache, mut made) = (Vec::new(), 0);
    let (main, ext) = ([2560, 1440], [1920, 1080]);
    for _ in 0..5 {
        for size in [main, ext] {
            let t = cached(&mut cache, size, || {
                made += 1;
                size
            });
            assert_eq!(*t, size);
        }
    }
    assert_eq!(made, 2, "one set of textures per window size");
    cached(&mut cache, [800, 600], || [800, 600]);
    assert_eq!(cache.iter().map(|e| e.0).collect::<Vec<_>>(), [ext, [800, 600]]);
}

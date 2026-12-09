//! 3D viewport: wgpu pipelines drawn inside egui through a paint callback,
//! orbit camera, picking rays, and CPU-side geometry building.

use eframe::egui;
use egui_wgpu::wgpu;
use egui_wgpu::wgpu::util::DeviceExt;
use fcm_core::trimesh::TriMesh;
use fcm_core::volmesh::{CellType, Preview};
use glam::{Mat4, Vec3, Vec4};
use std::collections::HashMap;

pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
pub const MSAA: u32 = 4;

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub pos: [f32; 3],
    pub nrm: [f32; 3],
    /// rgb + flag: alpha 1 = clipped by the cut plane, 2 = never clipped
    pub col: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct Uniforms {
    mvp: [[f32; 4]; 4],
    light: [f32; 4],
    clip: [f32; 4],
    opts: [f32; 4],
}

const SHADER: &str = r#"
struct Uniforms { mvp: mat4x4<f32>, light: vec4<f32>, clip: vec4<f32>, opts: vec4<f32> };
@group(0) @binding(0) var<uniform> u: Uniforms;
struct VsIn { @location(0) pos: vec3<f32>, @location(1) nrm: vec3<f32>, @location(2) col: vec4<f32> };
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) nrm: vec3<f32>,
    @location(1) col: vec4<f32>,
    @location(2) world: vec3<f32>,
};
@vertex fn vs_main(v: VsIn) -> VsOut {
    var o: VsOut;
    o.pos = u.mvp * vec4<f32>(v.pos, 1.0);
    o.nrm = v.nrm;
    o.col = v.col;
    o.world = v.pos;
    return o;
}
fn is_clipped(i: VsOut) -> bool {
    return u.opts.x > 0.5 && i.col.a < 1.5 && dot(i.world, u.clip.xyz) > u.clip.w;
}
@fragment fn fs_tri(i: VsOut) -> @location(0) vec4<f32> {
    if (is_clipped(i)) { discard; }
    let n = normalize(i.nrm);
    let d = abs(dot(n, normalize(u.light.xyz)));
    let shade = 0.30 + 0.70 * d + 0.12 * pow(d, 24.0);
    return vec4<f32>(i.col.rgb * shade, 1.0);
}
@fragment fn fs_line(i: VsOut) -> @location(0) vec4<f32> {
    if (is_clipped(i)) { discard; }
    return vec4<f32>(i.col.rgb, 1.0);
}
"#;

#[derive(Default)]
pub struct Layer {
    tris: Option<(wgpu::Buffer, u32)>,
    lines: Option<(wgpu::Buffer, u32)>,
    pub visible: bool,
}

pub struct ViewerResources {
    tri_pipeline: wgpu::RenderPipeline,
    line_pipeline: wgpu::RenderPipeline,
    uniform: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    layers: HashMap<&'static str, Layer>,
}

pub fn init(rs: &egui_wgpu::RenderState) {
    let device = &rs.device;
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("fcm viewer"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("fcm viewer bgl"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("fcm viewer layout"),
        bind_group_layouts: &[Some(&bgl)],
        immediate_size: 0,
    });
    let attrs = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x4];
    let vb = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &attrs,
    };
    let make = |topology: wgpu::PrimitiveTopology, fs: &str, bias: wgpu::DepthBiasState, compare: wgpu::CompareFunction| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("fcm viewer pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vb.clone())],
            },
            primitive: wgpu::PrimitiveState { topology, cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: Some(true),
                depth_compare: Some(compare),
                stencil: Default::default(),
                bias,
            }),
            multisample: wgpu::MultisampleState { count: MSAA, mask: !0, alpha_to_coverage_enabled: false },
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some(fs),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: rs.target_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let tri_pipeline = make(
        wgpu::PrimitiveTopology::TriangleList,
        "fs_tri",
        wgpu::DepthBiasState { constant: 2, slope_scale: 1.5, clamp: 0.0 },
        wgpu::CompareFunction::Less,
    );
    let line_pipeline = make(wgpu::PrimitiveTopology::LineList, "fs_line", Default::default(), wgpu::CompareFunction::LessEqual);
    let uniform = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("fcm viewer uniforms"),
        contents: bytemuck::bytes_of(&Uniforms { mvp: Mat4::IDENTITY.to_cols_array_2d(), light: [0.0; 4], clip: [0.0; 4], opts: [0.0; 4] }),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("fcm viewer bg"),
        layout: &bgl,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: uniform.as_entire_binding() }],
    });
    rs.renderer.write().callback_resources.insert(ViewerResources {
        tri_pipeline,
        line_pipeline,
        uniform,
        bind_group,
        layers: HashMap::new(),
    });
}

/// Replace a layer's geometry (empty vectors remove it).
pub fn set_layer(rs: &egui_wgpu::RenderState, name: &'static str, tris: &[Vertex], lines: &[Vertex]) {
    let mk = |data: &[Vertex]| -> Option<(wgpu::Buffer, u32)> {
        if data.is_empty() {
            return None;
        }
        let b = rs.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(name),
            contents: bytemuck::cast_slice(data),
            usage: wgpu::BufferUsages::VERTEX,
        });
        Some((b, data.len() as u32))
    };
    let layer = Layer { tris: mk(tris), lines: mk(lines), visible: true };
    let mut r = rs.renderer.write();
    if let Some(res) = r.callback_resources.get_mut::<ViewerResources>() {
        res.layers.insert(name, layer);
    }
}

pub fn set_visible(rs: &egui_wgpu::RenderState, name: &'static str, visible: bool) {
    let mut r = rs.renderer.write();
    if let Some(res) = r.callback_resources.get_mut::<ViewerResources>() {
        if let Some(l) = res.layers.get_mut(name) {
            l.visible = visible;
        }
    }
}

pub fn clear_layers(rs: &egui_wgpu::RenderState) {
    let mut r = rs.renderer.write();
    if let Some(res) = r.callback_resources.get_mut::<ViewerResources>() {
        res.layers.clear();
    }
}

struct ViewerCallback {
    uniforms: Uniforms,
    show_lines: bool,
}

impl egui_wgpu::CallbackTrait for ViewerCallback {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        queue: &wgpu::Queue,
        _sd: &egui_wgpu::ScreenDescriptor,
        _enc: &mut wgpu::CommandEncoder,
        res: &mut egui_wgpu::CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(r) = res.get::<ViewerResources>() {
            queue.write_buffer(&r.uniform, 0, bytemuck::bytes_of(&self.uniforms));
        }
        Vec::new()
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, rp: &mut wgpu::RenderPass<'static>, res: &egui_wgpu::CallbackResources) {
        let Some(r) = res.get::<ViewerResources>() else { return };
        rp.set_bind_group(0, &r.bind_group, &[]);
        rp.set_pipeline(&r.tri_pipeline);
        for l in r.layers.values().filter(|l| l.visible) {
            if let Some((b, n)) = &l.tris {
                rp.set_vertex_buffer(0, b.slice(..));
                rp.draw(0..*n, 0..1);
            }
        }
        if self.show_lines {
            rp.set_pipeline(&r.line_pipeline);
            for l in r.layers.values().filter(|l| l.visible) {
                if let Some((b, n)) = &l.lines {
                    rp.set_vertex_buffer(0, b.slice(..));
                    rp.draw(0..*n, 0..1);
                }
            }
        }
    }
}

/// Orbit camera, z up.
#[derive(Clone, Debug)]
pub struct Camera {
    pub target: Vec3,
    pub dist: f32,
    pub yaw: f32,
    pub pitch: f32,
    pub fov: f32,
    pub radius: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self { target: Vec3::ZERO, dist: 3.0, yaw: -2.2, pitch: 0.45, fov: 0.6, radius: 1.0 }
    }
}

impl Camera {
    pub fn eye(&self) -> Vec3 {
        let d = Vec3::new(self.pitch.cos() * self.yaw.cos(), self.pitch.cos() * self.yaw.sin(), self.pitch.sin());
        self.target + d * self.dist
    }
    pub fn view_proj(&self, aspect: f32) -> Mat4 {
        let up = Vec3::Z;
        let view = Mat4::look_at_rh(self.eye(), self.target, up);
        let near = (self.dist - 2.0 * self.radius).max(self.dist * 1e-3).max(1e-6);
        let far = self.dist + 4.0 * self.radius;
        Mat4::perspective_rh(self.fov, aspect.max(1e-3), near, far) * view
    }
    pub fn fit(&mut self, lo: Vec3, hi: Vec3) {
        self.target = (lo + hi) * 0.5;
        self.radius = ((hi - lo).length() * 0.5).max(1e-9);
        self.dist = self.radius / (self.fov * 0.5).sin() * 1.15;
    }
    pub fn top_view(&mut self) {
        self.pitch = std::f32::consts::FRAC_PI_2 - 1e-4;
        self.yaw = -std::f32::consts::FRAC_PI_2;
    }
    /// Picking ray through a screen position inside `rect`.
    pub fn ray(&self, rect: egui::Rect, pos: egui::Pos2) -> (Vec3, Vec3) {
        let aspect = rect.width() / rect.height();
        let inv = self.view_proj(aspect).inverse();
        let nx = (pos.x - rect.left()) / rect.width() * 2.0 - 1.0;
        let ny = 1.0 - (pos.y - rect.top()) / rect.height() * 2.0;
        let a = inv * Vec4::new(nx, ny, 0.0, 1.0);
        let b = inv * Vec4::new(nx, ny, 1.0, 1.0);
        let a = a.truncate() / a.w;
        let b = b.truncate() / b.w;
        (a, (b - a).normalize())
    }
    pub fn project(&self, rect: egui::Rect, p: Vec3) -> Option<egui::Pos2> {
        let c = self.view_proj(rect.width() / rect.height()) * p.extend(1.0);
        if c.w <= 0.0 {
            return None;
        }
        let n = c.truncate() / c.w;
        Some(egui::pos2(rect.left() + (n.x + 1.0) * 0.5 * rect.width(), rect.top() + (1.0 - n.y) * 0.5 * rect.height()))
    }
}

#[derive(Clone, Copy, PartialEq)]
pub struct Clip {
    pub enabled: bool,
    pub axis: usize,
    /// 0..1 across the model's bounding box
    pub position: f32,
    pub flip: bool,
}

impl Default for Clip {
    fn default() -> Self {
        Self { enabled: false, axis: 1, position: 0.5, flip: false }
    }
}

pub struct ViewResponse {
    pub clicked_ray: Option<(Vec3, Vec3)>,
}

/// Draw the viewport into the remaining space of `ui`.
pub fn show(ui: &mut egui::Ui, cam: &mut Camera, clip: &Clip, bbox: (Vec3, Vec3), show_lines: bool) -> ViewResponse {
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), egui::Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    // background gradient
    let top = egui::Color32::from_rgb(52, 58, 70);
    let bottom = egui::Color32::from_rgb(18, 20, 26);
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));

    if resp.dragged_by(egui::PointerButton::Primary) && !ui.input(|i| i.modifiers.shift) {
        let d = resp.drag_delta();
        cam.yaw -= d.x * 0.008;
        cam.pitch = (cam.pitch + d.y * 0.008).clamp(-std::f32::consts::FRAC_PI_2 + 1e-4, std::f32::consts::FRAC_PI_2 - 1e-4);
    }
    if resp.dragged_by(egui::PointerButton::Secondary)
        || resp.dragged_by(egui::PointerButton::Middle)
        || (resp.dragged_by(egui::PointerButton::Primary) && ui.input(|i| i.modifiers.shift))
    {
        let d = resp.drag_delta();
        let fwd = (cam.target - cam.eye()).normalize();
        let right = fwd.cross(Vec3::Z).normalize_or_zero();
        let right = if right == Vec3::ZERO { Vec3::X } else { right };
        let up = right.cross(fwd);
        let s = cam.dist * (cam.fov * 0.5).tan() * 2.0 / rect.height();
        cam.target += (-right * d.x + up * d.y) * s;
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            cam.dist *= (-scroll * 0.0015).exp();
            cam.dist = cam.dist.clamp(cam.radius * 1e-3, cam.radius * 200.0);
        }
    }
    let aspect = rect.width() / rect.height().max(1.0);
    let mvp = cam.view_proj(aspect);
    let light = (cam.eye() - cam.target).normalize() + Vec3::new(0.2, 0.1, 0.4) * 0.6;
    let (lo, hi) = bbox;
    // cut away the half that faces the camera, so the inside is visible
    let toward_cam = (cam.eye() - cam.target)[clip.axis] >= 0.0;
    let mut n = [0.0f32; 3];
    n[clip.axis] = if toward_cam != clip.flip { 1.0 } else { -1.0 };
    let pos = lo[clip.axis] + (hi[clip.axis] - lo[clip.axis]) * clip.position;
    let d = pos * n[clip.axis];
    let uniforms = Uniforms {
        mvp: mvp.to_cols_array_2d(),
        light: [light.x, light.y, light.z, 0.0],
        clip: [n[0], n[1], n[2], d],
        opts: [if clip.enabled { 1.0 } else { 0.0 }, 0.0, 0.0, 0.0],
    };
    painter.add(egui_wgpu::Callback::new_paint_callback(rect, ViewerCallback { uniforms, show_lines }));

    // axis triad
    let origin = rect.left_bottom() + egui::vec2(42.0, -42.0);
    let view = Mat4::look_at_rh(cam.eye() - cam.target, Vec3::ZERO, Vec3::Z);
    for (axis, col, name) in [
        (Vec3::X, egui::Color32::from_rgb(230, 80, 80), "x"),
        (Vec3::Y, egui::Color32::from_rgb(90, 200, 90), "y"),
        (Vec3::Z, egui::Color32::from_rgb(90, 140, 240), "z"),
    ] {
        let v = view.transform_vector3(axis);
        let end = origin + egui::vec2(v.x, -v.y) * 28.0;
        painter.line_segment([origin, end], egui::Stroke::new(2.0, col));
        painter.text(end + egui::vec2(v.x, -v.y) * 6.0, egui::Align2::CENTER_CENTER, name, egui::FontId::proportional(12.0), col);
    }
    let clicked_ray = if resp.clicked() { resp.interact_pointer_pos().map(|p| cam.ray(rect, p)) } else { None };
    ViewResponse { clicked_ray }
}

// ---------------------------------------------------------------------------
// geometry building

pub fn palette(i: usize) -> [f32; 3] {
    const P: [[f32; 3]; 12] = [
        [0.62, 0.68, 0.76],
        [0.95, 0.55, 0.25],
        [0.30, 0.70, 0.95],
        [0.45, 0.80, 0.40],
        [0.90, 0.40, 0.55],
        [0.80, 0.75, 0.30],
        [0.60, 0.45, 0.85],
        [0.35, 0.80, 0.75],
        [0.95, 0.70, 0.60],
        [0.55, 0.60, 0.35],
        [0.85, 0.50, 0.85],
        [0.40, 0.50, 0.70],
    ];
    P[i % P.len()]
}

/// Quality 0 (bad, red) .. 1 (good, green-blue).
pub fn quality_color(q: f32) -> [f32; 3] {
    let q = q.clamp(0.0, 1.0);
    if q < 0.5 {
        let t = q / 0.5;
        [0.85, 0.15 + 0.7 * t, 0.15]
    } else {
        let t = (q - 0.5) / 0.5;
        [0.85 - 0.6 * t, 0.85, 0.15 + 0.6 * t]
    }
}

fn v(p: Vec3, n: Vec3, c: [f32; 3], flag: f32) -> Vertex {
    Vertex { pos: p.to_array(), nrm: n.to_array(), col: [c[0], c[1], c[2], flag] }
}

/// Flat-shaded triangles of a surface with a colour per triangle.
pub fn surface_tris(m: &TriMesh, color: impl Fn(usize) -> [f32; 3]) -> Vec<Vertex> {
    let mut out = Vec::with_capacity(m.triangles.len() * 3);
    for (t, tri) in m.triangles.iter().enumerate() {
        let p: Vec<Vec3> = tri.iter().map(|&i| m.vertices[i as usize].as_vec3()).collect();
        let n = (p[1] - p[0]).cross(p[2] - p[0]).normalize_or_zero();
        let c = color(t);
        for q in p {
            out.push(v(q, n, c, 1.0));
        }
    }
    out
}

/// Unique edges of a surface as lines (skipped for very large meshes).
pub fn surface_edges(m: &TriMesh, color: [f32; 3], limit: usize) -> Vec<Vertex> {
    if m.triangles.len() > limit {
        return vec![];
    }
    let mut seen = std::collections::HashSet::with_capacity(m.triangles.len() * 2);
    let mut out = Vec::new();
    for tri in &m.triangles {
        for k in 0..3 {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            if seen.insert((a.min(b), a.max(b))) {
                out.push(v(m.vertices[a as usize].as_vec3(), Vec3::Z, color, 1.0));
                out.push(v(m.vertices[b as usize].as_vec3(), Vec3::Z, color, 1.0));
            }
        }
    }
    out
}

/// Open and non-manifold edges, highlighted.
pub fn problem_edges(m: &TriMesh) -> Vec<Vertex> {
    let em = m.edge_map();
    let mut out = Vec::new();
    for (&(a, b), uses) in &em {
        if uses.len() != 2 {
            let c = if uses.len() == 1 { [1.0, 0.15, 0.1] } else { [1.0, 0.9, 0.1] };
            out.push(v(m.vertices[a as usize].as_vec3(), Vec3::Z, c, 2.0));
            out.push(v(m.vertices[b as usize].as_vec3(), Vec3::Z, c, 2.0));
        }
    }
    out
}

/// Boundary (or planar) faces of a result mesh, coloured by patch; points
/// given separately so a filtered face list can reuse them.
pub fn preview_tris_with_points(points: &[[f32; 3]], p: &Preview, color: impl Fn(u16) -> [f32; 3]) -> Vec<Vertex> {
    let mut out = Vec::with_capacity(p.tris.len() * 3);
    for (t, tri) in p.tris.iter().enumerate() {
        let q: Vec<Vec3> = tri.iter().map(|&i| Vec3::from(points[i as usize])).collect();
        let n = (q[1] - q[0]).cross(q[2] - q[0]).normalize_or_zero();
        let c = color(p.tri_patch[t]);
        for x in q {
            out.push(v(x, n, c, 1.0));
        }
    }
    out
}

pub fn preview_edges(p: &Preview, color: [f32; 3], limit: usize) -> Vec<Vertex> {
    if p.edges.len() > limit {
        return vec![];
    }
    let mut out = Vec::with_capacity(p.edges.len() * 2);
    for e in &p.edges {
        out.push(v(Vec3::from(p.points[e[0] as usize]), Vec3::Z, color, 1.0));
        out.push(v(Vec3::from(p.points[e[1] as usize]), Vec3::Z, color, 1.0));
    }
    out
}

/// Crinkle cut: every cell crossed by the plane, drawn with all its faces and
/// coloured by quality. Returns (triangles, edges).
pub fn crinkle(p: &Preview, axis: usize, pos: f32, by_quality: bool) -> (Vec<Vertex>, Vec<Vertex>) {
    let mut tris = Vec::new();
    let mut lines = Vec::new();
    if p.cell_offsets.len() < 2 {
        return (tris, lines);
    }
    let n = p.cell_offsets.len() - 1;
    for c in 0..n {
        let nodes = &p.cell_nodes[p.cell_offsets[c] as usize..p.cell_offsets[c + 1] as usize];
        let (mut below, mut above) = (false, false);
        for &i in nodes {
            if p.points[i as usize][axis] < pos {
                below = true
            } else {
                above = true
            }
        }
        if !(below && above) {
            continue;
        }
        let Some(ct) = CellType::from_u8(p.cell_type[c]) else { continue };
        let col = if by_quality { quality_color(p.cell_quality.get(c).copied().unwrap_or(1.0)) } else { palette(p.cell_region[c] as usize + 3) };
        for cyc in ct.face_cycles() {
            let q: Vec<Vec3> = cyc.iter().map(|&k| Vec3::from(p.points[nodes[k] as usize])).collect();
            let nrm = (q[1] - q[0]).cross(q[2] - q[0]).normalize_or_zero();
            for k in 1..q.len() - 1 {
                tris.push(v(q[0], nrm, col, 2.0));
                tris.push(v(q[k], nrm, col, 2.0));
                tris.push(v(q[k + 1], nrm, col, 2.0));
            }
            for k in 0..q.len() {
                lines.push(v(q[k], Vec3::Z, [0.08, 0.08, 0.1], 2.0));
                lines.push(v(q[(k + 1) % q.len()], Vec3::Z, [0.08, 0.08, 0.1], 2.0));
            }
        }
    }
    (tris, lines)
}

/// Mesh bounding box of a preview.
pub fn preview_bbox(p: &Preview) -> (Vec3, Vec3) {
    let mut lo = Vec3::splat(f32::INFINITY);
    let mut hi = Vec3::splat(f32::NEG_INFINITY);
    for t in &p.tris {
        for &i in t {
            let q = Vec3::from(p.points[i as usize]);
            lo = lo.min(q);
            hi = hi.max(q);
        }
    }
    if !lo.is_finite() {
        return (Vec3::ZERO, Vec3::ONE);
    }
    (lo, hi)
}

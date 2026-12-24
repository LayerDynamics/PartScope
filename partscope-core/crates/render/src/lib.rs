use bytemuck::{Pod, Zeroable};
use glam::{DVec3, Mat4, Vec3, Vec4};
use image::{codecs::jpeg::JpegEncoder, codecs::png::PngEncoder, ColorType, ImageEncoder};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;
use thiserror::Error;
use wgpu::util::DeviceExt;

static TEMP_FILE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("no suitable wgpu adapter found: {0}")]
    NoAdapter(String),
    #[error("failed to create wgpu device: {0}")]
    Device(String),
    #[error("buffer map failed: {0}")]
    Map(String),
    #[error("image encode failed: {0}")]
    Image(#[from] image::ImageError),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("empty mesh (no triangles, edges, or points to render)")]
    EmptyMesh,
    #[error("invalid render dimensions: {0}x{1}")]
    InvalidDimensions(u32, u32),
    #[error("buffer size {0} bytes exceeds device limit {1}")]
    BufferTooLarge(u64, u64),
    #[error("invalid output path: {0}")]
    InvalidPath(String),
}

const MAX_RENDER_DIMENSION: u32 = 4096;

fn max_allowed_dim(device: &wgpu::Device) -> u32 {
    device.limits().max_texture_dimension_2d.min(MAX_RENDER_DIMENSION).max(16)
}

fn atomic_write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let raw = path.as_os_str();
    if raw.is_empty() || path.to_string_lossy().contains('\0') {
        return Err(RenderError::InvalidPath("empty or contains NUL byte".into()));
    }
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(dir) = parent {
        fs::create_dir_all(dir)?;
    }
    let dir_for_tmp = parent.unwrap_or_else(|| Path::new("."));
    let fname = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| RenderError::InvalidPath("missing target file name".into()))?;
    let seq = TEMP_FILE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path: PathBuf = dir_for_tmp.join(format!(".{fname}.tmp-{}-{seq}", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(bytes)?;
        f.flush()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(RenderError::Io(e));
    }
    if let Err(e) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(RenderError::Io(e));
    }
    Ok(())
}

pub type Result<T> = std::result::Result<T, RenderError>;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TriVertex {
    pos: [f32; 3],
    normal: [f32; 3],
    color: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ColorVertex {
    pos: [f32; 3],
    color: [f32; 3],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],
    eye: [f32; 4],
    params: [f32; 4], // x = alpha (1.0 opaque, 0.35 xray), y = up_axis (0=Z, 1=Y)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    Shaded,
    Edges,
    Wireframe,
    Xray,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpAxis {
    Z,
    Y,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewPreset {
    Iso,
    Front,
    Back,
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderQuality {
    Interactive,
    Settled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncodedFormat {
    Jpeg,
    Png,
}

pub struct EncodedFrame {
    pub width: u32,
    pub height: u32,
    pub quality: RenderQuality,
    pub format: EncodedFormat,
    pub bytes: Vec<u8>,
    pub render_ms: f32,
}

pub struct RenderInput<'a> {
    pub positions: &'a [[f64; 3]],
    pub normals: &'a [[f64; 3]],
    pub indices: &'a [u32],
    pub face_colors: &'a [[f32; 3]],
    pub edges: &'a [Vec<[f64; 3]>],
}

pub struct SceneUpload<'a> {
    pub positions: &'a [[f64; 3]],
    pub normals: &'a [[f64; 3]],
    pub indices: &'a [u32],
    pub face_colors: &'a [[f32; 3]],
    pub vertex_colors: Option<&'a [[f32; 3]]>,
    pub is_point_cloud: bool,
    pub edges: &'a [Vec<[f64; 3]>],
}

pub struct NodeUpload<'a> {
    pub node_id: u32,
    pub file_id: u32,
    pub is_construction: bool,
    pub positions: &'a [[f64; 3]],
    pub normals: &'a [[f64; 3]],
    pub indices: &'a [u32],
    pub face_colors: &'a [[f32; 3]],
    pub vertex_colors: Option<&'a [[f32; 3]]>,
    pub is_point_cloud: bool,
    pub edges: &'a [Vec<[f64; 3]>],
}

#[derive(Debug, Clone)]
pub struct NodeRenderState {
    pub show_construction: bool,
    pub hidden: HashSet<u32>,
    pub opacity: HashMap<u32, f32>,
    pub isolated: Option<HashSet<u32>>,
}

impl Default for NodeRenderState {
    fn default() -> Self {
        Self {
            show_construction: true,
            hidden: HashSet::new(),
            opacity: HashMap::new(),
            isolated: None,
        }
    }
}

impl NodeRenderState {
    pub fn is_visible(&self, node_id: u32, is_construction: bool) -> bool {
        if is_construction && !self.show_construction {
            return false;
        }
        if let Some(ref iso) = self.isolated {
            return iso.contains(&node_id);
        }
        !self.hidden.contains(&node_id)
    }

    pub fn node_opacity(&self, node_id: u32) -> f32 {
        self.opacity
            .get(&node_id)
            .copied()
            .filter(|v| v.is_finite())
            .map(|v| v.clamp(0.05, 1.0))
            .unwrap_or(1.0)
    }

    pub fn prune_nodes(&mut self, removed: &HashSet<u32>) {
        self.hidden.retain(|id| !removed.contains(id));
        self.opacity.retain(|id, _| !removed.contains(id));
        if let Some(ref mut iso) = self.isolated {
            iso.retain(|id| !removed.contains(id));
            if iso.is_empty() {
                self.isolated = None;
            }
        }
    }
}

pub struct RenderStats {
    pub adapter_name: String,
    pub backend: String,
    pub is_software: bool,
    pub width: u32,
    pub height: u32,
    pub msaa_samples: u32,
    pub render_ms: f64,
    pub readback_ms: f64,
    pub png_ms: f64,
    pub jpeg_ms: f64,
    pub png_bytes: usize,
    pub jpeg_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct CameraState {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: Vec3,
    pub extent: f32,
    pub ortho: bool,
    pub up_axis: UpAxis,
}

impl CameraState {
    pub fn from_extent(extent: f64) -> Self {
        let ext = if extent.is_finite() && extent > 0.0 {
            extent.max(1.0) as f32
        } else {
            1.0
        };
        Self {
            yaw: -0.85,
            pitch: 0.50,
            distance: ext * 1.45,
            target: Vec3::ZERO,
            extent: ext,
            ortho: false,
            up_axis: UpAxis::Z,
        }
    }

    pub fn up_vec(&self) -> Vec3 {
        match self.up_axis {
            UpAxis::Z => Vec3::Z,
            UpAxis::Y => Vec3::Y,
        }
    }

    fn sanitize(&mut self) {
        if !self.extent.is_finite() || self.extent <= 0.0 {
            self.extent = 1.0;
        }
        if !self.yaw.is_finite() {
            self.yaw = -0.85;
        }
        if !self.pitch.is_finite() {
            self.pitch = 0.50;
        } else {
            self.pitch = self.pitch.clamp(-1.52, 1.52);
        }
        if !self.distance.is_finite() || self.distance <= 0.0 {
            self.distance = self.extent * 1.45;
        } else {
            self.distance = self.distance.clamp(self.extent * 0.05, self.extent * 25.0);
        }
        if !self.target.is_finite() {
            self.target = Vec3::ZERO;
        }
    }

    pub fn orbit(&mut self, d_yaw: f32, d_pitch: f32) {
        if d_yaw.is_finite() {
            self.yaw += d_yaw;
        }
        if d_pitch.is_finite() {
            self.pitch = (self.pitch + d_pitch).clamp(-1.52, 1.52);
        }
        self.sanitize();
    }

    pub fn zoom(&mut self, delta: f32) {
        if !delta.is_finite() {
            self.sanitize();
            return;
        }
        let factor = (delta.clamp(-2000.0, 2000.0) * 0.0015).exp();
        if factor.is_finite() && factor > 0.0 {
            self.distance = (self.distance * factor).clamp(self.extent * 0.05, self.extent * 25.0);
        }
        self.sanitize();
    }

    pub fn pan(&mut self, dx: f32, dy: f32) {
        if !dx.is_finite() || !dy.is_finite() {
            self.sanitize();
            return;
        }
        let eye = self.eye_position();
        let fwd = (self.target - eye).normalize_or_zero();
        let right = fwd.cross(self.up_vec()).normalize_or_zero();
        let up = right.cross(fwd).normalize_or_zero();
        let scale = self.distance * 0.0015;
        self.target += -right * dx * scale + up * dy * scale;
        self.sanitize();
    }

    pub fn apply_preset(&mut self, preset: ViewPreset) {
        self.target = Vec3::ZERO;
        self.distance = self.extent * 1.45;
        match preset {
            ViewPreset::Iso => {
                self.yaw = -0.85;
                self.pitch = 0.50;
            }
            ViewPreset::Front => {
                self.yaw = -std::f32::consts::FRAC_PI_2;
                self.pitch = 0.0;
            }
            ViewPreset::Back => {
                self.yaw = std::f32::consts::FRAC_PI_2;
                self.pitch = 0.0;
            }
            ViewPreset::Right => {
                self.yaw = 0.0;
                self.pitch = 0.0;
            }
            ViewPreset::Left => {
                self.yaw = std::f32::consts::PI;
                self.pitch = 0.0;
            }
            ViewPreset::Top => {
                self.yaw = -std::f32::consts::FRAC_PI_2;
                self.pitch = 1.52;
            }
            ViewPreset::Bottom => {
                self.yaw = -std::f32::consts::FRAC_PI_2;
                self.pitch = -1.52;
            }
        }
    }

    pub fn fit(&mut self) {
        self.target = Vec3::ZERO;
        self.distance = self.extent * 1.45;
        if !self.yaw.is_finite() {
            self.yaw = -0.85;
        }
        if !self.pitch.is_finite() {
            self.pitch = 0.50;
        }
        self.sanitize();
    }

    pub fn eye_position(&self) -> Vec3 {
        let cp = self.pitch.cos();
        let sp = self.pitch.sin();
        let offset = match self.up_axis {
            UpAxis::Z => Vec3::new(cp * self.yaw.cos(), cp * self.yaw.sin(), sp),
            UpAxis::Y => Vec3::new(cp * self.yaw.cos(), sp, cp * self.yaw.sin()),
        };
        self.target + offset * self.distance
    }

    pub fn matrices(&self, width: u32, height: u32) -> (Mat4, Vec3) {
        let eye = self.eye_position();
        let up = self.up_vec();
        let f = (self.target - eye).normalize_or_zero();
        let s = f.cross(up).normalize_or_zero();
        let u = s.cross(f);
        let view = Mat4::from_cols(
            Vec4::new(s.x, u.x, -f.x, 0.0),
            Vec4::new(s.y, u.y, -f.y, 0.0),
            Vec4::new(s.z, u.z, -f.z, 0.0),
            Vec4::new(-s.dot(eye), -u.dot(eye), f.dot(eye), 1.0),
        );
        let aspect = (width as f32 / height.max(1) as f32).max(0.01);
        let near = (self.distance * 0.01).max(0.01);
        let far = (self.distance * 12.0).max(self.extent * 10.0);
        let proj = if self.ortho {
            let half_h = self.distance * (20.0_f32.to_radians()).tan();
            let half_w = half_h * aspect;
            // Right-handed ortho with WebGPU [0, 1] depth range.
            Mat4::from_cols(
                Vec4::new(1.0 / half_w, 0.0, 0.0, 0.0),
                Vec4::new(0.0, 1.0 / half_h, 0.0, 0.0),
                Vec4::new(0.0, 0.0, -1.0 / (far - near), 0.0),
                Vec4::new(0.0, 0.0, -near / (far - near), 1.0),
            )
        } else {
            let tan_half = 20.0_f32.to_radians().tan();
            Mat4::from_cols(
                Vec4::new(1.0 / (aspect * tan_half), 0.0, 0.0, 0.0),
                Vec4::new(0.0, 1.0 / tan_half, 0.0, 0.0),
                Vec4::new(0.0, 0.0, far / (near - far), -1.0),
                Vec4::new(0.0, 0.0, (far * near) / (near - far), 0.0),
            )
        };
        (proj * view, eye)
    }
}

pub struct GpuNode {
    pub node_id: u32,
    pub file_id: u32,
    pub is_construction: bool,
    tri_buf: Option<wgpu::Buffer>,
    tri_count: u32,
    edge_buf: Option<wgpu::Buffer>,
    edge_count: u32,
    point_buf: Option<wgpu::Buffer>,
    point_count: u32,
}

pub struct GpuScene {
    pub nodes: Vec<GpuNode>,
    grid_buf_z: wgpu::Buffer,
    grid_buf_y: wgpu::Buffer,
    grid_count: u32,
    pub origin: DVec3,
    pub extent: f64,
}

struct PipelineSet {
    tri_opaque: wgpu::RenderPipeline,
    tri_xray: wgpu::RenderPipeline,
    line: wgpu::RenderPipeline,
    point: wgpu::RenderPipeline,
}

struct FrameTargets {
    width: u32,
    height: u32,
    samples: u32,
    target_view: wgpu::TextureView,
    msaa_view: Option<wgpu::TextureView>,
    depth_view: wgpu::TextureView,
    _target_tex: wgpu::Texture,
    _msaa_tex: Option<wgpu::Texture>,
    _depth_tex: wgpu::Texture,
}

impl FrameTargets {
    fn new(device: &wgpu::Device, width: u32, height: u32, samples: u32) -> Self {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let target_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("color-target"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let msaa_tex = if samples > 1 {
            Some(device.create_texture(&wgpu::TextureDescriptor {
                label: Some("msaa-color"),
                size,
                mip_level_count: 1,
                sample_count: samples,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
                texture_binding_view_dimension: None,
            }))
        } else {
            None
        };
        let depth_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("depth"),
            size,
            mip_level_count: 1,
            sample_count: samples,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Depth32Float,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let target_view = target_tex.create_view(&Default::default());
        let msaa_view = msaa_tex.as_ref().map(|t| t.create_view(&Default::default()));
        let depth_view = depth_tex.create_view(&Default::default());
        Self {
            width,
            height,
            samples,
            target_view,
            msaa_view,
            depth_view,
            _target_tex: target_tex,
            _msaa_tex: msaa_tex,
            _depth_tex: depth_tex,
        }
    }
}

struct StagingRing {
    width: u32,
    height: u32,
    padded_bpr: u32,
    unpadded_bpr: u32,
    buffer: wgpu::Buffer,
    targets: Option<FrameTargets>,
}

impl StagingRing {
    fn new(device: &wgpu::Device, width: u32, height: u32) -> Result<Self> {
        let max_dim = max_allowed_dim(device);
        if width == 0 || height == 0 || width > max_dim || height > max_dim {
            return Err(RenderError::InvalidDimensions(width, height));
        }
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64;
        let unpadded_bpr = (width as u64)
            .checked_mul(4)
            .ok_or(RenderError::InvalidDimensions(width, height))?;
        let padded_bpr = unpadded_bpr
            .checked_add(align - 1)
            .map(|v| (v / align) * align)
            .ok_or(RenderError::InvalidDimensions(width, height))?;
        let size = padded_bpr
            .checked_mul(height as u64)
            .ok_or(RenderError::InvalidDimensions(width, height))?;
        let max_buf = device.limits().max_buffer_size;
        if size > max_buf {
            return Err(RenderError::BufferTooLarge(size, max_buf));
        }
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("staging-readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        Ok(Self {
            width,
            height,
            padded_bpr: padded_bpr as u32,
            unpadded_bpr: unpadded_bpr as u32,
            buffer,
            targets: None,
        })
    }

    fn ensure_targets_and_buf(&mut self, device: &wgpu::Device, samples: u32) -> (&FrameTargets, &wgpu::Buffer) {
        let needs_rebuild = match &self.targets {
            Some(t) => t.width != self.width || t.height != self.height || t.samples != samples,
            None => true,
        };
        if needs_rebuild {
            self.targets = Some(FrameTargets::new(device, self.width, self.height, samples));
        }
        (self.targets.as_ref().unwrap(), &self.buffer)
    }
}

pub struct Viewport {
    pub width: u32,
    pub height: u32,
    pub camera: CameraState,
    pub mode: RenderMode,
    pub show_grid: bool,
    pub node_state: NodeRenderState,
    ring_settled: StagingRing,
    ring_interactive: StagingRing,
    uniform_buf: wgpu::Buffer,
    uniform_capacity: usize,
    bind_group: wgpu::BindGroup,
    interactive_w: u32,
    interactive_h: u32,
    pub next_frame_seq: u64,
}

const INITIAL_UNIFORM_SLOTS: usize = 64;

fn align_up(value: u64, alignment: u64) -> u64 {
    let a = alignment.max(1);
    value.div_ceil(a) * a
}

impl Viewport {
    pub fn new(renderer: &HeadlessRenderer, width: u32, height: u32, extent: f64) -> Self {
        let device = &renderer.device;
        let max_dim = max_allowed_dim(device);
        let w = width.clamp(16, max_dim);
        let h = height.clamp(16, max_dim);
        let iw = ((w as f32 * 0.75).round() as u32).clamp(16, max_dim);
        let ih = ((h as f32 * 0.75).round() as u32).clamp(16, max_dim);
        let slot_size = renderer.uniform_stride;
        let uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vp-uniforms"),
            size: slot_size * INITIAL_UNIFORM_SLOTS as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vp-uniform-bg"),
            layout: &renderer.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &uniform_buf,
                    offset: 0,
                    size: std::num::NonZeroU64::new(std::mem::size_of::<Uniforms>() as u64),
                }),
            }],
        });
        let ring_settled = StagingRing::new(device, w, h)
            .expect("clamped viewport settled staging ring");
        let ring_interactive = StagingRing::new(device, iw, ih)
            .expect("clamped viewport interactive staging ring");
        Self {
            width: w,
            height: h,
            camera: CameraState::from_extent(extent),
            mode: RenderMode::Edges,
            show_grid: false,
            node_state: NodeRenderState::default(),
            ring_settled,
            ring_interactive,
            uniform_buf,
            uniform_capacity: INITIAL_UNIFORM_SLOTS,
            bind_group,
            interactive_w: iw,
            interactive_h: ih,
            next_frame_seq: 1,
        }
    }

    fn ensure_uniform_capacity(&mut self, renderer: &HeadlessRenderer, needed: usize) -> Result<()> {
        if needed <= self.uniform_capacity {
            return Ok(());
        }
        let next_cap = needed.next_power_of_two().max(INITIAL_UNIFORM_SLOTS);
        let size = renderer
            .uniform_stride
            .checked_mul(next_cap as u64)
            .ok_or(RenderError::BufferTooLarge(u64::MAX, renderer.device.limits().max_buffer_size))?;
        let max_buf = renderer.device.limits().max_buffer_size;
        if size > max_buf {
            return Err(RenderError::BufferTooLarge(size, max_buf));
        }
        let buf = renderer.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("vp-uniforms"),
            size,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bg = renderer.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("vp-uniform-bg"),
            layout: &renderer.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer: &buf,
                    offset: 0,
                    size: std::num::NonZeroU64::new(std::mem::size_of::<Uniforms>() as u64),
                }),
            }],
        });
        self.uniform_buf = buf;
        self.bind_group = bg;
        self.uniform_capacity = next_cap;
        Ok(())
    }

    pub fn resize(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let max_dim = max_allowed_dim(device);
        let w = width.clamp(16, max_dim);
        let h = height.clamp(16, max_dim);
        if w != self.width || h != self.height {
            if let Ok(ring) = StagingRing::new(device, w, h) {
                self.width = w;
                self.height = h;
                self.ring_settled = ring;
            }
        }
    }

    fn ensure_interactive_ring(&mut self, device: &wgpu::Device, iw: u32, ih: u32) -> Result<()> {
        if iw != self.interactive_w || ih != self.interactive_h {
            let ring = StagingRing::new(device, iw, ih)?;
            self.interactive_w = iw;
            self.interactive_h = ih;
            self.ring_interactive = ring;
        }
        Ok(())
    }
}

pub struct HeadlessRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipelines_msaa: PipelineSet,
    pipelines_1x: PipelineSet,
    bind_group_layout: wgpu::BindGroupLayout,
    uniform_stride: u64,
    pub settled_msaa_samples: u32,
    pub adapter_name: String,
    pub backend: String,
    pub is_software: bool,
}

const SHADER: &str = r#"
struct Uniforms {
    view_proj: mat4x4<f32>,
    eye: vec4<f32>,
    params: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> u: Uniforms;

struct TriIn {
    @location(0) pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec3<f32>,
};

struct TriOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) world_n: vec3<f32>,
    @location(2) color: vec3<f32>,
};

@vertex
fn vs_tri(in: TriIn) -> TriOut {
    var out: TriOut;
    out.clip_pos = u.view_proj * vec4<f32>(in.pos, 1.0);
    out.world_pos = in.pos;
    out.world_n = in.normal;
    out.color = in.color;
    return out;
}

@fragment
fn fs_tri(in: TriOut, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    var n = normalize(in.world_n);
    if (!front) {
        n = -n;
    }
    let v = normalize(u.eye.xyz - in.world_pos);
    let key_dir = normalize(vec3<f32>(0.55, -0.45, 0.70));
    let fill_dir = normalize(vec3<f32>(-0.60, 0.50, 0.25));

    let up_dot = select(n.z, n.y, u.params.y > 0.5);
    let hemi = 0.28 + 0.14 * up_dot;
    let key = max(dot(n, key_dir), 0.0) * 0.72;
    let fill = max(dot(n, fill_dir), 0.0) * 0.24;
    let h = normalize(key_dir + v);
    let spec = pow(max(dot(n, h), 0.0), 32.0) * 0.20;

    let lit = in.color * (hemi + key + fill) + vec3<f32>(spec);
    return vec4<f32>(clamp(lit, vec3<f32>(0.0), vec3<f32>(1.0)), u.params.x);
}

struct ColorIn {
    @location(0) pos: vec3<f32>,
    @location(1) color: vec3<f32>,
};

struct ColorOut {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) color: vec3<f32>,
};

@vertex
fn vs_color(in: ColorIn) -> ColorOut {
    var out: ColorOut;
    out.clip_pos = u.view_proj * vec4<f32>(in.pos, 1.0);
    out.color = in.color;
    return out;
}

@fragment
fn fs_color(in: ColorOut) -> @location(0) vec4<f32> {
    return vec4<f32>(in.color, 1.0);
}
"#;

const MSAA_SAMPLES: u32 = 4;

fn build_pipelines(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    sample_count: u32,
) -> PipelineSet {
    let color_format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let depth_format = wgpu::TextureFormat::Depth32Float;

    let tri_opaque = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("tri-opaque"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_tri"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<TriVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3],
            })],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_tri"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: wgpu::DepthBiasState {
                constant: 2,
                slope_scale: 1.5,
                clamp: 0.0,
            },
        }),
        multisample: wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    });

    let tri_xray = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("tri-xray"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_tri"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<TriVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3],
            })],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_tri"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    });

    let line = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("line-pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_color"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<ColorVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
            })],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_color"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::LineList,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: Some(false),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    });

    let point = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("point-pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_color"),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<ColorVertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3],
            })],
            compilation_options: Default::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_color"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: None,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: Default::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::PointList,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::LessEqual),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview_mask: None,
        cache: None,
    });

    PipelineSet {
        tri_opaque,
        tri_xray,
        line,
        point,
    }
}

fn build_grid_vertices(extent: f64, up: UpAxis, floor_offset: f32) -> Vec<ColorVertex> {
    let half = (extent * 1.2) as f32;
    let steps = 10i32;
    let step = half / steps as f32;
    let grid_col = [0.60, 0.63, 0.68];
    let axis_x = [0.78, 0.20, 0.20];
    let axis_2 = [0.20, 0.62, 0.28];
    let mut out = Vec::new();
    for i in -steps..=steps {
        let p = i as f32 * step;
        let c1 = if i == 0 { axis_x } else { grid_col };
        let c2 = if i == 0 { axis_2 } else { grid_col };
        match up {
            UpAxis::Z => {
                out.push(ColorVertex { pos: [-half, p, floor_offset], color: c1 });
                out.push(ColorVertex { pos: [half, p, floor_offset], color: c1 });
                out.push(ColorVertex { pos: [p, -half, floor_offset], color: c2 });
                out.push(ColorVertex { pos: [p, half, floor_offset], color: c2 });
            }
            UpAxis::Y => {
                out.push(ColorVertex { pos: [-half, floor_offset, p], color: c1 });
                out.push(ColorVertex { pos: [half, floor_offset, p], color: c1 });
                out.push(ColorVertex { pos: [p, floor_offset, -half], color: c2 });
                out.push(ColorVertex { pos: [p, floor_offset, half], color: c2 });
            }
        }
    }
    out
}

impl HeadlessRenderer {
    pub fn new() -> Result<Self> {
        pollster::block_on(Self::new_async())
    }

    async fn new_async() -> Result<Self> {
        let instance =
            wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = match instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
                apply_limit_buckets: false,
            })
            .await
        {
            Ok(a) => a,
            Err(_) => instance
                .request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::LowPower,
                    compatible_surface: None,
                    force_fallback_adapter: true,
                    apply_limit_buckets: false,
                })
                .await
                .map_err(|e| RenderError::NoAdapter(e.to_string()))?,
        };

        let info = adapter.get_info();
        let is_software = matches!(info.device_type, wgpu::DeviceType::Cpu);

        let color_msaa = adapter
            .get_texture_format_features(wgpu::TextureFormat::Rgba8UnormSrgb)
            .flags
            .contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4);
        let depth_msaa = adapter
            .get_texture_format_features(wgpu::TextureFormat::Depth32Float)
            .flags
            .contains(wgpu::TextureFormatFeatureFlags::MULTISAMPLE_X4);
        let settled_msaa_samples = if !is_software && color_msaa && depth_msaa {
            MSAA_SAMPLES
        } else {
            1
        };

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("partscope-headless"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                default_queue: wgpu::QueueDescriptor { label: None },
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
                memory_hints: wgpu::MemoryHints::Performance,
                trace: wgpu::Trace::Off,
            })
            .await
            .map_err(|e| RenderError::Device(e.to_string()))?;

        device.on_uncaptured_error(Arc::new(|err| {
            eprintln!("partscope-render uncaptured wgpu error: {err}");
        }));

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("partscope-shader"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });

        let uniform_stride = align_up(
            std::mem::size_of::<Uniforms>() as u64,
            device.limits().min_uniform_buffer_offset_alignment as u64,
        );

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("uniform-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: std::num::NonZeroU64::new(
                        std::mem::size_of::<Uniforms>() as u64,
                    ),
                },
                count: None,
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("partscope-pl"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        let pipelines_1x = build_pipelines(&device, &pipeline_layout, &shader, 1);
        let pipelines_msaa = if settled_msaa_samples > 1 {
            build_pipelines(&device, &pipeline_layout, &shader, settled_msaa_samples)
        } else {
            build_pipelines(&device, &pipeline_layout, &shader, 1)
        };

        Ok(Self {
            device,
            queue,
            pipelines_msaa,
            pipelines_1x,
            bind_group_layout,
            uniform_stride,
            settled_msaa_samples,
            adapter_name: info.name,
            backend: format!("{:?}", info.backend),
            is_software,
        })
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn max_texture_dimension(&self) -> u32 {
        max_allowed_dim(&self.device)
    }

    fn create_vertex_buffer<T: Pod>(&self, label: &str, items: &[T]) -> Result<wgpu::Buffer> {
        let bytes: &[u8] = bytemuck::cast_slice(items);
        let max_buf = self.device.limits().max_buffer_size;
        let len = bytes.len() as u64;
        if len > max_buf {
            return Err(RenderError::BufferTooLarge(len, max_buf));
        }
        Ok(self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytes,
                usage: wgpu::BufferUsages::VERTEX,
            }))
    }

    pub fn upload_scene(&self, upload: SceneUpload<'_>) -> Result<GpuScene> {
        self.upload_nodes(&[NodeUpload {
            node_id: 1,
            file_id: 1,
            is_construction: false,
            positions: upload.positions,
            normals: upload.normals,
            indices: upload.indices,
            face_colors: upload.face_colors,
            vertex_colors: upload.vertex_colors,
            is_point_cloud: upload.is_point_cloud,
            edges: upload.edges,
        }])
    }

    pub fn upload_nodes(&self, uploads: &[NodeUpload<'_>]) -> Result<GpuScene> {
        let mut mn = DVec3::splat(f64::INFINITY);
        let mut mx = DVec3::splat(f64::NEG_INFINITY);
        for u in uploads {
            for p in u.positions {
                if p[0].is_finite() && p[1].is_finite() && p[2].is_finite() {
                    let v = DVec3::from_array(*p);
                    mn = mn.min(v);
                    mx = mx.max(v);
                }
            }
            for poly in u.edges {
                for p in poly {
                    if p[0].is_finite() && p[1].is_finite() && p[2].is_finite() {
                        let v = DVec3::from_array(*p);
                        mn = mn.min(v);
                        mx = mx.max(v);
                    }
                }
            }
        }
        let (origin, extent) = if mn.x.is_finite() {
            let o = (mn + mx) * 0.5;
            let e = (mx - mn).length().max(1.0);
            if o.is_finite() && e.is_finite() {
                (o, e)
            } else {
                (DVec3::ZERO, 1.0)
            }
        } else {
            return Err(RenderError::EmptyMesh);
        };

        let edge_col = [0.08, 0.10, 0.14];
        let mut min_z = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut gpu_nodes = Vec::with_capacity(uploads.len());

        for u in uploads {
            if u.indices.is_empty() && u.edges.is_empty() && !u.is_point_cloud {
                continue;
            }
            if u.is_point_cloud && u.positions.is_empty() {
                continue;
            }
            let rebased = rebase_positions(u.positions, origin);
            for p in &rebased {
                if p[2].is_finite() {
                    min_z = min_z.min(p[2]);
                }
                if p[1].is_finite() {
                    min_y = min_y.min(p[1]);
                }
            }

            let (tri_buf, tri_count) = if !u.is_point_cloud && !u.indices.is_empty() {
                let tc = u.indices.len() / 3;
                let mut verts = Vec::with_capacity(tc.saturating_mul(3));
                for ti in 0..tc {
                    let raw_c = u
                        .face_colors
                        .get(ti)
                        .copied()
                        .unwrap_or([0.68, 0.74, 0.80]);
                    let color = [
                        if raw_c[0].is_finite() { raw_c[0].clamp(0.0, 1.0) } else { 0.68 },
                        if raw_c[1].is_finite() { raw_c[1].clamp(0.0, 1.0) } else { 0.74 },
                        if raw_c[2].is_finite() { raw_c[2].clamp(0.0, 1.0) } else { 0.80 },
                    ];
                    let (i0, i1, i2) = (
                        u.indices[ti * 3] as usize,
                        u.indices[ti * 3 + 1] as usize,
                        u.indices[ti * 3 + 2] as usize,
                    );
                    let (Some(&p0), Some(&p1), Some(&p2)) =
                        (rebased.get(i0), rebased.get(i1), rebased.get(i2))
                    else {
                        continue;
                    };
                    if !p0.iter().all(|v| v.is_finite())
                        || !p1.iter().all(|v| v.is_finite())
                        || !p2.iter().all(|v| v.is_finite())
                    {
                        continue;
                    }
                    for (idx, pos) in [(i0, p0), (i1, p1), (i2, p2)] {
                        let n = u.normals.get(idx).copied().unwrap_or([0.0, 0.0, 1.0]);
                        let nf = if n.iter().all(|v| v.is_finite()) {
                            [n[0] as f32, n[1] as f32, n[2] as f32]
                        } else {
                            [0.0, 0.0, 1.0]
                        };
                        verts.push(TriVertex {
                            pos,
                            normal: nf,
                            color,
                        });
                    }
                }
                if verts.is_empty() {
                    (None, 0)
                } else {
                    let count = u32::try_from(verts.len()).map_err(|_| {
                        RenderError::BufferTooLarge(verts.len() as u64, u32::MAX as u64)
                    })?;
                    let buf = self.create_vertex_buffer("scene-tri-vb", &verts)?;
                    (Some(buf), count)
                }
            } else {
                (None, 0)
            };

            let mut line_verts = Vec::new();
            for poly in u.edges {
                for win in poly.windows(2) {
                    if !win[0].iter().all(|v| v.is_finite())
                        || !win[1].iter().all(|v| v.is_finite())
                    {
                        continue;
                    }
                    let a = DVec3::from_array(win[0]) - origin;
                    let b = DVec3::from_array(win[1]) - origin;
                    let af = [a.x as f32, a.y as f32, a.z as f32];
                    let bf = [b.x as f32, b.y as f32, b.z as f32];
                    if !af.iter().all(|v| v.is_finite()) || !bf.iter().all(|v| v.is_finite()) {
                        continue;
                    }
                    line_verts.push(ColorVertex {
                        pos: af,
                        color: edge_col,
                    });
                    line_verts.push(ColorVertex {
                        pos: bf,
                        color: edge_col,
                    });
                }
            }
            let (edge_buf, edge_count) = if !line_verts.is_empty() {
                let count = u32::try_from(line_verts.len()).map_err(|_| {
                    RenderError::BufferTooLarge(line_verts.len() as u64, u32::MAX as u64)
                })?;
                let buf = self.create_vertex_buffer("scene-edge-vb", &line_verts)?;
                (Some(buf), count)
            } else {
                (None, 0)
            };

            let (point_buf, point_count) = if u.is_point_cloud && !rebased.is_empty() {
                let pverts: Vec<ColorVertex> = rebased
                    .iter()
                    .enumerate()
                    .filter(|(_, p)| p.iter().all(|v| v.is_finite()))
                    .map(|(i, &pos)| {
                        let raw_c = u
                            .vertex_colors
                            .and_then(|vc| vc.get(i).copied())
                            .unwrap_or([0.2, 0.55, 0.85]);
                        ColorVertex {
                            pos,
                            color: [
                                if raw_c[0].is_finite() { raw_c[0].clamp(0.0, 1.0) } else { 0.2 },
                                if raw_c[1].is_finite() { raw_c[1].clamp(0.0, 1.0) } else { 0.55 },
                                if raw_c[2].is_finite() { raw_c[2].clamp(0.0, 1.0) } else { 0.85 },
                            ],
                        }
                    })
                    .collect();
                if pverts.is_empty() {
                    (None, 0)
                } else {
                    let count = u32::try_from(pverts.len()).map_err(|_| {
                        RenderError::BufferTooLarge(pverts.len() as u64, u32::MAX as u64)
                    })?;
                    let buf = self.create_vertex_buffer("scene-point-vb", &pverts)?;
                    (Some(buf), count)
                }
            } else {
                (None, 0)
            };

            if tri_buf.is_none() && edge_buf.is_none() && point_buf.is_none() {
                continue;
            }
            gpu_nodes.push(GpuNode {
                node_id: u.node_id,
                file_id: u.file_id,
                is_construction: u.is_construction,
                tri_buf,
                tri_count,
                edge_buf,
                edge_count,
                point_buf,
                point_count,
            });
        }

        if gpu_nodes.is_empty() {
            return Err(RenderError::EmptyMesh);
        }

        let floor_z = if min_z.is_finite() { min_z } else { 0.0 };
        let floor_y = if min_y.is_finite() { min_y } else { 0.0 };
        let gz = build_grid_vertices(extent, UpAxis::Z, floor_z);
        let gy = build_grid_vertices(extent, UpAxis::Y, floor_y);
        let grid_count = gz.len() as u32;
        let grid_buf_z = self.create_vertex_buffer("grid-z", &gz)?;
        let grid_buf_y = self.create_vertex_buffer("grid-y", &gy)?;

        Ok(GpuScene {
            nodes: gpu_nodes,
            grid_buf_z,
            grid_buf_y,
            grid_count,
            origin,
            extent,
        })
    }

    pub fn render_viewport_frame(
        &self,
        scene: &GpuScene,
        vp: &mut Viewport,
        quality: RenderQuality,
        interactive_scale: f32,
    ) -> Result<EncodedFrame> {
        let t0 = Instant::now();
        let max_dim = max_allowed_dim(&self.device);
        let (rw, rh, samples, format) = match quality {
            RenderQuality::Interactive => {
                let cap = if self.is_software { 0.5 } else { 1.0 };
                let scale = if interactive_scale.is_finite() {
                    interactive_scale.clamp(0.25, cap)
                } else {
                    cap.min(0.75)
                };
                let iw = ((vp.width as f32 * scale).round() as u32).clamp(16, max_dim);
                let ih = ((vp.height as f32 * scale).round() as u32).clamp(16, max_dim);
                vp.ensure_interactive_ring(&self.device, iw, ih)?;
                (iw, ih, 1, EncodedFormat::Jpeg)
            }
            RenderQuality::Settled => (
                vp.width,
                vp.height,
                self.settled_msaa_samples,
                EncodedFormat::Png,
            ),
        };

        let needed_slots = {
            let mut seen = HashSet::<u16>::new();
            seen.insert(1000);
            for node in &scene.nodes {
                if !vp.node_state.is_visible(node.node_id, node.is_construction) {
                    continue;
                }
                let op = vp.node_state.node_opacity(node.node_id);
                let eff_alpha = if vp.mode == RenderMode::Xray {
                    0.35 * op
                } else {
                    op
                };
                seen.insert((eff_alpha.clamp(0.0, 1.0) * 1000.0).round() as u16);
            }
            seen.len()
        };
        vp.ensure_uniform_capacity(self, needed_slots)?;

        let rgba = self.render_rgba(
            scene,
            &vp.camera,
            vp.mode,
            vp.show_grid,
            &vp.node_state,
            rw,
            rh,
            samples,
            Some((&vp.uniform_buf, &vp.bind_group)),
            match quality {
                RenderQuality::Interactive => &mut vp.ring_interactive,
                RenderQuality::Settled => &mut vp.ring_settled,
            },
        )?;

        let bytes = match format {
            EncodedFormat::Png => {
                let mut out = Vec::new();
                PngEncoder::new(&mut out).write_image(&rgba, rw, rh, ColorType::Rgba8.into())?;
                out
            }
            EncodedFormat::Jpeg => {
                let mut rgb = Vec::with_capacity((rw as usize) * (rh as usize) * 3);
                for p in rgba.chunks_exact(4) {
                    rgb.push(p[0]);
                    rgb.push(p[1]);
                    rgb.push(p[2]);
                }
                let mut out = Vec::new();
                JpegEncoder::new_with_quality(&mut out, 82)
                    .write_image(&rgb, rw, rh, ColorType::Rgb8.into())?;
                out
            }
        };

        Ok(EncodedFrame {
            width: rw,
            height: rh,
            quality,
            format,
            bytes,
            render_ms: t0.elapsed().as_secs_f32() * 1000.0,
        })
    }

    pub fn save_snapshot_png(
        &self,
        scene: &GpuScene,
        camera: &CameraState,
        mode: RenderMode,
        show_grid: bool,
        width: u32,
        height: u32,
        path: &Path,
    ) -> Result<()> {
        self.save_snapshot_png_with_state(
            scene,
            camera,
            mode,
            show_grid,
            &NodeRenderState::default(),
            width,
            height,
            path,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_snapshot_png_with_state(
        &self,
        scene: &GpuScene,
        camera: &CameraState,
        mode: RenderMode,
        show_grid: bool,
        node_state: &NodeRenderState,
        width: u32,
        height: u32,
        path: &Path,
    ) -> Result<()> {
        if width == 0 || height == 0 {
            return Err(RenderError::InvalidDimensions(width, height));
        }
        let max_dim = max_allowed_dim(&self.device);
        let w = width.clamp(1, max_dim);
        let h = height.clamp(1, max_dim);
        let mut ring = StagingRing::new(&self.device, w, h)?;
        let rgba = self.render_rgba(
            scene,
            camera,
            mode,
            show_grid,
            node_state,
            w,
            h,
            self.settled_msaa_samples,
            None,
            &mut ring,
        )?;
        let mut out = Vec::new();
        PngEncoder::new(&mut out).write_image(&rgba, w, h, ColorType::Rgba8.into())?;
        atomic_write_file(path, &out)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn render_rgba(
        &self,
        scene: &GpuScene,
        camera: &CameraState,
        mode: RenderMode,
        show_grid: bool,
        node_state: &NodeRenderState,
        width: u32,
        height: u32,
        samples: u32,
        shared_uniform: Option<(&wgpu::Buffer, &wgpu::BindGroup)>,
        ring: &mut StagingRing,
    ) -> Result<Vec<u8>> {
        if width == 0 || height == 0 || width != ring.width || height != ring.height {
            return Err(RenderError::InvalidDimensions(width, height));
        }
        let mut safe_cam = camera.clone();
        safe_cam.sanitize();
        let (view_proj, eye) = safe_cam.matrices(width, height);
        let vp_arr = view_proj.to_cols_array_2d();
        let eye_arr = [eye.x, eye.y, eye.z, 1.0];
        let up_flag = if safe_cam.up_axis == UpAxis::Y { 1.0 } else { 0.0 };
        let stride = self.uniform_stride as usize;
        let base_uniform = Uniforms {
            view_proj: vp_arr,
            eye: eye_arr,
            params: [1.0, up_flag, 0.0, 0.0],
        };
        let u_bytes = bytemuck::bytes_of(&base_uniform);

        // Deduplicate dynamic uniform slots by quantized effective alpha so large
        // assemblies of opaque parts share slot 0 instead of allocating one slot per node.
        let mut alpha_slots: HashMap<u16, u32> = HashMap::new();
        alpha_slots.insert(1000, 0);
        let mut slot_alphas: Vec<f32> = vec![1.0];

        let mut node_draw: Vec<(usize, u32, f32)> = Vec::new();
        for (i, node) in scene.nodes.iter().enumerate() {
            if !node_state.is_visible(node.node_id, node.is_construction) {
                continue;
            }
            let op = node_state.node_opacity(node.node_id);
            let eff_alpha = if mode == RenderMode::Xray {
                0.35 * op
            } else {
                op
            };
            let q = (eff_alpha.clamp(0.0, 1.0) * 1000.0).round() as u16;
            let dyn_off = if let Some(&existing) = alpha_slots.get(&q) {
                existing
            } else {
                let slot_idx = slot_alphas.len();
                let off_u64 = (slot_idx as u64)
                    .checked_mul(self.uniform_stride)
                    .ok_or(RenderError::BufferTooLarge(u64::MAX, self.device.limits().max_buffer_size))?;
                let off = u32::try_from(off_u64)
                    .map_err(|_| RenderError::BufferTooLarge(off_u64, u32::MAX as u64))?;
                alpha_slots.insert(q, off);
                slot_alphas.push(q as f32 / 1000.0);
                off
            };
            node_draw.push((i, dyn_off, eff_alpha));
        }

        let blob_len_u64 = (slot_alphas.len() as u64)
            .checked_mul(self.uniform_stride)
            .ok_or(RenderError::BufferTooLarge(u64::MAX, self.device.limits().max_buffer_size))?;
        let max_buf = self.device.limits().max_buffer_size;
        if blob_len_u64 > max_buf {
            return Err(RenderError::BufferTooLarge(blob_len_u64, max_buf));
        }
        let mut uniform_blob = vec![0u8; blob_len_u64 as usize];
        uniform_blob[..u_bytes.len()].copy_from_slice(u_bytes);
        for (slot_idx, &alpha) in slot_alphas.iter().enumerate().skip(1) {
            let slot_off = slot_idx * stride;
            let nu = Uniforms {
                view_proj: vp_arr,
                eye: eye_arr,
                params: [alpha, up_flag, 0.0, 0.0],
            };
            let nb = bytemuck::bytes_of(&nu);
            uniform_blob[slot_off..slot_off + nb.len()].copy_from_slice(nb);
        }

        let owned_uniform;
        let bind_group = if let Some((ubuf, bg)) = shared_uniform {
            self.queue.write_buffer(ubuf, 0, &uniform_blob);
            bg
        } else {
            let ubuf = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("uniforms"),
                    contents: &uniform_blob,
                    usage: wgpu::BufferUsages::UNIFORM,
                });
            owned_uniform = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("uniform-bg"),
                layout: &self.bind_group_layout,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: &ubuf,
                        offset: 0,
                        size: std::num::NonZeroU64::new(std::mem::size_of::<Uniforms>() as u64),
                    }),
                }],
            });
            &owned_uniform
        };

        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let padded_bpr = ring.padded_bpr;
        let unpadded_bpr = ring.unpadded_bpr;
        let (targets, staging_buf) = ring.ensure_targets_and_buf(&self.device, samples);
        let pipes = if samples > 1 {
            &self.pipelines_msaa
        } else {
            &self.pipelines_1x
        };

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("vp-encoder"),
            });
        {
            let (color_view, resolve_target) = if let Some(ref mv) = targets.msaa_view {
                (mv, Some(&targets.target_view))
            } else {
                (&targets.target_view, None)
            };
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("main-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    depth_slice: None,
                    resolve_target,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.94,
                            g: 0.95,
                            b: 0.97,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &targets.depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
                multiview_mask: None,
            });
            pass.set_bind_group(0, bind_group, &[0]);

            if show_grid {
                pass.set_pipeline(&pipes.line);
                let gbuf = match safe_cam.up_axis {
                    UpAxis::Z => &scene.grid_buf_z,
                    UpAxis::Y => &scene.grid_buf_y,
                };
                pass.set_vertex_buffer(0, gbuf.slice(..));
                pass.draw(0..scene.grid_count, 0..1);
            }

            // Visible point clouds
            for &(idx, dyn_off, _) in &node_draw {
                if let Some(pb) = &scene.nodes[idx].point_buf {
                    pass.set_bind_group(0, bind_group, &[dyn_off]);
                    pass.set_pipeline(&pipes.point);
                    pass.set_vertex_buffer(0, pb.slice(..));
                    pass.draw(0..scene.nodes[idx].point_count, 0..1);
                }
            }

            // Pass 1: opaque triangles (depth write ON)
            if matches!(mode, RenderMode::Shaded | RenderMode::Edges) {
                pass.set_pipeline(&pipes.tri_opaque);
                for &(idx, dyn_off, eff_alpha) in &node_draw {
                    if eff_alpha >= 0.99 {
                        if let Some(tb) = &scene.nodes[idx].tri_buf {
                            pass.set_bind_group(0, bind_group, &[dyn_off]);
                            pass.set_vertex_buffer(0, tb.slice(..));
                            pass.draw(0..scene.nodes[idx].tri_count, 0..1);
                        }
                    }
                }
            }

            // Pass 2: translucent triangles (X-ray or per-node opacity < 0.99, depth write OFF)
            if mode != RenderMode::Wireframe {
                pass.set_pipeline(&pipes.tri_xray);
                for &(idx, dyn_off, eff_alpha) in &node_draw {
                    if eff_alpha < 0.99 {
                        if let Some(tb) = &scene.nodes[idx].tri_buf {
                            pass.set_bind_group(0, bind_group, &[dyn_off]);
                            pass.set_vertex_buffer(0, tb.slice(..));
                            pass.draw(0..scene.nodes[idx].tri_count, 0..1);
                        }
                    }
                }
            }

            // Visible feature/wireframe edges
            if matches!(mode, RenderMode::Edges | RenderMode::Wireframe | RenderMode::Xray) {
                pass.set_pipeline(&pipes.line);
                for &(idx, dyn_off, _) in &node_draw {
                    if let Some(eb) = &scene.nodes[idx].edge_buf {
                        pass.set_bind_group(0, bind_group, &[dyn_off]);
                        pass.set_vertex_buffer(0, eb.slice(..));
                        pass.draw(0..scene.nodes[idx].edge_count, 0..1);
                    }
                }
            }
        }
        let target_tex = &targets._target_tex;
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: target_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: staging_buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(height),
                },
            },
            size,
        );
        self.queue.submit(Some(encoder.finish()));

        let slice = staging_buf.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        rx.recv()
            .map_err(|e| RenderError::Map(e.to_string()))?
            .map_err(|e| RenderError::Map(format!("{e:?}")))?;

        let mapped = slice
            .get_mapped_range()
            .map_err(|e| RenderError::Map(format!("{e:?}")))?;
        let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
        for row in 0..height {
            let start = (row as usize) * (padded_bpr as usize);
            let end = start + (unpadded_bpr as usize);
            rgba.extend_from_slice(&mapped[start..end]);
        }
        drop(mapped);
        staging_buf.unmap();
        Ok(rgba)
    }

    /// One-shot render helper for offscreen PNG/JPEG output and pixel tests.
    pub fn render_to_files(
        &self,
        input: RenderInput<'_>,
        width: u32,
        height: u32,
        png_path: &Path,
        jpeg_path: &Path,
    ) -> Result<RenderStats> {
        if width == 0 || height == 0 {
            return Err(RenderError::InvalidDimensions(width, height));
        }
        let max_dim = max_allowed_dim(&self.device);
        let w = width.clamp(1, max_dim);
        let h = height.clamp(1, max_dim);
        let scene = self.upload_scene(SceneUpload {
            positions: input.positions,
            normals: input.normals,
            indices: input.indices,
            face_colors: input.face_colors,
            vertex_colors: None,
            is_point_cloud: false,
            edges: input.edges,
        })?;
        let camera = CameraState::from_extent(scene.extent);
        let mut ring = StagingRing::new(&self.device, w, h)?;

        let t_render = Instant::now();
        let rgba = self.render_rgba(
            &scene,
            &camera,
            RenderMode::Edges,
            false,
            &NodeRenderState::default(),
            w,
            h,
            self.settled_msaa_samples,
            None,
            &mut ring,
        )?;
        let total_ms = t_render.elapsed().as_secs_f64() * 1000.0;

        let t_png = Instant::now();
        let mut png_bytes_vec = Vec::new();
        PngEncoder::new(&mut png_bytes_vec).write_image(&rgba, w, h, ColorType::Rgba8.into())?;
        atomic_write_file(png_path, &png_bytes_vec)?;
        let png_ms = t_png.elapsed().as_secs_f64() * 1000.0;

        let t_jpg = Instant::now();
        let mut rgb = Vec::with_capacity((w as usize) * (h as usize) * 3);
        for p in rgba.chunks_exact(4) {
            rgb.push(p[0]);
            rgb.push(p[1]);
            rgb.push(p[2]);
        }
        let mut jpg_bytes_vec = Vec::new();
        JpegEncoder::new_with_quality(&mut jpg_bytes_vec, 82).write_image(
            &rgb,
            w,
            h,
            ColorType::Rgb8.into(),
        )?;
        atomic_write_file(jpeg_path, &jpg_bytes_vec)?;
        let jpeg_ms = t_jpg.elapsed().as_secs_f64() * 1000.0;

        Ok(RenderStats {
            adapter_name: self.adapter_name.clone(),
            backend: self.backend.clone(),
            is_software: self.is_software,
            width: w,
            height: h,
            msaa_samples: self.settled_msaa_samples,
            render_ms: total_ms,
            readback_ms: 0.0,
            png_ms,
            jpeg_ms,
            png_bytes: png_bytes_vec.len(),
            jpeg_bytes: jpg_bytes_vec.len(),
        })
    }
}

/// Computes the `f64` bbox center (`origin`) and diagonal length (`extent`) for rebasing.
pub fn compute_rebased_bounds(positions: &[[f64; 3]], edges: &[Vec<[f64; 3]>]) -> (DVec3, f64) {
    let mut mn = DVec3::splat(f64::INFINITY);
    let mut mx = DVec3::splat(f64::NEG_INFINITY);
    for p in positions {
        if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
            continue;
        }
        let v = DVec3::from_array(*p);
        mn = mn.min(v);
        mx = mx.max(v);
    }
    if !mn.x.is_finite() {
        for poly in edges {
            for p in poly {
                if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
                    continue;
                }
                let v = DVec3::from_array(*p);
                mn = mn.min(v);
                mx = mx.max(v);
            }
        }
    }
    if !mn.x.is_finite() {
        return (DVec3::ZERO, 1.0);
    }
    let origin = (mn + mx) * 0.5;
    let extent = (mx - mn).length().max(1.0);
    if !origin.is_finite() || !extent.is_finite() {
        return (DVec3::ZERO, 1.0);
    }
    (origin, extent)
}

/// Subtracts the `f64` scene origin before narrowing vertex positions to `f32` for GPU upload.
pub fn rebase_positions(positions: &[[f64; 3]], origin: DVec3) -> Vec<[f32; 3]> {
    positions
        .iter()
        .map(|p| {
            let v = DVec3::from_array(*p) - origin;
            [v.x as f32, v.y as f32, v.z as f32]
        })
        .collect()
}

/// Builds the Z-up right-handed isometric camera (`view_proj`, `eye`) for WebGPU `[0, 1]` NDC depth.
pub fn build_isometric_camera(extent: f64, width: u32, height: u32) -> (Mat4, Vec3) {
    CameraState::from_extent(extent).matrices(width, height)
}

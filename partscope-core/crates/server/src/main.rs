use partscope_kernel::{LoadOpts, LoadSummary, MeshBuffers, Topology, UnifiedKernel};
use partscope_proto::{
    write_binary_frame, write_json, Ack, AddFileRequest, CameraAction, CameraInputRequest,
    CancelRequest, CloseRequest, CreateViewportRequest, DestroyViewportRequest, ErrorMsg,
    FrameAckRequest, FrameMeta, FrameQuality, FrameReader, Hello, HelloAck, ImageFormat, MsgType,
    OpenRequest, Progress, RemoveFileRequest, RenderMode as ProtoRenderMode, ResizeViewportRequest,
    SaveSnapshotRequest, SceneNodeMeta, SceneOpened, SceneUpdated, SetRenderStateRequest,
    StreamEnd, UpAxis as ProtoUpAxis, ViewPreset as ProtoViewPreset, ViewportCreated,
    PROTOCOL_VERSION,
};
use partscope_render::{
    GpuScene, HeadlessRenderer, NodeUpload, RenderMode, RenderQuality, UpAxis, ViewPreset,
    Viewport,
};
use serde::de::DeserializeOwned;
use std::collections::{HashMap, HashSet};
#[cfg(unix)]
use std::fs;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{FileTypeExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const SETTLE_DELAY: Duration = Duration::from_millis(120);
const FRAME_ACK_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_IN_FLIGHT: usize = 2;

struct LoadedPart {
    node_id: u32,
    is_construction: bool,
    mesh: MeshBuffers,
}

struct LoadedFile {
    file_id: u32,
    #[allow(dead_code)]
    path: String,
    nodes: Vec<SceneNodeMeta>,
    parts: Vec<LoadedPart>,
    triangle_count: usize,
    face_count: usize,
    bbox_min: Option<[f64; 3]>,
    bbox_max: Option<[f64; 3]>,
}

struct SceneEntry {
    files: Vec<LoadedFile>,
    next_file_id: u32,
    next_node_id: u32,
    gpu: GpuScene,
}

impl SceneEntry {
    fn total_bbox(&self) -> (Option<[f64; 3]>, Option<[f64; 3]>) {
        let mut mn = [f64::INFINITY; 3];
        let mut mx = [f64::NEG_INFINITY; 3];
        let mut found = false;
        for f in &self.files {
            if let (Some(a), Some(b)) = (f.bbox_min, f.bbox_max) {
                found = true;
                for k in 0..3 {
                    mn[k] = mn[k].min(a[k]);
                    mx[k] = mx[k].max(b[k]);
                }
            }
        }
        if found {
            (Some(mn), Some(mx))
        } else {
            (None, None)
        }
    }

    fn total_triangles(&self) -> usize {
        self.files.iter().map(|f| f.triangle_count).sum()
    }

    fn total_faces(&self) -> usize {
        self.files.iter().map(|f| f.face_count).sum()
    }
}

fn part_properties(part: &partscope_kernel::ScenePart) -> Option<partscope_proto::PartProperties> {
    let mesh = &part.mesh;
    if mesh.topology != Topology::Triangles || mesh.indices.is_empty() {
        return None;
    }
    // Use the placed triangles so nonuniform scale and shear affect the surface area.
    let mut area_mm2 = 0.0;
    for tri in mesh.indices.chunks_exact(3) {
        let a = mesh.positions.get(tri[0] as usize)?;
        let b = mesh.positions.get(tri[1] as usize)?;
        let c = mesh.positions.get(tri[2] as usize)?;
        let [x, y, z] = std::array::from_fn(|i| b[i] - a[i]);
        let [u, v, w] = std::array::from_fn(|i| c[i] - a[i]);
        area_mm2 += 0.5 * (y*w-z*v).hypot(z*u-x*w).hypot(x*v-y*u);
    }
    area_mm2.is_finite().then(|| partscope_proto::PartProperties {
        area_mm2,
        volume_mm3: part.solid_mass.as_ref().map(|p| p.volume_mm3),
        center_mm: part.solid_mass.as_ref().map(|p| p.center_mm),
    })
}

fn apply_transform_f64(mesh: &mut MeshBuffers, m: [f64; 16], mass: &mut Option<partscope_kernel::SolidMass>) -> std::result::Result<(), String> {
    if !m.iter().all(|v| v.is_finite()) {
        return Err("transform_f64 contains non-finite value".into());
    }
    let tx_pt = |p: [f64; 3]| -> [f64; 3] {
        [
            m[0] * p[0] + m[4] * p[1] + m[8] * p[2] + m[12],
            m[1] * p[0] + m[5] * p[1] + m[9] * p[2] + m[13],
            m[2] * p[0] + m[6] * p[1] + m[10] * p[2] + m[14],
        ]
    };
    for p in &mut mesh.positions {
        *p = tx_pt(*p);
    }
    for poly in &mut mesh.edges {
        for p in &mut poly.positions {
            *p = tx_pt(*p);
        }
    }
    // Inverse-transpose of upper-left 3x3 for normals (falls back to 3x3 if singular).
    let a = [
        [m[0], m[4], m[8]],
        [m[1], m[5], m[9]],
        [m[2], m[6], m[10]],
    ];
    let det = a[0][0] * (a[1][1] * a[2][2] - a[1][2] * a[2][1])
        - a[0][1] * (a[1][0] * a[2][2] - a[1][2] * a[2][0])
        + a[0][2] * (a[1][0] * a[2][1] - a[1][1] * a[2][0]);
    if let Some(p) = mass {
        p.center_mm = tx_pt(p.center_mm);
        p.volume_mm3 *= det.abs();
        if p.volume_mm3 <= 0.0 || !p.volume_mm3.is_finite() || !p.center_mm.iter().all(|v| v.is_finite()) {
            *mass = None;
        }
    }
    let nm = if det.is_finite() && det.abs() > 1e-12 {
        let inv = 1.0 / det;
        [
            [
                (a[1][1] * a[2][2] - a[1][2] * a[2][1]) * inv,
                (a[1][2] * a[2][0] - a[1][0] * a[2][2]) * inv,
                (a[1][0] * a[2][1] - a[1][1] * a[2][0]) * inv,
            ],
            [
                (a[0][2] * a[2][1] - a[0][1] * a[2][2]) * inv,
                (a[0][0] * a[2][2] - a[0][2] * a[2][0]) * inv,
                (a[0][1] * a[2][0] - a[0][0] * a[2][1]) * inv,
            ],
            [
                (a[0][1] * a[1][2] - a[0][2] * a[1][1]) * inv,
                (a[0][2] * a[1][0] - a[0][0] * a[1][2]) * inv,
                (a[0][0] * a[1][1] - a[0][1] * a[1][0]) * inv,
            ],
        ]
    } else {
        a
    };
    for n in &mut mesh.normals {
        let nx = nm[0][0] * n[0] + nm[0][1] * n[1] + nm[0][2] * n[2];
        let ny = nm[1][0] * n[0] + nm[1][1] * n[1] + nm[1][2] * n[2];
        let nz = nm[2][0] * n[0] + nm[2][1] * n[1] + nm[2][2] * n[2];
        let len = (nx * nx + ny * ny + nz * nz).sqrt();
        if len.is_finite() && len > 1e-12 {
            *n = [nx / len, ny / len, nz / len];
        } else {
            *n = [0.0, 0.0, 1.0];
        }
    }
    Ok(())
}

fn build_loaded_file(
    file_id: u32,
    path: String,
    mut summary: LoadSummary,
    next_node_id: &mut u32,
    transform_f64: Option<[f64; 16]>,
) -> std::result::Result<LoadedFile, String> {
    if summary.parts.is_empty() {
        let stem = Path::new(&path)
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Part")
            .to_string();
        summary.parts.push(partscope_kernel::ScenePart {
            name: stem,
            color: None,
            is_construction: false,
            solid_mass: None,
            mesh: summary.mesh.clone(),
        });
    }

    let mut nodes: Vec<SceneNodeMeta> = Vec::new();
    let mut parts: Vec<LoadedPart> = Vec::new();
    let mut mn = [f64::INFINITY; 3];
    let mut mx = [f64::NEG_INFINITY; 3];
    let mut has_bbox = false;

    let parent_id = if summary.parts.len() > 1 {
        let root_id = *next_node_id;
        *next_node_id = next_node_id.saturating_add(1);
        let root_name = Path::new(&path)
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("File")
            .to_string();
        nodes.push(SceneNodeMeta {
            node_id: root_id,
            properties: None,
            parent_id: None,
            file_id,
            name: root_name,
            color: None,
            is_construction: false,
        });
        Some(root_id)
    } else {
        None
    };

    for mut sp in summary.parts {
        if let Some(m) = transform_f64 {
            apply_transform_f64(&mut sp.mesh, m, &mut sp.solid_mass)?;
        }
        if let Some((a, b)) = sp.mesh.bbox() {
            has_bbox = true;
            for k in 0..3 {
                mn[k] = mn[k].min(a[k]);
                mx[k] = mx[k].max(b[k]);
            }
        }
        let nid = *next_node_id;
        *next_node_id = next_node_id.saturating_add(1);
        nodes.push(SceneNodeMeta {
            node_id: nid,
            properties: part_properties(&sp),
            parent_id,
            file_id,
            name: sp.name,
            color: sp.color,
            is_construction: sp.is_construction,
        });
        parts.push(LoadedPart {
            node_id: nid,
            is_construction: sp.is_construction,
            mesh: sp.mesh,
        });
    }

    Ok(LoadedFile {
        file_id,
        path,
        nodes,
        parts,
        triangle_count: summary.mesh.triangle_count(),
        face_count: summary.face_count,
        bbox_min: if has_bbox { Some(mn) } else { summary.bbox_min },
        bbox_max: if has_bbox { Some(mx) } else { summary.bbox_max },
    })
}

fn upload_loaded_files(
    renderer: &HeadlessRenderer,
    files: &[LoadedFile],
) -> std::result::Result<GpuScene, String> {
    let mut edge_storage: Vec<Vec<Vec<[f64; 3]>>> = Vec::new();
    for f in files {
        for p in &f.parts {
            edge_storage.push(p.mesh.edges.iter().map(|e| e.positions.clone()).collect());
        }
    }
    let mut uploads: Vec<NodeUpload<'_>> = Vec::with_capacity(edge_storage.len());
    let mut ei = 0usize;
    for f in files {
        for p in &f.parts {
            let is_pc = p.mesh.topology == Topology::Points;
            uploads.push(NodeUpload {
                node_id: p.node_id,
                file_id: f.file_id,
                is_construction: p.is_construction,
                positions: &p.mesh.positions,
                normals: &p.mesh.normals,
                indices: &p.mesh.indices,
                face_colors: &p.mesh.face_colors,
                vertex_colors: p.mesh.vertex_colors.as_deref(),
                is_point_cloud: is_pc,
                edges: &edge_storage[ei],
            });
            ei += 1;
        }
    }
    let res = catch_unwind(AssertUnwindSafe(|| renderer.upload_nodes(&uploads)));
    match res {
        Ok(Ok(gpu)) => Ok(gpu),
        Ok(Err(e)) => Err(e.to_string()),
        Err(panic) => Err(format!("GPU upload panicked: {}", panic_message(panic))),
    }
}

struct ViewportEntry {
    scene_id: u32,
    vp: Viewport,
    interactive_scale: f32,
    in_flight: usize,
    last_acked_seq: u64,
    last_sent_at: Option<Instant>,
    dirty_interactive: bool,
    dirty_settled_at: Option<Instant>,
    last_req_id: u32,
}

impl ViewportEntry {
    fn expire_stale_in_flight(&mut self, now: Instant) {
        if self.in_flight > 0 {
            if let Some(sent_at) = self.last_sent_at {
                if now.saturating_duration_since(sent_at) >= FRAME_ACK_TIMEOUT {
                    self.in_flight = 0;
                    self.last_acked_seq = self.vp.next_frame_seq.saturating_sub(1);
                    self.last_sent_at = None;
                }
            }
        }
    }

    fn can_send_frame(&mut self, now: Instant) -> bool {
        self.expire_stale_in_flight(now);
        self.in_flight < MAX_IN_FLIGHT
    }
}

struct ServerState {
    renderer: HeadlessRenderer,
    next_scene_id: u32,
    next_viewport_id: u32,
    scenes: HashMap<u32, SceneEntry>,
    viewports: HashMap<u32, ViewportEntry>,
    hello_done: bool,
}

fn send_error<W: Write>(
    w: &mut W,
    req_id: u32,
    code: &str,
    message: impl Into<String>,
) -> partscope_proto::Result<()> {
    write_json(
        w,
        MsgType::Error,
        req_id,
        &ErrorMsg {
            code: code.into(),
            message: message.into(),
        },
    )
}

fn parse_json<T: DeserializeOwned>(payload: &[u8]) -> std::result::Result<T, String> {
    serde_json::from_slice(payload).map_err(|e| format!("invalid JSON payload: {e}"))
}

fn panic_message(p: Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = p.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = p.downcast_ref::<String>() {
        s.clone()
    } else {
        "internal panic".to_string()
    }
}

fn compute_pixel_dims(
    width: u32,
    height: u32,
    dpr: f32,
    max_dim: u32,
) -> std::result::Result<(u32, u32), String> {
    if !dpr.is_finite() || dpr <= 0.0 {
        return Err(format!("invalid dpr: {dpr}"));
    }
    if width == 0 || height == 0 {
        return Err(format!("invalid viewport dimensions: {width}x{height}"));
    }
    let scale = (dpr as f64).clamp(0.5, 4.0);
    let pw = ((width as f64) * scale).round();
    let ph = ((height as f64) * scale).round();
    if !pw.is_finite() || !ph.is_finite() {
        return Err("viewport pixel dimensions overflow".into());
    }
    let w = (pw.clamp(16.0, max_dim as f64)) as u32;
    let h = (ph.clamp(16.0, max_dim as f64)) as u32;
    Ok((w, h))
}

fn validate_snapshot_path(raw: &str) -> std::result::Result<PathBuf, String> {
    if raw.is_empty() || raw.contains('\0') {
        return Err("snapshot path is empty or contains NUL byte".into());
    }
    let p = PathBuf::from(raw);
    if p.file_name().is_none() {
        return Err("snapshot path must name a file".into());
    }
    let ext = p
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    if ext != "png" {
        return Err("snapshot path must end with .png".into());
    }
    Ok(p)
}

impl ServerState {
    fn new() -> std::result::Result<Self, String> {
        let renderer = HeadlessRenderer::new()
            .map_err(|e| format!("failed to initialize wgpu headless renderer: {e}"))?;
        Ok(Self {
            renderer,
            next_scene_id: 1,
            next_viewport_id: 1,
            scenes: HashMap::new(),
            viewports: HashMap::new(),
            hello_done: false,
        })
    }

    fn emit_frame<W: Write>(
        &mut self,
        w: &mut W,
        viewport_id: u32,
        quality: RenderQuality,
    ) -> partscope_proto::Result<()> {
        let Some(entry) = self.viewports.get_mut(&viewport_id) else {
            return Ok(());
        };
        let Some(scene) = self.scenes.get(&entry.scene_id) else {
            return Ok(());
        };
        let renderer = &self.renderer;
        let frame_res = catch_unwind(AssertUnwindSafe(|| {
            renderer.render_viewport_frame(
                &scene.gpu,
                &mut entry.vp,
                quality,
                entry.interactive_scale,
            )
        }));
        match frame_res {
            Ok(Ok(f)) => {
                let seq = entry.vp.next_frame_seq;
                entry.vp.next_frame_seq = entry.vp.next_frame_seq.saturating_add(1);
                entry.in_flight = entry.in_flight.saturating_add(1);
                entry.last_sent_at = Some(Instant::now());
                let meta = FrameMeta {
                    viewport_id,
                    frame_seq: seq,
                    width: f.width,
                    height: f.height,
                    quality: match f.quality {
                        RenderQuality::Interactive => FrameQuality::Interactive,
                        RenderQuality::Settled => FrameQuality::Settled,
                    },
                    format: match f.format {
                        partscope_render::EncodedFormat::Jpeg => ImageFormat::Jpeg,
                        partscope_render::EncodedFormat::Png => ImageFormat::Png,
                    },
                    render_ms: f.render_ms,
                    overlay_labels: Vec::new(),
                };
                write_binary_frame(w, entry.last_req_id, &meta, &f.bytes)?;
            }
            Ok(Err(e)) => {
                send_error(w, entry.last_req_id, "render_error", e.to_string())?;
            }
            Err(panic) => {
                send_error(
                    w,
                    entry.last_req_id,
                    "render_panic",
                    format!("renderer panicked: {}", panic_message(panic)),
                )?;
            }
        }
        Ok(())
    }

    fn request_settled_frame<W: Write>(
        &mut self,
        w: &mut W,
        viewport_id: u32,
        now: Instant,
    ) -> partscope_proto::Result<()> {
        let can_send = match self.viewports.get_mut(&viewport_id) {
            Some(entry) => {
                if entry.can_send_frame(now) {
                    entry.dirty_interactive = false;
                    entry.dirty_settled_at = None;
                    true
                } else {
                    // Coalesce bursty settled updates behind the in-flight frame cap.
                    entry.dirty_interactive = false;
                    entry.dirty_settled_at = Some(now);
                    false
                }
            }
            None => false,
        };
        if can_send {
            self.emit_frame(w, viewport_id, RenderQuality::Settled)?;
        }
        Ok(())
    }

    fn handle_packet<W: Write>(
        &mut self,
        w: &mut W,
        pkt: partscope_proto::RawPacket,
    ) -> partscope_proto::Result<()> {
        let req_id = pkt.request_id;
        let msg_type = match MsgType::try_from(pkt.msg_type) {
            Ok(m) => m,
            Err(e) => return send_error(w, req_id, "unknown_msg", e.to_string()),
        };

        if !self.hello_done && msg_type != MsgType::Hello {
            return send_error(
                w,
                req_id,
                "handshake_required",
                "send Hello before any other message",
            );
        }

        match msg_type {
            MsgType::Hello => {
                let req: Hello = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                if req.protocol_version != PROTOCOL_VERSION {
                    return send_error(
                        w,
                        req_id,
                        "version_mismatch",
                        format!(
                            "expected protocol_version={PROTOCOL_VERSION}, got {}",
                            req.protocol_version
                        ),
                    );
                }
                self.hello_done = true;
                let mut backends = Vec::new();
                #[cfg(feature = "ogeom")]
                backends.push("ogeom-0.27.0".into());
                #[cfg(feature = "cadrum")]
                backends.push("cadrum-0.9.3".into());
                backends.push("meshio".into());
                write_json(
                    w,
                    MsgType::HelloAck,
                    req_id,
                    &HelloAck {
                        protocol_version: PROTOCOL_VERSION,
                        server_version: env!("CARGO_PKG_VERSION").into(),
                        backends,
                        capabilities: vec!["binary_frame".into(), "offscreen_wgpu".into()],
                        gpu_adapter: self.renderer.adapter_name.clone(),
                        is_software: self.renderer.is_software,
                    },
                )?;
            }
            MsgType::Open => {
                let req: OpenRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                if req.path.is_empty() || req.path.contains('\0') {
                    return send_error(w, req_id, "invalid_path", "path is empty or contains NUL");
                }
                let _ = write_json(
                    w,
                    MsgType::Progress,
                    req_id,
                    &Progress {
                        done: 0,
                        total: 1,
                        stage: "loading".into(),
                    },
                );
                let opts = LoadOpts {
                    linear_deflection: req.linear_deflection,
                    angular_deflection: req.angular_deflection,
                };
                let load_res = catch_unwind(AssertUnwindSafe(|| {
                    UnifiedKernel.load_with_preference(
                        Path::new(&req.path),
                        opts,
                        req.preferred_backend.as_deref(),
                    )
                }));
                let summary = match load_res {
                    Ok(Ok(s)) => s,
                    Ok(Err(e)) => return send_error(w, req_id, "open_error", e.to_string()),
                    Err(panic) => {
                        return send_error(
                            w,
                            req_id,
                            "open_panic",
                            format!("kernel panicked: {}", panic_message(panic)),
                        );
                    }
                };
                let point_count = if summary.mesh.topology == Topology::Points {
                    summary.mesh.positions.len()
                } else {
                    0
                };
                let warnings = summary.warnings.clone();
                let backend = summary.backend.clone();
                let unit_reported = summary.unit_reported.clone();
                let solid_count = summary.solid_count;
                let shell_count = summary.shell_count;
                let edge_count = summary.edge_count;

                let mut next_node_id = 1u32;
                let loaded_file = match build_loaded_file(
                    1,
                    req.path.clone(),
                    summary,
                    &mut next_node_id,
                    None,
                ) {
                    Ok(lf) => lf,
                    Err(msg) => return send_error(w, req_id, "open_error", msg),
                };
                let files = vec![loaded_file];
                match upload_loaded_files(&self.renderer, &files) {
                    Ok(gpu) => {
                        let scene_id = self.next_scene_id;
                        self.next_scene_id = self.next_scene_id.saturating_add(1);
                        let nodes = files[0].nodes.clone();
                        let tri_count = files[0].triangle_count;
                        let face_count = files[0].face_count;
                        let (bbox_min, bbox_max) = (files[0].bbox_min, files[0].bbox_max);
                        self.scenes.insert(
                            scene_id,
                            SceneEntry {
                                files,
                                next_file_id: 2,
                                next_node_id,
                                gpu,
                            },
                        );
                        let opened = SceneOpened {
                            scene_id,
                            backend,
                            unit_reported,
                            solid_count,
                            shell_count,
                            face_count,
                            edge_count,
                            triangle_count: tri_count,
                            point_count,
                            bbox_min,
                            bbox_max,
                            warnings,
                            nodes,
                        };
                        write_json(w, MsgType::SceneOpened, req_id, &opened)?;
                        write_json(w, MsgType::StreamEnd, req_id, &StreamEnd {})?;
                    }
                    Err(msg) => {
                        send_error(w, req_id, "gpu_upload_error", msg)?;
                    }
                }
            }
            MsgType::AddFile => {
                let req: AddFileRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                if req.path.is_empty() || req.path.contains('\0') {
                    return send_error(w, req_id, "invalid_path", "path is empty or contains NUL");
                }
                if let Some(m) = req.transform_f64 {
                    if !m.iter().all(|v| v.is_finite()) {
                        return send_error(
                            w,
                            req_id,
                            "invalid_transform",
                            "transform_f64 contains non-finite value",
                        );
                    }
                }
                if !self.scenes.contains_key(&req.scene_id) {
                    return send_error(
                        w,
                        req_id,
                        "not_found",
                        format!("unknown scene_id {}", req.scene_id),
                    );
                }
                let _ = write_json(
                    w,
                    MsgType::Progress,
                    req_id,
                    &Progress {
                        done: 0,
                        total: 1,
                        stage: "loading".into(),
                    },
                );
                let opts = LoadOpts {
                    linear_deflection: req.linear_deflection,
                    angular_deflection: req.angular_deflection,
                };
                let load_res = catch_unwind(AssertUnwindSafe(|| {
                    UnifiedKernel.load_with_preference(
                        Path::new(&req.path),
                        opts,
                        req.preferred_backend.as_deref(),
                    )
                }));
                let summary = match load_res {
                    Ok(Ok(s)) => s,
                    Ok(Err(e)) => return send_error(w, req_id, "open_error", e.to_string()),
                    Err(panic) => {
                        return send_error(
                            w,
                            req_id,
                            "open_panic",
                            format!("kernel panicked: {}", panic_message(panic)),
                        );
                    }
                };
                let warnings = summary.warnings.clone();
                let (file_id, added_nodes, total_tris, total_faces, bbox_min, bbox_max, new_extent) = {
                    let scene = self.scenes.get_mut(&req.scene_id).unwrap();
                    let fid = scene.next_file_id;
                    let mut tmp_next_node = scene.next_node_id;
                    let lf = match build_loaded_file(
                        fid,
                        req.path.clone(),
                        summary,
                        &mut tmp_next_node,
                        req.transform_f64,
                    ) {
                        Ok(lf) => lf,
                        Err(msg) => return send_error(w, req_id, "add_file_error", msg),
                    };
                    let added_nodes = lf.nodes.clone();
                    scene.files.push(lf);
                    let new_gpu = match upload_loaded_files(&self.renderer, &scene.files) {
                        Ok(g) => g,
                        Err(msg) => {
                            scene.files.pop();
                            return send_error(w, req_id, "gpu_upload_error", msg);
                        }
                    };
                    scene.next_file_id = scene.next_file_id.saturating_add(1);
                    scene.next_node_id = tmp_next_node;
                    let new_extent = new_gpu.extent;
                    scene.gpu = new_gpu;
                    let (bmin, bmax) = scene.total_bbox();
                    (
                        fid,
                        added_nodes,
                        scene.total_triangles(),
                        scene.total_faces(),
                        bmin,
                        bmax,
                        new_extent,
                    )
                };
                write_json(
                    w,
                    MsgType::SceneUpdated,
                    req_id,
                    &SceneUpdated {
                        scene_id: req.scene_id,
                        file_id,
                        added_nodes,
                        total_triangle_count: total_tris,
                        total_face_count: total_faces,
                        bbox_min,
                        bbox_max,
                        warnings,
                    },
                )?;
                write_json(w, MsgType::StreamEnd, req_id, &StreamEnd {})?;

                let vp_ids: Vec<u32> = self
                    .viewports
                    .iter_mut()
                    .filter(|(_, v)| v.scene_id == req.scene_id)
                    .map(|(&id, v)| {
                        v.vp.camera.extent = (new_extent as f32).max(1.0);
                        v.vp.camera.fit();
                        v.last_req_id = req_id;
                        id
                    })
                    .collect();
                let now = Instant::now();
                for vp_id in vp_ids {
                    self.request_settled_frame(w, vp_id, now)?;
                }
            }
            MsgType::RemoveFile => {
                let req: RemoveFileRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                let (removed_nodes, new_extent) = {
                    let Some(scene) = self.scenes.get_mut(&req.scene_id) else {
                        return send_error(
                            w,
                            req_id,
                            "not_found",
                            format!("unknown scene_id {}", req.scene_id),
                        );
                    };
                    if scene.files.len() <= 1 {
                        return send_error(
                            w,
                            req_id,
                            "cannot_remove_last_file",
                            "cannot remove the last remaining file in a scene",
                        );
                    }
                    let Some(pos) = scene.files.iter().position(|f| f.file_id == req.file_id) else {
                        return send_error(
                            w,
                            req_id,
                            "not_found",
                            format!("unknown file_id {}", req.file_id),
                        );
                    };
                    let removed = scene.files.remove(pos);
                    let new_gpu = match upload_loaded_files(&self.renderer, &scene.files) {
                        Ok(g) => g,
                        Err(msg) => {
                            scene.files.insert(pos, removed);
                            return send_error(w, req_id, "gpu_upload_error", msg);
                        }
                    };
                    let removed_ids: HashSet<u32> =
                        removed.nodes.iter().map(|n| n.node_id).collect();
                    let ext = new_gpu.extent;
                    scene.gpu = new_gpu;
                    (removed_ids, ext)
                };
                let vp_ids: Vec<u32> = self
                    .viewports
                    .iter_mut()
                    .filter(|(_, v)| v.scene_id == req.scene_id)
                    .map(|(&id, v)| {
                        v.vp.node_state.prune_nodes(&removed_nodes);
                        v.vp.camera.extent = (new_extent as f32).max(1.0);
                        v.vp.camera.fit();
                        v.last_req_id = req_id;
                        id
                    })
                    .collect();
                write_json(w, MsgType::Ack, req_id, &Ack { ok: true })?;
                let now = Instant::now();
                for vp_id in vp_ids {
                    self.request_settled_frame(w, vp_id, now)?;
                }
            }
            MsgType::Close => {
                let req: CloseRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                self.viewports.retain(|_, v| v.scene_id != req.scene_id);
                self.scenes.remove(&req.scene_id);
                write_json(w, MsgType::Ack, req_id, &Ack { ok: true })?;
            }
            MsgType::CreateViewport => {
                let req: CreateViewportRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                let (pw, ph) = match compute_pixel_dims(
                    req.width,
                    req.height,
                    req.dpr,
                    self.renderer.max_texture_dimension(),
                ) {
                    Ok(d) => d,
                    Err(msg) => return send_error(w, req_id, "invalid_dimensions", msg),
                };
                let Some(scene) = self.scenes.get(&req.scene_id) else {
                    return send_error(
                        w,
                        req_id,
                        "not_found",
                        format!("unknown scene_id {}", req.scene_id),
                    );
                };
                let vp = Viewport::new(&self.renderer, pw, ph, scene.gpu.extent);
                let viewport_id = self.next_viewport_id;
                self.next_viewport_id = self.next_viewport_id.saturating_add(1);
                self.viewports.insert(
                    viewport_id,
                    ViewportEntry {
                        scene_id: req.scene_id,
                        vp,
                        interactive_scale: 0.75,
                        in_flight: 0,
                        last_acked_seq: 0,
                        last_sent_at: None,
                        dirty_interactive: false,
                        dirty_settled_at: None,
                        last_req_id: req_id,
                    },
                );
                write_json(
                    w,
                    MsgType::ViewportCreated,
                    req_id,
                    &ViewportCreated { viewport_id },
                )?;
                self.emit_frame(w, viewport_id, RenderQuality::Settled)?;
            }
            MsgType::ResizeViewport => {
                let req: ResizeViewportRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                let (pw, ph) = match compute_pixel_dims(
                    req.width,
                    req.height,
                    req.dpr,
                    self.renderer.max_texture_dimension(),
                ) {
                    Ok(d) => d,
                    Err(msg) => return send_error(w, req_id, "invalid_dimensions", msg),
                };
                if let Some(entry) = self.viewports.get_mut(&req.viewport_id) {
                    entry.vp.resize(self.renderer.device(), pw, ph);
                    entry.last_req_id = req_id;
                    self.request_settled_frame(w, req.viewport_id, Instant::now())?;
                }
            }
            MsgType::CameraInput => {
                let req: CameraInputRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                let mut is_discrete = false;
                let mut found = false;
                if let Some(entry) = self.viewports.get_mut(&req.viewport_id) {
                    found = true;
                    is_discrete = !matches!(
                        req.action,
                        CameraAction::Orbit { .. }
                            | CameraAction::Pan { .. }
                            | CameraAction::Zoom { .. }
                    );
                    match req.action {
                        CameraAction::Orbit { d_yaw, d_pitch } => {
                            entry.vp.camera.orbit(d_yaw, d_pitch);
                        }
                        CameraAction::Pan { dx, dy } => entry.vp.camera.pan(dx, dy),
                        CameraAction::Zoom { delta } => entry.vp.camera.zoom(delta),
                        CameraAction::Preset { view } => {
                            entry.vp.camera.apply_preset(match view {
                                ProtoViewPreset::Iso => ViewPreset::Iso,
                                ProtoViewPreset::Front => ViewPreset::Front,
                                ProtoViewPreset::Back => ViewPreset::Back,
                                ProtoViewPreset::Left => ViewPreset::Left,
                                ProtoViewPreset::Right => ViewPreset::Right,
                                ProtoViewPreset::Top => ViewPreset::Top,
                                ProtoViewPreset::Bottom => ViewPreset::Bottom,
                            });
                        }
                        CameraAction::SetProjection { ortho } => entry.vp.camera.ortho = ortho,
                        CameraAction::SetUpAxis { axis } => {
                            entry.vp.camera.up_axis = match axis {
                                ProtoUpAxis::Z => UpAxis::Z,
                                ProtoUpAxis::Y => UpAxis::Y,
                            };
                        }
                        CameraAction::Fit => entry.vp.camera.fit(),
                    }
                    entry.last_req_id = req_id;
                    if !is_discrete {
                        entry.dirty_interactive = true;
                        entry.dirty_settled_at = Some(Instant::now() + SETTLE_DELAY);
                    }
                }
                if found && is_discrete {
                    self.request_settled_frame(w, req.viewport_id, Instant::now())?;
                }
            }
            MsgType::SetRenderState => {
                let req: SetRenderStateRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                if let Some(entry) = self.viewports.get_mut(&req.viewport_id) {
                    entry.vp.mode = match req.mode {
                        ProtoRenderMode::Shaded => RenderMode::Shaded,
                        ProtoRenderMode::Edges => RenderMode::Edges,
                        ProtoRenderMode::Wireframe => RenderMode::Wireframe,
                        ProtoRenderMode::Xray => RenderMode::Xray,
                    };
                    entry.vp.show_grid = req.show_grid;
                    entry.interactive_scale = if req.interactive_scale.is_finite() {
                        req.interactive_scale.clamp(0.25, 1.0)
                    } else {
                        0.75
                    };
                    entry.vp.node_state.show_construction = req.show_construction;
                    entry.vp.node_state.hidden = req.hidden_nodes.into_iter().collect();
                    entry.vp.node_state.opacity.clear();
                    for item in req.node_opacity {
                        if item.opacity.is_finite() {
                            let op = item.opacity.clamp(0.05, 1.0);
                            if op < 0.999 {
                                entry.vp.node_state.opacity.insert(item.node_id, op);
                            }
                        }
                    }
                    entry.vp.node_state.isolated = req.isolated_nodes.and_then(|v| {
                        let s: HashSet<u32> = v.into_iter().collect();
                        if s.is_empty() {
                            None
                        } else {
                            Some(s)
                        }
                    });
                    entry.last_req_id = req_id;
                    self.request_settled_frame(w, req.viewport_id, Instant::now())?;
                }
            }
            MsgType::SaveSnapshot => {
                let req: SaveSnapshotRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                let target_path = match validate_snapshot_path(&req.path) {
                    Ok(p) => p,
                    Err(msg) => return send_error(w, req_id, "snapshot_error", msg),
                };
                if req.width == 0 || req.height == 0 {
                    return send_error(
                        w,
                        req_id,
                        "snapshot_error",
                        format!("invalid snapshot dimensions: {}x{}", req.width, req.height),
                    );
                }
                let res = (|| -> std::result::Result<(), String> {
                    let entry = self
                        .viewports
                        .get(&req.viewport_id)
                        .ok_or_else(|| format!("unknown viewport {}", req.viewport_id))?;
                    let scene = self
                        .scenes
                        .get(&entry.scene_id)
                        .ok_or_else(|| format!("unknown scene {}", entry.scene_id))?;
                    let renderer = &self.renderer;
                    let r = catch_unwind(AssertUnwindSafe(|| {
                        renderer.save_snapshot_png_with_state(
                            &scene.gpu,
                            &entry.vp.camera,
                            entry.vp.mode,
                            entry.vp.show_grid,
                            &entry.vp.node_state,
                            req.width,
                            req.height,
                            &target_path,
                        )
                    }));
                    match r {
                        Ok(Ok(())) => Ok(()),
                        Ok(Err(e)) => Err(e.to_string()),
                        Err(panic) => Err(format!("snapshot panicked: {}", panic_message(panic))),
                    }
                })();
                match res {
                    Ok(()) => write_json(w, MsgType::Ack, req_id, &Ack { ok: true })?,
                    Err(msg) => send_error(w, req_id, "snapshot_error", msg)?,
                }
            }
            MsgType::DestroyViewport => {
                let req: DestroyViewportRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                self.viewports.remove(&req.viewport_id);
                write_json(w, MsgType::Ack, req_id, &Ack { ok: true })?;
            }
            MsgType::FrameAck => {
                let req: FrameAckRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                if let Some(entry) = self.viewports.get_mut(&req.viewport_id) {
                    let max_sent = entry.vp.next_frame_seq.saturating_sub(1);
                    if req.frame_seq <= max_sent && req.frame_seq > entry.last_acked_seq {
                        let delta = (req.frame_seq - entry.last_acked_seq) as usize;
                        entry.last_acked_seq = req.frame_seq;
                        entry.in_flight = entry.in_flight.saturating_sub(delta);
                        if entry.in_flight == 0 {
                            entry.last_sent_at = None;
                        }
                    }
                }
            }
            MsgType::Cancel => {
                let _req: CancelRequest = match parse_json(&pkt.payload) {
                    Ok(v) => v,
                    Err(msg) => return send_error(w, req_id, "invalid_json", msg),
                };
                write_json(w, MsgType::Ack, req_id, &Ack { ok: true })?;
            }
            _ => {
                send_error(
                    w,
                    req_id,
                    "unexpected_msg",
                    format!("server does not accept {msg_type:?}"),
                )?;
            }
        }
        Ok(())
    }

    fn flush_pending_frames<W: Write>(&mut self, w: &mut W) -> partscope_proto::Result<()> {
        let now = Instant::now();
        let mut to_emit: Vec<(u32, RenderQuality)> = Vec::new();
        for (&vp_id, entry) in &mut self.viewports {
            let has_work = entry.dirty_interactive
                || entry.dirty_settled_at.is_some_and(|d| now >= d);
            if !has_work {
                continue;
            }
            if !entry.can_send_frame(now) {
                continue;
            }
            if entry.dirty_interactive {
                entry.dirty_interactive = false;
                to_emit.push((vp_id, RenderQuality::Interactive));
            } else if let Some(deadline) = entry.dirty_settled_at {
                if now >= deadline {
                    entry.dirty_settled_at = None;
                    entry.dirty_interactive = false;
                    to_emit.push((vp_id, RenderQuality::Settled));
                }
            }
        }
        for (vp_id, quality) in to_emit {
            self.emit_frame(w, vp_id, quality)?;
        }
        Ok(())
    }

    fn has_pending_timers(&self) -> bool {
        self.viewports
            .values()
            .any(|e| e.dirty_interactive || e.dirty_settled_at.is_some() || e.in_flight > 0)
    }
}

fn serve_rw<R: Read, W: Write>(reader: &mut R, writer: &mut W, state: &mut ServerState) {
    let mut fr = FrameReader::new();
    loop {
        match fr.next_packet(reader) {
            Ok(Some(pkt)) => {
                if let Err(e) = state.handle_packet(writer, pkt) {
                    eprintln!("partscope-core packet error: {e}");
                    break;
                }
                if let Err(e) = state.flush_pending_frames(writer) {
                    eprintln!("partscope-core frame flush error: {e}");
                    break;
                }
            }
            Ok(None) => {
                // Clean EOF: client closed connection.
                break;
            }
            Err(partscope_proto::ProtoError::Io(ref e))
                if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) =>
            {
                if state.has_pending_timers() {
                    if let Err(err) = state.flush_pending_frames(writer) {
                        eprintln!("partscope-core timer frame error: {err}");
                        break;
                    }
                }
            }
            Err(e) => {
                eprintln!("partscope-core read error: {e}");
                break;
            }
        }
    }
}

#[cfg(unix)]
fn redirect_stdout_to_stderr() {
    // Prevent OCCT C++ stdout diagnostics from corrupting logs or IPC streams.
    unsafe {
        let fd = libc::fcntl(2, libc::F_GETFD);
        if fd != -1 {
            let _ = libc::dup2(2, 1);
        }
    }
}

#[cfg(unix)]
fn prepare_unix_socket(socket_path: &Path) -> io::Result<UnixListener> {
    if let Ok(meta) = fs::symlink_metadata(socket_path) {
        if !meta.file_type().is_socket() {
            return Err(io::Error::new(
                io::ErrorKind::AlreadyExists,
                format!(
                    "refusing to unlink existing non-socket path: {}",
                    socket_path.display()
                ),
            ));
        }
        fs::remove_file(socket_path)?;
    }
    if let Some(parent) = socket_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        if !parent.exists() {
            fs::create_dir_all(parent)?;
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
        }
    }
    let listener = UnixListener::bind(socket_path)?;
    fs::set_permissions(socket_path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

#[cfg(unix)]
fn serve_stream(stream: UnixStream, state: &mut ServerState) {
    let mut reader = match stream.try_clone() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("partscope-core failed to clone unix stream: {e}");
            return;
        }
    };
    let mut writer = stream;
    let _ = reader.set_read_timeout(Some(Duration::from_millis(25)));
    serve_rw(&mut reader, &mut writer, state);
}

#[cfg(windows)]
mod win_pipe {
    use super::*;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::ptr;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_BROKEN_PIPE, ERROR_NO_DATA, ERROR_PIPE_CONNECTED,
        HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        FlushFileBuffers, ReadFile, WriteFile, PIPE_ACCESS_DUPLEX,
    };
    use windows_sys::Win32::System::Pipes::{
        ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PeekNamedPipe,
        PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
    };

    const PIPE_BUF_SIZE: u32 = 256 * 1024;

    struct PipeHandle(HANDLE);

    impl Drop for PipeHandle {
        fn drop(&mut self) {
            unsafe {
                let _ = FlushFileBuffers(self.0);
                let _ = DisconnectNamedPipe(self.0);
                let _ = CloseHandle(self.0);
            }
        }
    }

    struct PipeReader {
        handle: HANDLE,
    }

    impl Read for PipeReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut avail: u32 = 0;
            let peek_ok = unsafe {
                PeekNamedPipe(
                    self.handle,
                    ptr::null_mut(),
                    0,
                    ptr::null_mut(),
                    &mut avail,
                    ptr::null_mut(),
                )
            };
            if peek_ok == 0 {
                let err = unsafe { GetLastError() };
                if err == ERROR_BROKEN_PIPE || err == ERROR_NO_DATA {
                    return Ok(0);
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            if avail == 0 {
                std::thread::sleep(Duration::from_millis(25));
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "named pipe read poll timeout",
                ));
            }
            let to_read = (buf.len().min(u32::MAX as usize)) as u32;
            let mut read_bytes: u32 = 0;
            let ok = unsafe {
                ReadFile(
                    self.handle,
                    buf.as_mut_ptr(),
                    to_read,
                    &mut read_bytes,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                if err == ERROR_BROKEN_PIPE || err == ERROR_NO_DATA {
                    return Ok(0);
                }
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            Ok(read_bytes as usize)
        }
    }

    struct PipeWriter {
        handle: HANDLE,
    }

    impl Write for PipeWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let to_write = (buf.len().min(u32::MAX as usize)) as u32;
            let mut written: u32 = 0;
            let ok = unsafe {
                WriteFile(
                    self.handle,
                    buf.as_ptr(),
                    to_write,
                    &mut written,
                    ptr::null_mut(),
                )
            };
            if ok == 0 {
                let err = unsafe { GetLastError() };
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            Ok(written as usize)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    pub fn serve_named_pipe(pipe_path: &Path, state: &mut ServerState) -> io::Result<()> {
        let wide: Vec<u16> = OsStr::new(pipe_path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        eprintln!(
            "partscope-core listening on {} (adapter={} software={})",
            pipe_path.display(),
            state.renderer.adapter_name,
            state.renderer.is_software
        );
        loop {
            let raw = unsafe {
                CreateNamedPipeW(
                    wide.as_ptr(),
                    PIPE_ACCESS_DUPLEX,
                    PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                    1,
                    PIPE_BUF_SIZE,
                    PIPE_BUF_SIZE,
                    0,
                    ptr::null(),
                )
            };
            if raw == INVALID_HANDLE_VALUE {
                let err = unsafe { GetLastError() };
                return Err(io::Error::from_raw_os_error(err as i32));
            }
            let pipe = PipeHandle(raw);
            let connected = unsafe { ConnectNamedPipe(pipe.0, ptr::null_mut()) };
            if connected == 0 {
                let err = unsafe { GetLastError() };
                if err != ERROR_PIPE_CONNECTED {
                    return Err(io::Error::from_raw_os_error(err as i32));
                }
            }
            let mut reader = PipeReader { handle: pipe.0 };
            let mut writer = PipeWriter { handle: pipe.0 };
            serve_rw(&mut reader, &mut writer, state);
            if state.hello_done {
                break;
            }
        }
        Ok(())
    }
}

fn parse_socket_arg() -> PathBuf {
    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        if args[i] == "--socket" && i + 1 < args.len() {
            return PathBuf::from(&args[i + 1]);
        }
        i += 1;
    }
    eprintln!("Usage: partscope-core --socket <path>");
    std::process::exit(2);
}

fn main() {
    #[cfg(unix)]
    redirect_stdout_to_stderr();

    let socket_path = parse_socket_arg();
    #[cfg(unix)]
    {
        let listener = match prepare_unix_socket(&socket_path) {
            Ok(l) => l,
            Err(e) => {
                eprintln!(
                    "partscope-core failed to bind unix socket {}: {e}",
                    socket_path.display()
                );
                std::process::exit(1);
            }
        };
        let mut state = match ServerState::new() {
            Ok(s) => s,
            Err(e) => {
                let _ = fs::remove_file(&socket_path);
                eprintln!("partscope-core startup error: {e}");
                std::process::exit(1);
            }
        };
        eprintln!(
            "partscope-core listening on {} (adapter={} software={})",
            socket_path.display(),
            state.renderer.adapter_name,
            state.renderer.is_software
        );

        while let Ok((stream, _)) = listener.accept() {
            serve_stream(stream, &mut state);
            if state.hello_done {
                break;
            }
        }
        let _ = fs::remove_file(&socket_path);
    }
    #[cfg(windows)]
    {
        let mut state = match ServerState::new() {
            Ok(s) => s,
            Err(e) => {
                eprintln!("partscope-core startup error: {e}");
                std::process::exit(1);
            }
        };
        if let Err(e) = win_pipe::serve_named_pipe(&socket_path, &mut state) {
            eprintln!(
                "partscope-core named pipe error on {}: {e}",
                socket_path.display()
            );
            std::process::exit(1);
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = socket_path;
        eprintln!("partscope-core IPC transport is unsupported on this platform.");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::apply_transform_f64;
    use partscope_kernel::{MeshBuffers, Topology};

    fn sample_mesh() -> MeshBuffers {
        MeshBuffers {
            topology: Topology::Triangles,
            positions: vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            normals: vec![[0.0, 0.0, 1.0]; 3],
            indices: vec![0, 1, 2],
            face_ids: vec![0],
            face_colors: vec![[0.5, 0.5, 0.5]],
            vertex_colors: None,
            edges: vec![],
        }
    }

    #[test]
    fn apply_transform_f64_rejects_non_finite_matrices() {
        let mut m = [
            1.0, 0.0, 0.0, 0.0,
            0.0, 1.0, 0.0, 0.0,
            0.0, 0.0, 1.0, 0.0,
            0.0, 0.0, 0.0, 1.0,
        ];
        m[12] = f64::NAN;
        let mut mesh = sample_mesh();
        assert!(apply_transform_f64(&mut mesh, m, &mut None).is_err());

        m[12] = f64::INFINITY;
        assert!(apply_transform_f64(&mut mesh, m, &mut None).is_err());

        m[12] = 10.0;
        apply_transform_f64(&mut mesh, m, &mut None).unwrap();
        assert_eq!(mesh.positions[0], [10.0, 0.0, 0.0]);
    }
}

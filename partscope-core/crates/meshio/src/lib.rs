use ogeom::core::Tolerances;
use ogeom::io::{
    read_3mf_within, read_glb, read_gltf, read_obj, read_ply_bytes, stl, ThreeMfLimits,
};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path};
use thiserror::Error;

pub const DEFAULT_MAX_FILE_BYTES: u64 = 256 * 1024 * 1024;
const MAX_GLTF_JSON_BYTES: u64 = 16 * 1024 * 1024;
const MAX_GLTF_BUFFERS: usize = 64;
const MAX_GLTF_SINGLE_BIN_BYTES: u64 = 64 * 1024 * 1024;
const MAX_GLTF_TOTAL_INLINED_BYTES: u64 = 128 * 1024 * 1024;
const MAX_GLTF_DATA_URI_BYTES: usize = 128 * 1024 * 1024;
const MAX_GLTF_IMAGES: usize = 256;
const MAX_3MF_MESHES: usize = 50_000;

#[derive(Debug, Error)]
pub enum MeshIoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported mesh format: .{0}")]
    Unsupported(String),
    #[error("parse error: {0}")]
    Parse(String),
    #[error("file too large: {0} bytes (max {1})")]
    FileTooLarge(u64, u64),
    #[error("path traversal rejected for external resource '{0}'")]
    PathTraversal(String),
    #[error("invalid mesh data: {0}")]
    InvalidData(String),
}

pub type Result<T> = std::result::Result<T, MeshIoError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topology {
    Triangles,
    Points,
}

#[derive(Debug, Clone)]
pub struct MeshNodeMeta {
    pub name: String,
    pub triangle_count: usize,
    pub point_count: usize,
}

#[derive(Debug, Clone)]
pub struct MeshAsset {
    pub format: String,
    pub topology: Topology,
    pub positions: Vec<[f64; 3]>,
    pub normals: Vec<[f64; 3]>,
    pub indices: Vec<u32>,
    /// Optional per-vertex linear RGB colors (used for PLY point clouds / vertex-colored meshes).
    pub vertex_colors: Option<Vec<[f32; 3]>>,
    /// Per-triangle linear RGB colors (empty for point clouds).
    pub face_colors: Vec<[f32; 3]>,
    /// Per-triangle face IDs (triangle index for raw mesh formats).
    pub face_ids: Vec<u64>,
    pub nodes: Vec<MeshNodeMeta>,
    pub warnings: Vec<String>,
}

impl MeshAsset {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn point_count(&self) -> usize {
        if self.topology == Topology::Points {
            self.positions.len()
        } else {
            0
        }
    }

    pub fn bbox(&self) -> Option<([f64; 3], [f64; 3])> {
        let mut mn = [f64::INFINITY; 3];
        let mut mx = [f64::NEG_INFINITY; 3];
        let mut any = false;
        for p in &self.positions {
            if !is_finite3(*p) {
                continue;
            }
            any = true;
            for i in 0..3 {
                mn[i] = mn[i].min(p[i]);
                mx[i] = mx[i].max(p[i]);
            }
        }
        any.then_some((mn, mx))
    }
}

pub fn load_mesh(path: &Path) -> Result<MeshAsset> {
    load_mesh_with_limit(path, DEFAULT_MAX_FILE_BYTES)
}

pub fn load_mesh_with_limit(path: &Path, max_file_bytes: u64) -> Result<MeshAsset> {
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match ext.as_str() {
        "stl" => load_stl(path, max_file_bytes),
        "obj" => load_obj(path, max_file_bytes),
        "ply" => load_ply(path, max_file_bytes),
        "3mf" => load_3mf(path, max_file_bytes),
        "glb" => load_glb(path, max_file_bytes),
        "gltf" => load_gltf(path, max_file_bytes),
        other => Err(MeshIoError::Unsupported(other.to_string())),
    }
}

const DEFAULT_COLOR: [f32; 3] = [0.68, 0.74, 0.80];

fn is_finite3(p: [f64; 3]) -> bool {
    p[0].is_finite() && p[1].is_finite() && p[2].is_finite()
}

fn sanitize_color(c: [f32; 3]) -> [f32; 3] {
    [
        if c[0].is_finite() { c[0].clamp(0.0, 1.0) } else { DEFAULT_COLOR[0] },
        if c[1].is_finite() { c[1].clamp(0.0, 1.0) } else { DEFAULT_COLOR[1] },
        if c[2].is_finite() { c[2].clamp(0.0, 1.0) } else { DEFAULT_COLOR[2] },
    ]
}

fn sanitize_normal(n: [f64; 3], fallback: [f64; 3]) -> [f64; 3] {
    if !is_finite3(n) {
        return fallback;
    }
    let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    if len.is_finite() && len > 1e-12 {
        [n[0] / len, n[1] / len, n[2] / len]
    } else {
        fallback
    }
}

fn triangle_flat_normal(a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> [f64; 3] {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let nx = u[1] * v[2] - u[2] * v[1];
    let ny = u[2] * v[0] - u[0] * v[2];
    let nz = u[0] * v[1] - u[1] * v[0];
    sanitize_normal([nx, ny, nz], [0.0, 0.0, 1.0])
}

fn read_file_limited(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    let meta = fs::metadata(path)?;
    if meta.len() > max_bytes {
        return Err(MeshIoError::FileTooLarge(meta.len(), max_bytes));
    }
    let file = File::open(path)?;
    read_handle_limited(file, meta.len(), max_bytes)
}

fn read_handle_limited(file: File, hint_len: u64, max_bytes: u64) -> Result<Vec<u8>> {
    let cap = hint_len.min(max_bytes).min(16 * 1024 * 1024) as usize;
    let mut buf = Vec::with_capacity(cap);
    let read_limit = max_bytes.saturating_add(1);
    file.take(read_limit).read_to_end(&mut buf)?;
    if (buf.len() as u64) > max_bytes {
        return Err(MeshIoError::FileTooLarge(buf.len() as u64, max_bytes));
    }
    Ok(buf)
}

fn read_text_limited_lossy(path: &Path, max_bytes: u64) -> Result<String> {
    let bytes = read_file_limited(path, max_bytes)?;
    match String::from_utf8(bytes) {
        Ok(s) => Ok(s),
        Err(err) => Ok(err.into_bytes().into_iter().map(char::from).collect()),
    }
}

fn compute_flat_normals(positions: &[[f64; 3]], indices: &[u32]) -> Vec<[f64; 3]> {
    let mut normals = vec![[0.0, 0.0, 1.0]; positions.len()];
    for tri in indices.chunks_exact(3) {
        let (i0, i1, i2) = (tri[0] as usize, tri[1] as usize, tri[2] as usize);
        let (Some(&a), Some(&b), Some(&c)) =
            (positions.get(i0), positions.get(i1), positions.get(i2))
        else {
            continue;
        };
        if !is_finite3(a) || !is_finite3(b) || !is_finite3(c) {
            continue;
        }
        let n = triangle_flat_normal(a, b, c);
        if let Some(slot) = normals.get_mut(i0) {
            *slot = n;
        }
        if let Some(slot) = normals.get_mut(i1) {
            *slot = n;
        }
        if let Some(slot) = normals.get_mut(i2) {
            *slot = n;
        }
    }
    normals
}

struct ConvertedTriangles {
    positions: Vec<[f64; 3]>,
    normals: Vec<[f64; 3]>,
    indices: Vec<u32>,
    face_colors: Vec<[f32; 3]>,
    face_ids: Vec<u64>,
    dropped_tris: usize,
}

/// Converts raw triangle soup/indexed geometry into safe, finite buffers.
/// When smooth vertex normals are already supplied, vertices stay indexed/shared
/// instead of being tripled. Otherwise vertices are unshared so flat faces stay crisp.
fn convert_triangles(
    raw_pos: &[[f64; 3]],
    raw_idx: &[[u32; 3]],
    raw_nrm: Option<&[[f64; 3]]>,
    color: [f32; 3],
) -> Result<ConvertedTriangles> {
    let safe_color = sanitize_color(color);

    if let Some(ns) = raw_nrm {
        if ns.len() == raw_pos.len() {
            let mut positions = Vec::with_capacity(raw_pos.len());
            let mut normals = Vec::with_capacity(raw_pos.len());
            let mut remap: Vec<Option<u32>> = vec![None; raw_pos.len()];
            let mut dropped_tris = 0usize;

            for (vi, &p) in raw_pos.iter().enumerate() {
                if !is_finite3(p) {
                    continue;
                }
                let idx = u32::try_from(positions.len())
                    .map_err(|_| MeshIoError::InvalidData("vertex count exceeded u32::MAX".into()))?;
                positions.push(p);
                let n = ns.get(vi).copied().unwrap_or([0.0, 0.0, 1.0]);
                normals.push(sanitize_normal(n, [0.0, 0.0, 1.0]));
                remap[vi] = Some(idx);
            }

            let mut indices = Vec::with_capacity(raw_idx.len() * 3);
            let mut face_colors = Vec::with_capacity(raw_idx.len());
            let mut face_ids = Vec::with_capacity(raw_idx.len());
            for (ti, tri) in raw_idx.iter().enumerate() {
                let (Some(Some(i0)), Some(Some(i1)), Some(Some(i2))) = (
                    remap.get(tri[0] as usize).copied(),
                    remap.get(tri[1] as usize).copied(),
                    remap.get(tri[2] as usize).copied(),
                ) else {
                    dropped_tris += 1;
                    continue;
                };
                indices.push(i0);
                indices.push(i1);
                indices.push(i2);
                face_colors.push(safe_color);
                face_ids.push(ti as u64);
            }

            return Ok(ConvertedTriangles {
                positions,
                normals,
                indices,
                face_colors,
                face_ids,
                dropped_tris,
            });
        }
    }

    // No smooth normals supplied: unshare vertices so flat faces keep crisp edges.
    let mut positions = Vec::with_capacity(raw_idx.len().saturating_mul(3));
    let mut normals = Vec::with_capacity(raw_idx.len().saturating_mul(3));
    let mut indices = Vec::with_capacity(raw_idx.len().saturating_mul(3));
    let mut face_colors = Vec::with_capacity(raw_idx.len());
    let mut face_ids = Vec::with_capacity(raw_idx.len());
    let mut dropped_tris = 0usize;

    for (ti, tri) in raw_idx.iter().enumerate() {
        let (Some(&a), Some(&b), Some(&c)) = (
            raw_pos.get(tri[0] as usize),
            raw_pos.get(tri[1] as usize),
            raw_pos.get(tri[2] as usize),
        ) else {
            dropped_tris += 1;
            continue;
        };
        if !is_finite3(a) || !is_finite3(b) || !is_finite3(c) {
            dropped_tris += 1;
            continue;
        }
        let base = u32::try_from(positions.len())
            .map_err(|_| MeshIoError::InvalidData("vertex count exceeded u32::MAX".into()))?;
        let flat = triangle_flat_normal(a, b, c);
        for (k, p) in [a, b, c].into_iter().enumerate() {
            let idx = base
                .checked_add(k as u32)
                .ok_or_else(|| MeshIoError::InvalidData("vertex index overflow".into()))?;
            positions.push(p);
            normals.push(flat);
            indices.push(idx);
        }
        face_colors.push(safe_color);
        face_ids.push(ti as u64);
    }

    Ok(ConvertedTriangles {
        positions,
        normals,
        indices,
        face_colors,
        face_ids,
        dropped_tris,
    })
}

fn load_stl(path: &Path, max_file_bytes: u64) -> Result<MeshAsset> {
    let bytes = read_file_limited(path, max_file_bytes)?;
    let parsed = stl::read_with_quantum(&bytes, Tolerances::default())
        .map_err(|e| MeshIoError::Parse(e.to_string()))?;
    let raw_pos: Vec<[f64; 3]> = parsed.mesh.positions.iter().map(|p| [p.x, p.y, p.z]).collect();
    let conv = convert_triangles(&raw_pos, &parsed.mesh.triangles, None, DEFAULT_COLOR)?;
    let mut warnings = Vec::new();
    if conv.dropped_tris > 0 {
        warnings.push(format!(
            "dropped {} invalid/non-finite triangles",
            conv.dropped_tris
        ));
    }
    let tri_count = conv.indices.len() / 3;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("STL")
        .to_string();
    Ok(MeshAsset {
        format: "stl".into(),
        topology: Topology::Triangles,
        positions: conv.positions,
        normals: conv.normals,
        indices: conv.indices,
        vertex_colors: None,
        face_colors: conv.face_colors,
        face_ids: conv.face_ids,
        nodes: vec![MeshNodeMeta {
            name,
            triangle_count: tri_count,
            point_count: 0,
        }],
        warnings,
    })
}

fn load_obj(path: &Path, max_file_bytes: u64) -> Result<MeshAsset> {
    let text = read_text_limited_lossy(path, max_file_bytes)?;
    let mesh = read_obj(&text).map_err(|e| MeshIoError::Parse(e.to_string()))?;
    let raw_pos: Vec<[f64; 3]> = mesh.positions.iter().map(|p| [p.x, p.y, p.z]).collect();
    let raw_nrm: Option<Vec<[f64; 3]>> = if mesh.normals.len() == mesh.positions.len() {
        Some(mesh.normals.iter().map(|n| [n.x, n.y, n.z]).collect())
    } else {
        None
    };
    let conv = convert_triangles(&raw_pos, &mesh.triangles, raw_nrm.as_deref(), DEFAULT_COLOR)?;
    let mut warnings = Vec::new();
    if conv.dropped_tris > 0 {
        warnings.push(format!(
            "dropped {} invalid/non-finite triangles",
            conv.dropped_tris
        ));
    }
    let tri_count = conv.indices.len() / 3;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("OBJ")
        .to_string();
    Ok(MeshAsset {
        format: "obj".into(),
        topology: Topology::Triangles,
        positions: conv.positions,
        normals: conv.normals,
        indices: conv.indices,
        vertex_colors: None,
        face_colors: conv.face_colors,
        face_ids: conv.face_ids,
        nodes: vec![MeshNodeMeta {
            name,
            triangle_count: tri_count,
            point_count: 0,
        }],
        warnings,
    })
}

fn load_ply(path: &Path, max_file_bytes: u64) -> Result<MeshAsset> {
    let bytes = read_file_limited(path, max_file_bytes)?;
    let parsed = read_ply_bytes(&bytes).map_err(|e| MeshIoError::Parse(e.to_string()))?;
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("PLY")
        .to_string();
    let mut warnings = parsed.warnings;
    let raw_pos: Vec<[f64; 3]> = parsed
        .vertices
        .points
        .iter()
        .map(|p| [p.x, p.y, p.z])
        .collect();
    let raw_vc: Option<Vec<[f32; 3]>> = parsed
        .vertices
        .colours
        .as_ref()
        .filter(|cs| cs.len() == raw_pos.len())
        .map(|cs| {
            cs.iter()
                .map(|c| sanitize_color([c[0] as f32, c[1] as f32, c[2] as f32]))
                .collect()
        });
    let raw_nrm: Option<Vec<[f64; 3]>> = parsed
        .vertices
        .normals
        .as_ref()
        .filter(|ns| ns.len() == raw_pos.len())
        .map(|ns| {
            ns.iter()
                .map(|n| sanitize_normal([n.x, n.y, n.z], [0.0, 0.0, 1.0]))
                .collect()
        });

    if parsed.triangles.is_empty() {
        let mut positions = Vec::with_capacity(raw_pos.len());
        let mut normals = Vec::with_capacity(raw_pos.len());
        let mut vertex_colors = raw_vc.as_ref().map(|_| Vec::with_capacity(raw_pos.len()));
        let mut dropped_pts = 0usize;
        for (i, &p) in raw_pos.iter().enumerate() {
            if !is_finite3(p) {
                dropped_pts += 1;
                continue;
            }
            positions.push(p);
            normals.push(
                raw_nrm
                    .as_ref()
                    .and_then(|ns| ns.get(i).copied())
                    .unwrap_or([0.0, 0.0, 1.0]),
            );
            if let (Some(out_vc), Some(in_vc)) = (vertex_colors.as_mut(), raw_vc.as_ref()) {
                out_vc.push(in_vc.get(i).copied().unwrap_or(DEFAULT_COLOR));
            }
        }
        if dropped_pts > 0 {
            warnings.push(format!("dropped {dropped_pts} non-finite points"));
        }
        let count = positions.len();
        return Ok(MeshAsset {
            format: "ply".into(),
            topology: Topology::Points,
            positions,
            normals,
            indices: Vec::new(),
            vertex_colors,
            face_colors: Vec::new(),
            face_ids: Vec::new(),
            nodes: vec![MeshNodeMeta {
                name,
                triangle_count: 0,
                point_count: count,
            }],
            warnings,
        });
    }

    // Remap finite vertices cleanly and drop out-of-bounds/non-finite triangles.
    let mut positions = Vec::with_capacity(raw_pos.len());
    let mut remap: Vec<Option<u32>> = vec![None; raw_pos.len()];
    let mut out_vc = raw_vc.as_ref().map(|_| Vec::with_capacity(raw_pos.len()));
    let mut kept_raw_nrm = raw_nrm.as_ref().map(|_| Vec::with_capacity(raw_pos.len()));
    for (vi, &p) in raw_pos.iter().enumerate() {
        if !is_finite3(p) {
            continue;
        }
        let idx = u32::try_from(positions.len())
            .map_err(|_| MeshIoError::InvalidData("vertex count exceeded u32::MAX".into()))?;
        positions.push(p);
        remap[vi] = Some(idx);
        if let (Some(vc_out), Some(vc_in)) = (out_vc.as_mut(), raw_vc.as_ref()) {
            vc_out.push(vc_in.get(vi).copied().unwrap_or(DEFAULT_COLOR));
        }
        if let (Some(n_out), Some(n_in)) = (kept_raw_nrm.as_mut(), raw_nrm.as_ref()) {
            n_out.push(n_in.get(vi).copied().unwrap_or([0.0, 0.0, 1.0]));
        }
    }

    let mut indices = Vec::with_capacity(parsed.triangles.len() * 3);
    let mut face_colors = Vec::with_capacity(parsed.triangles.len());
    let mut face_ids = Vec::with_capacity(parsed.triangles.len());
    let mut dropped_tris = 0usize;

    for (ti, t) in parsed.triangles.iter().enumerate() {
        let (Some(Some(i0)), Some(Some(i1)), Some(Some(i2))) = (
            remap.get(t[0] as usize).copied(),
            remap.get(t[1] as usize).copied(),
            remap.get(t[2] as usize).copied(),
        ) else {
            dropped_tris += 1;
            continue;
        };
        indices.push(i0);
        indices.push(i1);
        indices.push(i2);
        let color = if let Some(tc) = &parsed.triangle_colours {
            tc.get(ti)
                .map(|c| sanitize_color([c[0] as f32, c[1] as f32, c[2] as f32]))
                .unwrap_or(DEFAULT_COLOR)
        } else if let Some(vc) = &out_vc {
            let c0 = vc.get(i0 as usize).copied().unwrap_or(DEFAULT_COLOR);
            let c1 = vc.get(i1 as usize).copied().unwrap_or(DEFAULT_COLOR);
            let c2 = vc.get(i2 as usize).copied().unwrap_or(DEFAULT_COLOR);
            sanitize_color([
                (c0[0] + c1[0] + c2[0]) / 3.0,
                (c0[1] + c1[1] + c2[1]) / 3.0,
                (c0[2] + c1[2] + c2[2]) / 3.0,
            ])
        } else {
            DEFAULT_COLOR
        };
        face_colors.push(color);
        face_ids.push(ti as u64);
    }
    if dropped_tris > 0 {
        warnings.push(format!("dropped {dropped_tris} invalid/non-finite triangles"));
    }

    let normals = kept_raw_nrm.unwrap_or_else(|| compute_flat_normals(&positions, &indices));
    let tri_count = indices.len() / 3;

    Ok(MeshAsset {
        format: "ply".into(),
        topology: Topology::Triangles,
        positions,
        normals,
        indices,
        vertex_colors: out_vc,
        face_colors,
        face_ids,
        nodes: vec![MeshNodeMeta {
            name,
            triangle_count: tri_count,
            point_count: 0,
        }],
        warnings,
    })
}

fn load_3mf(path: &Path, max_file_bytes: u64) -> Result<MeshAsset> {
    let bytes = read_file_limited(path, max_file_bytes)?;
    let limits = ThreeMfLimits::DEFAULT
        .with_bytes(max_file_bytes)
        .with_meshes(MAX_3MF_MESHES);
    let parsed = read_3mf_within(&bytes, Tolerances::default(), limits)
        .map_err(|e| MeshIoError::Parse(e.to_string()))?;

    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    let mut face_colors = Vec::new();
    let mut face_ids = Vec::new();
    let mut nodes = Vec::new();
    let mut warnings = parsed.warnings;
    let mut next_fid = 0u64;
    let mut dropped_total = 0usize;

    for (oi, obj) in parsed.objects.iter().enumerate() {
        let color = obj
            .colour
            .map(|c| sanitize_color([c[0] as f32, c[1] as f32, c[2] as f32]))
            .unwrap_or(DEFAULT_COLOR);
        let raw_pos: Vec<[f64; 3]> = obj.mesh.positions.iter().map(|p| [p.x, p.y, p.z]).collect();
        let conv = convert_triangles(&raw_pos, &obj.mesh.triangles, None, color)?;
        dropped_total += conv.dropped_tris;
        let base = u32::try_from(positions.len())
            .map_err(|_| MeshIoError::InvalidData("vertex count exceeded u32::MAX".into()))?;
        positions.extend(conv.positions);
        normals.extend(conv.normals);
        for i in conv.indices {
            indices.push(
                base.checked_add(i)
                    .ok_or_else(|| MeshIoError::InvalidData("vertex index overflow".into()))?,
            );
        }
        let tc = conv.face_colors.len();
        face_colors.extend(conv.face_colors);
        for _ in 0..tc {
            face_ids.push(next_fid);
            next_fid += 1;
        }
        nodes.push(MeshNodeMeta {
            name: obj
                .name
                .clone()
                .unwrap_or_else(|| format!("Object-{}", oi + 1)),
            triangle_count: tc,
            point_count: 0,
        });
    }
    if dropped_total > 0 {
        warnings.push(format!("dropped {dropped_total} invalid/non-finite triangles"));
    }

    Ok(MeshAsset {
        format: "3mf".into(),
        topology: Topology::Triangles,
        positions,
        normals,
        indices,
        vertex_colors: None,
        face_colors,
        face_ids,
        nodes,
        warnings,
    })
}

fn imported_meshes_to_asset(format: &str, meshes: Vec<ogeom::io::ImportedMesh>) -> Result<MeshAsset> {
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    let mut face_colors = Vec::new();
    let mut face_ids = Vec::new();
    let mut nodes = Vec::new();
    let mut warnings = Vec::new();
    let mut next_fid = 0u64;
    let mut dropped_total = 0usize;

    for (mi, im) in meshes.into_iter().enumerate() {
        let color = im
            .colour
            .map(|c| sanitize_color([c[0] as f32, c[1] as f32, c[2] as f32]))
            .unwrap_or(DEFAULT_COLOR);
        let raw_pos: Vec<[f64; 3]> = im.mesh.positions.iter().map(|p| [p.x, p.y, p.z]).collect();
        let raw_nrm: Option<Vec<[f64; 3]>> = if im.mesh.normals.len() == im.mesh.positions.len() {
            Some(im.mesh.normals.iter().map(|n| [n.x, n.y, n.z]).collect())
        } else {
            None
        };
        let conv = convert_triangles(&raw_pos, &im.mesh.triangles, raw_nrm.as_deref(), color)?;
        dropped_total += conv.dropped_tris;
        let base = u32::try_from(positions.len())
            .map_err(|_| MeshIoError::InvalidData("vertex count exceeded u32::MAX".into()))?;
        positions.extend(conv.positions);
        normals.extend(conv.normals);
        for i in conv.indices {
            indices.push(
                base.checked_add(i)
                    .ok_or_else(|| MeshIoError::InvalidData("vertex index overflow".into()))?,
            );
        }
        let tc = conv.face_colors.len();
        face_colors.extend(conv.face_colors);
        for _ in 0..tc {
            face_ids.push(next_fid);
            next_fid += 1;
        }
        nodes.push(MeshNodeMeta {
            name: im.name.unwrap_or_else(|| format!("Mesh-{}", mi + 1)),
            triangle_count: tc,
            point_count: 0,
        });
    }
    if dropped_total > 0 {
        warnings.push(format!("dropped {dropped_total} invalid/non-finite triangles"));
    }

    Ok(MeshAsset {
        format: format.into(),
        topology: Topology::Triangles,
        positions,
        normals,
        indices,
        vertex_colors: None,
        face_colors,
        face_ids,
        nodes,
        warnings,
    })
}

fn load_glb(path: &Path, max_file_bytes: u64) -> Result<MeshAsset> {
    let bytes = read_file_limited(path, max_file_bytes)?;
    let meshes = read_glb(&bytes).map_err(|e| MeshIoError::Parse(e.to_string()))?;
    imported_meshes_to_asset("glb", meshes)
}

fn load_gltf(path: &Path, max_file_bytes: u64) -> Result<MeshAsset> {
    let gltf_cap = max_file_bytes.min(MAX_GLTF_JSON_BYTES);
    let inlined = resolve_confined_gltf_with_limit(path, gltf_cap)?;
    let meshes = read_gltf(&inlined).map_err(|e| MeshIoError::Parse(e.to_string()))?;
    imported_meshes_to_asset("gltf", meshes)
}

fn percent_decode_strict(uri: &str) -> Result<String> {
    let bytes = uri.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(MeshIoError::PathTraversal(uri.to_string()));
            }
            let h1 = (bytes[i + 1] as char)
                .to_digit(16)
                .ok_or_else(|| MeshIoError::PathTraversal(uri.to_string()))?;
            let h2 = (bytes[i + 2] as char)
                .to_digit(16)
                .ok_or_else(|| MeshIoError::PathTraversal(uri.to_string()))?;
            let decoded = ((h1 << 4) | h2) as u8;
            if decoded == 0 || decoded < 0x20 || decoded == 0x7f || decoded == b'/' || decoded == b'\\' {
                return Err(MeshIoError::PathTraversal(uri.to_string()));
            }
            out.push(decoded);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| MeshIoError::PathTraversal(uri.to_string()))
}

fn has_uri_scheme(uri: &str) -> bool {
    // Reject any `:` before `/`, `\`, `?`, or `#` (catches `file:/x`, `http:foo`, `C:foo`, etc.).
    for b in uri.bytes() {
        match b {
            b':' => return true,
            b'/' | b'\\' | b'?' | b'#' => return false,
            _ => {}
        }
    }
    false
}

fn validate_confined_uri<'a>(canon_parent: &Path, uri: &'a str) -> Result<Option<std::path::PathBuf>> {
    if uri.is_empty() || uri.bytes().any(|b| b < 0x20 || b == 0x7f) {
        return Err(MeshIoError::PathTraversal(uri.to_string()));
    }
    if uri.starts_with("data:") {
        if uri.len() > MAX_GLTF_DATA_URI_BYTES {
            return Err(MeshIoError::FileTooLarge(
                uri.len() as u64,
                MAX_GLTF_DATA_URI_BYTES as u64,
            ));
        }
        return Ok(None);
    }
    if has_uri_scheme(uri) || uri.contains('?') || uri.contains('#') || uri.contains('\\') {
        return Err(MeshIoError::PathTraversal(uri.to_string()));
    }
    let decoded = percent_decode_strict(uri)?;
    if has_uri_scheme(&decoded)
        || decoded.starts_with('/')
        || decoded.contains('\\')
        || decoded.contains('?')
        || decoded.contains('#')
    {
        return Err(MeshIoError::PathTraversal(uri.to_string()));
    }

    let rel = Path::new(&decoded);
    if rel.is_absolute()
        || rel.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(MeshIoError::PathTraversal(uri.to_string()));
    }

    // Walk every component from canon_parent and reject symlinks.
    let mut cur = canon_parent.to_path_buf();
    for comp in rel.components() {
        if let Component::Normal(seg) = comp {
            cur.push(seg);
            let meta = fs::symlink_metadata(&cur).map_err(|_| {
                MeshIoError::Parse(format!("missing external glTF resource '{uri}'"))
            })?;
            if meta.file_type().is_symlink() {
                return Err(MeshIoError::PathTraversal(uri.to_string()));
            }
        }
    }

    let canon_target = fs::canonicalize(&cur)
        .map_err(|_| MeshIoError::Parse(format!("missing external glTF resource '{uri}'")))?;
    if !canon_target.starts_with(canon_parent) {
        return Err(MeshIoError::PathTraversal(uri.to_string()));
    }
    Ok(Some(canon_target))
}

/// Validates every external buffer and image URI in a `.gltf` stays strictly inside
/// `path.parent()` (blocking schemes, query/fragment, control chars, percent-encoded
/// traversal, `..`, absolute paths, and symlink escapes) and inlines `.bin` bytes as
/// `data:` URIs for `ogeom::io::read_gltf` under strict size/amplification caps.
pub fn resolve_confined_gltf(path: &Path) -> Result<String> {
    resolve_confined_gltf_with_limit(path, MAX_GLTF_JSON_BYTES)
}

fn resolve_confined_gltf_with_limit(path: &Path, max_json_bytes: u64) -> Result<String> {
    let parent = path
        .parent()
        .ok_or_else(|| MeshIoError::Parse("gltf path has no parent directory".into()))?;
    let canon_parent = fs::canonicalize(parent)?;
    let text = read_text_limited_lossy(path, max_json_bytes)?;
    let mut doc: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| MeshIoError::Parse(e.to_string()))?;

    // Validate image URIs even though ogeom-0.27.0 currently ignores them.
    if let Some(images) = doc.get("images").and_then(|v| v.as_array()) {
        if images.len() > MAX_GLTF_IMAGES {
            return Err(MeshIoError::InvalidData(format!(
                "glTF exceeds max image count ({} > {MAX_GLTF_IMAGES})",
                images.len()
            )));
        }
        for img in images {
            if let Some(uri) = img.get("uri").and_then(|u| u.as_str()) {
                let _ = validate_confined_uri(&canon_parent, uri)?;
            }
        }
    }

    if let Some(buffers) = doc.get_mut("buffers").and_then(|b| b.as_array_mut()) {
        if buffers.len() > MAX_GLTF_BUFFERS {
            return Err(MeshIoError::InvalidData(format!(
                "glTF exceeds max buffer count ({} > {MAX_GLTF_BUFFERS})",
                buffers.len()
            )));
        }
        let mut cache: HashMap<std::path::PathBuf, String> = HashMap::new();
        let mut total_inlined: u64 = 0;

        for buf in buffers {
            let Some(uri) = buf.get("uri").and_then(|u| u.as_str()).map(str::to_string) else {
                continue;
            };
            let Some(canon_target) = validate_confined_uri(&canon_parent, &uri)? else {
                // Already a validated data: URI; charge against total budget.
                total_inlined = total_inlined.saturating_add(uri.len() as u64);
                if total_inlined > MAX_GLTF_TOTAL_INLINED_BYTES {
                    return Err(MeshIoError::FileTooLarge(
                        total_inlined,
                        MAX_GLTF_TOTAL_INLINED_BYTES,
                    ));
                }
                continue;
            };

            let data_uri = if let Some(cached) = cache.get(&canon_target) {
                total_inlined = total_inlined.saturating_add(cached.len() as u64);
                if total_inlined > MAX_GLTF_TOTAL_INLINED_BYTES {
                    return Err(MeshIoError::FileTooLarge(
                        total_inlined,
                        MAX_GLTF_TOTAL_INLINED_BYTES,
                    ));
                }
                cached.clone()
            } else {
                let bytes = read_file_limited(&canon_target, MAX_GLTF_SINGLE_BIN_BYTES)?;
                let encoded = base64_encode(&bytes);
                let uri_str = format!("data:application/octet-stream;base64,{encoded}");
                total_inlined = total_inlined.saturating_add(uri_str.len() as u64);
                if total_inlined > MAX_GLTF_TOTAL_INLINED_BYTES {
                    return Err(MeshIoError::FileTooLarge(
                        total_inlined,
                        MAX_GLTF_TOTAL_INLINED_BYTES,
                    ));
                }
                cache.insert(canon_target, uri_str.clone());
                uri_str
            };

            buf["uri"] = serde_json::Value::String(data_uri);
        }
    }

    serde_json::to_string(&doc).map_err(|e| MeshIoError::Parse(e.to_string()))
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

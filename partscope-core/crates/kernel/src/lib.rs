use std::path::Path;
use thiserror::Error;

#[cfg(feature = "cadrum")]
pub mod cadrum_backend;
#[cfg(feature = "ogeom")]
pub mod ogeom_backend;
pub mod unified;

#[cfg(feature = "cadrum")]
pub use cadrum;
#[cfg(feature = "ogeom")]
pub use ogeom;
pub use unified::UnifiedKernel;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Topology {
    Triangles,
    Points,
}

#[derive(Debug, Error)]
pub enum KernelError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported format: {0}")]
    Unsupported(String),
    #[error("kernel error: {0}")]
    Backend(String),
}

pub type Result<T> = std::result::Result<T, KernelError>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Units {
    Mm,
    Inch,
    Meter,
    Centimeter,
    Unknown,
}

#[derive(Debug, Clone, Copy)]
pub struct LoadOpts {
    pub linear_deflection: f64,
    pub angular_deflection: f64,
}

impl Default for LoadOpts {
    fn default() -> Self {
        Self {
            linear_deflection: 0.1,
            angular_deflection: 0.35,
        }
    }
}

#[derive(Debug, Clone)]
pub struct EdgePolyline {
    pub edge_id: u64,
    pub positions: Vec<[f64; 3]>,
}

#[derive(Debug, Clone)]
pub struct MeshBuffers {
    pub topology: Topology,
    /// Vertex positions in f64 world space (rebase before GPU upload).
    pub positions: Vec<[f64; 3]>,
    pub normals: Vec<[f64; 3]>,
    pub indices: Vec<u32>,
    /// Per-triangle face ID (len == indices.len() / 3).
    pub face_ids: Vec<u64>,
    /// Per-triangle linear RGB color (len == indices.len() / 3).
    pub face_colors: Vec<[f32; 3]>,
    /// Optional per-vertex linear RGB color (PLY point clouds / vertex-colored meshes).
    pub vertex_colors: Option<Vec<[f32; 3]>>,
    pub edges: Vec<EdgePolyline>,
}

impl MeshBuffers {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn bbox(&self) -> Option<([f64; 3], [f64; 3])> {
        let first = *self.positions.first()?;
        let mut mn = first;
        let mut mx = first;
        for p in &self.positions[1..] {
            for i in 0..3 {
                mn[i] = mn[i].min(p[i]);
                mx[i] = mx[i].max(p[i]);
            }
        }
        Some((mn, mx))
    }
}

#[derive(Debug, Clone)]
pub enum SurfaceInfo {
    Plane,
    Cylinder {
        radius: f64,
        origin: [f64; 3],
        axis: [f64; 3],
    },
    Cone {
        radius: f64,
        semi_angle: f64,
    },
    Sphere {
        radius: f64,
    },
    Torus {
        major_radius: f64,
        minor_radius: f64,
    },
    Other,
}

#[derive(Debug, Clone)]
pub struct SolidMass {
    pub volume_mm3: f64,
    pub center_mm: [f64; 3],
}

#[derive(Debug, Clone)]
pub struct ScenePart {
    /// Uniform-density properties. Sheets, wires and unverified meshes have no solid volume.
    pub solid_mass: Option<SolidMass>,
    pub name: String,
    pub color: Option<[u8; 4]>,
    pub is_construction: bool,
    pub mesh: MeshBuffers,
}

#[derive(Debug, Clone)]
pub struct LoadSummary {
    pub backend: String,
    pub file_name: String,
    pub load_ms: f64,
    pub tess_ms: f64,
    pub unit_reported: Option<String>,
    pub product_names: Vec<String>,
    pub solid_count: usize,
    pub shell_count: usize,
    pub construction_count: usize,
    pub face_count: usize,
    pub edge_count: usize,
    pub colored_faces: usize,
    pub colored_products: usize,
    pub non_identity_placements: usize,
    pub analytic_surfaces: Vec<SurfaceInfo>,
    pub volume: Option<f64>,
    pub bbox_min: Option<[f64; 3]>,
    pub bbox_max: Option<[f64; 3]>,
    pub warnings: Vec<String>,
    pub mesh: MeshBuffers,
    pub parts: Vec<ScenePart>,
}

pub trait Kernel {
    fn name(&self) -> &'static str;
    fn load_and_tessellate(&self, path: &Path, opts: LoadOpts) -> Result<LoadSummary>;
}

pub fn clamp_load_opts(opts: LoadOpts) -> LoadOpts {
    let linear_deflection = if !opts.linear_deflection.is_finite() || opts.linear_deflection <= 0.0
    {
        0.1
    } else {
        opts.linear_deflection.clamp(1e-4, 100.0)
    };
    let angular_deflection =
        if !opts.angular_deflection.is_finite() || opts.angular_deflection <= 0.0 {
            0.35
        } else {
            opts.angular_deflection.clamp(0.02, 1.5)
        };
    LoadOpts {
        linear_deflection,
        angular_deflection,
    }
}

pub fn format_bbox(min: Option<[f64; 3]>, max: Option<[f64; 3]>) -> String {
    match (min, max) {
        (Some(mn), Some(mx)) => format!(
            "[{:.1},{:.1},{:.1}]..[{:.1},{:.1},{:.1}]",
            mn[0], mn[1], mn[2], mx[0], mx[1], mx[2]
        ),
        _ => "none".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mesh_bbox_computes_bounds() {
        let mesh = MeshBuffers {
            topology: Topology::Triangles,
            positions: vec![[50000.0, -25000.0, 10000.0], [50050.0, -24970.0, 10020.0]],
            normals: vec![[0.0, 0.0, 1.0]; 2],
            indices: vec![],
            face_ids: vec![],
            face_colors: vec![],
            vertex_colors: None,
            edges: vec![],
        };
        let (mn, mx) = mesh.bbox().expect("bbox");
        assert_eq!(mn, [50000.0, -25000.0, 10000.0]);
        assert_eq!(mx, [50050.0, -24970.0, 10020.0]);
    }
}

use crate::{EdgePolyline, Kernel, KernelError, LoadOpts, LoadSummary, MeshBuffers, Result, SurfaceInfo};
use cadrum::{Solid, Step, SurfaceKind, Tessellation, Unit};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

pub struct CadrumKernel;

fn step_has_open_shells(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.len() > 32 * 1024 * 1024 {
        return false;
    }
    let Ok(file) = File::open(path) else {
        return false;
    };
    let mut bytes = Vec::new();
    if file.take(32 * 1024 * 1024).read_to_end(&mut bytes).is_err() {
        return false;
    }
    bytes.windows(11).any(|w| w.eq_ignore_ascii_case(b"OPEN_SHELL("))
        || bytes
            .windows(26)
            .any(|w| w.eq_ignore_ascii_case(b"SHELL_BASED_SURFACE_MODEL("))
}

impl Kernel for CadrumKernel {
    fn name(&self) -> &'static str {
        "cadrum-0.9.3"
    }

    fn load_and_tessellate(&self, path: &Path, opts: LoadOpts) -> Result<LoadSummary> {
        let opts = crate::clamp_load_opts(opts);
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let t0 = Instant::now();
        let (solids, has_open_shells): (Vec<Solid>, bool) = match ext.as_str() {
            "step" | "stp" => {
                let mut file = File::open(path)?;
                let solids = Solid::read_step(
                    &mut file,
                    Step {
                        unit: Unit::Millimeter,
                        ..Default::default()
                    },
                )
                .map_err(|e| KernelError::Backend(e.to_string()))?;
                (solids, step_has_open_shells(path))
            }
            "brep" | "brp" => {
                let mut file = File::open(path)?;
                let solids =
                    Solid::read_brep(&mut file).map_err(|e| KernelError::Backend(e.to_string()))?;
                (solids, false)
            }
            other => {
                return Err(KernelError::Unsupported(format!(
                    "cadrum-0.9.3 has no .{other} importer (only STEP and BinTools BREP)"
                )));
            }
        };
        let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let t1 = Instant::now();
        let mesh_raw = Solid::mesh(
            solids.iter(),
            Tessellation {
                deflection_linear: opts.linear_deflection,
                deflection_angular: opts.angular_deflection,
                ..Default::default()
            },
        )
        .map_err(|e| KernelError::Backend(e.to_string()))?;
        let tess_ms = t1.elapsed().as_secs_f64() * 1000.0;

        let mut face_count = 0usize;
        let mut edge_count = 0usize;
        let mut colored_faces = 0usize;
        let mut analytic_surfaces = Vec::new();
        let mut total_vol = 0.0f64;

        let mut moment = [0.0; 3];
        for s in &solids {
            let volume = s.volume();
            total_vol += volume;
            for (sum, c) in moment.iter_mut().zip(s.center().to_array()) {
                *sum += c * volume;
            }
            for f in s.iter_face() {
                face_count += 1;
                if s.colormap().contains_key(&f.id()) {
                    colored_faces += 1;
                }
                if let Some(surf) = f.surface() {
                    let info = match surf.kind {
                        SurfaceKind::Plane => SurfaceInfo::Plane,
                        SurfaceKind::Cylinder { radius } => SurfaceInfo::Cylinder {
                            radius,
                            origin: [surf.origin.x, surf.origin.y, surf.origin.z],
                            axis: [surf.axis_z.x, surf.axis_z.y, surf.axis_z.z],
                        },
                        SurfaceKind::Cone { radius, semi_angle } => SurfaceInfo::Cone {
                            radius,
                            semi_angle,
                        },
                        SurfaceKind::Sphere { radius } => SurfaceInfo::Sphere { radius },
                        SurfaceKind::Torus {
                            major_radius,
                            minor_radius,
                        } => SurfaceInfo::Torus {
                            major_radius,
                            minor_radius,
                        },
                    };
                    analytic_surfaces.push(info);
                } else {
                    analytic_surfaces.push(SurfaceInfo::Other);
                }
            }
            edge_count += s.iter_edge().count();
        }

        // Convert NaN-separated edge polylines into EdgePolyline items.
        let mut edges = Vec::new();
        let mut current: Vec<[f64; 3]> = Vec::new();
        let mut eid = 0u64;
        for pt in &mesh_raw.edges {
            if pt.x.is_nan() || pt.y.is_nan() || pt.z.is_nan() {
                if current.len() >= 2 {
                    edges.push(EdgePolyline {
                        edge_id: eid,
                        positions: std::mem::take(&mut current),
                    });
                    eid += 1;
                } else {
                    current.clear();
                }
            } else {
                current.push([pt.x, pt.y, pt.z]);
            }
        }
        if current.len() >= 2 {
            edges.push(EdgePolyline {
                edge_id: eid,
                positions: current,
            });
        }

        let default_color = [0.68f32, 0.74, 0.80];
        let tri_count = mesh_raw.indices.len() / 3;
        let face_colors: Vec<[f32; 3]> = (0..tri_count)
            .map(|ti| {
                mesh_raw
                    .face_ids
                    .get(ti)
                    .and_then(|fid| mesh_raw.colormap.get(fid))
                    .map(|c| [c.r, c.g, c.b])
                    .unwrap_or(default_color)
            })
            .collect();

        let mut indices = Vec::with_capacity(mesh_raw.indices.len());
        for &i in &mesh_raw.indices {
            let idx = u32::try_from(i)
                .map_err(|_| KernelError::Backend("mesh vertex index exceeded u32::MAX".into()))?;
            indices.push(idx);
        }

        let mesh = MeshBuffers {
            topology: crate::Topology::Triangles,
            positions: mesh_raw
                .vertices
                .iter()
                .map(|v| [v.x, v.y, v.z])
                .collect(),
            normals: mesh_raw
                .normals
                .iter()
                .map(|n| [n.x, n.y, n.z])
                .collect(),
            indices,
            face_ids: mesh_raw.face_ids.clone(),
            face_colors,
            vertex_colors: None,
            edges,
        };
        let bbox = mesh.bbox();

        let mut warnings = Vec::new();
        if solids.is_empty() {
            warnings.push(
                "0 solids returned (open shells/surfaces are dropped by solids_of())".to_string(),
            );
        } else if has_open_shells {
            warnings.push(
                "file contains open shells/surfaces which are dropped by cadrum solids_of()"
                    .to_string(),
            );
        }

        let file_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let part_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Part")
            .to_string();
        let parts = vec![crate::ScenePart {
            name: part_name,
            solid_mass: (total_vol.is_finite() && total_vol > 0.0 && moment.iter().all(|v| v.is_finite()))
                .then(|| crate::SolidMass {
                    volume_mm3: total_vol,
                    center_mm: moment.map(|c| c / total_vol),
                }),
            color: None,
            is_construction: false,
            mesh: mesh.clone(),
        }];

        Ok(LoadSummary {
            backend: self.name().to_string(),
            file_name,
            load_ms,
            tess_ms,
            // cadrum converts into caller's target Unit and never reports the file's original unit.
            unit_reported: None,
            product_names: Vec::new(),
            solid_count: solids.len(),
            shell_count: 0,
            construction_count: 0,
            face_count,
            edge_count,
            colored_faces,
            colored_products: solids
                .iter()
                .filter(|s| s.colormap().contains_key(&s.id()))
                .count(),
            non_identity_placements: 0,
            analytic_surfaces,
            volume: if solids.is_empty() {
                None
            } else {
                Some(total_vol)
            },
            bbox_min: bbox.map(|b| b.0),
            bbox_max: bbox.map(|b| b.1),
            warnings,
            mesh,
            parts,
        })
    }
}

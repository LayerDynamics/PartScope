use crate::{
    EdgePolyline, Kernel, KernelError, LoadOpts, LoadSummary, MeshBuffers, Result, Topology,
};
use partscope_meshio::{load_mesh, Topology as MeshTopo};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

/// Routes every supported CAD and mesh extension to the best backend:
/// - `.step`/`.stp` -> `OgeomKernel` (full assembly tree, names, instancing, open shells),
///   falling back to `CadrumKernel` if `ogeom` errors.
/// - `.iges`/`.igs` -> `OgeomKernel`.
/// - `.brep`/`.brp` -> sniff header (`DBRep_DrawableShape` ASCII -> `OgeomKernel`, binary -> `CadrumKernel`).
/// - `.stl`/`.obj`/`.ply`/`.3mf`/`.gltf`/`.glb` -> pure-Rust `partscope-meshio`.
pub struct UnifiedKernel;

fn sniff_is_ascii_brep(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 64];
    let mut filled = 0usize;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    let head = &buf[..filled];
    std::str::from_utf8(head)
        .map(|s| s.trim_start().starts_with("DBRep_DrawableShape"))
        .unwrap_or(false)
}

impl UnifiedKernel {
    pub fn load_with_preference(
        &self,
        path: &Path,
        opts: LoadOpts,
        preferred_backend: Option<&str>,
    ) -> Result<LoadSummary> {
        if let Some(pref) = preferred_backend {
            if !matches!(pref, "ogeom" | "cadrum") {
                return Err(KernelError::Unsupported(format!(
                    "unknown preferred_backend: '{pref}' (expected 'ogeom' or 'cadrum')"
                )));
            }
        }
        let opts = crate::clamp_load_opts(opts);
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        match ext.as_str() {
            "stl" | "obj" | "ply" | "3mf" | "gltf" | "glb" => {
                let t0 = Instant::now();
                let asset = load_mesh(path).map_err(|e| KernelError::Backend(e.to_string()))?;
                let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
                let bbox = asset.bbox();
                let topo = match asset.topology {
                    MeshTopo::Triangles => Topology::Triangles,
                    MeshTopo::Points => Topology::Points,
                };
                let product_names: Vec<String> =
                    asset.nodes.iter().map(|n| n.name.clone()).collect();
                let mesh = MeshBuffers {
                    topology: topo,
                    positions: asset.positions,
                    normals: asset.normals,
                    indices: asset.indices,
                    face_ids: asset.face_ids,
                    face_colors: asset.face_colors,
                    vertex_colors: asset.vertex_colors,
                    edges: Vec::<EdgePolyline>::new(),
                };
                let part_name = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Mesh")
                    .to_string();
                let parts = vec![crate::ScenePart {
                    name: part_name,
                    color: None,
                    is_construction: false,
                    solid_mass: None,
                    mesh: mesh.clone(),
                }];
                Ok(LoadSummary {
                    backend: format!("meshio-{}", asset.format),
                    file_name: path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string(),
                    load_ms,
                    tess_ms: 0.0,
                    unit_reported: None,
                    product_names,
                    solid_count: 0,
                    shell_count: 0,
                    construction_count: 0,
                    face_count: mesh.triangle_count(),
                    edge_count: 0,
                    colored_faces: 0,
                    colored_products: 0,
                    non_identity_placements: 0,
                    analytic_surfaces: Vec::new(),
                    volume: None,
                    bbox_min: bbox.map(|b| b.0),
                    bbox_max: bbox.map(|b| b.1),
                    warnings: asset.warnings,
                    mesh,
                    parts,
                })
            }
            "step" | "stp" => {
                if preferred_backend == Some("cadrum") {
                    #[cfg(feature = "cadrum")]
                    {
                        return crate::cadrum_backend::CadrumKernel.load_and_tessellate(path, opts);
                    }
                    #[cfg(not(feature = "cadrum"))]
                    {
                        return Err(KernelError::Unsupported("cadrum feature disabled".into()));
                    }
                }
                #[cfg(feature = "ogeom")]
                {
                    let ogeom_err = match crate::ogeom_backend::OgeomKernel
                        .load_and_tessellate(path, opts)
                    {
                        Ok(summary) => return Ok(summary),
                        Err(e) => e,
                    };
                    #[cfg(feature = "cadrum")]
                    {
                        if preferred_backend != Some("ogeom") {
                            match crate::cadrum_backend::CadrumKernel
                                .load_and_tessellate(path, opts)
                            {
                                Ok(mut fb) => {
                                    fb.warnings.push(format!(
                                        "fell back from ogeom to cadrum: {ogeom_err}"
                                    ));
                                    return Ok(fb);
                                }
                                Err(cadrum_err) => {
                                    return Err(KernelError::Backend(format!(
                                        "both backends failed — ogeom: {ogeom_err}; cadrum: {cadrum_err}"
                                    )));
                                }
                            }
                        }
                    }
                    Err(ogeom_err)
                }
                #[cfg(all(not(feature = "ogeom"), feature = "cadrum"))]
                {
                    crate::cadrum_backend::CadrumKernel.load_and_tessellate(path, opts)
                }
                #[cfg(all(not(feature = "ogeom"), not(feature = "cadrum")))]
                {
                    Err(KernelError::Unsupported("no CAD kernel enabled".into()))
                }
            }
            "iges" | "igs" => {
                #[cfg(feature = "ogeom")]
                {
                    crate::ogeom_backend::OgeomKernel.load_and_tessellate(path, opts)
                }
                #[cfg(not(feature = "ogeom"))]
                {
                    Err(KernelError::Unsupported(
                        "IGES requires the ogeom backend".into(),
                    ))
                }
            }
            "brep" | "brp" => {
                if sniff_is_ascii_brep(path) {
                    #[cfg(feature = "ogeom")]
                    {
                        return crate::ogeom_backend::OgeomKernel.load_and_tessellate(path, opts);
                    }
                    #[cfg(not(feature = "ogeom"))]
                    {
                        return Err(KernelError::Unsupported(
                            "ASCII BREP requires the ogeom backend".into(),
                        ));
                    }
                }
                #[cfg(feature = "cadrum")]
                {
                    crate::cadrum_backend::CadrumKernel.load_and_tessellate(path, opts)
                }
                #[cfg(not(feature = "cadrum"))]
                {
                    Err(KernelError::Unsupported(
                        "binary BinTools BREP requires the cadrum backend".into(),
                    ))
                }
            }
            other => Err(KernelError::Unsupported(format!(
                "unsupported file format: .{other}"
            ))),
        }
    }
}

impl Kernel for UnifiedKernel {
    fn name(&self) -> &'static str {
        "unified"
    }

    fn load_and_tessellate(&self, path: &Path, opts: LoadOpts) -> Result<LoadSummary> {
        self.load_with_preference(path, opts, None)
    }
}

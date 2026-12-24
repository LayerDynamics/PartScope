use crate::{
    EdgePolyline, Kernel, KernelError, LoadOpts, LoadSummary, MeshBuffers, Result, SurfaceInfo,
};
use ogeom::algo::{shape_bounds, volume_properties};
use ogeom::core::Tolerances;
use ogeom::doc::ProductKind;
use ogeom::geom::SurfaceGeometry;
use ogeom::io::{brep, read_iges, read_step};
use ogeom::mesh::{face_meshes_for, polyline_of_edge, Deflection};
use ogeom::topo::{explore, explore_unique, Filter, NodeData, Shape, ShapeType};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

const MAX_CAD_FILE_BYTES: u64 = 256 * 1024 * 1024;

pub struct OgeomKernel;

fn read_cad_text_lossy(path: &Path) -> Result<String> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_CAD_FILE_BYTES {
        return Err(KernelError::Backend(format!(
            "CAD file too large: {} bytes (max {MAX_CAD_FILE_BYTES})",
            meta.len()
        )));
    }
    let file = File::open(path)?;
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(16 * 1024 * 1024));
    file.take(MAX_CAD_FILE_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_CAD_FILE_BYTES {
        return Err(KernelError::Backend(format!(
            "CAD file exceeded {MAX_CAD_FILE_BYTES} bytes while reading"
        )));
    }
    match String::from_utf8(bytes) {
        Ok(s) => Ok(s),
        Err(err) => {
            // Preserve ISO-8859-1 / Latin-1 CAD headers (e.g. `°`, `Ø`, accented names).
            let raw = err.into_bytes();
            Ok(raw.into_iter().map(char::from).collect())
        }
    }
}

fn scale_mm_label(scale_mm: f64) -> String {
    if (scale_mm - 1.0).abs() < 1e-6 {
        "mm (scale=1.0)".to_string()
    } else if (scale_mm - 25.4).abs() < 1e-4 {
        "inch (scale=25.4)".to_string()
    } else if (scale_mm - 1000.0).abs() < 1e-3 {
        "m (scale=1000.0)".to_string()
    } else if (scale_mm - 10.0).abs() < 1e-4 {
        "cm (scale=10.0)".to_string()
    } else {
        format!("scale={scale_mm:.6} mm")
    }
}

/// Strips `/* ... */` comments outside `'...'` string literals from a STEP fragment.
fn strip_step_comments(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    while i < bytes.len() {
        if in_str {
            if bytes[i] == b'\'' {
                out.push('\'');
                i += 1;
                if i < bytes.len() && bytes[i] == b'\'' {
                    out.push('\'');
                    i += 1;
                } else {
                    in_str = false;
                }
            } else {
                out.push(bytes[i] as char);
                i += 1;
            }
        } else if bytes[i] == b'\'' {
            in_str = true;
            out.push('\'');
            i += 1;
        } else if bytes[i] == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            i = (i + 2).min(bytes.len());
            out.push(' ');
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn parse_entity_ref(s: &str) -> Option<u64> {
    let t = s.trim();
    let rest = t.strip_prefix('#')?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    rest[..end].parse::<u64>().ok()
}

fn parse_step_float(s: &str) -> Option<f64> {
    let mut norm = s.trim().to_string();
    // Support Fortran D/d exponent notation (`2.54D+01`).
    norm = norm.replace(['D', 'd'], "E");
    let v: f64 = norm.parse().ok()?;
    if v.is_finite() && v > 0.0 {
        Some(v)
    } else {
        None
    }
}

fn si_prefix_to_mm(si_upper: &str) -> Option<f64> {
    let idx = si_upper.find("SI_UNIT(")?;
    let args = &si_upper[idx + "SI_UNIT(".len()..];
    let end = args.find(')')?;
    let mut parts = args[..end].split(',');
    let prefix = parts.next()?.trim();
    let name = parts.next()?.trim();
    if name != ".METRE." {
        return None;
    }
    match prefix {
        ".MILLI." => Some(1.0),
        ".CENTI." => Some(10.0),
        ".DECI." => Some(100.0),
        "$" | "" => Some(1000.0),
        ".MICRO." => Some(0.001),
        ".NANO." => Some(1e-6),
        ".KILO." => Some(1_000_000.0),
        _ => None,
    }
}

/// Entity-scoped fallback parser for ISO-10303-21 `CONVERSION_BASED_UNIT` +
/// `LENGTH_MEASURE_WITH_UNIT` + referenced `SI_UNIT` (ignores comments and angular units,
/// supports Fortran `D` exponents, and avoids full-file duplicate allocations).
pub(crate) fn detect_step_length_unit_scale_mm(text: &str) -> Option<(f64, String)> {
    let mut conv_entities: Vec<String> = Vec::new();
    let mut lmw_entities: HashMap<u64, String> = HashMap::new();
    let mut si_entities: HashMap<u64, String> = HashMap::new();

    // Scan entity statements only within DATA section if present.
    let scan_src = match text.find("DATA;") {
        Some(idx) => &text[idx + 5..],
        None => text,
    };

    let bytes = scan_src.as_bytes();
    let mut i = 0;
    let mut in_str = false;
    let mut in_comment = false;
    let mut stmt_start: Option<usize> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if in_comment {
            if b == b'*' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
                in_comment = false;
                i += 2;
                continue;
            }
            i += 1;
            continue;
        }
        if in_str {
            if b == b'\'' {
                if i + 1 < bytes.len() && bytes[i + 1] == b'\'' {
                    i += 2;
                    continue;
                }
                in_str = false;
            }
            i += 1;
            continue;
        }
        if b == b'\'' {
            in_str = true;
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'*' {
            in_comment = true;
            i += 2;
            continue;
        }
        if stmt_start.is_none() && b == b'#' {
            stmt_start = Some(i);
        } else if b == b';' {
            if let Some(start) = stmt_start.take() {
                let stmt = &scan_src[start..i];
                if let Some(eq_idx) = stmt.find('=') {
                    let id_str = stmt[1..eq_idx].trim();
                    let body = &stmt[eq_idx + 1..];
                    // Quick case-insensitive byte substring checks before allocating.
                    let has_conv = contains_ascii_icase(body, "CONVERSION_BASED_UNIT");
                    let has_lmw = contains_ascii_icase(body, "LENGTH_MEASURE_WITH_UNIT");
                    let has_si = contains_ascii_icase(body, "SI_UNIT");
                    if has_conv || has_lmw || has_si {
                        if let Ok(id) = id_str.parse::<u64>() {
                            let clean = strip_step_comments(body).to_ascii_uppercase();
                            let compact: String = clean.split_whitespace().collect();
                            if has_conv && compact.contains("CONVERSION_BASED_UNIT(") {
                                conv_entities.push(compact.clone());
                            }
                            if has_lmw && compact.contains("LENGTH_MEASURE_WITH_UNIT(") {
                                lmw_entities.insert(id, compact.clone());
                            }
                            if has_si && compact.contains("SI_UNIT(") {
                                si_entities.insert(id, compact);
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }

    for conv in &conv_entities {
        // Require a length unit context and skip angular units.
        if !conv.contains("LENGTH_UNIT")
            || conv.contains("PLANE_ANGLE_UNIT")
            || conv.contains("SOLID_ANGLE_UNIT")
        {
            continue;
        }
        let Some(c_idx) = conv.find("CONVERSION_BASED_UNIT(") else {
            continue;
        };
        let rest = &conv[c_idx + "CONVERSION_BASED_UNIT(".len()..];
        let Some(end) = rest.find(')') else {
            continue;
        };
        let args = &rest[..end];
        let Some((_, ref_part)) = args.split_once(',') else {
            continue;
        };
        let Some(lmw_id) = parse_entity_ref(ref_part) else {
            continue;
        };
        let Some(lmw) = lmw_entities.get(&lmw_id) else {
            continue;
        };
        let Some(l_idx) = lmw.find("LENGTH_MEASURE_WITH_UNIT(") else {
            continue;
        };
        let l_args = &lmw[l_idx + "LENGTH_MEASURE_WITH_UNIT(".len()..];
        let inner = if let Some(after_lm) = l_args.strip_prefix("LENGTH_MEASURE(") {
            let Some(val_end) = after_lm.find(')') else {
                continue;
            };
            let Some(factor) = parse_step_float(&after_lm[..val_end]) else {
                continue;
            };
            let after_val = after_lm[val_end + 1..].trim_start();
            let Some(si_ref_str) = after_val.strip_prefix(',') else {
                continue;
            };
            (factor, si_ref_str)
        } else {
            let Some((val_str, si_ref_str)) = l_args.split_once(',') else {
                continue;
            };
            let Some(factor) = parse_step_float(val_str) else {
                continue;
            };
            (factor, si_ref_str)
        };
        let (factor, si_ref_str) = inner;
        if (factor - 1.0).abs() < 1e-9 {
            continue;
        }
        let Some(si_id) = parse_entity_ref(si_ref_str) else {
            continue;
        };
        let Some(si_body) = si_entities.get(&si_id) else {
            continue;
        };
        let Some(unit_mm) = si_prefix_to_mm(si_body) else {
            continue;
        };
        let scale_mm = factor * unit_mm;
        if scale_mm.is_finite() && scale_mm > 0.0 {
            return Some((scale_mm, scale_mm_label(scale_mm)));
        }
    }
    None
}

fn contains_ascii_icase(haystack: &str, needle_upper: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle_upper.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

fn push_flat_normals(
    positions: &[[f64; 3]],
    indices: &[u32],
    normals: &mut [[f64; 3]],
    start_tri: usize,
) {
    let total_tris = indices.len() / 3;
    for ti in start_tri..total_tris {
        let i0 = indices[ti * 3] as usize;
        let i1 = indices[ti * 3 + 1] as usize;
        let i2 = indices[ti * 3 + 2] as usize;
        let (Some(&a), Some(&b), Some(&c)) =
            (positions.get(i0), positions.get(i1), positions.get(i2))
        else {
            continue;
        };
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let nx = u[1] * v[2] - u[2] * v[1];
        let ny = u[2] * v[0] - u[0] * v[2];
        let nz = u[0] * v[1] - u[1] * v[0];
        let len = (nx * nx + ny * ny + nz * nz).sqrt();
        let n = if len.is_finite() && len > 1e-12 {
            [nx / len, ny / len, nz / len]
        } else {
            [0.0, 0.0, 1.0]
        };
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
}

impl Kernel for OgeomKernel {
    fn name(&self) -> &'static str {
        "ogeom-0.27.0"
    }

    fn load_and_tessellate(&self, path: &Path, opts: LoadOpts) -> Result<LoadSummary> {
        let opts = crate::clamp_load_opts(opts);
        let ext = path
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();

        let t0 = Instant::now();
        let text = read_cad_text_lossy(path)?;
        // Type 114 bicubic patches can exhaust the synchronous viewer worker
        // under fine subdivision. Detect directory records, independent of filename.
        let mut opts = opts;
        let spline_preview = matches!(ext.as_str(), "igs" | "iges") && text.lines().any(|line| {
            line.as_bytes().get(72) == Some(&b'D') && line.get(..8).map(str::trim) == Some("114")
        }) && (opts.linear_deflection < 1.5 || opts.angular_deflection < 0.6);
        if spline_preview {
            opts.linear_deflection = opts.linear_deflection.max(1.5);
            opts.angular_deflection = opts.angular_deflection.max(0.6);
        }
        let tol = Tolerances::default();
        let defl = Deflection::curvature_only(opts.linear_deflection, opts.angular_deflection)
            .map_err(|e| KernelError::Backend(e.to_string()))?;

        let mut fallback_scale = 1.0f64;
        let (doc, shapes, solid_count, shell_count, unit_reported, mut warnings) = match ext.as_str() {
            "step" | "stp" => {
                let imp = read_step(&text, tol)
                    .map_err(|e| KernelError::Backend(e.to_string()))?;
                let mut shapes: Vec<(Option<ogeom::doc::ProductId>, Shape, Option<[f32; 3]>)> =
                    Vec::new();
                for root in imp.document.roots() {
                    if let Ok(occs) = imp.document.occurrences_of(root) {
                        for occ in occs {
                            let c = occ
                                .colour
                                .map(|col| [col.r as f32, col.g as f32, col.b as f32]);
                            shapes.push((Some(occ.part), occ.shape, c));
                        }
                    }
                }
                if shapes.is_empty() {
                    for s in imp.solids.iter().chain(imp.shells.iter()) {
                        shapes.push((None, s.clone(), None));
                    }
                }

                let missed_unit = (imp.report.scale_mm - 1.0).abs() < 1e-9
                    && imp
                        .report
                        .warnings
                        .iter()
                        .any(|w| w.to_ascii_lowercase().contains("no length unit found"));
                let (unit_str, warnings) = if missed_unit {
                    if let Some((scale_mm, label)) = detect_step_length_unit_scale_mm(&text) {
                        fallback_scale = scale_mm;
                        let kept: Vec<String> = imp
                            .report
                            .warnings
                            .into_iter()
                            .filter(|w| !w.to_ascii_lowercase().contains("no length unit found"))
                            .collect();
                        (Some(label), kept)
                    } else {
                        (Some(scale_mm_label(imp.report.scale_mm)), imp.report.warnings)
                    }
                } else {
                    (Some(scale_mm_label(imp.report.scale_mm)), imp.report.warnings)
                };

                (
                    imp.document,
                    shapes,
                    imp.solids.len(),
                    imp.shells.len(),
                    unit_str,
                    warnings,
                )
            }
            "iges" | "igs" => {
                let imp = read_iges(&text, tol)
                    .map_err(|e| KernelError::Backend(e.to_string()))?;
                let mut shapes = Vec::new();
                for s in imp
                    .solids
                    .iter()
                    .chain(imp.sheets.iter())
                    .chain(imp.wires.iter())
                {
                    shapes.push((None, s.clone(), None));
                }
                (
                    imp.document,
                    shapes,
                    imp.solids.len(),
                    imp.sheets.len(),
                    Some(scale_mm_label(imp.report.scale_mm)),
                    imp.report.warnings,
                )
            }
            "brep" | "brp" => {
                let (model, root) =
                    brep::read(&text, tol).map_err(|e| KernelError::Backend(e.to_string()))?;
                let doc = ogeom::doc::Document::over(model);
                let solid_count = explore(doc.model(), &root, Filter::OfType(ShapeType::Solid))
                    .map(|v| v.len())
                    .unwrap_or(0);
                let shell_count = if solid_count == 0 {
                    explore(doc.model(), &root, Filter::OfType(ShapeType::Shell))
                        .map(|v| v.len())
                        .unwrap_or(0)
                } else {
                    0
                };
                (
                    doc,
                    vec![(None, root, None)],
                    solid_count,
                    shell_count,
                    None,
                    Vec::new(),
                )
            }
            other => {
                return Err(KernelError::Unsupported(format!(
                    "ogeom backend does not handle .{other}"
                )));
            }
        };
        let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

        let mut product_names = Vec::new();
        let mut colored_product_ids: HashSet<u32> = HashSet::new();
        let mut non_identity_placements = 0usize;
        for (pid, prod) in doc.products() {
            if !prod.name.is_empty() {
                product_names.push(prod.name.clone());
            }
            if prod.colour.is_some() {
                colored_product_ids.insert(pid.index());
            }
            if let ProductKind::Assembly { children } = &prod.kind {
                for ch in children {
                    if !ch.location.is_identity() {
                        non_identity_placements += 1;
                    }
                    if ch.colour.is_some() {
                        colored_product_ids.insert(ch.product.index());
                    }
                }
            }
        }
        if spline_preview {
            warnings.push("IGES Type 114 detected: using draft tessellation for this document".into());
        }
        let construction_count = doc.construction().len();

        let t1 = Instant::now();
        let model = doc.model();
        let mut positions: Vec<[f64; 3]> = Vec::new();
        let mut normals: Vec<[f64; 3]> = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut face_ids: Vec<u64> = Vec::new();
        let mut face_colors: Vec<[f32; 3]> = Vec::new();
        let mut edges: Vec<EdgePolyline> = Vec::new();
        let mut analytic_surfaces: Vec<SurfaceInfo> = Vec::new();
        let mut face_count = 0usize;
        let mut edge_count = 0usize;
        let mut colored_faces = 0usize;
        let mut total_vol = 0.0f64;
        let mut has_vol = false;
        let mut bmin = [f64::INFINITY; 3];
        let mut bmax = [f64::NEG_INFINITY; 3];
        let mut has_bbox = false;

        let default_color = [0.68f32, 0.74, 0.80];
        let scaled_defl = if (fallback_scale - 1.0).abs() > 1e-9 {
            Deflection::curvature_only(
                (opts.linear_deflection / fallback_scale).clamp(1e-4, 100.0),
                opts.angular_deflection,
            )
            .unwrap_or(defl)
        } else {
            defl
        };

        let mut parts: Vec<crate::ScenePart> = Vec::new();
        let file_stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Part")
            .to_string();

        for (shape_idx, (prod_id, shape, occ_color)) in shapes.iter().enumerate() {
            let mut part_positions: Vec<[f64; 3]> = Vec::new();
            let mut part_normals: Vec<[f64; 3]> = Vec::new();
            let mut part_indices: Vec<u32> = Vec::new();
            let mut part_face_ids: Vec<u64> = Vec::new();
            let mut part_face_colors: Vec<[f32; 3]> = Vec::new();
            let mut part_edges: Vec<EdgePolyline> = Vec::new();
            let mut part_color_rgba: Option<[u8; 4]> = None;

            if occ_color.is_some() || doc.colour_of(shape).is_some() {
                if let Some(pid) = prod_id {
                    colored_product_ids.insert(pid.index());
                }
            }
            if let Some(c) = occ_color.or_else(|| {
                doc.colour_of(shape)
                    .map(|col| [col.r as f32, col.g as f32, col.b as f32])
            }) {
                part_color_rgba = Some([
                    (c[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (c[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (c[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                    255,
                ]);
            }

            if let Ok(aabb) = shape_bounds(model, shape, tol) {
                if let (Some(lo), Some(hi)) = (aabb.low(), aabb.high()) {
                    if [lo.x, lo.y, lo.z, hi.x, hi.y, hi.z]
                        .iter()
                        .all(|v| v.is_finite())
                    {
                        has_bbox = true;
                        bmin[0] = bmin[0].min(lo.x * fallback_scale);
                        bmin[1] = bmin[1].min(lo.y * fallback_scale);
                        bmin[2] = bmin[2].min(lo.z * fallback_scale);
                        bmax[0] = bmax[0].max(hi.x * fallback_scale);
                        bmax[1] = bmax[1].max(hi.y * fallback_scale);
                        bmax[2] = bmax[2].max(hi.z * fallback_scale);
                    }
                }
            }

            // Only call volume_properties on shapes that actually contain solids.
            let is_solid_shape = explore(model, shape, Filter::OfType(ShapeType::Solid))
                .map(|v| !v.is_empty())
                .unwrap_or(false);
            let mut solid_mass = None;
            if is_solid_shape {
                if let Ok(mp) = volume_properties(model, shape, scaled_defl, tol) {
                    if mp.mass.is_finite() {
                        let volume_mm3 = mp.mass * fallback_scale.powi(3);
                        let center_mm = [mp.centre.x, mp.centre.y, mp.centre.z].map(|c| c * fallback_scale);
                        if volume_mm3.is_finite() && volume_mm3 > 0.0 && center_mm.iter().all(|v| v.is_finite()) {
                            solid_mass = Some(crate::SolidMass { volume_mm3, center_mm });
                        }
                        total_vol += volume_mm3;
                        has_vol = true;
                    }
                }
            }

            let shape_defl = if let Ok(aabb) = shape_bounds(model, shape, tol) {
                let diag = aabb.diagonal();
                if diag.is_finite() && diag > 0.0 {
                    let chord = (opts.linear_deflection / fallback_scale)
                        .max(diag * 1e-4)
                        .clamp(1e-4, 100.0);
                    Deflection::curvature_only(chord, opts.angular_deflection)
                        .unwrap_or(scaled_defl)
                } else {
                    scaled_defl
                }
            } else {
                scaled_defl
            };

            // Use unshared per-face meshes so 90° edges stay crisp while cylinders stay smooth.
            if let Ok((face_meshes, _chords)) =
                face_meshes_for(model, shape, shape_defl, None, tol)
            {
                for (fi, (f, tri_res)) in face_meshes.into_iter().enumerate() {
                    let global_face_id = face_count as u64;
                    face_count += 1;

                    let direct_color = doc.colour_of(&f);
                    if direct_color.is_some() {
                        colored_faces += 1;
                    }
                    let resolved = prod_id
                        .and_then(|pid| doc.resolved_colour(pid, &f))
                        .or(direct_color)
                        .map(|c| [c.r as f32, c.g as f32, c.b as f32])
                        .or(*occ_color)
                        .unwrap_or(default_color);
                    if part_color_rgba.is_none() && (direct_color.is_some() || prod_id.and_then(|pid| doc.resolved_colour(pid, &f)).is_some()) {
                        part_color_rgba = Some([
                            (resolved[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                            (resolved[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                            (resolved[2].clamp(0.0, 1.0) * 255.0).round() as u8,
                            255,
                        ]);
                    }
                    let _ = fi;

                    if let Some(node) = model.node(&f) {
                        if let NodeData::Face(fd) = node.data() {
                            if let Some(surf_data) = model.geometry().surface(fd.surface) {
                                let info = match surf_data {
                                    SurfaceGeometry::Plane(_) => SurfaceInfo::Plane,
                                    SurfaceGeometry::Cylinder(c) => SurfaceInfo::Cylinder {
                                        radius: c.cylinder().radius() * fallback_scale,
                                        origin: [
                                            c.cylinder().axis().location.x * fallback_scale,
                                            c.cylinder().axis().location.y * fallback_scale,
                                            c.cylinder().axis().location.z * fallback_scale,
                                        ],
                                        axis: [
                                            c.cylinder().axis().direction.x(),
                                            c.cylinder().axis().direction.y(),
                                            c.cylinder().axis().direction.z(),
                                        ],
                                    },
                                    SurfaceGeometry::Cone(c) => SurfaceInfo::Cone {
                                        radius: c.cone().reference_radius() * fallback_scale,
                                        semi_angle: c.cone().half_angle(),
                                    },
                                    SurfaceGeometry::Sphere(s) => SurfaceInfo::Sphere {
                                        radius: s.sphere().radius() * fallback_scale,
                                    },
                                    SurfaceGeometry::Torus(t) => SurfaceInfo::Torus {
                                        major_radius: t.torus().major_radius() * fallback_scale,
                                        minor_radius: t.torus().minor_radius() * fallback_scale,
                                    },
                                    _ => SurfaceInfo::Other,
                                };
                                analytic_surfaces.push(info);
                            }
                        }
                    }

                    if let Ok(tri_mesh) = tri_res {
                        let Ok(base) = u32::try_from(positions.len()) else {
                            warnings.push("mesh vertex count exceeded u32::MAX; truncating remaining faces".into());
                            break;
                        };
                        let Ok(part_base) = u32::try_from(part_positions.len()) else {
                            warnings.push("part vertex count exceeded u32::MAX; truncating remaining faces".into());
                            break;
                        };
                        let start_tri = indices.len() / 3;
                        let part_start_tri = part_indices.len() / 3;
                        let has_normals = tri_mesh.normals.len() == tri_mesh.positions.len();
                        for (vi, p) in tri_mesh.positions.iter().enumerate() {
                            let pt = [
                                p.x * fallback_scale,
                                p.y * fallback_scale,
                                p.z * fallback_scale,
                            ];
                            let nrm = if has_normals {
                                let n = tri_mesh.normals[vi];
                                let len = (n.x * n.x + n.y * n.y + n.z * n.z).sqrt();
                                if len.is_finite() && len > 1e-12 {
                                    [n.x / len, n.y / len, n.z / len]
                                } else {
                                    [0.0, 0.0, 1.0]
                                }
                            } else {
                                [0.0, 0.0, 1.0]
                            };
                            positions.push(pt);
                            normals.push(nrm);
                            part_positions.push(pt);
                            part_normals.push(nrm);
                        }
                        let vlen = tri_mesh.positions.len() as u32;
                        for tri in &tri_mesh.triangles {
                            if tri[0] >= vlen || tri[1] >= vlen || tri[2] >= vlen {
                                continue;
                            }
                            if let (Some(i0), Some(i1), Some(i2)) = (
                                base.checked_add(tri[0]),
                                base.checked_add(tri[1]),
                                base.checked_add(tri[2]),
                            ) {
                                indices.push(i0);
                                indices.push(i1);
                                indices.push(i2);
                                face_ids.push(global_face_id);
                                face_colors.push(resolved);
                            }
                            if let (Some(p0), Some(p1), Some(p2)) = (
                                part_base.checked_add(tri[0]),
                                part_base.checked_add(tri[1]),
                                part_base.checked_add(tri[2]),
                            ) {
                                part_indices.push(p0);
                                part_indices.push(p1);
                                part_indices.push(p2);
                                part_face_ids.push(global_face_id);
                                part_face_colors.push(resolved);
                            }
                        }
                        if !has_normals {
                            push_flat_normals(&positions, &indices, &mut normals, start_tri);
                            push_flat_normals(
                                &part_positions,
                                &part_indices,
                                &mut part_normals,
                                part_start_tri,
                            );
                        }
                    }
                }
            }

            // Deduplicate shared edges across adjacent faces (cube = 12, box_with_hole = 15).
            let shape_edges =
                explore_unique(model, shape, ShapeType::Edge).unwrap_or_default();
            for e in &shape_edges {
                let eid = edge_count as u64;
                edge_count += 1;
                if let Ok(poly) = polyline_of_edge(model, e, shape_defl, tol) {
                    if poly.len() >= 2 {
                        let pts: Vec<[f64; 3]> = poly
                            .iter()
                            .map(|p| {
                                [
                                    p.x * fallback_scale,
                                    p.y * fallback_scale,
                                    p.z * fallback_scale,
                                ]
                            })
                            .collect();
                        edges.push(EdgePolyline {
                            edge_id: eid,
                            positions: pts.clone(),
                        });
                        part_edges.push(EdgePolyline {
                            edge_id: eid,
                            positions: pts,
                        });
                    }
                }
            }

            if !part_indices.is_empty() || !part_edges.is_empty() {
                let part_name = prod_id
                    .and_then(|pid| {
                        doc.products()
                            .find(|(p, _)| *p == pid)
                            .map(|(_, prod)| prod.name.trim().to_string())
                            .filter(|s| !s.is_empty())
                    })
                    .unwrap_or_else(|| {
                        if shapes.len() == 1 {
                            file_stem.clone()
                        } else {
                            format!("Part {}", shape_idx + 1)
                        }
                    });
                parts.push(crate::ScenePart {
                    name: part_name,
                    solid_mass,
                    color: part_color_rgba,
                    is_construction: false,
                    mesh: MeshBuffers {
                        topology: crate::Topology::Triangles,
                        positions: part_positions,
                        normals: part_normals,
                        indices: part_indices,
                        face_ids: part_face_ids,
                        face_colors: part_face_colors,
                        vertex_colors: None,
                        edges: part_edges,
                    },
                });
            }
        }
        if construction_count > 0 {
            // Walk placements separately so assembly-level datums and repeated
            // occurrences inherit their own transforms, never a solid's local offset.
            let mut by_product = HashMap::new();
            for item in doc.construction() {
                by_product.entry(item.product).or_insert_with(Vec::new).push(item);
            }
            let mut stack: Vec<_> = doc.roots().into_iter()
                .map(|id| (id, ogeom::topo::Location::identity())).collect();
            while let Some((id, placement)) = stack.pop() {
                if let Some(items) = by_product.get(&id) {
                    let transform = placement.composed(model.datums())
                        .map_err(|e| KernelError::Backend(e.to_string()))?;
                    for item in items {
                        if let Some(part) = datum_part(item, &transform, fallback_scale, tol) {
                            parts.push(part);
                        } else {
                            warnings.push(format!("Cannot evaluate reference geometry {}", item.name));
                        }
                    }
                }
                if let Some(ProductKind::Assembly { children }) = doc.get(id).map(|p| &p.kind) {
                    for child in children {
                        stack.push((child.product, placement.then(&child.location)));
                    }
                }
            }
        }
        let tess_ms = t1.elapsed().as_secs_f64() * 1000.0;

        let mesh = MeshBuffers {
            topology: crate::Topology::Triangles,
            positions,
            normals,
            indices,
            face_ids,
            face_colors,
            vertex_colors: None,
            edges,
        };
        if parts.is_empty() {
            parts.push(crate::ScenePart {
                name: file_stem,
                solid_mass: None,
                color: None,
                is_construction: false,
                mesh: mesh.clone(),
            });
        }

        Ok(LoadSummary {
            backend: self.name().to_string(),
            file_name: path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string(),
            load_ms,
            tess_ms,
            unit_reported,
            product_names,
            solid_count,
            shell_count,
            construction_count,
            face_count,
            edge_count,
            colored_faces,
            colored_products: colored_product_ids.len(),
            non_identity_placements,
            analytic_surfaces,
            volume: if has_vol { Some(total_vol) } else { None },
            bbox_min: if has_bbox { Some(bmin) } else { None },
            bbox_max: if has_bbox { Some(bmax) } else { None },
            warnings,
            mesh,
            parts,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::detect_step_length_unit_scale_mm;

    #[test]
    fn step_unit_fallback_scopes_to_length_unit_and_supports_fortran_d() {
        let step = r#"
ISO-10303-21;
HEADER;
/* CONVERSION_BASED_UNIT('FOOT', #999) */
ENDSEC;
DATA;
#1 = ( NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.) );
#2 = ( CONVERSION_BASED_UNIT('DEGREE',#3) NAMED_UNIT(*) PLANE_ANGLE_UNIT() );
#3 = PLANE_ANGLE_MEASURE_WITH_UNIT(PLANE_ANGLE_MEASURE(1.745329E-2),#1);
#10 = ( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) );
#11 = ( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT($,.METRE.) );
#12 = LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(2.54D-02),#11);
#13 = ( CONVERSION_BASED_UNIT('INCH',#12) LENGTH_UNIT() NAMED_UNIT(#14) );
ENDSEC;
"#;
        let (scale, label) = detect_step_length_unit_scale_mm(step).expect("inch scale");
        assert!((scale - 25.4).abs() < 1e-6, "got {scale} ({label})");
        assert_eq!(label, "inch (scale=25.4)");
    }
}

// Render reference geometry as its own line node. Do not include these
// display strokes in the B-Rep edge count, solid properties or export mesh.
fn datum_part(
    item: &ogeom::doc::Construction,
    transform: &ogeom::math::Transform,
    scale: f64,
    tol: Tolerances,
) -> Option<crate::ScenePart> {
    use ogeom::doc::ConstructionGeometry as G;
    use ogeom::geom::{Curve3d, Surface};
    use ogeom::math::{Point, Vector};
    let mut edges = Vec::new();
    let mut positions = Vec::new();
    let mut stroke = |points: Vec<Point>| {
        let mut line = Vec::new();
        for point in points {
            let p = transform.apply(point);
            let xyz = [p.x * scale, p.y * scale, p.z * scale];
            if !xyz.iter().all(|x| x.is_finite()) {
                return None;
            }
            positions.push(xyz);
            line.push(xyz);
        }
        edges.push(EdgePolyline { edge_id: edges.len() as u64, positions: line });
        Some(())
    };
    let lerp = |(lo, hi): (f64, f64), t: f64| lo + (hi - lo) * t;
    match &item.geometry {
        G::Point(p) => {
            // One-millimetre world-space crosshair.
            for axis in [Vector::new(1.,0.,0.), Vector::new(0.,1.,0.), Vector::new(0.,0.,1.)] {
                let half = axis * (0.5 / scale);
                stroke(vec![*p - half, *p, *p + half])?;
            }
        }
        G::Axis(frame) => {
            for axis in [frame.x(), frame.y(), frame.z()] {
                stroke(vec![frame.origin(), frame.origin() + axis.vector() * (10. / scale)])?;
            }
        }
        G::Curve { curve, range } => {
            stroke((0..=128).map(|i| curve.point_at(lerp(*range, i as f64 / 128.), tol))
                .collect::<std::result::Result<Vec<_>, _>>().ok()?)?;
        }
        G::Surface { surface, u, v } => {
            // Boundary and interior isoparametric lines over the finite patch.
            for i in 0..=4 {
                let a = i as f64 / 4.;
                for swap in [false, true] {
                    stroke((0..=32).map(|j| {
                        let b = j as f64 / 32.;
                        let (s,t) = if swap { (b,a) } else { (a,b) };
                        surface.point_at(lerp(*u,s), lerp(*v,t), tol)
                    }).collect::<std::result::Result<Vec<_>, _>>().ok()?)?;
                }
            }
        }
    }
    Some(crate::ScenePart {
        name: if item.name.trim().is_empty() { "Reference".into() } else { item.name.clone() },
        color: None,
        is_construction: true,
        solid_mass: None,
        mesh: MeshBuffers {
            topology: crate::Topology::Triangles,
            positions,
            normals: vec![], indices: vec![], face_ids: vec![], face_colors: vec![],
            vertex_colors: None, edges,
        },
    })
}

use glam::Vec4;
use partscope_render::{
    build_isometric_camera, compute_rebased_bounds, rebase_positions, HeadlessRenderer,
    RenderError, RenderInput,
};
use std::fs;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};

fn shared_renderer() -> MutexGuard<'static, HeadlessRenderer> {
    static RENDERER: OnceLock<Mutex<HeadlessRenderer>> = OnceLock::new();
    RENDERER
        .get_or_init(|| Mutex::new(HeadlessRenderer::new().expect("acquire wgpu adapter")))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn make_box_mesh(origin: [f64; 3], size: [f64; 3], color: [f32; 3]) -> (
    Vec<[f64; 3]>,
    Vec<[f64; 3]>,
    Vec<u32>,
    Vec<[f32; 3]>,
    Vec<Vec<[f64; 3]>>,
) {
    let [ox, oy, oz] = origin;
    let [sx, sy, sz] = size;
    let corners = [
        [ox, oy, oz],           // 0
        [ox + sx, oy, oz],      // 1
        [ox + sx, oy + sy, oz], // 2
        [ox, oy + sy, oz],      // 3
        [ox, oy, oz + sz],      // 4
        [ox + sx, oy, oz + sz], // 5
        [ox + sx, oy + sy, oz + sz], // 6
        [ox, oy + sy, oz + sz], // 7
    ];
    let faces: [([usize; 4], [f64; 3]); 6] = [
        ([0, 3, 2, 1], [0.0, 0.0, -1.0]), // bottom
        ([4, 5, 6, 7], [0.0, 0.0, 1.0]),  // top
        ([0, 1, 5, 4], [0.0, -1.0, 0.0]), // front (-Y)
        ([2, 3, 7, 6], [0.0, 1.0, 0.0]),  // back (+Y)
        ([1, 2, 6, 5], [1.0, 0.0, 0.0]),  // right (+X)
        ([3, 0, 4, 7], [-1.0, 0.0, 0.0]), // left (-X)
    ];
    let mut positions = Vec::new();
    let mut normals = Vec::new();
    let mut indices = Vec::new();
    let mut face_colors = Vec::new();
    for (quad, n) in faces {
        let base = positions.len() as u32;
        for &ci in &quad {
            positions.push(corners[ci]);
            normals.push(n);
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        face_colors.push(color);
        face_colors.push(color);
    }
    let edge_pairs = [
        (0, 1), (1, 2), (2, 3), (3, 0),
        (4, 5), (5, 6), (6, 7), (7, 4),
        (0, 4), (1, 5), (2, 6), (3, 7),
    ];
    let edges: Vec<Vec<[f64; 3]>> = edge_pairs
        .iter()
        .map(|&(a, b)| vec![corners[a], corners[b]])
        .collect();
    (positions, normals, indices, face_colors, edges)
}

fn temp_out(name: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("partscope-render-tests-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    (dir.join(format!("{name}.png")), dir.join(format!("{name}.jpg")))
}

// ---------- Pure math tests (no GPU needed) ----------

#[test]
fn rebase_eliminates_f32_precision_loss_far_from_origin() {
    let (p_origin, _, _, _, e_origin) = make_box_mesh([0.0, 0.0, 0.0], [50.0, 30.0, 20.0], [1.0; 3]);
    let (p_far, _, _, _, e_far) =
        make_box_mesh([50000.0, -25000.0, 10000.0], [50.0, 30.0, 20.0], [1.0; 3]);

    let (o1, ext1) = compute_rebased_bounds(&p_origin, &e_origin);
    let (o2, ext2) = compute_rebased_bounds(&p_far, &e_far);
    assert!((ext1 - ext2).abs() < 1e-6);

    let r1 = rebase_positions(&p_origin, o1);
    let r2 = rebase_positions(&p_far, o2);
    for (a, b) in r1.iter().zip(r2.iter()) {
        for k in 0..3 {
            assert!((a[k] - b[k]).abs() < 1e-5, "coord mismatch: {a:?} vs {b:?}");
        }
    }
}

#[test]
fn camera_projects_rebased_bbox_inside_ndc_clip_volume() {
    let (positions, _, _, _, edges) = make_box_mesh([0.0, 0.0, 0.0], [80.0, 60.0, 40.0], [1.0; 3]);
    let (origin, extent) = compute_rebased_bounds(&positions, &edges);
    let rebased = rebase_positions(&positions, origin);
    let (view_proj, _) = build_isometric_camera(extent, 1280, 800);

    for p in rebased {
        let clip = view_proj * Vec4::new(p[0], p[1], p[2], 1.0);
        let ndc = clip.truncate() / clip.w;
        assert!(ndc.x.abs() < 1.0, "ndc.x out of bounds: {ndc:?}");
        assert!(ndc.y.abs() < 1.0, "ndc.y out of bounds: {ndc:?}");
        assert!(ndc.z > 0.0 && ndc.z < 1.0, "ndc.z out of [0,1]: {ndc:?}");
    }
}

// ---------- Real headless wgpu GPU pixel tests ----------

#[test]
fn empty_mesh_returns_empty_mesh_error() {
    let renderer = shared_renderer();
    let (png, jpg) = temp_out("empty");
    let res = renderer.render_to_files(
        RenderInput {
            positions: &[],
            normals: &[],
            indices: &[],
            face_colors: &[],
            edges: &[],
        },
        320,
        240,
        &png,
        &jpg,
    );
    assert!(matches!(res, Err(RenderError::EmptyMesh)));
}

#[test]
fn renders_valid_png_and_jpeg_with_shaded_faces_and_crisp_edges() {
    let renderer = shared_renderer();
    let (pos, nrm, idx, col, edges) =
        make_box_mesh([0.0, 0.0, 0.0], [40.0, 30.0, 20.0], [0.29, 0.56, 0.85]);
    let (png, jpg) = temp_out("shaded_box");
    let stats = renderer
        .render_to_files(
            RenderInput {
                positions: &pos,
                normals: &nrm,
                indices: &idx,
                face_colors: &col,
                edges: &edges,
            },
            640,
            400,
            &png,
            &jpg,
        )
        .unwrap();

    assert!(stats.png_bytes > 1000 && stats.jpeg_bytes > 1000);
    let img_png = image::open(&png).expect("decode png").to_rgba8();
    let img_jpg = image::open(&jpg).expect("decode jpg").to_rgb8();
    assert_eq!(img_png.dimensions(), (640, 400));
    assert_eq!(img_jpg.dimensions(), (640, 400));

    // Background corner should be bright neutral.
    let bg = img_png.get_pixel(4, 4);
    assert!(bg[0] > 235 && bg[1] > 235 && bg[2] > 235, "unexpected bg pixel: {bg:?}");

    let total = (640 * 400) as f32;
    let mut shaded = 0usize;
    let mut dark_edges = 0usize;
    for p in img_png.pixels() {
        let luma = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
        if p[2] > p[0].saturating_add(15) {
            shaded += 1;
        }
        // Linear edge color (0.08, 0.10, 0.14) encodes to sRGB ~(80, 89, 104) (luma ~88)
        // before 4x MSAA blending; shaded blue faces sit well above luma 140.
        if luma < 120.0 {
            dark_edges += 1;
        }
    }
    let frac = shaded as f32 / total;
    assert!(
        (0.10..=0.75).contains(&frac),
        "shaded coverage out of range: {frac:.3}"
    );
    assert!(dark_edges > 200, "expected crisp dark edge pixels, got {dark_edges}");
}

#[test]
fn renders_multi_part_distinct_colors_accurately() {
    let renderer = shared_renderer();
    let (mut pos, mut nrm, mut idx, mut col, mut edges) =
        make_box_mesh([0.0, 0.0, 0.0], [50.0, 40.0, 15.0], [0.29, 0.56, 0.85]);
    let (pos2, nrm2, idx2, col2, edges2) =
        make_box_mesh([60.0, 10.0, 0.0], [20.0, 20.0, 35.0], [0.90, 0.49, 0.13]);
    let base = pos.len() as u32;
    pos.extend(pos2);
    nrm.extend(nrm2);
    idx.extend(idx2.into_iter().map(|i| i + base));
    col.extend(col2);
    edges.extend(edges2);

    let (png, jpg) = temp_out("multi_color");
    renderer
        .render_to_files(
            RenderInput {
                positions: &pos,
                normals: &nrm,
                indices: &idx,
                face_colors: &col,
                edges: &edges,
            },
            640,
            400,
            &png,
            &jpg,
        )
        .unwrap();

    let img = image::open(&png).unwrap().to_rgba8();
    let blue = img.pixels().filter(|p| p[2] > p[0].saturating_add(30)).count();
    let orange = img.pixels().filter(|p| p[0] > p[2].saturating_add(40)).count();
    assert!(blue > 5000, "expected blue pixels > 5000, got {blue}");
    assert!(orange > 3000, "expected orange pixels > 3000, got {orange}");
}

#[test]
fn far_from_origin_renders_identically_to_origin_centered() {
    let renderer = shared_renderer();
    let (p1, n1, i1, c1, e1) = make_box_mesh([0.0, 0.0, 0.0], [50.0, 30.0, 20.0], [0.6, 0.35, 0.7]);
    let (p2, n2, i2, c2, e2) =
        make_box_mesh([50000.0, -25000.0, 10000.0], [50.0, 30.0, 20.0], [0.6, 0.35, 0.7]);

    let (png1, jpg1) = temp_out("rebase_origin");
    let (png2, jpg2) = temp_out("rebase_far");
    renderer
        .render_to_files(
            RenderInput {
                positions: &p1,
                normals: &n1,
                indices: &i1,
                face_colors: &c1,
                edges: &e1,
            },
            640,
            400,
            &png1,
            &jpg1,
        )
        .unwrap();
    renderer
        .render_to_files(
            RenderInput {
                positions: &p2,
                normals: &n2,
                indices: &i2,
                face_colors: &c2,
                edges: &e2,
            },
            640,
            400,
            &png2,
            &jpg2,
        )
        .unwrap();

    let img1 = image::open(&png1).unwrap().to_rgba8();
    let img2 = image::open(&png2).unwrap().to_rgba8();
    let mut max_diff = 0u8;
    for (a, b) in img1.pixels().zip(img2.pixels()) {
        for k in 0..3 {
            max_diff = max_diff.max(a[k].abs_diff(b[k]));
        }
    }
    assert!(
        max_diff <= 1,
        "origin vs far-from-origin pixel drift detected: max_diff={max_diff}"
    );
}

#[test]
fn double_sided_open_shell_renders_visible_pixels_regardless_of_winding() {
    let renderer = shared_renderer();
    let pos = vec![
        [0.0, 0.0, 0.0],
        [40.0, 0.0, 0.0],
        [40.0, 30.0, 0.0],
        [0.0, 30.0, 0.0],
    ];
    let nrm = vec![[0.0, 0.0, 1.0]; 4];
    let col = vec![[0.2, 0.7, 0.4]; 2];
    let edges = vec![
        vec![pos[0], pos[1]],
        vec![pos[1], pos[2]],
        vec![pos[2], pos[3]],
        vec![pos[3], pos[0]],
    ];

    for (tag, idx) in [
        ("sheet_ccw", vec![0, 1, 2, 0, 2, 3]),
        ("sheet_cw", vec![0, 2, 1, 0, 3, 2]),
    ] {
        let (png, jpg) = temp_out(tag);
        renderer
            .render_to_files(
                RenderInput {
                    positions: &pos,
                    normals: &nrm,
                    indices: &idx,
                    face_colors: &col,
                    edges: &edges,
                },
                480,
                320,
                &png,
                &jpg,
            )
            .unwrap();
        let img = image::open(&png).unwrap().to_rgba8();
        let green = img.pixels().filter(|p| p[1] > p[0].saturating_add(20)).count();
        assert!(green > 10000, "{tag} expected >10000 green pixels, got {green}");
    }
}

#[test]
fn depth_bias_prevents_occluded_back_edges_bleeding_through_front_faces() {
    let renderer = shared_renderer();
    let (pos, nrm, idx, col, edges) =
        make_box_mesh([0.0, 0.0, 0.0], [40.0, 30.0, 20.0], [0.29, 0.56, 0.85]);
    let w = 640u32;
    let h = 400u32;
    let (png, jpg) = temp_out("depth_bias_cube");
    renderer
        .render_to_files(
            RenderInput {
                positions: &pos,
                normals: &nrm,
                indices: &idx,
                face_colors: &col,
                edges: &edges,
            },
            w,
            h,
            &png,
            &jpg,
        )
        .unwrap();

    // Camera is at (+X, -Y, +Z), so corner 3 = (0, 30, 0) is the completely occluded back-bottom-left corner.
    let (origin, extent) = compute_rebased_bounds(&pos, &edges);
    let (view_proj, _) = build_isometric_camera(extent, w, h);
    let hidden_corner = [0.0 - origin.x, 30.0 - origin.y, 0.0 - origin.z];
    let clip = view_proj
        * Vec4::new(
            hidden_corner[0] as f32,
            hidden_corner[1] as f32,
            hidden_corner[2] as f32,
            1.0,
        );
    let ndc = clip.truncate() / clip.w;
    let px = ((ndc.x * 0.5 + 0.5) * w as f32).round() as i32;
    let py = ((0.5 - ndc.y * 0.5) * h as f32).round() as i32;

    let img = image::open(&png).unwrap().to_rgba8();
    // Check a small 3x3 patch around the projected occluded corner: every pixel must remain
    // shaded blue face (no dark back-edge bleed through the front faces).
    for dy in -1..=1 {
        for dx in -1..=1 {
            let x = (px + dx) as u32;
            let y = (py + dy) as u32;
            let p = img.get_pixel(x, y);
            let luma = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
            assert!(
                luma > 125.0,
                "occluded back-corner edge bled through at ({x},{y}): pixel={p:?}, luma={luma:.1}"
            );
        }
    }
}

#[test]
fn interactive_viewport_modes_camera_grid_and_point_cloud() {
    use partscope_render::{EncodedFormat, RenderMode, RenderQuality, SceneUpload, Viewport};

    let renderer = shared_renderer();
    let (pos, nrm, idx, col, edges) =
        make_box_mesh([0.0, 0.0, 0.0], [40.0, 30.0, 20.0], [0.29, 0.56, 0.85]);
    let scene = renderer
        .upload_scene(SceneUpload {
            positions: &pos,
            normals: &nrm,
            indices: &idx,
            face_colors: &col,
            vertex_colors: None,
            is_point_cloud: false,
            edges: &edges,
        })
        .unwrap();
    let mut vp = Viewport::new(&renderer, 640, 400, scene.extent);

    // 1. Settled PNG (full res) vs Interactive JPEG (scaled down)
    let settled = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.5)
        .unwrap();
    assert_eq!(settled.format, EncodedFormat::Png);
    assert_eq!((settled.width, settled.height), (640, 400));

    let interactive = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Interactive, 0.5)
        .unwrap();
    assert_eq!(interactive.format, EncodedFormat::Jpeg);
    assert_eq!((interactive.width, interactive.height), (320, 200));

    // 2. Wireframe differs sharply from Shaded+Edges (far fewer blue pixels)
    let img_edges = image::load_from_memory(&settled.bytes).unwrap().to_rgba8();
    vp.mode = RenderMode::Wireframe;
    let wf = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.75)
        .unwrap();
    let img_wf = image::load_from_memory(&wf.bytes).unwrap().to_rgba8();
    let blue_edges = img_edges.pixels().filter(|p| p[2] > p[0].saturating_add(40) && p[2] > 140).count();
    let blue_wf = img_wf.pixels().filter(|p| p[2] > p[0].saturating_add(40) && p[2] > 140).count();
    assert!(blue_edges > 10000 && blue_wf < 500, "edges={blue_edges} wf={blue_wf}");

    // 3. X-Ray shows background blended through faces (distinct from opaque Shaded)
    vp.mode = RenderMode::Xray;
    let xr = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.75)
        .unwrap();
    let img_xr = image::load_from_memory(&xr.bytes).unwrap().to_rgba8();
    assert_ne!(img_xr.as_raw(), img_edges.as_raw());

    // 4. Grid toggle adds pixels over empty background
    vp.mode = RenderMode::Shaded;
    vp.show_grid = false;
    let no_grid = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.75)
        .unwrap();
    vp.show_grid = true;
    let with_grid = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.75)
        .unwrap();
    assert_ne!(no_grid.bytes, with_grid.bytes);

    // 5. Orbit changes rendered frame
    vp.camera.orbit(0.6, 0.25);
    let orbited = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.75)
        .unwrap();
    assert_ne!(with_grid.bytes, orbited.bytes);

    // 6. Point cloud uploads and renders cleanly
    let pc_pos = vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0], [0.0, 0.0, 10.0]];
    let pc_col = vec![[1.0, 0.0, 0.0]; 4];
    let pc_scene = renderer
        .upload_scene(SceneUpload {
            positions: &pc_pos,
            normals: &[],
            indices: &[],
            face_colors: &[],
            vertex_colors: Some(&pc_col),
            is_point_cloud: true,
            edges: &[],
        })
        .unwrap();
    let mut pc_vp = Viewport::new(&renderer, 320, 240, pc_scene.extent);
    let pc_frame = renderer
        .render_viewport_frame(&pc_scene, &mut pc_vp, RenderQuality::Settled, 0.75)
        .unwrap();
    assert!(pc_frame.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
}

#[test]
fn snapshot_edge_dims_relative_path_and_nan_sanitization() {
    use partscope_render::{CameraState, RenderMode, SceneUpload};

    let renderer = shared_renderer();
    let (pos, nrm, idx, col, edges) =
        make_box_mesh([0.0, 0.0, 0.0], [20.0, 20.0, 20.0], [0.3, 0.6, 0.9]);
    let scene = renderer
        .upload_scene(SceneUpload {
            positions: &pos,
            normals: &nrm,
            indices: &idx,
            face_colors: &col,
            vertex_colors: None,
            is_point_cloud: false,
            edges: &edges,
        })
        .unwrap();

    // NaN/Inf camera inputs must never corrupt camera permanently.
    let mut cam = CameraState::from_extent(scene.extent);
    cam.orbit(f32::NAN, f32::INFINITY);
    cam.pan(f32::NEG_INFINITY, f32::NAN);
    cam.zoom(f32::NAN);
    assert!(cam.yaw.is_finite() && cam.pitch.is_finite() && cam.distance.is_finite());
    assert!(cam.target.is_finite());
    cam.yaw = f32::NAN;
    cam.pitch = f32::INFINITY;
    cam.fit();
    assert!(cam.yaw.is_finite() && cam.pitch.is_finite());

    let dir = std::env::temp_dir().join(format!("partscope-render-edge-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();

    // 0x0 snapshot rejected cleanly.
    assert!(matches!(
        renderer.save_snapshot_png(&scene, &cam, RenderMode::Edges, false, 0, 100, &dir.join("zero.png")),
        Err(RenderError::InvalidDimensions(0, 100))
    ));

    // 1x1 and 15x15 snapshots produce exact matching PNG dimensions.
    for (w, h) in [(1, 1), (15, 15)] {
        let p = dir.join(format!("snap_{w}x{h}.png"));
        renderer
            .save_snapshot_png(&scene, &cam, RenderMode::Edges, false, w, h, &p)
            .unwrap();
        let img = image::open(&p).unwrap();
        assert_eq!(img.width(), w);
        assert_eq!(img.height(), h);
    }

    // >max_texture_dimension_2d snapshot clamps cleanly instead of panicking/overflowing.
    let max_d = renderer.max_texture_dimension();
    let big_p = dir.join("clamped_big.png");
    renderer
        .save_snapshot_png(&scene, &cam, RenderMode::Edges, false, max_d + 500, 64, &big_p)
        .unwrap();
    let big_img = image::open(&big_p).unwrap();
    assert_eq!(big_img.width(), max_d);
    assert_eq!(big_img.height(), 64);

    // Relative filename with empty parent succeeds (and clean up).
    let rel_name = format!("partscope-rel-snap-{}.png", std::process::id());
    let rel_path = std::path::Path::new(&rel_name);
    let rel_res = renderer.save_snapshot_png(&scene, &cam, RenderMode::Edges, false, 32, 32, rel_path);
    let _ = fs::remove_file(rel_path);
    rel_res.unwrap();

    // NaN positions & out-of-bounds indices don't panic upload_scene.
    let nan_pos = vec![[f64::NAN, 0.0, 0.0], [0.0, 0.0, 0.0], [10.0, 0.0, 0.0], [0.0, 10.0, 0.0]];
    let nan_nrm = vec![[f64::NAN, 0.0, 0.0]; 4];
    let mixed_idx = vec![0, 1, 2, 1, 2, 3, 1, 2, 99];
    let mixed_col = vec![[0.5, 0.5, 0.5]; 3];
    let mixed_scene = renderer
        .upload_scene(SceneUpload {
            positions: &nan_pos,
            normals: &nan_nrm,
            indices: &mixed_idx,
            face_colors: &mixed_col,
            vertex_colors: None,
            is_point_cloud: false,
            edges: &[],
        })
        .unwrap();
    renderer
        .save_snapshot_png(&mixed_scene, &cam, RenderMode::Shaded, false, 32, 32, &dir.join("nan.png"))
        .unwrap();

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn multi_node_visibility_isolate_and_opacity_pixel_diffs() {
    use partscope_render::{NodeUpload, RenderMode, RenderQuality, Viewport};

    let renderer = shared_renderer();
    // Left red cube (node 1) and right blue cube (node 2), well separated.
    let (p1, n1, i1, c1, e1) = make_box_mesh([-40.0, 0.0, 0.0], [20.0, 20.0, 20.0], [0.90, 0.15, 0.15]);
    let (p2, n2, i2, c2, e2) = make_box_mesh([20.0, 0.0, 0.0], [20.0, 20.0, 20.0], [0.15, 0.30, 0.92]);

    let scene = renderer
        .upload_nodes(&[
            NodeUpload {
                node_id: 1,
                file_id: 1,
                is_construction: false,
                positions: &p1,
                normals: &n1,
                indices: &i1,
                face_colors: &c1,
                vertex_colors: None,
                is_point_cloud: false,
                edges: &e1,
            },
            NodeUpload {
                node_id: 2,
                file_id: 2,
                is_construction: false,
                positions: &p2,
                normals: &n2,
                indices: &i2,
                face_colors: &c2,
                vertex_colors: None,
                is_point_cloud: false,
                edges: &e2,
            },
        ])
        .unwrap();

    let mut vp = Viewport::new(&renderer, 400, 300, scene.extent);
    vp.mode = RenderMode::Shaded;
    vp.show_grid = false;

    let count_red_blue = |png_bytes: &[u8]| -> (usize, usize) {
        let img = image::load_from_memory(png_bytes).unwrap().to_rgba8();
        let red = img
            .pixels()
            .filter(|p| p[0] > p[2].saturating_add(50) && p[0] > 140)
            .count();
        let blue = img
            .pixels()
            .filter(|p| p[2] > p[0].saturating_add(50) && p[2] > 140)
            .count();
        (red, blue)
    };

    // Default: both red and blue visible.
    let f_all = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.75)
        .unwrap();
    let (red_all, blue_all) = count_red_blue(&f_all.bytes);
    assert!(red_all > 1000 && blue_all > 1000, "all: red={red_all} blue={blue_all}");

    // Hide node 2: red stays, blue disappears.
    vp.node_state.hidden.insert(2);
    let f_hide2 = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.75)
        .unwrap();
    let (red_h, blue_h) = count_red_blue(&f_hide2.bytes);
    assert!(red_h > 1000 && blue_h < 50, "hide2: red={red_h} blue={blue_h}");

    // Isolate node 2 (overrides hidden): blue stays, red disappears.
    vp.node_state.isolated = Some([2].into_iter().collect());
    let f_iso2 = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.75)
        .unwrap();
    let (red_i, blue_i) = count_red_blue(&f_iso2.bytes);
    assert!(red_i < 50 && blue_i > 1000, "iso2: red={red_i} blue={blue_i}");

    // Clear isolate & hide, set node 1 opacity = 0.25 -> measurably blended pixels.
    vp.node_state.isolated = None;
    vp.node_state.hidden.clear();
    vp.node_state.opacity.insert(1, 0.25);
    let f_trans = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.75)
        .unwrap();
    let img_all = image::load_from_memory(&f_all.bytes).unwrap().to_rgba8();
    let img_hide2 = image::load_from_memory(&f_hide2.bytes).unwrap().to_rgba8();
    let img_trans = image::load_from_memory(&f_trans.bytes).unwrap().to_rgba8();
    assert_ne!(img_trans.as_raw(), img_all.as_raw(), "opacity=0.25 must differ from opaque");
    assert_ne!(img_trans.as_raw(), img_hide2.as_raw(), "opacity=0.25 must differ from hidden");

    // Verify blended red region actually lightens toward background (~240) relative to opaque red.
    let mut blended_luma_sum = 0.0f64;
    let mut opaque_luma_sum = 0.0f64;
    let mut sample_count = 0usize;
    for (pa, pt) in img_all.pixels().zip(img_trans.pixels()) {
        if pa[0] > pa[2].saturating_add(80) && pa[0] > 150 {
            opaque_luma_sum += 0.299 * pa[0] as f64 + 0.587 * pa[1] as f64 + 0.114 * pa[2] as f64;
            blended_luma_sum += 0.299 * pt[0] as f64 + 0.587 * pt[1] as f64 + 0.114 * pt[2] as f64;
            sample_count += 1;
        }
    }
    assert!(sample_count > 1000);
    let avg_opaque = opaque_luma_sum / sample_count as f64;
    let avg_blended = blended_luma_sum / sample_count as f64;
    assert!(
        avg_blended > avg_opaque + 25.0 && avg_blended < 238.0,
        "expected blended luma between opaque ({avg_opaque:.1}) and bg (~240), got {avg_blended:.1}"
    );
}

#[test]
fn deduplicated_alpha_slots_render_100_opaque_plus_distinct_translucent_nodes() {
    use partscope_render::{NodeUpload, RenderMode, RenderQuality, Viewport};

    let renderer = shared_renderer();
    let mut meshes = Vec::new();
    for i in 0..100 {
        let x = (i % 10) as f64 * 12.0;
        let y = (i / 10) as f64 * 12.0;
        meshes.push((
            (i + 1) as u32,
            make_box_mesh([x, y, 0.0], [6.0, 6.0, 6.0], [0.25, 0.50, 0.80]),
        ));
    }
    meshes.push((101, make_box_mesh([140.0, 0.0, 0.0], [20.0, 20.0, 20.0], [0.90, 0.15, 0.15])));
    meshes.push((102, make_box_mesh([140.0, 40.0, 0.0], [20.0, 20.0, 20.0], [0.15, 0.80, 0.25])));

    let uploads: Vec<NodeUpload<'_>> = meshes
        .iter()
        .map(|(nid, (p, n, idx, c, e))| NodeUpload {
            node_id: *nid,
            file_id: 1,
            is_construction: false,
            positions: p,
            normals: n,
            indices: idx,
            face_colors: c,
            vertex_colors: None,
            is_point_cloud: false,
            edges: e,
        })
        .collect();
    let scene = renderer.upload_nodes(&uploads).unwrap();

    let mut vp = Viewport::new(&renderer, 400, 300, scene.extent);
    vp.mode = RenderMode::Shaded;
    vp.show_grid = false;

    let opaque = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.75)
        .unwrap();
    assert!(opaque.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

    vp.node_state.opacity.insert(101, 0.3);
    vp.node_state.opacity.insert(102, 0.6);
    let blended = renderer
        .render_viewport_frame(&scene, &mut vp, RenderQuality::Settled, 0.75)
        .unwrap();
    assert!(blended.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    assert_ne!(opaque.bytes, blended.bytes);
}

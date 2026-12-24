use partscope_kernel::ogeom_backend::OgeomKernel;
use partscope_kernel::{Kernel, LoadOpts};
use std::path::PathBuf;

fn iges_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("test-corpus")
        .join("iges")
}

#[test]
fn third_party_pythonocc_surf114_loads_finite_surface_mesh() {
    use std::time::Instant;

    let path = iges_dir().join("surf114.igs");
    assert!(path.exists(), "missing {}", path.display());
    let t0 = Instant::now();
    // Use draft-preset deflection so debug-mode tests on high-curvature Type 114 patches finish quickly.
    let s = OgeomKernel
        .load_and_tessellate(
            &path,
            LoadOpts {
                linear_deflection: 1.5,
                angular_deflection: 0.6,
            },
        )
        .expect("read_iges + tessellate surf114.igs");
    let dt = t0.elapsed();
    println!(
        "surf114.igs loaded in {dt:?}: solids={} shells={} faces={} edges={} tris={} unit={:?} warnings={:?} bbox={:?}..{:?}",
        s.solid_count, s.shell_count, s.face_count, s.edge_count, s.mesh.triangle_count(),
        s.unit_reported, s.warnings, s.bbox_min, s.bbox_max
    );
    assert_eq!(s.shell_count, 4);
    assert_eq!(s.face_count, 4);
    assert_eq!(s.unit_reported.as_deref(), Some("inch (scale=25.4)"));
    assert!(s.mesh.triangle_count() > 0, "expected triangulated spline patches");
    assert!(s.mesh.positions.iter().all(|p| p.iter().all(|v| v.is_finite())));
}

#[test]
fn third_party_pythonocc_curve_geom_plate_parses_without_panic() {
    let path = iges_dir().join("curve_geom_plate.igs");
    assert!(path.exists(), "missing {}", path.display());
    let res = OgeomKernel.load_and_tessellate(&path, LoadOpts::default());
    match &res {
        Ok(s) => {
            println!(
                "curve_geom_plate.igs: solids={} shells={} faces={} edges={} tris={} edge_polys={} unit={:?} warnings={:?}",
                s.solid_count, s.shell_count, s.face_count, s.edge_count,
                s.mesh.triangle_count(), s.mesh.edges.len(), s.unit_reported, s.warnings
            );
            assert!(
                s.edge_count > 0 || s.mesh.triangle_count() > 0 || !s.warnings.is_empty(),
                "expected wireframe edges, geometry, or explicit warning"
            );
        }
        Err(e) => {
            println!("curve_geom_plate.igs ERR: {e}");
            panic!("read_iges failed on curve_geom_plate.igs: {e}");
        }
    }
}

#[test]
fn standards_iges_408_subfigure_assembly_places_both_instances() {
    let path = iges_dir().join("assembly_subfigures_408.igs");
    assert!(path.exists(), "missing {}", path.display());
    let s = OgeomKernel
        .load_and_tessellate(&path, LoadOpts::default())
        .expect("read_iges on assembly_subfigures_408.igs");
    println!(
        "assembly_subfigures_408.igs: solids={} shells={} faces={} edges={} tris={} unit={:?} warnings={:?} bbox={:?}..{:?}",
        s.solid_count, s.shell_count, s.face_count, s.edge_count, s.mesh.triangle_count(),
        s.unit_reported, s.warnings, s.bbox_min, s.bbox_max
    );
    assert!(s.face_count >= 2, "expected 2 placed subfigure faces, got {}", s.face_count);
    let mn = s.bbox_min.expect("bbox_min");
    let mx = s.bbox_max.expect("bbox_max");
    // Instance 1: [50..70, 0..10, 0]; Instance 2 (rot 90Z + (0,40,10)): [-10..0, 40..60, 10]
    assert!(mn[0] <= -9.9 && mx[0] >= 69.9, "X span mismatch: {mn:?}..{mx:?}");
    assert!(mn[1] <= 0.1 && mx[1] >= 59.9, "Y span mismatch: {mn:?}..{mx:?}");
    assert!(mn[2] <= 0.1 && mx[2] >= 9.9, "Z span mismatch: {mn:?}..{mx:?}");
}

#[test]
fn standards_iges_144_trimmed_surface_honors_inch_units() {
    let path = iges_dir().join("trimmed_surface_inch_144.igs");
    assert!(path.exists(), "missing {}", path.display());
    let s = OgeomKernel
        .load_and_tessellate(&path, LoadOpts::default())
        .expect("read_iges on trimmed_surface_inch_144.igs");
    println!(
        "trimmed_surface_inch_144.igs: solids={} shells={} faces={} edges={} tris={} unit={:?} warnings={:?} bbox={:?}..{:?}",
        s.solid_count, s.shell_count, s.face_count, s.edge_count, s.mesh.triangle_count(),
        s.unit_reported, s.warnings, s.bbox_min, s.bbox_max
    );
    assert_eq!(s.face_count, 1);
    assert_eq!(s.unit_reported.as_deref(), Some("inch (scale=25.4)"));
    let mn = s.bbox_min.expect("bbox_min");
    let mx = s.bbox_max.expect("bbox_max");
    assert!((mx[0] - mn[0] - 50.8).abs() < 0.2, "expected 50.8 mm width, got {mn:?}..{mx:?}");
    assert!((mx[1] - mn[1] - 25.4).abs() < 0.2, "expected 25.4 mm height, got {mn:?}..{mx:?}");
}

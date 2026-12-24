use partscope_kernel::cadrum_backend::CadrumKernel;
use partscope_kernel::ogeom_backend::OgeomKernel;
use partscope_kernel::{Kernel, KernelError, LoadOpts, LoadSummary, SurfaceInfo};
use std::f64::consts::PI;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const OPEN_SHELL_STEP: &str = r#"ISO-10303-21;
HEADER;
FILE_DESCRIPTION(('Open shell surface test'),'2;1');
FILE_NAME('open_shell_surface.step','2026-12-23T00:00:00',('PartScope'),(''),'','','');
FILE_SCHEMA(('AUTOMOTIVE_DESIGN'));
ENDSEC;
DATA;
#1 = APPLICATION_CONTEXT('core data for automotive mechanical design processes');
#2 = APPLICATION_PROTOCOL_DEFINITION('international standard','automotive_design',2000,#1);
#3 = PRODUCT_CONTEXT('',#1,'mechanical');
#4 = PRODUCT('OpenSheet','OpenSheet','',(#3));
#5 = PRODUCT_DEFINITION_FORMATION('','',#4);
#6 = PRODUCT_DEFINITION_CONTEXT('part definition',#1,'design');
#7 = PRODUCT_DEFINITION('design','',#5,#6);
#8 = PRODUCT_DEFINITION_SHAPE('','',#7);
#10 = ( LENGTH_UNIT() NAMED_UNIT(*) SI_UNIT(.MILLI.,.METRE.) );
#11 = ( NAMED_UNIT(*) PLANE_ANGLE_UNIT() SI_UNIT($,.RADIAN.) );
#12 = ( NAMED_UNIT(*) SI_UNIT($,.STERADIAN.) SOLID_ANGLE_UNIT() );
#13 = UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-05),#10,'distance_accuracy_value','confusion accuracy');
#14 = ( GEOMETRIC_REPRESENTATION_CONTEXT(3) GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#13)) GLOBAL_UNIT_ASSIGNED_CONTEXT((#10,#11,#12)) REPRESENTATION_CONTEXT('Context3D','3D Context') );
#20 = CARTESIAN_POINT('',(0.,0.,0.));
#21 = CARTESIAN_POINT('',(40.,0.,0.));
#22 = CARTESIAN_POINT('',(40.,30.,0.));
#23 = CARTESIAN_POINT('',(0.,30.,0.));
#24 = VERTEX_POINT('',#20);
#25 = VERTEX_POINT('',#21);
#26 = VERTEX_POINT('',#22);
#27 = VERTEX_POINT('',#23);
#30 = DIRECTION('',(1.,0.,0.));
#31 = DIRECTION('',(0.,1.,0.));
#32 = DIRECTION('',(-1.,0.,0.));
#33 = DIRECTION('',(0.,-1.,0.));
#34 = DIRECTION('',(0.,0.,1.));
#40 = VECTOR('',#30,1.);
#41 = VECTOR('',#31,1.);
#42 = VECTOR('',#32,1.);
#43 = VECTOR('',#33,1.);
#44 = LINE('',#20,#40);
#45 = LINE('',#21,#41);
#46 = LINE('',#22,#42);
#47 = LINE('',#23,#43);
#50 = EDGE_CURVE('',#24,#25,#44,.T.);
#51 = EDGE_CURVE('',#25,#26,#45,.T.);
#52 = EDGE_CURVE('',#26,#27,#46,.T.);
#53 = EDGE_CURVE('',#27,#24,#47,.T.);
#54 = ORIENTED_EDGE('',*,*,#50,.T.);
#55 = ORIENTED_EDGE('',*,*,#51,.T.);
#56 = ORIENTED_EDGE('',*,*,#52,.T.);
#57 = ORIENTED_EDGE('',*,*,#53,.T.);
#58 = EDGE_LOOP('',(#54,#55,#56,#57));
#59 = FACE_OUTER_BOUND('',#58,.T.);
#60 = AXIS2_PLACEMENT_3D('',#20,#34,#30);
#61 = PLANE('',#60);
#62 = ADVANCED_FACE('SheetTop',(#59),#61,.T.);
#63 = OPEN_SHELL('OpenSheetShell',(#62));
#64 = SHELL_BASED_SURFACE_MODEL('SheetModel',(#63));
#65 = MANIFOLD_SURFACE_SHAPE_REPRESENTATION('SheetRep',(#64,#60),#14);
#66 = SHAPE_DEFINITION_REPRESENTATION(#8,#65);
ENDSEC;
END-ISO-10303-21;
"#;

fn fixtures_dir() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = std::env::temp_dir().join(format!(
            "partscope-kernel-tests-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("create temp fixture dir");

        // cadrum-generated STEP/BinTools-BREP fixtures
        {
            use partscope_kernel::cadrum::{DVec3, Solid, Step, Unit, WriteAssembly};

            let block = Solid::cube(DVec3::ZERO, DVec3::new(40.0, 30.0, 20.0)).color("#4a90d9");
            let hole = Solid::cylinder(5.0, DVec3::Z * 24.0)
                .translate(DVec3::new(20.0, 15.0, -2.0))
                .color("#e67e22");
            let box_with_hole = (&block - &hole).build().expect("eval box_with_hole");

            let mut f = File::create(dir.join("box_with_hole.step")).unwrap();
            Solid::write_step(
                [&box_with_hole],
                &mut f,
                Step {
                    assembly: WriteAssembly::Off,
                    unit: Unit::Millimeter,
                },
            )
            .unwrap();

            let mut fb = File::create(dir.join("sample_binary.brep")).unwrap();
            Solid::write_brep([&box_with_hole], &mut fb).unwrap();

            let inch_blk = Solid::cube(DVec3::ZERO, DVec3::new(1.0, 2.0, 3.0)).color("#2ecc71");
            let mut fi = File::create(dir.join("inch_units_block.step")).unwrap();
            Solid::write_step(
                [&inch_blk],
                &mut fi,
                Step {
                    assembly: WriteAssembly::Off,
                    unit: Unit::Inch,
                },
            )
            .unwrap();

            let far = Solid::cube(DVec3::ZERO, DVec3::new(50.0, 30.0, 20.0))
                .translate(DVec3::new(50000.0, -25000.0, 10000.0))
                .color("#9b59b6");
            let mut ff = File::create(dir.join("far_from_origin.step")).unwrap();
            Solid::write_step(
                [&far],
                &mut ff,
                Step {
                    assembly: WriteAssembly::Off,
                    unit: Unit::Millimeter,
                },
            )
            .unwrap();
        }

        // Open shell fixture
        fs::write(dir.join("open_shell_surface.step"), OPEN_SHELL_STEP).unwrap();

        // ogeom-generated assembly, IGES, and ASCII BREP fixtures
        {
            use partscope_kernel::ogeom::algo::{make_box, make_cylinder};
            use partscope_kernel::ogeom::core::Tolerances;
            use partscope_kernel::ogeom::doc::{Colour, Document};
            use partscope_kernel::ogeom::io::{brep, write_iges, write_step};
            use partscope_kernel::ogeom::math::{Direction, Frame, Point, Transform, Vector};

            let tol = Tolerances::default();
            let mut doc = Document::new();
            let world_frame = Frame::new(Point::ORIGIN, Direction::Z, Direction::X, tol).unwrap();

            let base_built = make_box(doc.model_mut(), world_frame, (80.0, 60.0, 10.0), tol).unwrap();
            let pin_built = make_cylinder(doc.model_mut(), world_frame, 5.0, 25.0, tol).unwrap();

            let ascii_brep = brep::write(doc.model(), &base_built.shape, tol).unwrap();
            fs::write(dir.join("sample_ascii.brep"), ascii_brep).unwrap();

            let base_id = doc.add_part("BasePlate", base_built.shape);
            let pin_id = doc.add_part("GuidePin", pin_built.shape);
            doc.set_product_colour(base_id, Colour::rgb(0.29, 0.56, 0.85))
                .unwrap();
            doc.set_product_colour(pin_id, Colour::rgb(0.90, 0.49, 0.13))
                .unwrap();

            let asm_id = doc.add_assembly("FixtureAssembly");
            doc.add_instance(asm_id, base_id, Transform::IDENTITY, Some("Base-1".into()))
                .unwrap();
            doc.add_instance(
                asm_id,
                pin_id,
                Transform::translation(Vector::new(15.0, 15.0, 10.0)),
                Some("Pin-Left".into()),
            )
            .unwrap();
            doc.add_instance(
                asm_id,
                pin_id,
                Transform::translation(Vector::new(65.0, 45.0, 10.0)),
                Some("Pin-Right".into()),
            )
            .unwrap();

            fs::write(
                dir.join("multi_part_colored_assembly.step"),
                write_step(&doc, tol).unwrap(),
            )
            .unwrap();
            fs::write(dir.join("sample_iges.igs"), write_iges(&doc, tol).unwrap()).unwrap();
        }

        // Uppercase copies using DISTINCT basenames (APFS on macOS is case-insensitive,
        // so copying box_with_hole.step -> BOX_WITH_HOLE.STEP truncates the source to 0 bytes!).
        fs::copy(
            dir.join("box_with_hole.step"),
            dir.join("UPPERCASE_BOX.STEP"),
        )
        .unwrap();
        fs::copy(dir.join("sample_iges.igs"), dir.join("UPPERCASE_SAMPLE.IGS")).unwrap();

        // Corrupt/malformed fixtures
        fs::write(dir.join("empty.step"), "").unwrap();
        fs::write(dir.join("garbage.step"), "NOT A STEP FILE AT ALL").unwrap();
        let full = fs::read_to_string(dir.join("box_with_hole.step")).unwrap();
        fs::write(dir.join("truncated.step"), &full[..full.len() / 4]).unwrap();
        fs::write(
            dir.join("random.step"),
            [0xFFu8, 0x00, 0xFE, 0x12, 0x34, 0x99, 0xAA, 0x55],
        )
        .unwrap();

        dir
    })
    .as_path()
}

fn assert_bbox_close(summary: &LoadSummary, expected_min: [f64; 3], expected_max: [f64; 3], tol: f64) {
    let mn = summary.bbox_min.expect("expected bbox_min");
    let mx = summary.bbox_max.expect("expected bbox_max");
    for i in 0..3 {
        assert!(
            (mn[i] - expected_min[i]).abs() <= tol,
            "{} bbox_min[{i}] mismatch: got {}, want {} (tol {tol})",
            summary.backend,
            mn[i],
            expected_min[i]
        );
        assert!(
            (mx[i] - expected_max[i]).abs() <= tol,
            "{} bbox_max[{i}] mismatch: got {}, want {} (tol {tol})",
            summary.backend,
            mx[i],
            expected_max[i]
        );
    }
}

fn assert_mesh_integrity(summary: &LoadSummary) {
    let m = &summary.mesh;
    assert_eq!(m.positions.len(), m.normals.len(), "positions/normals len");
    assert_eq!(m.indices.len() % 3, 0, "indices divisible by 3");
    let tris = m.triangle_count();
    assert!(tris > 0, "expected non-empty mesh");
    assert_eq!(m.face_ids.len(), tris, "face_ids len == tri count");
    assert_eq!(m.face_colors.len(), tris, "face_colors len == tri count");

    for (i, p) in m.positions.iter().enumerate() {
        assert!(p.iter().all(|v| v.is_finite()), "non-finite pos at {i}: {p:?}");
    }
    for (i, n) in m.normals.iter().enumerate() {
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        assert!(
            n.iter().all(|v| v.is_finite()) && (len - 1.0).abs() < 1e-3,
            "invalid normal at {i}: {n:?} (len={len})"
        );
    }
    for &idx in &m.indices {
        assert!(
            (idx as usize) < m.positions.len(),
            "index out of bounds: {idx} >= {}",
            m.positions.len()
        );
    }
    assert!(!m.edges.is_empty(), "expected non-empty B-Rep edges");
    for e in &m.edges {
        assert!(e.positions.len() >= 2, "edge {} has < 2 pts", e.edge_id);
        for p in &e.positions {
            assert!(p.iter().all(|v| v.is_finite()), "non-finite edge pt");
        }
    }
}

fn triangle_area_sum(summary: &LoadSummary) -> f64 {
    let m = &summary.mesh;
    let mut sum = 0.0;
    for ti in 0..m.triangle_count() {
        let a = m.positions[m.indices[ti * 3] as usize];
        let b = m.positions[m.indices[ti * 3 + 1] as usize];
        let c = m.positions[m.indices[ti * 3 + 2] as usize];
        let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let cx = u[1] * v[2] - u[2] * v[1];
        let cy = u[2] * v[0] - u[0] * v[2];
        let cz = u[0] * v[1] - u[1] * v[0];
        sum += 0.5 * (cx * cx + cy * cy + cz * cz).sqrt();
    }
    sum
}

fn has_color_matching(colors: &[[f32; 3]], pred: impl Fn([f32; 3]) -> bool) -> bool {
    colors.iter().copied().any(pred)
}

#[test]
fn cadrum_and_ogeom_agree_on_box_with_hole_geometry() {
    let path = fixtures_dir().join("box_with_hole.step");
    let expected_vol = 40.0 * 30.0 * 20.0 - PI * 5.0 * 5.0 * 20.0;

    for backend in [&CadrumKernel as &dyn Kernel, &OgeomKernel as &dyn Kernel] {
        let s = backend.load_and_tessellate(&path, LoadOpts::default()).unwrap();
        assert_mesh_integrity(&s);
        assert_eq!(s.solid_count, 1, "{}", s.backend);
        assert_eq!(s.face_count, 7, "{}", s.backend);
        assert_eq!(
            s.edge_count, 15,
            "{} should deduplicate edges to 15 (box 12 + hole 2 circles + 1 seam)",
            s.backend
        );
        assert_bbox_close(&s, [0.0, 0.0, 0.0], [40.0, 30.0, 20.0], 1e-3);

        let vol = s.volume.expect("volume");
        assert!(
            (vol - expected_vol).abs() / expected_vol < 0.001,
            "{} vol mismatch: got {vol}, want {expected_vol}",
            s.backend
        );

        let planes = s
            .analytic_surfaces
            .iter()
            .filter(|surf| matches!(surf, SurfaceInfo::Plane))
            .count();
        let cyls: Vec<_> = s
            .analytic_surfaces
            .iter()
            .filter_map(|surf| match surf {
                SurfaceInfo::Cylinder {
                    radius,
                    origin,
                    axis,
                } => Some((*radius, *origin, *axis)),
                _ => None,
            })
            .collect();
        assert_eq!(planes, 6, "{}", s.backend);
        assert_eq!(cyls.len(), 1, "{}", s.backend);
        let (r, origin, axis) = cyls[0];
        assert!((r - 5.0).abs() < 1e-4, "{} radius={r}", s.backend);
        assert!((origin[0] - 20.0).abs() < 1e-3, "{} origin.x={}", s.backend, origin[0]);
        assert!((origin[1] - 15.0).abs() < 1e-3, "{} origin.y={}", s.backend, origin[1]);
        assert!(axis[2].abs() > 0.9999, "{} axis={axis:?}", s.backend);
    }
}

#[test]
fn ogeom_planar_face_normals_are_sharp_not_averaged() {
    for fname in ["far_from_origin.step", "multi_part_colored_assembly.step"] {
        let path = fixtures_dir().join(fname);
        let s = OgeomKernel
            .load_and_tessellate(&path, LoadOpts::default())
            .unwrap();
        assert_mesh_integrity(&s);

        // On far_from_origin (pure box), every single triangle must have exact flat normals.
        if fname == "far_from_origin.step" {
            let m = &s.mesh;
            for ti in 0..m.triangle_count() {
                let i0 = m.indices[ti * 3] as usize;
                let i1 = m.indices[ti * 3 + 1] as usize;
                let i2 = m.indices[ti * 3 + 2] as usize;
                let a = m.positions[i0];
                let b = m.positions[i1];
                let c = m.positions[i2];
                let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
                let nx = u[1] * v[2] - u[2] * v[1];
                let ny = u[2] * v[0] - u[0] * v[2];
                let nz = u[0] * v[1] - u[1] * v[0];
                let len = (nx * nx + ny * ny + nz * nz).sqrt();
                let tn = [nx / len, ny / len, nz / len];
                for idx in [i0, i1, i2] {
                    let vn = m.normals[idx];
                    let dot = (vn[0] * tn[0] + vn[1] * tn[1] + vn[2] * tn[2]).abs();
                    assert!(
                        dot > 0.999,
                        "smoothed normal regression on {fname} tri {ti}: dot={dot}, vn={vn:?}, tn={tn:?}"
                    );
                }
            }
        } else {
            // In multi_part_colored_assembly, all BasePlate faces (blue) are planar.
            let m = &s.mesh;
            let mut checked = 0usize;
            for ti in 0..m.triangle_count() {
                let c = m.face_colors[ti];
                if c[2] > c[0] + 0.2 {
                    let i0 = m.indices[ti * 3] as usize;
                    let i1 = m.indices[ti * 3 + 1] as usize;
                    let i2 = m.indices[ti * 3 + 2] as usize;
                    let a = m.positions[i0];
                    let b = m.positions[i1];
                    let cc = m.positions[i2];
                    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
                    let v = [cc[0] - a[0], cc[1] - a[1], cc[2] - a[2]];
                    let nx = u[1] * v[2] - u[2] * v[1];
                    let ny = u[2] * v[0] - u[0] * v[2];
                    let nz = u[0] * v[1] - u[1] * v[0];
                    let len = (nx * nx + ny * ny + nz * nz).sqrt();
                    let tn = [nx / len, ny / len, nz / len];
                    for idx in [i0, i1, i2] {
                        let vn = m.normals[idx];
                        let dot = (vn[0] * tn[0] + vn[1] * tn[1] + vn[2] * tn[2]).abs();
                        assert!(
                            dot > 0.999,
                            "BasePlate normal bleeding regressed on tri {ti}: dot={dot}"
                        );
                    }
                    checked += 1;
                }
            }
            assert!(checked >= 12, "expected >= 12 BasePlate triangles, got {checked}");
        }
    }
}

#[test]
fn assembly_tree_instancing_and_colors_parity() {
    let path = fixtures_dir().join("multi_part_colored_assembly.step");
    let expected_vol = 80.0 * 60.0 * 10.0 + 2.0 * PI * 5.0 * 5.0 * 25.0;

    let og = OgeomKernel
        .load_and_tessellate(&path, LoadOpts::default())
        .unwrap();
    let cd = CadrumKernel
        .load_and_tessellate(&path, LoadOpts::default())
        .unwrap();

    assert_mesh_integrity(&og);
    assert_mesh_integrity(&cd);

    // ogeom preserves assembly tree, names, instancing, placements, and colors
    assert_eq!(og.solid_count, 2, "ogeom should instance 2 unique solids");
    assert_eq!(og.non_identity_placements, 2);
    assert!(og.product_names.iter().any(|n| n == "BasePlate"));
    assert!(og.product_names.iter().any(|n| n == "GuidePin"));
    assert!(og.product_names.iter().any(|n| n == "FixtureAssembly"));
    // Colors may resolve via occurrence/face STYLED_ITEM entries rather than prod.colour.
    assert!(
        og.colored_products > 0 || og.colored_faces > 0,
        "expected ogeom to record colored products or faces (got p={}, f={})",
        og.colored_products,
        og.colored_faces
    );

    // cadrum flattens into 3 solids without names or transforms
    assert_eq!(cd.solid_count, 3);
    assert!(cd.product_names.is_empty());
    assert_eq!(cd.non_identity_placements, 0);

    // Both agree on volume, bbox, and distinct blue/orange face colors
    for s in [&og, &cd] {
        let vol = s.volume.expect("volume");
        assert!(
            (vol - expected_vol).abs() / expected_vol < 0.005,
            "{} vol={vol}, want {expected_vol}",
            s.backend
        );
        assert_bbox_close(s, [0.0, 0.0, 0.0], [80.0, 60.0, 35.0], 1e-2);
        assert!(
            has_color_matching(&s.mesh.face_colors, |c| c[2] > c[0] + 0.2),
            "{} missing blue BasePlate color",
            s.backend
        );
        assert!(
            has_color_matching(&s.mesh.face_colors, |c| c[0] > c[2] + 0.3),
            "{} missing orange GuidePin color",
            s.backend
        );
    }
}

#[test]
fn open_shell_surface_handled_by_ogeom_and_documented_for_cadrum() {
    let path = fixtures_dir().join("open_shell_surface.step");

    let og = OgeomKernel
        .load_and_tessellate(&path, LoadOpts::default())
        .unwrap();
    assert_mesh_integrity(&og);
    assert_eq!(og.solid_count, 0);
    assert_eq!(og.shell_count, 1);
    assert_eq!(og.face_count, 1);
    assert_eq!(og.edge_count, 4);
    assert!(og.volume.is_none());
    assert!(og.product_names.iter().any(|n| n == "OpenSheet"));
    assert_bbox_close(&og, [0.0, 0.0, 0.0], [40.0, 30.0, 0.0], 1e-3);
    assert!(og.parts.iter().all(|p| p.solid_mass.is_none()));
    assert!((triangle_area_sum(&og) - 1200.0).abs() < 1e-2);

    let cd = CadrumKernel
        .load_and_tessellate(&path, LoadOpts::default())
        .unwrap();
    assert_eq!(cd.solid_count, 0);
    assert!(!cd.warnings.is_empty(), "cadrum should warn about dropped open shell");
}

#[test]
fn inch_units_step_conversion_and_reporting() {
    let path = fixtures_dir().join("inch_units_block.step");
    let expected_vol = 25.4 * 50.8 * 76.2;

    let cd = CadrumKernel
        .load_and_tessellate(&path, LoadOpts::default())
        .unwrap();
    let og = OgeomKernel
        .load_and_tessellate(&path, LoadOpts::default())
        .unwrap();

    for s in [&cd, &og] {
        assert_mesh_integrity(s);
        assert_bbox_close(s, [0.0, 0.0, 0.0], [25.4, 50.8, 76.2], 1e-2);
        let vol = s.volume.expect("volume");
        let mass = s.parts[0].solid_mass.as_ref().expect("solid properties");
        assert!((mass.volume_mm3 - vol).abs() < 1e-5);
        for (v, expected) in mass.center_mm.iter().zip([12.7, 25.4, 38.1]) {
            assert!((v - expected).abs() < 0.01, "{mass:?}");
        }
        assert!(
            (vol - expected_vol).abs() / expected_vol < 0.005,
            "{} vol={vol}, want {expected_vol}",
            s.backend
        );
    }
    assert_eq!(og.unit_reported.as_deref(), Some("inch (scale=25.4)"));
    assert_eq!(cd.unit_reported, None);
}

#[test]
fn far_from_origin_preserves_f64_precision() {
    let path = fixtures_dir().join("far_from_origin.step");
    for backend in [&CadrumKernel as &dyn Kernel, &OgeomKernel as &dyn Kernel] {
        let s = backend.load_and_tessellate(&path, LoadOpts::default()).unwrap();
        assert_mesh_integrity(&s);
        assert_bbox_close(
            &s,
            [50000.0, -25000.0, 10000.0],
            [50050.0, -24970.0, 10020.0],
            1e-4,
        );
        assert!((s.volume.unwrap() - 30000.0).abs() < 0.1);
    }
}

#[test]
fn brep_formats_binary_and_ascii() {
    let bin_brep = fixtures_dir().join("sample_binary.brep");
    let asc_brep = fixtures_dir().join("sample_ascii.brep");

    let cd = CadrumKernel
        .load_and_tessellate(&bin_brep, LoadOpts::default())
        .unwrap();
    assert_mesh_integrity(&cd);
    assert_eq!(cd.face_count, 7);
    assert_bbox_close(&cd, [0.0, 0.0, 0.0], [40.0, 30.0, 20.0], 1e-3);

    // ogeom rejects binary BinTools BREP cleanly without panicking.
    assert!(
        OgeomKernel
            .load_and_tessellate(&bin_brep, LoadOpts::default())
            .is_err()
    );

    // ogeom reads ASCII BRepTools cleanly.
    let og = OgeomKernel
        .load_and_tessellate(&asc_brep, LoadOpts::default())
        .unwrap();
    assert_mesh_integrity(&og);
    assert_eq!(og.face_count, 6);
    assert_eq!(og.edge_count, 12);
    assert_bbox_close(&og, [0.0, 0.0, 0.0], [80.0, 60.0, 10.0], 1e-3);
}

#[test]
fn iges_import_and_cadrum_unsupported_error() {
    let iges = fixtures_dir().join("sample_iges.igs");
    let og = OgeomKernel
        .load_and_tessellate(&iges, LoadOpts::default())
        .unwrap();
    assert_mesh_integrity(&og);
    assert!(og.solid_count >= 1);
    assert!(og
        .analytic_surfaces
        .iter()
        .any(|s| matches!(s, SurfaceInfo::Cylinder { radius, .. } if (*radius - 5.0).abs() < 1e-3)));

    assert!(matches!(
        CadrumKernel.load_and_tessellate(&iges, LoadOpts::default()),
        Err(KernelError::Unsupported(_))
    ));
    assert!(matches!(
        CadrumKernel.load_and_tessellate(&fixtures_dir().join("foo.xyz"), LoadOpts::default()),
        Err(KernelError::Unsupported(_))
    ));
}

#[test]
fn corrupt_truncated_and_missing_files_never_panic() {
    let bad_files = [
        "does_not_exist.step",
        "empty.step",
        "garbage.step",
        "truncated.step",
        "random.step",
    ];
    for backend in [&CadrumKernel as &dyn Kernel, &OgeomKernel as &dyn Kernel] {
        for fname in bad_files {
            let path = fixtures_dir().join(fname);
            let res = backend.load_and_tessellate(&path, LoadOpts::default());
            if fname == "does_not_exist.step" {
                assert!(matches!(res, Err(KernelError::Io(_))), "{} {fname}", backend.name());
            } else if let Ok(s) = res {
                // If a kernel didn't error out on garbage/empty, it must not claim valid geometry.
                assert_eq!(
                    s.mesh.triangle_count(),
                    0,
                    "{} unexpectedly produced triangles for {fname}",
                    backend.name()
                );
            }
        }
    }
}

#[test]
fn tessellation_tolerance_controls_mesh_density() {
    let path = fixtures_dir().join("box_with_hole.step");
    let coarse = LoadOpts {
        linear_deflection: 1.0,
        angular_deflection: 0.8,
    };
    let fine = LoadOpts {
        linear_deflection: 0.02,
        angular_deflection: 0.1,
    };
    for backend in [&CadrumKernel as &dyn Kernel, &OgeomKernel as &dyn Kernel] {
        let c = backend.load_and_tessellate(&path, coarse).unwrap();
        let f = backend.load_and_tessellate(&path, fine).unwrap();
        assert!(
            f.mesh.triangle_count() > c.mesh.triangle_count(),
            "{}: expected fine ({}) > coarse ({})",
            backend.name(),
            f.mesh.triangle_count(),
            c.mesh.triangle_count()
        );
        let dv = (f.volume.unwrap() - c.volume.unwrap()).abs() / c.volume.unwrap();
        assert!(dv < 0.05, "{} volume shifted by {dv}", backend.name());
    }
}

#[test]
fn uppercase_file_extensions_load_cleanly() {
    let step_upper = fixtures_dir().join("UPPERCASE_BOX.STEP");
    let iges_upper = fixtures_dir().join("UPPERCASE_SAMPLE.IGS");

    for backend in [&CadrumKernel as &dyn Kernel, &OgeomKernel as &dyn Kernel] {
        let s = backend
            .load_and_tessellate(&step_upper, LoadOpts::default())
            .unwrap();
        assert_eq!(s.face_count, 7);
    }
    let ig = OgeomKernel
        .load_and_tessellate(&iges_upper, LoadOpts::default())
        .unwrap();
    assert!(ig.mesh.triangle_count() > 0);
}

#[test]
fn unified_kernel_routes_all_cad_and_mesh_extensions() {
    use partscope_kernel::UnifiedKernel;

    let step = UnifiedKernel
        .load_and_tessellate(&fixtures_dir().join("box_with_hole.step"), LoadOpts::default())
        .unwrap();
    assert_eq!(step.backend, "ogeom-0.27.0");

    let step_cd = UnifiedKernel
        .load_with_preference(
            &fixtures_dir().join("box_with_hole.step"),
            LoadOpts::default(),
            Some("cadrum"),
        )
        .unwrap();
    assert_eq!(step_cd.backend, "cadrum-0.9.3");

    let bin_brep = UnifiedKernel
        .load_and_tessellate(&fixtures_dir().join("sample_binary.brep"), LoadOpts::default())
        .unwrap();
    assert_eq!(bin_brep.backend, "cadrum-0.9.3");

    let asc_brep = UnifiedKernel
        .load_and_tessellate(&fixtures_dir().join("sample_ascii.brep"), LoadOpts::default())
        .unwrap();
    assert_eq!(asc_brep.backend, "ogeom-0.27.0");

    let iges = UnifiedKernel
        .load_and_tessellate(&fixtures_dir().join("sample_iges.igs"), LoadOpts::default())
        .unwrap();
    assert_eq!(iges.backend, "ogeom-0.27.0");

    let stl_path = fixtures_dir().join("route_test.stl");
    fs::write(
        &stl_path,
        "solid t\n facet normal 0 0 1\n  outer loop\n   vertex 0 0 0\n   vertex 5 0 0\n   vertex 0 5 0\n  endloop\n endfacet\nendsolid t\n",
    )
    .unwrap();
    let stl = UnifiedKernel
        .load_and_tessellate(&stl_path, LoadOpts::default())
        .unwrap();
    assert_eq!(stl.backend, "meshio-stl");
    assert_eq!(stl.mesh.triangle_count(), 1);
}

#[test]
fn validates_deflections_unknown_backend_double_error_and_latin1() {
    use partscope_kernel::{clamp_load_opts, UnifiedKernel};

    for bad in [
        LoadOpts { linear_deflection: 0.0, angular_deflection: -1.0 },
        LoadOpts { linear_deflection: f64::NAN, angular_deflection: f64::INFINITY },
        LoadOpts { linear_deflection: 1e-12, angular_deflection: 1e-9 },
        LoadOpts { linear_deflection: 1e9, angular_deflection: 99.0 },
    ] {
        let c = clamp_load_opts(bad);
        assert!(c.linear_deflection.is_finite() && (1e-4..=100.0).contains(&c.linear_deflection));
        assert!(c.angular_deflection.is_finite() && (0.02..=1.5).contains(&c.angular_deflection));
    }

    // Unknown preferred_backend is explicitly rejected.
    let err = UnifiedKernel.load_with_preference(
        &fixtures_dir().join("box_with_hole.step"),
        LoadOpts::default(),
        Some("nonexistent"),
    );
    assert!(matches!(err, Err(KernelError::Unsupported(_))));

    // Double failure preserves errors from both ogeom and cadrum.
    let bad_step = fixtures_dir().join("garbage.step");
    let dbl = UnifiedKernel
        .load_with_preference(&bad_step, LoadOpts::default(), None)
        .unwrap_err()
        .to_string();
    assert!(dbl.contains("ogeom") && dbl.contains("cadrum"), "got: {dbl}");

    // Non-UTF-8 (Latin-1 `Ø` = 0xD8, `°` = 0xB0) STEP header loads cleanly via ogeom.
    let dir = std::env::temp_dir().join(format!("partscope-latin1-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let latin1_step = dir.join("latin1.step");
    let mut raw = fs::read(fixtures_dir().join("box_with_hole.step")).unwrap();
    // Inject a Latin-1 comment inside HEADER section.
    let marker = b"ENDSEC;";
    if let Some(pos) = raw.windows(marker.len()).position(|w| w == marker) {
        let mut patched = Vec::with_capacity(raw.len() + 16);
        patched.extend_from_slice(&raw[..pos]);
        patched.extend_from_slice(b"/* \xD8 10mm 90\xB0 */\n");
        patched.extend_from_slice(&raw[pos..]);
        raw = patched;
    }
    fs::write(&latin1_step, raw).unwrap();
    let res = OgeomKernel.load_and_tessellate(&latin1_step, LoadOpts::default());
    let _ = fs::remove_dir_all(&dir);
    let s = res.expect("Latin-1 STEP should load without UTF-8 error");
    assert_eq!(s.face_count, 7);
}

#[test]
fn multi_part_step_emits_distinct_scene_parts() {
    let asm_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .join("test-corpus")
        .join("step")
        .join("multi_part_colored_assembly.step");
    assert!(asm_path.exists(), "missing {}", asm_path.display());

    let s = OgeomKernel
        .load_and_tessellate(&asm_path, LoadOpts::default())
        .expect("load multi_part_colored_assembly.step");
    assert!(
        s.parts.len() >= 2,
        "expected >= 2 distinct parts, got {}",
        s.parts.len()
    );
    for p in &s.parts {
        assert!(!p.name.is_empty(), "empty part name");
        assert!(p.mesh.triangle_count() > 0, "empty part mesh for {}", p.name);
    }
    let names: std::collections::HashSet<&str> = s.parts.iter().map(|p| p.name.as_str()).collect();
    assert!(
        names.len() >= 2,
        "expected distinct product names, got {:?}",
        s.parts.iter().map(|p| &p.name).collect::<Vec<_>>()
    );
}

#[test]
fn step_reference_point_becomes_a_separate_toggleable_node() {
    let step = include_str!("../../../../test-corpus/step/box_with_hole.step");
    let path = fixtures_dir().join("datum.step");
    let mut data = step.to_owned();
    let end = data.rfind("ENDSEC;").expect("STEP data section terminator");
    data.insert_str(end, "#900=CARTESIAN_POINT('Fixture datum',(3.,4.,25.));
#901=GEOMETRIC_CURVE_SET('',(#900));
#902=GEOMETRICALLY_BOUNDED_WIREFRAME_SHAPE_REPRESENTATION('COMPOUND',(#901),#429);
#903=SHAPE_REPRESENTATION_RELATIONSHIP('','',#10,#902);
");
    fs::write(&path, data).unwrap();
    let loaded = OgeomKernel.load_and_tessellate(&path, LoadOpts::default()).unwrap();
    assert_eq!(loaded.construction_count, 1);
    assert_eq!(loaded.edge_count, 15);
    let datum = loaded.parts.iter().find(|p| p.is_construction).unwrap();
    assert_eq!(datum.name, "Fixture datum");
    assert_eq!(datum.mesh.edges.len(), 3);
    assert!(datum.mesh.edges.iter().all(|e| e.positions[1] == [3.,4.,25.]));
    assert!(datum.solid_mass.is_none());
    assert!(loaded.parts.iter().any(|p| !p.is_construction && p.mesh.triangle_count() > 0));
}

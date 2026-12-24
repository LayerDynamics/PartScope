use partscope_meshio::{load_mesh, MeshIoError, Topology};
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;

fn tmp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "partscope-meshio-{}-{}",
        tag,
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_binary_stl(path: &Path) {
    let mut bytes = vec![0u8; 80];
    bytes.extend_from_slice(&1u32.to_le_bytes()); // 1 triangle
    let floats: [f32; 12] = [
        0.0, 0.0, 1.0, // normal
        0.0, 0.0, 0.0, // v0
        10.0, 0.0, 0.0, // v1
        0.0, 10.0, 0.0, // v2
    ];
    for f in floats {
        bytes.extend_from_slice(&f.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    fs::write(path, bytes).unwrap();
}

#[test]
fn loads_binary_and_ascii_stl() {
    let dir = tmp_dir("stl");
    let bin = dir.join("tri.stl");
    write_binary_stl(&bin);
    let a = load_mesh(&bin).unwrap();
    assert_eq!(a.topology, Topology::Triangles);
    assert_eq!(a.triangle_count(), 1);
    let (mn, mx) = a.bbox().unwrap();
    assert_eq!(mn, [0.0, 0.0, 0.0]);
    assert_eq!(mx, [10.0, 10.0, 0.0]);

    let asc = dir.join("tri_ascii.STL");
    fs::write(
        &asc,
        "solid t\n facet normal 0 0 1\n  outer loop\n   vertex 0 0 0\n   vertex 5 0 0\n   vertex 0 5 0\n  endloop\n endfacet\nendsolid t\n",
    )
    .unwrap();
    let b = load_mesh(&asc).unwrap();
    assert_eq!(b.triangle_count(), 1);
}

#[test]
fn loads_obj_quad_as_two_triangles() {
    let dir = tmp_dir("obj");
    let p = dir.join("quad.obj");
    fs::write(
        &p,
        "v 0 0 0\nv 20 0 0\nv 20 10 0\nv 0 10 0\nf 1 2 3 4\n",
    )
    .unwrap();
    let m = load_mesh(&p).unwrap();
    assert_eq!(m.triangle_count(), 2);
    let (mn, mx) = m.bbox().unwrap();
    assert_eq!(mn, [0.0, 0.0, 0.0]);
    assert_eq!(mx, [20.0, 10.0, 0.0]);
}

#[test]
fn loads_ply_point_cloud_and_colored_mesh() {
    let dir = tmp_dir("ply");
    let cloud = dir.join("cloud.ply");
    fs::write(
        &cloud,
        "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nend_header\n0 0 0 255 0 0\n1 0 0 0 255 0\n0 1 0 0 0 255\n",
    )
    .unwrap();
    let c = load_mesh(&cloud).unwrap();
    assert_eq!(c.topology, Topology::Points);
    assert_eq!(c.point_count(), 3);
    assert_eq!(c.triangle_count(), 0);
    let vc = c.vertex_colors.unwrap();
    assert_eq!(vc.len(), 3);
    assert!(vc[0][0] > 0.9 && vc[1][1] > 0.9 && vc[2][2] > 0.9);

    let mesh = dir.join("colored.ply");
    fs::write(
        &mesh,
        "ply\nformat ascii 1.0\nelement vertex 3\nproperty float x\nproperty float y\nproperty float z\nproperty uchar red\nproperty uchar green\nproperty uchar blue\nelement face 1\nproperty list uchar int vertex_indices\nend_header\n0 0 0 255 0 0\n10 0 0 255 0 0\n0 10 0 255 0 0\n3 0 1 2\n",
    )
    .unwrap();
    let m = load_mesh(&mesh).unwrap();
    assert_eq!(m.topology, Topology::Triangles);
    assert_eq!(m.triangle_count(), 1);
    assert!(m.face_colors[0][0] > 0.9);
}

#[test]
fn loads_colored_3mf_package() {
    let dir = tmp_dir("3mf");
    let path = dir.join("part.3mf");
    let file = File::create(&path).unwrap();
    let mut zip = zip::ZipWriter::new(file);
    let opts = SimpleFileOptions::default();

    zip.start_file("[Content_Types].xml", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="model" ContentType="application/vnd.ms-package.3dmanufacturing-3dmodel+xml"/>
</Types>"#,
    )
    .unwrap();

    zip.start_file("_rels/.rels", opts).unwrap();
    zip.write_all(
        br#"<?xml version="1.0" encoding="UTF-8"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Target="/3D/3dmodel.model" Id="rel0" Type="http://schemas.microsoft.com/3dmanufacturing/2013/01/3dmodel"/>
</Relationships>"#,
    )
    .unwrap();

    zip.start_file("3D/3dmodel.model", opts).unwrap();
    zip.write_all(
        br##"<?xml version="1.0" encoding="UTF-8"?>
<model unit="millimeter" xmlns="http://schemas.microsoft.com/3dmanufacturing/core/2015/02">
  <resources>
    <basematerials id="1">
      <base name="Orange" displaycolor="#E67E22"/>
    </basematerials>
    <object id="2" name="Wedge" type="model" pid="1" pindex="0">
      <mesh>
        <vertices>
          <vertex x="0" y="0" z="0"/>
          <vertex x="10" y="0" z="0"/>
          <vertex x="0" y="10" z="0"/>
          <vertex x="0" y="0" z="10"/>
        </vertices>
        <triangles>
          <triangle v1="0" v2="2" v3="1"/>
          <triangle v1="0" v2="1" v3="3"/>
          <triangle v1="0" v2="3" v3="2"/>
          <triangle v1="1" v2="2" v3="3"/>
        </triangles>
      </mesh>
    </object>
  </resources>
  <build><item objectid="2"/></build>
</model>"##,
    )
    .unwrap();
    zip.finish().unwrap();

    let m = load_mesh(&path).unwrap();
    assert_eq!(m.triangle_count(), 4);
    assert!(m.face_colors[0][0] > 0.7 && m.face_colors[0][2] < 0.3);
    assert_eq!(m.nodes[0].name, "Wedge");
}

fn single_triangle_gltf_json(uri: &str, byte_len: usize) -> String {
    format!(
        r#"{{
  "asset": {{ "version": "2.0" }},
  "buffers": [{{ "uri": "{uri}", "byteLength": {byte_len} }}],
  "bufferViews": [{{ "buffer": 0, "byteOffset": 0, "byteLength": {byte_len} }}],
  "accessors": [{{
    "bufferView": 0,
    "componentType": 5126,
    "count": 3,
    "type": "VEC3",
    "min": [0, 0, 0],
    "max": [1, 1, 0]
  }}],
  "materials": [{{ "pbrMetallicRoughness": {{ "baseColorFactor": [0.2, 0.8, 0.3, 1.0] }} }}],
  "meshes": [{{ "name": "TriMesh", "primitives": [{{ "attributes": {{ "POSITION": 0 }}, "material": 0 }}] }}],
  "nodes": [{{ "name": "RootTri", "mesh": 0 }}],
  "scenes": [{{ "nodes": [0] }}],
  "scene": 0
}}"#
    )
}

fn triangle_bin() -> Vec<u8> {
    let vals: [f32; 9] = [0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    let mut out = Vec::with_capacity(36);
    for v in vals {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

#[test]
fn loads_glb_and_gltf_with_confined_external_bin() {
    let dir = tmp_dir("gltf");
    let bin = triangle_bin();
    fs::write(dir.join("geom.bin"), &bin).unwrap();
    let gltf_path = dir.join("scene.gltf");
    fs::write(&gltf_path, single_triangle_gltf_json("geom.bin", bin.len())).unwrap();

    let m = load_mesh(&gltf_path).unwrap();
    assert_eq!(m.triangle_count(), 1);
    assert!(m.face_colors[0][1] > 0.7);
    assert_eq!(m.nodes[0].name, "RootTri");

    // Pack equivalent binary GLB
    let json_raw = r#"{"asset":{"version":"2.0"},"buffers":[{"byteLength":36}],"bufferViews":[{"buffer":0,"byteOffset":0,"byteLength":36}],"accessors":[{"bufferView":0,"componentType":5126,"count":3,"type":"VEC3","min":[0,0,0],"max":[1,1,0]}],"meshes":[{"primitives":[{"attributes":{"POSITION":0}}]}],"nodes":[{"mesh":0}],"scenes":[{"nodes":[0]}],"scene":0}"#;
    let mut json_padded = json_raw.as_bytes().to_vec();
    while json_padded.len() % 4 != 0 {
        json_padded.push(b' ');
    }
    let total_len = 12 + 8 + json_padded.len() + 8 + bin.len();
    let mut glb = Vec::with_capacity(total_len);
    glb.extend_from_slice(&0x46546C67u32.to_le_bytes()); // "glTF"
    glb.extend_from_slice(&2u32.to_le_bytes());
    glb.extend_from_slice(&(total_len as u32).to_le_bytes());
    glb.extend_from_slice(&(json_padded.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x4E4F534Au32.to_le_bytes()); // "JSON"
    glb.extend_from_slice(&json_padded);
    glb.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    glb.extend_from_slice(&0x004E4942u32.to_le_bytes()); // "BIN\0"
    glb.extend_from_slice(&bin);
    let glb_path = dir.join("scene.glb");
    fs::write(&glb_path, glb).unwrap();

    let g = load_mesh(&glb_path).unwrap();
    assert_eq!(g.triangle_count(), 1);
}

#[test]
fn rejects_gltf_path_traversal_and_symlink_escape() {
    let base = tmp_dir("gltf-sec");
    let inner = base.join("inner");
    fs::create_dir_all(&inner).unwrap();
    let bin = triangle_bin();
    fs::write(base.join("secret.bin"), &bin).unwrap();

    // 1. ../ traversal rejected
    let p_dotdot = inner.join("bad_dotdot.gltf");
    fs::write(&p_dotdot, single_triangle_gltf_json("../secret.bin", bin.len())).unwrap();
    assert!(matches!(
        load_mesh(&p_dotdot),
        Err(MeshIoError::PathTraversal(_))
    ));

    // 2. Absolute path rejected (escape backslashes for JSON on Windows, plus forward-slash form)
    let abs_raw = base.join("secret.bin").to_string_lossy().to_string();
    let abs_json_escaped = abs_raw.replace('\\', "\\\\");
    let p_abs = inner.join("bad_abs.gltf");
    fs::write(&p_abs, single_triangle_gltf_json(&abs_json_escaped, bin.len())).unwrap();
    assert!(matches!(
        load_mesh(&p_abs),
        Err(MeshIoError::PathTraversal(_))
    ));
    let abs_slash = abs_raw.replace('\\', "/");
    let p_abs_slash = inner.join("bad_abs_slash.gltf");
    fs::write(&p_abs_slash, single_triangle_gltf_json(&abs_slash, bin.len())).unwrap();
    assert!(matches!(
        load_mesh(&p_abs_slash),
        Err(MeshIoError::PathTraversal(_))
    ));

    // 3. Symlink escaping parent directory rejected
    #[cfg(unix)]
    {
        let link = inner.join("escape.bin");
        std::os::unix::fs::symlink(base.join("secret.bin"), &link).unwrap();
        let p_sym = inner.join("bad_symlink.gltf");
        fs::write(&p_sym, single_triangle_gltf_json("escape.bin", bin.len())).unwrap();
        assert!(matches!(
            load_mesh(&p_sym),
            Err(MeshIoError::PathTraversal(_))
        ));
    }
}

#[test]
fn corrupt_inputs_return_errors_without_panicking() {
    let dir = tmp_dir("corrupt");
    for name in ["bad.stl", "bad.obj", "bad.ply", "bad.3mf", "bad.glb", "bad.gltf"] {
        let p = dir.join(name);
        fs::write(&p, b"\xFF\x00not valid geometry\xFE").unwrap();
        let res = load_mesh(&p);
        // Should cleanly error (never panic).
        assert!(res.is_err() || res.unwrap().triangle_count() == 0, "{name}");
    }
    assert!(matches!(
        load_mesh(&dir.join("unknown.foo")),
        Err(MeshIoError::Unsupported(_))
    ));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn rejects_gltf_images_schemes_percent_traversal_and_control_chars() {
    let base = tmp_dir("gltf-adv");
    let inner = base.join("inner");
    fs::create_dir_all(&inner).unwrap();
    let bin = triangle_bin();
    fs::write(inner.join("ok.bin"), &bin).unwrap();

    let bad_uris = [
        "file:/etc/passwd",
        "http:evil.com/a.bin",
        "C:secret.bin",
        "%2e%2e/secret.bin",
        "sub%2fok.bin",
        "sub%5cok.bin",
        "ok.bin?token=1",
        "ok.bin#frag",
        "ok\\bin",
        "ok\n.bin",
    ];
    for (i, uri) in bad_uris.iter().enumerate() {
        let escaped = uri.replace('\\', "\\\\").replace('\n', "\\n");
        let p = inner.join(format!("bad_buf_{i}.gltf"));
        fs::write(&p, single_triangle_gltf_json(&escaped, bin.len())).unwrap();
        assert!(
            matches!(load_mesh(&p), Err(MeshIoError::PathTraversal(_))),
            "expected PathTraversal for buffer uri {uri:?}"
        );

        let img_json = format!(
            r#"{{
  "asset": {{ "version": "2.0" }},
  "buffers": [{{ "uri": "ok.bin", "byteLength": {} }}],
  "images": [{{ "uri": "{escaped}" }}],
  "bufferViews": [{{ "buffer": 0, "byteOffset": 0, "byteLength": {} }}],
  "accessors": [{{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0,0,0], "max": [1,1,0] }}],
  "meshes": [{{ "primitives": [{{ "attributes": {{ "POSITION": 0 }} }}] }}],
  "nodes": [{{ "mesh": 0 }}],
  "scenes": [{{ "nodes": [0] }}],
  "scene": 0
}}"#,
            bin.len(),
            bin.len()
        );
        let p_img = inner.join(format!("bad_img_{i}.gltf"));
        fs::write(&p_img, img_json).unwrap();
        assert!(
            matches!(load_mesh(&p_img), Err(MeshIoError::PathTraversal(_))),
            "expected PathTraversal for image uri {uri:?}"
        );
    }

    // Duplicate .bin refs exceeding buffer count cap (64) rejected.
    let too_many_bufs = (0..65)
        .map(|_| format!(r#"{{"uri":"ok.bin","byteLength":{}}}"#, bin.len()))
        .collect::<Vec<_>>()
        .join(",");
    let p_many = inner.join("many.gltf");
    fs::write(
        &p_many,
        format!(r#"{{"asset":{{"version":"2.0"}},"buffers":[{too_many_bufs}]}}"#),
    )
    .unwrap();
    assert!(matches!(
        load_mesh(&p_many),
        Err(MeshIoError::InvalidData(_))
    ));

    let _ = fs::remove_dir_all(&base);
}

#[test]
fn sanitizes_nan_inf_stl_and_zero_length_ply_normals_and_enforces_size_limit() {
    let dir = tmp_dir("sanitize");

    // Binary STL with 1 NaN triangle + 1 valid triangle
    let stl_path = dir.join("nan.stl");
    let mut bytes = vec![0u8; 80];
    bytes.extend_from_slice(&2u32.to_le_bytes());
    let tri1: [f32; 12] = [0.0, 0.0, 1.0, f32::NAN, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    for f in tri1 {
        bytes.extend_from_slice(&f.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    let tri2: [f32; 12] = [0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 5.0, 0.0, 0.0, 0.0, 5.0, 0.0];
    for f in tri2 {
        bytes.extend_from_slice(&f.to_le_bytes());
    }
    bytes.extend_from_slice(&0u16.to_le_bytes());
    fs::write(&stl_path, &bytes).unwrap();
    let m = load_mesh(&stl_path).unwrap();
    assert_eq!(m.triangle_count(), 1);
    assert!(m.positions.iter().all(|p| p.iter().all(|v| v.is_finite())));
    assert!(m.normals.iter().all(|n| n.iter().all(|v| v.is_finite())));
    assert!(m.warnings.iter().any(|w| w.contains("dropped 1")));

    // File size limit enforced cleanly.
    assert!(matches!(
        partscope_meshio::load_mesh_with_limit(&stl_path, 32),
        Err(MeshIoError::FileTooLarge(_, 32))
    ));

    // PLY with zero-length / NaN normals normalized safely.
    let ply_path = dir.join("zero_nrm.ply");
    fs::write(
        &ply_path,
        "ply\nformat ascii 1.0\nelement vertex 2\nproperty float x\nproperty float y\nproperty float z\nproperty float nx\nproperty float ny\nproperty float nz\nend_header\n0 0 0 0 0 0\n1 0 0 nan inf 0\n",
    )
    .unwrap();
    let p = load_mesh(&ply_path).unwrap();
    assert_eq!(p.point_count(), 2);
    for n in &p.normals {
        assert!(n.iter().all(|v| v.is_finite()), "non-finite normal: {n:?}");
        let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
        assert!((len - 1.0).abs() < 1e-6, "unnormalized normal: {n:?}");
    }

    // Zero-triangle STL does not panic.
    let empty_stl = dir.join("empty.stl");
    fs::write(&empty_stl, "solid empty\nendsolid empty\n").unwrap();
    let res = load_mesh(&empty_stl);
    assert!(res.is_err() || res.unwrap().triangle_count() == 0);

    // OBJ with smooth normals stays shared (not tripled).
    let obj_smooth = dir.join("smooth.obj");
    fs::write(
        &obj_smooth,
        "v 0 0 0\nv 1 0 0\nv 1 1 0\nv 0 1 0\nvn 0 0 1\nvn 0 0 1\nvn 0 0 1\nvn 0 0 1\nf 1//1 2//2 3//3\nf 1//1 3//3 4//4\n",
    )
    .unwrap();
    let obj = load_mesh(&obj_smooth).unwrap();
    assert_eq!(obj.triangle_count(), 2);
    assert_eq!(obj.positions.len(), 4);

    let _ = fs::remove_dir_all(&dir);
}

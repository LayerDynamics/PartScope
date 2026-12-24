#[cfg(unix)]
mod unix_e2e {
    use partscope_proto::{
        decode_binary_frame, read_raw, write_json, write_raw, CameraAction, CameraInputRequest,
        CloseRequest, CreateViewportRequest, DestroyViewportRequest, ErrorMsg, FrameAckRequest,
        FrameQuality, Hello, HelloAck, ImageFormat, MsgType, OpenRequest, RenderMode,
        SaveSnapshotRequest, SceneOpened, SetRenderStateRequest, ViewportCreated,
        PROTOCOL_VERSION,
    };
    use std::fs;
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::process::{Child, Command};
    use std::time::{Duration, Instant};

    fn wait_for_socket(path: &PathBuf) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(10) {
            if path.exists() && UnixStream::connect(path).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("timed out waiting for socket {}", path.display());
    }

    struct SidecarGuard {
        child: Child,
        sock: PathBuf,
        dir: PathBuf,
    }
    impl Drop for SidecarGuard {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            let _ = fs::remove_file(&self.sock);
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn sidecar_unix_socket_core_e2e() {
        let bin = env!("CARGO_BIN_EXE_partscope-core");
        let dir = std::env::temp_dir().join(format!("partscope-srv-e2e-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("core.sock");

        let step_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("test-corpus")
            .join("step")
            .join("box_with_hole.step");
        assert!(
            step_path.exists(),
            "missing consolidated fixture {}",
            step_path.display()
        );

        let child = Command::new(bin)
            .args(["--socket", sock.to_str().unwrap()])
            .spawn()
            .expect("spawn partscope-core");
        let mut guard = SidecarGuard {
            child,
            sock: sock.clone(),
            dir: dir.clone(),
        };

        wait_for_socket(&sock);

        // Verify Unix socket is restricted to owner (0600).
        let mode = fs::metadata(&sock).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "expected socket mode 0600, got {mode:o}");

        let mut stream = UnixStream::connect(&sock).expect("connect unix socket");
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();

        // 1. Version mismatch rejected before handshake completes
        write_json(
            &mut stream,
            MsgType::Hello,
            1,
            &Hello {
                protocol_version: 999,
                client_capabilities: vec![],
            },
        )
        .unwrap();
        let err_pkt = read_raw(&mut stream).unwrap().unwrap();
        assert_eq!(MsgType::try_from(err_pkt.msg_type).unwrap(), MsgType::Error);
        let err: ErrorMsg = serde_json::from_slice(&err_pkt.payload).unwrap();
        assert_eq!(err.code, "version_mismatch");

        // 2. Valid Hello sent split across >25ms read timeout to prove incremental FrameReader works
        let hello_bytes = serde_json::to_vec(&Hello {
            protocol_version: PROTOCOL_VERSION,
            client_capabilities: vec!["binary_frame".into()],
        })
        .unwrap();
        let mut hdr = [0u8; 10];
        hdr[0..4].copy_from_slice(&(hello_bytes.len() as u32).to_le_bytes());
        hdr[4] = MsgType::Hello as u8;
        hdr[5] = 0;
        hdr[6..10].copy_from_slice(&2u32.to_le_bytes());
        stream.write_all(&hdr[..4]).unwrap();
        stream.flush().unwrap();
        std::thread::sleep(Duration::from_millis(60));
        stream.write_all(&hdr[4..]).unwrap();
        stream.write_all(&hello_bytes[..5]).unwrap();
        stream.flush().unwrap();
        std::thread::sleep(Duration::from_millis(60));
        stream.write_all(&hello_bytes[5..]).unwrap();
        stream.flush().unwrap();

        let ack_pkt = read_raw(&mut stream).unwrap().unwrap();
        assert_eq!(MsgType::try_from(ack_pkt.msg_type).unwrap(), MsgType::HelloAck);
        let hello_ack: HelloAck = serde_json::from_slice(&ack_pkt.payload).unwrap();
        assert_eq!(hello_ack.protocol_version, PROTOCOL_VERSION);
        assert!(!hello_ack.gpu_adapter.is_empty());

        // 3. Malformed JSON does NOT kill the server
        write_raw(&mut stream, MsgType::Open, 0, 99, b"{not valid json").unwrap();
        let bad_pkt = read_raw(&mut stream).unwrap().unwrap();
        assert_eq!(MsgType::try_from(bad_pkt.msg_type).unwrap(), MsgType::Error);
        let bad_err: ErrorMsg = serde_json::from_slice(&bad_pkt.payload).unwrap();
        assert_eq!(bad_err.code, "invalid_json");

        // 4. Open consolidated box_with_hole.step
        write_json(
            &mut stream,
            MsgType::Open,
            3,
            &OpenRequest {
                path: step_path.to_string_lossy().to_string(),
                linear_deflection: 0.1,
                angular_deflection: 0.35,
                preferred_backend: None,
            },
        )
        .unwrap();
        let mut opened: Option<SceneOpened> = None;
        loop {
            let p = read_raw(&mut stream).unwrap().unwrap();
            match MsgType::try_from(p.msg_type).unwrap() {
                MsgType::Progress => {}
                MsgType::SceneOpened => {
                    opened = Some(serde_json::from_slice(&p.payload).unwrap());
                }
                MsgType::StreamEnd => break,
                other => panic!("unexpected during Open: {other:?}"),
            }
        }
        let scene_id = opened.expect("SceneOpened").scene_id;

        // 5. Invalid CreateViewport (huge dpr = 0) returns Error without crashing
        write_json(
            &mut stream,
            MsgType::CreateViewport,
            40,
            &CreateViewportRequest {
                scene_id,
                width: 640,
                height: 400,
                dpr: 0.0,
            },
        )
        .unwrap();
        let bad_vp = read_raw(&mut stream).unwrap().unwrap();
        assert_eq!(MsgType::try_from(bad_vp.msg_type).unwrap(), MsgType::Error);

        // 6. Valid CreateViewport -> ViewportCreated + initial Settled PNG Frame
        write_json(
            &mut stream,
            MsgType::CreateViewport,
            4,
            &CreateViewportRequest {
                scene_id,
                width: 640,
                height: 400,
                dpr: 1.0,
            },
        )
        .unwrap();
        let vp_pkt = read_raw(&mut stream).unwrap().unwrap();
        assert_eq!(MsgType::try_from(vp_pkt.msg_type).unwrap(), MsgType::ViewportCreated);
        let vp_id = serde_json::from_slice::<ViewportCreated>(&vp_pkt.payload)
            .unwrap()
            .viewport_id;

        let f1_pkt = read_raw(&mut stream).unwrap().unwrap();
        assert_eq!(MsgType::try_from(f1_pkt.msg_type).unwrap(), MsgType::Frame);
        let (f1_meta, f1_bytes) = decode_binary_frame(&f1_pkt.payload).unwrap();
        assert_eq!(f1_meta.quality, FrameQuality::Settled);
        assert_eq!(f1_meta.format, ImageFormat::Png);
        assert!(f1_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));

        // Forged u64::MAX FrameAck must be ignored (not disable backpressure)
        write_json(
            &mut stream,
            MsgType::FrameAck,
            41,
            &FrameAckRequest {
                viewport_id: vp_id,
                frame_seq: u64::MAX,
            },
        )
        .unwrap();

        write_json(
            &mut stream,
            MsgType::FrameAck,
            5,
            &FrameAckRequest {
                viewport_id: vp_id,
                frame_seq: f1_meta.frame_seq,
            },
        )
        .unwrap();

        // 7. Burst CameraInput -> Interactive JPEG followed automatically by Settled PNG
        for i in 0..3 {
            write_json(
                &mut stream,
                MsgType::CameraInput,
                10 + i,
                &CameraInputRequest {
                    viewport_id: vp_id,
                    action: CameraAction::Orbit {
                        d_yaw: 0.2,
                        d_pitch: 0.05,
                    },
                },
            )
            .unwrap();
        }
        let mut saw_interactive = false;
        let mut saw_settled = false;
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) && !(saw_interactive && saw_settled) {
            let p = read_raw(&mut stream).unwrap().unwrap();
            if MsgType::try_from(p.msg_type).unwrap() == MsgType::Frame {
                let (m, bytes) = decode_binary_frame(&p.payload).unwrap();
                if m.quality == FrameQuality::Interactive {
                    assert_eq!(m.format, ImageFormat::Jpeg);
                    assert!(bytes.starts_with(&[0xFF, 0xD8, 0xFF]));
                    saw_interactive = true;
                } else {
                    assert_eq!(m.format, ImageFormat::Png);
                    assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
                    saw_settled = true;
                }
                write_json(
                    &mut stream,
                    MsgType::FrameAck,
                    20,
                    &FrameAckRequest {
                        viewport_id: vp_id,
                        frame_seq: m.frame_seq,
                    },
                )
                .unwrap();
            }
        }
        assert!(saw_interactive, "expected Interactive JPEG frame");
        assert!(saw_settled, "expected automatic Settled PNG frame after idle delay");

        // 8. SetRenderState(wireframe) — decode and verify valid PNG
        write_json(
            &mut stream,
            MsgType::SetRenderState,
            30,
            &SetRenderStateRequest {
                viewport_id: vp_id,
                mode: RenderMode::Wireframe,
                show_grid: true,
                interactive_scale: 0.5,
                show_construction: true,
                hidden_nodes: vec![],
                node_opacity: vec![],
                isolated_nodes: None,
            },
        )
        .unwrap();
        let wf_pkt = read_raw(&mut stream).unwrap().unwrap();
        assert_eq!(MsgType::try_from(wf_pkt.msg_type).unwrap(), MsgType::Frame);
        let (wf_meta, wf_bytes) = decode_binary_frame(&wf_pkt.payload).unwrap();
        assert_eq!(wf_meta.format, ImageFormat::Png);
        assert!(wf_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        write_json(
            &mut stream,
            MsgType::FrameAck,
            300,
            &FrameAckRequest {
                viewport_id: vp_id,
                frame_seq: wf_meta.frame_seq,
            },
        )
        .unwrap();

        // 9. Bad SaveSnapshot (0x0 and non-.png) return Error without crashing
        write_json(
            &mut stream,
            MsgType::SaveSnapshot,
            301,
            &SaveSnapshotRequest {
                viewport_id: vp_id,
                width: 0,
                height: 600,
                path: dir.join("zero.png").to_string_lossy().to_string(),
            },
        )
        .unwrap();
        assert_eq!(
            MsgType::try_from(read_raw(&mut stream).unwrap().unwrap().msg_type).unwrap(),
            MsgType::Error
        );
        write_json(
            &mut stream,
            MsgType::SaveSnapshot,
            302,
            &SaveSnapshotRequest {
                viewport_id: vp_id,
                width: 320,
                height: 240,
                path: dir.join("bad.txt").to_string_lossy().to_string(),
            },
        )
        .unwrap();
        assert_eq!(
            MsgType::try_from(read_raw(&mut stream).unwrap().unwrap().msg_type).unwrap(),
            MsgType::Error
        );

        // 10. Valid SaveSnapshot to disk (atomic write)
        let snap = dir.join("snap.png");
        write_json(
            &mut stream,
            MsgType::SaveSnapshot,
            31,
            &SaveSnapshotRequest {
                viewport_id: vp_id,
                width: 800,
                height: 600,
                path: snap.to_string_lossy().to_string(),
            },
        )
        .unwrap();
        let snap_ack = read_raw(&mut stream).unwrap().unwrap();
        assert_eq!(MsgType::try_from(snap_ack.msg_type).unwrap(), MsgType::Ack);
        assert!(fs::read(&snap).unwrap().starts_with(b"\x89PNG\r\n\x1a\n"));

        // 10b. Dropped FrameAck timeout recovery: send 2 unacked frames then wait past 2s expiry
        write_json(
            &mut stream,
            MsgType::SetRenderState,
            401,
            &SetRenderStateRequest {
                viewport_id: vp_id,
                mode: RenderMode::Shaded,
                show_grid: false,
                interactive_scale: 0.5,
                show_construction: true,
                hidden_nodes: vec![],
                node_opacity: vec![],
                isolated_nodes: None,
            },
        )
        .unwrap();
        let _ = read_raw(&mut stream).unwrap().unwrap();
        write_json(
            &mut stream,
            MsgType::SetRenderState,
            402,
            &SetRenderStateRequest {
                viewport_id: vp_id,
                mode: RenderMode::Edges,
                show_grid: false,
                interactive_scale: 0.5,
                show_construction: true,
                hidden_nodes: vec![],
                node_opacity: vec![],
                isolated_nodes: None,
            },
        )
        .unwrap();
        let _ = read_raw(&mut stream).unwrap().unwrap();
        // Now in_flight == 2 with no ACKs sent. Waiting >2s lets FRAME_ACK_TIMEOUT clear deadlock.
        std::thread::sleep(Duration::from_millis(2150));
        write_json(
            &mut stream,
            MsgType::CameraInput,
            403,
            &CameraInputRequest {
                viewport_id: vp_id,
                action: CameraAction::Orbit {
                    d_yaw: 0.15,
                    d_pitch: 0.0,
                },
            },
        )
        .unwrap();
        let recovered_pkt = read_raw(&mut stream).unwrap().unwrap();
        assert_eq!(MsgType::try_from(recovered_pkt.msg_type).unwrap(), MsgType::Frame);

        // 11. DestroyViewport + Close + clean EOF exit
        write_json(
            &mut stream,
            MsgType::DestroyViewport,
            32,
            &DestroyViewportRequest { viewport_id: vp_id },
        )
        .unwrap();
        assert_eq!(
            MsgType::try_from(read_raw(&mut stream).unwrap().unwrap().msg_type).unwrap(),
            MsgType::Ack
        );

        write_json(&mut stream, MsgType::Close, 33, &CloseRequest { scene_id }).unwrap();
        assert_eq!(
            MsgType::try_from(read_raw(&mut stream).unwrap().unwrap().msg_type).unwrap(),
            MsgType::Ack
        );

        drop(stream);
        let status = guard.child.wait().unwrap();
        assert!(status.success(), "partscope-core exited with {status}");
    }

    #[test]
    fn sidecar_multifile_and_node_state_e2e() {
        use partscope_proto::{AddFileRequest, NodeOpacity, RemoveFileRequest, SceneUpdated};

        let bin = env!("CARGO_BIN_EXE_partscope-core");
        let dir = std::env::temp_dir().join(format!("partscope-srv-p2a-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("core.sock");

        let corpus = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("test-corpus")
            .join("step");
        let asm_path = corpus.join("multi_part_colored_assembly.step");
        let box_path = corpus.join("box_with_hole.step");
        assert!(asm_path.exists() && box_path.exists());

        let child = Command::new(bin)
            .args(["--socket", sock.to_str().unwrap()])
            .spawn()
            .expect("spawn partscope-core");
        let mut guard = SidecarGuard {
            child,
            sock: sock.clone(),
            dir: dir.clone(),
        };
        wait_for_socket(&sock);

        let mut stream = UnixStream::connect(&sock).unwrap();
        stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();

        write_json(
            &mut stream,
            MsgType::Hello,
            1,
            &Hello {
                protocol_version: PROTOCOL_VERSION,
                client_capabilities: vec!["binary_frame".into()],
            },
        )
        .unwrap();
        assert_eq!(
            MsgType::try_from(read_raw(&mut stream).unwrap().unwrap().msg_type).unwrap(),
            MsgType::HelloAck
        );

        // Open multi-part assembly
        write_json(
            &mut stream,
            MsgType::Open,
            2,
            &OpenRequest {
                path: asm_path.to_string_lossy().to_string(),
                linear_deflection: 0.2,
                angular_deflection: 0.4,
                preferred_backend: None,
            },
        )
        .unwrap();
        let mut opened: Option<SceneOpened> = None;
        loop {
            let p = read_raw(&mut stream).unwrap().unwrap();
            match MsgType::try_from(p.msg_type).unwrap() {
                MsgType::Progress => {}
                MsgType::SceneOpened => opened = Some(serde_json::from_slice(&p.payload).unwrap()),
                MsgType::StreamEnd => break,
                other => panic!("unexpected during Open: {other:?}"),
            }
        }
        let opened = opened.expect("SceneOpened");
        let scene_id = opened.scene_id;
        assert!(opened.nodes.len() >= 3, "expected container + >=2 part nodes, got {:?}", opened.nodes);
        let child_ids: Vec<u32> = opened
            .nodes
            .iter()
            .filter(|n| n.parent_id.is_some())
            .map(|n| n.node_id)
            .collect();
        assert!(child_ids.len() >= 2);

        // Refusing to remove sole remaining file
        write_json(
            &mut stream,
            MsgType::RemoveFile,
            3,
            &RemoveFileRequest { scene_id, file_id: 1 },
        )
        .unwrap();
        let err_pkt = read_raw(&mut stream).unwrap().unwrap();
        assert_eq!(MsgType::try_from(err_pkt.msg_type).unwrap(), MsgType::Error);
        let err: ErrorMsg = serde_json::from_slice(&err_pkt.payload).unwrap();
        assert_eq!(err.code, "cannot_remove_last_file");

        // Create viewport + ACK initial frame
        write_json(
            &mut stream,
            MsgType::CreateViewport,
            4,
            &CreateViewportRequest {
                scene_id,
                width: 480,
                height: 320,
                dpr: 1.0,
            },
        )
        .unwrap();
        let vp_id = serde_json::from_slice::<ViewportCreated>(
            &read_raw(&mut stream).unwrap().unwrap().payload,
        )
        .unwrap()
        .viewport_id;
        let (f0_meta, f0_bytes) = {
            let p = read_raw(&mut stream).unwrap().unwrap();
            let (m, b) = decode_binary_frame(&p.payload).unwrap();
            (m, b.to_vec())
        };
        assert!(f0_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        write_json(
            &mut stream,
            MsgType::FrameAck,
            5,
            &FrameAckRequest { viewport_id: vp_id, frame_seq: f0_meta.frame_seq },
        )
        .unwrap();

        // AddFile with +X translation
        write_json(
            &mut stream,
            MsgType::AddFile,
            6,
            &AddFileRequest {
                scene_id,
                path: box_path.to_string_lossy().to_string(),
                linear_deflection: 0.2,
                angular_deflection: 0.4,
                transform_f64: Some([
                    1.0, 0.0, 0.0, 0.0,
                    0.0, 1.0, 0.0, 0.0,
                    0.0, 0.0, 1.0, 0.0,
                    90.0, 0.0, 0.0, 1.0,
                ]),
                preferred_backend: None,
            },
        )
        .unwrap();
        let mut updated: Option<SceneUpdated> = None;
        loop {
            let p = read_raw(&mut stream).unwrap().unwrap();
            match MsgType::try_from(p.msg_type).unwrap() {
                MsgType::Progress => {}
                MsgType::SceneUpdated => updated = Some(serde_json::from_slice(&p.payload).unwrap()),
                MsgType::StreamEnd => break,
                other => panic!("unexpected during AddFile: {other:?}"),
            }
        }
        let updated = updated.expect("SceneUpdated");
        assert_eq!(updated.file_id, 2);
        let props = updated.added_nodes[0].properties.as_ref().unwrap();
        assert!((props.center_mm.unwrap()[0] - 110.0).abs() < 0.1, "{props:?}");
        assert!(props.volume_mm3.unwrap() > 0.0 && props.area_mm2 > 0.0);
        assert!(updated.total_triangle_count > opened.triangle_count);

        let (f1_meta, f1_bytes) = {
            let p = read_raw(&mut stream).unwrap().unwrap();
            assert_eq!(MsgType::try_from(p.msg_type).unwrap(), MsgType::Frame);
            let (m, b) = decode_binary_frame(&p.payload).unwrap();
            (m, b.to_vec())
        };
        assert_ne!(f0_bytes, f1_bytes, "AddFile must emit updated frame");
        write_json(
            &mut stream,
            MsgType::FrameAck,
            7,
            &FrameAckRequest { viewport_id: vp_id, frame_seq: f1_meta.frame_seq },
        )
        .unwrap();

        // Hide first child part & lower opacity on second
        write_json(
            &mut stream,
            MsgType::SetRenderState,
            8,
            &SetRenderStateRequest {
                viewport_id: vp_id,
                mode: RenderMode::Shaded,
                show_grid: false,
                interactive_scale: 0.75,
                show_construction: true,
                hidden_nodes: vec![child_ids[0]],
                node_opacity: vec![NodeOpacity { node_id: child_ids[1], opacity: 0.3 }],
                isolated_nodes: None,
            },
        )
        .unwrap();
        let (f2_meta, f2_bytes) = {
            let p = read_raw(&mut stream).unwrap().unwrap();
            let (m, b) = decode_binary_frame(&p.payload).unwrap();
            (m, b.to_vec())
        };
        assert_ne!(f1_bytes, f2_bytes, "hide/opacity must change rendered PNG");
        write_json(
            &mut stream,
            MsgType::FrameAck,
            9,
            &FrameAckRequest { viewport_id: vp_id, frame_seq: f2_meta.frame_seq },
        )
        .unwrap();

        // Isolate added file node
        let added_nid = updated.added_nodes[0].node_id;
        write_json(
            &mut stream,
            MsgType::SetRenderState,
            10,
            &SetRenderStateRequest {
                viewport_id: vp_id,
                mode: RenderMode::Shaded,
                show_grid: false,
                interactive_scale: 0.75,
                show_construction: true,
                hidden_nodes: vec![],
                node_opacity: vec![],
                isolated_nodes: Some(vec![added_nid]),
            },
        )
        .unwrap();
        let (f3_meta, f3_bytes) = {
            let p = read_raw(&mut stream).unwrap().unwrap();
            let (m, b) = decode_binary_frame(&p.payload).unwrap();
            (m, b.to_vec())
        };
        assert_ne!(f2_bytes, f3_bytes, "isolate must change rendered PNG");
        write_json(
            &mut stream,
            MsgType::FrameAck,
            11,
            &FrameAckRequest { viewport_id: vp_id, frame_seq: f3_meta.frame_seq },
        )
        .unwrap();

        // RemoveFile on unknown file_id returns Error without corrupting scene
        write_json(
            &mut stream,
            MsgType::RemoveFile,
            12,
            &RemoveFileRequest { scene_id, file_id: 999 },
        )
        .unwrap();
        let unk_pkt = read_raw(&mut stream).unwrap().unwrap();
        assert_eq!(MsgType::try_from(unk_pkt.msg_type).unwrap(), MsgType::Error);

        // RemoveFile(file_id=2) -> Ack + updated frame (isolate pruned automatically)
        write_json(
            &mut stream,
            MsgType::RemoveFile,
            13,
            &RemoveFileRequest { scene_id, file_id: 2 },
        )
        .unwrap();
        assert_eq!(
            MsgType::try_from(read_raw(&mut stream).unwrap().unwrap().msg_type).unwrap(),
            MsgType::Ack
        );
        let (f4_meta, f4_bytes) = {
            let p = read_raw(&mut stream).unwrap().unwrap();
            let (m, b) = decode_binary_frame(&p.payload).unwrap();
            (m, b.to_vec())
        };
        assert!(f4_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert_ne!(f3_bytes, f4_bytes, "RemoveFile must re-render scene without removed file");
        write_json(
            &mut stream,
            MsgType::FrameAck,
            14,
            &FrameAckRequest { viewport_id: vp_id, frame_seq: f4_meta.frame_seq },
        )
        .unwrap();

        drop(stream);
        let status = guard.child.wait().unwrap();
        assert!(status.success(), "partscope-core exited with {status}");
    }
}

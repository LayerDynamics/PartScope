# PartScope v0.4 design specification

## 1. Overview

PartScope opens CAD files and meshes in a read-only VS Code editor. The Rust process, `partscope-core`, imports the model, tessellates surfaces and renders frames with wgpu. The webview sends camera input and displays the frames on a 2D canvas.

Version 0.4.0 supports multiple files per scene, an assembly tree, visibility and opacity controls, and approximate part properties. See the [viewer guide](extension/README.md) for available controls.

This document also describes proposed features. Section planes, interactive measurements, generated protocol bindings and WebP frames are design targets. The [Rust protocol](partscope-core/crates/proto/src/lib.rs) defines the messages the server currently accepts.

Platform packages include the renderer. Local files work offline. For a remote workspace, PartScope prefers the local extension host and copies model data through the VS Code file system API.

## 2. Goals & Non-Goals

### Goals
- View CAD and mesh files in VS Code, AGY-IDE, Cursor, VSCodium (including Remote-SSH, Dev Containers, and WSL)
- True B-Rep formats (STEP, IGES, BREP) with assembly tree and colours
- Mesh formats (STL, OBJ, PLY, 3MF, glTF/GLB)
- Native tessellation with adjustable tolerance and exact analytic measurements (hole diameters, cylinder axes) from B-Rep, not just mesh vertices
- Axis-aligned section plane (X/Y/Z + flip + offset) with native capped cut face; measurement; model statistics; high-resolution PNG snapshot export (`SaveSnapshot`)
- Multi-file scenes composed inside an open viewer tab (`AddFile` / `RemoveFile`), with per-node visibility (VS Code's `CustomReadonlyEditorProvider` binds one tab to one root URI)

### Non-Goals (v1)
- Editing geometry, parametric modelling, export/conversion (other than PNG viewport snapshots)
- Collaboration
- Web-only hosts (vscode.dev / github.dev) — a native sidecar cannot run there. A WASM fallback is an optional future backend, not part of v1.
- glTF external textures / PBR image maps and Draco compression (v1 renders geometry + `baseColorFactor` only)
- Arbitrary-angle section plane UI gizmos (v1 ships axis-aligned X/Y/Z + flip + offset; the protocol already carries a general plane equation `[f64; 4]` so UI gizmos can be added later)
- Python `build123d` / CadQuery execution live-link (covered cleanly via debounced file-watcher reload without spawning user Python environments)

## 3. Supported Formats

All extension matching is case-insensitive (Windows CAD tools commonly emit `.STEP`, `.STP`, `.STL`, `.IGS`, etc.).

| Format | Extensions | Backend | Notes |
|---|---|---|---|
| STEP | `.step` `.stp` | CAD kernel | AP203/AP214/AP242, colours, assemblies, names, open shells/surfaces; hidden construction geometry (datum planes/axes) flagged for toggle/filtering |
| IGES | `.iges` `.igs` | CAD kernel | surfaces, open shells, and solids; construction geometry flagged for toggle/filtering |
| BREP | `.brep` `.brp` | CAD kernel | OCCT native format |
| STL | `.stl` | pure-Rust mesh parser | binary + ASCII |
| OBJ | `.obj` | pure-Rust mesh parser | geometry; `.mtl` optional (v1.1) |
| PLY | `.ply` | pure-Rust mesh parser | meshes, point clouds, vertex colours |
| 3MF | `.3mf` | pure-Rust mesh parser | geometry + colours, slicer metadata ignored |
| glTF/GLB | `.glb` `.gltf` | pure-Rust parser | `.gltf` external `.bin` resolution must canonicalize paths and confine them to the `.gltf` parent directory (reject `..` traversal and escaping symlinks). For `vscode-remote://` `.gltf` files, the extension resolves and stages confined `.bin` siblings via `vscode.workspace.fs.readFile` into the same local cache folder. Geometry + `baseColorFactor` only in v1; no external texture/PBR image maps and no Draco |

## 4. Architecture

### 4.1 Process model & IPC

```
┌─────────────────────── VS Code / AGY-IDE (UI host) ───────────────────────┐
│  Extension Host (Node/TS, ui-first)            Webview (2D <canvas> + HUD)│
│  - CustomReadonlyEditorProvider   ──postMsg──▶  encoded frames / SVG HUD  │
│  - local path or remote fs cache  ◀──postMsg──  input / UI commands       │
│  - spawns + supervises sidecar                  display only (no WebGL)   │
│        │  Unix socket / Windows named pipe                                │
│        │  (length-prefixed binary frames)                                 │
│        ▼                                                                  │
│  partscope-core  (native sidecar, Rust)                                   │
│  - parsing, tessellation, section, measure, stats                         │
│  - wgpu offscreen renderer, GPU picking, frame encoder                    │
└───────────────────────────────────────────────────────────────────────────┘
```

The sidecar is spawned once per window on the **UI host** (`extensionKind: ["ui", "workspace"]`) and serves all open editors. For local `file://` URIs it receives `uri.fsPath` directly. For remote `vscode-remote://` URIs, `CadDocument` stages the file into a bounded local LRU cache via `vscode.workspace.fs` (see 4.2).

IPC is never network-bound: `partscope-core` communicates over a **Unix domain socket (macOS/Linux) or Windows named pipe** created per window. Raw `stdio` is intentionally avoided as the primary transport because OCCT C++ internals and dependencies occasionally write diagnostics directly to `stdout` (`std::cout`/`printf`), which would corrupt a length-prefixed binary stream. Keeping IPC on a socket/pipe also leaves `stdout`/`stderr` clean for structured sidecar logging. (If a socket/pipe cannot be created, a fallback mode may redirect `fd 1` → `stderr` at startup and speak the protocol over a dedicated duplicated fd.)

v1 streams encoded image frames over the existing socket/pipe → `webview.postMessage` path without opening a TCP port. If profiling later shows Node Extension Host IPC bottlenecking 4K 60 fps dragging, an optional **localhost-only, token-authenticated WebSocket fast-path** (`127.0.0.1` + CSP `connect-src`) can bypass the Extension Host for frame bytes without changing the renderer or protocol semantics.

**Crash isolation:** Because one sidecar serves every open tab in a window, a crash (e.g., an OCCT segfault or OOM on a malformed file) tears down all active scenes. The supervisor automatically restarts the sidecar, re-`Open`s all healthy `CadDocument`s, and recreates their viewports, while tracking a per-file crash counter (poison-file circuit breaker) so a repeatedly crashing file is quarantined with an error banner rather than triggering an infinite restart loop.

### 4.2 Native offscreen `wgpu` rendering, remote/no-GPU fallbacks & lifecycle

A native OS window surface cannot be embedded inside a VS Code webview, and maintaining a second WebGL renderer would duplicate every shader, clipping, edge, and picking path. Instead, **`partscope-core` renders offscreen with `wgpu` and streams progressive image frames to a thin 2D `<canvas>` + HTML/SVG HUD webview.**

**Headless `wgpu` backends:**
- macOS: **Metal**
- Windows: **DX12** (Vulkan optional)
- Linux: **Vulkan**

**Remote-SSH / Dev Containers / WSL fallback (`extensionKind: ["ui", "workspace"]`):**
Running `partscope-core` on a GPU-less remote SSH server or dev container would force slow CPU rasterization *and* add SSH network round-trip latency to every mouse drag. Running **UI-first** avoids both problems while keeping a single `wgpu` renderer codebase:
1. Local `file://` URIs pass `uri.fsPath` straight to local `partscope-core`.
2. Remote `vscode-remote://` URIs are checked via `vscode.workspace.fs.stat(uri)` (`mtime` + `size`) against a bounded LRU temp cache at `context.globalStorageUri/remote-cache/`. On miss or change, `CadDocument` fetches the bytes **once** via `vscode.workspace.fs.readFile(uri)` (with progress notification, cancellation, and a configurable `partScope.maxRemoteFileMB` prompt/cap, default `250`), stages confined `.gltf` `.bin` siblings into the same directory, and hands the local cached path to local `partscope-core`.
3. After staging, the local renderer can process camera input without a network round trip for each frame.
4. Keeping `"workspace"` as the second preference still allows workspace-side fallback if a host forces remote execution (or a user overrides `remote.extensionKind` for huge files sitting on a GPU-equipped remote workstation).

**GPU-less / headless fallback (local VMs, VDI, RDP, forced workspace mode):**
When no hardware GPU is available, `wgpu` automatically selects a software adapter (**WARP** on Windows, **Lavapipe / llvmpipe** on Linux). `HelloAck` reports `gpu_adapter` and `is_software`; when `is_software == true`, PartScope automatically lowers interactive resolution scale (e.g. `0.5×`) and caps interactive FPS at `20–30 fps`. The status bar always displays the active backend (e.g. `GPU (Metal)` vs. `SW (Lavapipe)`).

**Event-driven + two-tier progressive frame streaming:**
- **Idle:** `0 fps`, 0% GPU/CPU, 0 IPC traffic. Frames render only on camera input, viewport resize, pick, render-state/section change, or live reload.
- **Interactive (orbit / pan / zoom / section drag):** rendered at `partScope.interactiveScale` (default `0.75×` HiDPI; auto-lowered on software adapters), encoded via fast JPEG/WebP (~80–250 KB/frame), with pointer-event coalescing and strict **1–2 frames in flight** backpressure (`FrameAck`) so stale renders are dropped rather than queued.
- **Settled (100–150 ms after last input):** renders 1 full-HiDPI **4× MSAA** frame encoded losslessly (fast PNG or lossless WebP) so 1 px B-Rep edges, wireframes, and grid lines are razor-sharp.

**Async GPU readback ring:** A double/triple-buffered `wgpu::Buffer` (`MAP_READ`) staging ring lets frame `N+1` render on the GPU while frame `N` maps and encodes on Rayon worker threads, preventing pipeline stalls.

**Crisp vector HUD overlay:** The sidecar projects 3D measurement anchor points, hover callouts, and axis-triad orientation to 2D screen coordinates (`overlay_labels`), so text like `Ø 12.00 mm` renders as crisp HTML/SVG over the `<canvas>` even during lossy interactive drags.

**Tab lifecycle.** The webview uses a 2D canvas. When VS Code hides a tab, the design calls for saving view state with `vscode.setState()`, releasing the viewport with `DestroyViewport` and requesting a new frame when the tab returns.

**Coordinate system & precision:**
- Canonical up-axis is **Z-up** for CAD formats, with a user Y-up toggle (honouring `partScope.upAxis`).
- All geometry, transforms, bounding boxes, and measurements remain in `f64` inside `partscope-core`. `wgpu` renders with camera-relative / scene-origin-rebased `f32` matrices so automotive/aerospace assemblies positioned far from `(0, 0, 0)` never jitter or z-fight.

### 4.3 Kernel backend options (the swappable part)

| Option | Language | Formats | Pros | Cons |
|---|---|---|---|---|
| A. `cadrum` (static headless OCCT) | Rust | STEP, BREP in; glb/STL out | Static link, no system OCCT, actively packaged | Prebuilt OCCT C++ underneath (no custom toolkit stripping); IGES not listed in docs |
| B. `opencascade-rs` (cxx bindings) | Rust | STEP, STL and more | Full OCCT surface, dynamic link possible to cut build time | "Work in progress" per its README; heavy C++ build |
| C. `ogeom` | Rust | STEP and IGES read/write, assemblies, colours | Pure Rust, no C++ toolchain | `LGPL-2.1-only` derivative of OCCT (no OCCT Exception); young project, validate on real-world files |
| D. Python `fascat` or `cascadio` | Python | STEP/IGES/BREP (fascat), STEP→GLB (cascadio) | Fast to prototype; fascat tessellate/repair pipeline | Requires bundled Python runtime or PyInstaller; larger vsix; OCCT underneath |
| E. `pythonocc-core` | Python | STEP, IGES, BREP | Complete OCCT API | Heaviest distribution |
| F. C/C++ via ST-Developer or OCCT directly | C/C++ | STEP/IGES | Mature | ST-Developer is commercial; raw OCCT means hand-written FFI |

**Honest note:** "native" does not mean "not OCCT." Options A, B, D, E all run OCCT, just compiled natively instead of to WASM, which removes the download, heap, and single-thread limits. Only option C is a non-OCCT-linking kernel. IronStream (pure-Rust) currently advertises STL/STEP *writers*, so it is not a viewer-side importer.

**Licensing distinction:** OCCT is licensed under `LGPL-2.1` **with the Open CASCADE Exception 1.0** (`OCCT_LGPL_EXCEPTION.txt`), which **only** permits incorporating material from OCCT *header files* (including CDL generic classes) into object code with prominent notice — it does **not** waive LGPL-2.1 Section 6 relinking requirements for statically linked `.a`/`.lib` archives. `ogeom` is licensed under `LGPL-2.1-only` **without** the OCCT exception, which likewise carries LGPL Section 6 obligations for static linking. PartScope itself ships as free, open-source software under the **MIT** license for original code (`extension/` + PartScope-authored Rust crates), isolated via local IPC from the `partscope-core` sidecar binary. Combined `.vsix` packages declare mixed licensing (`MIT AND LGPL-2.1-only`) and bundle verbatim `COPYING.LESSER`, `COPYING`, `OCCT_LGPL_EXCEPTION.txt`, and `THIRD_PARTY_NOTICES.md` (with OCCT attribution, §6(a) source pointer, §6(b) 3-year written source offer, and relink instructions with pinned `Cargo.lock`). MIT is compatible with both OCCT (`LGPL-2.1 + Exception`) and `ogeom` (`LGPL-2.1-only`), unlike Apache-2.0, which is not compatible with `LGPL-2.1-only`.

The [kernel router](partscope-core/crates/kernel/src/unified.rs) uses ogeom for STEP, IGES and ASCII BREP. Builds with cadrum use OCCT for binary BREP and as a STEP fallback. The Windows ARM64 build omits cadrum because the required OCCT archive is unavailable.

The [kernel integration tests](partscope-core/crates/kernel/tests/) cover the following import requirements.
1. **XCAF STEP assembly trees:** nested product names, occurrence/instance transforms, and per-part / per-face colors (not a flattened list of solids).
2. **Non-solid / open-shell STEP files:** sheet bodies, open shells, and construction planes/axes are imported or flagged cleanly rather than rejected or silently dropped.
3. **Indexed buffers & B-Rep topology:** raw triangle buffers with per-triangle `face_id` and curve-sampled B-Rep edge polylines with `edge_id` (not only opaque `.glb`/`.stl` exports).
4. **Units & analytic surfaces:** STEP length unit extraction and analytic surface parameter queries (cylinder radius/axis, cone angle, sphere center) on imported faces.

Note: because `cadrum` links *prebuilt* static OCCT archives, stripping unused OCCT toolkits to reduce binary size only applies if building OCCT from source (Option B/F).

```rust
trait Kernel {
    fn load(&self, path: &Path, opts: &LoadOpts) -> Result<Assembly>;
    // Assembly carries instanced parts, scene graph, f64 transforms, units, colors, construction flags.

    fn tessellate(&self, part: PartId, tol: Tolerance) -> Result<MeshBuffers>;
    // Stays inside partscope-core and uploads directly into wgpu GPU buffers (never sent over IPC).

    fn measure(&self, scene: &Scene, a: PickRef, b: Option<PickRef>) -> Result<Measurement>;
    // b == None supports single-pick metrics (cylinder radius/diameter, edge length, face area).

    fn props(&self, part: PartId) -> MassProps;
    // volume and center_of_mass are Option<f64> / Option<[f64; 3]> for open shells.
}
```

Mesh-level plane clipping and cap triangulation intentionally live in `crates/section/` rather than inside `Kernel`, so section capping works uniformly across B-Rep CAD files and mesh formats (STL/OBJ/PLY/3MF/glTF). Exact B-Rep section contours remain an optional future `Kernel` extension.

### 4.4 Extension host components

| File | Responsibility |
|---|---|
| `package.json` | manifest, `customEditors`, commands, settings, `os`/`cpu`-specific packaging |
| `extension/src/extension.ts` | activation, registers `CadEditorProvider` for both `viewType`s (`partScope.cadEditor` and `partScope.meshTextEditor`) and commands (`Open`, `AddFile`, `RemoveFile`, `SaveSnapshot`) |
| `extension/src/sidecar.ts` | locate platform binary, create socket/pipe, spawn, `Hello` handshake, restart on crash, poison-file circuit breaker, kill on deactivate |
| `extension/src/protocol.ts` | framed binary protocol encode/decode (hand-maintained in Phase 1; Rust schema codegen planned) |
| `src/CadEditorProvider.ts` | `resolveCustomEditor`, webview HTML with CSP nonce, viewport create/resize/destroy, relays input/commands and `Frame` / `FrameAck` messages, restores camera/UI state on tab switch |
| `src/CadDocument.ts` | `CustomDocument` holding root URI + attached file URIs; direct `file://` path or `vscode.workspace.fs` staging into bounded LRU cache (`globalStorageUri/remote-cache/`) with progress/cancel, `maxRemoteFileMB` guard, and confined `.gltf` `.bin` sibling staging; debounced file watcher (200–300 ms + retry on transient parse error) preserving camera pose, section plane, and node visibility |
| `src/settings.ts` | `partScope.*` configuration |

Note: for local files, the extension passes **file paths**, not file bytes. For remote files, it stages bytes once into the local cache and still hands `partscope-core` a local file path.

### 4.5 Sidecar crate layout (Rust workspace)

> **Implementation status:** In `v0.4.0` (Phase 1 MVP), `proto`, `kernel`, `meshio`, `render`, `server`, and `spike` exist. `tess/`, `section/`, and `measure/` are **planned (Phase 2a/2b)** and do not yet exist on disk.

```
partscope-core/
  crates/
    proto/        // [shipped] frame header, handshake, SceneTree, Frame (TS types maintained manually in Phase 1; schema codegen planned)
    kernel/       // [shipped] Kernel trait + OgeomKernel (primary) & CadrumKernel (binary BREP / fallback)
    meshio/       // [shipped] STL, OBJ, PLY, 3MF, glTF/GLB parsers (with path-confinement checks)
    render/       // [shipped] wgpu headless device (+ WARP/Lavapipe fallback), shaded/edges/wireframe/X-ray,
                  //           PNG/JPEG encoding (async MAP_READ staging ring & WebP planned)
    server/       // [shipped] socket/pipe server, viewport manager, frame-ack backpressure, cancel (Rayon pool planned)
    spike/        // [Phase 0 dev only — excluded from .vsix]
    tess/         // [planned Phase 2a] tolerance policy, LOD, normals, edge extraction
    section/      // [planned Phase 2b] plane-mesh clipping + per-part cap triangulation (CAD + mesh)
    measure/      // [planned Phase 2b] pick resolution, analytic/mesh distance, angle, radius/diameter
```

### 4.6 Protocol

> **Implementation status (Phase 1 MVP + Phase 2a):** `Hello`, `Open`, `AddFile`, `RemoveFile`, `Close`, `CreateViewport`, `ResizeViewport`, `CameraInput`, `SetRenderState` (incl. `show_construction`, `hidden_nodes`, `node_opacity`, `isolated_nodes`), `SaveSnapshot`, `DestroyViewport`, `FrameAck`, `Cancel`, and server responses `HelloAck`, `SceneOpened`, `SceneUpdated`, `ViewportCreated`, `Frame` (`Png`/`Jpeg`), `Progress`, `StreamEnd`, `Ack`, `Error` are shipped. **`Retessellate`, `SetSection`, `Pick`, `Measure`, `Props`, and `Webp` are planned for Phase 2b.** `extension/src/protocol.ts` is hand-maintained (generated TS schema is planned).

**Wire framing (little-endian):**
`u32 payload_len | u8 msg_type | u8 flags | u32 request_id | payload`

Binary payloads (no JSON for frames or state). Geometry buffers never cross IPC.

**Handshake (required before any scene or viewport request):**
Verifies protocol compatibility (especially when `partScope.sidecarPath` overrides the bundled binary) and reports the active `wgpu` adapter.

| Request | Response |
|---|---|
| `Hello{protocol_version, client_capabilities}` | `HelloAck{protocol_version, server_version, backends, capabilities, gpu_adapter, is_software}` |

**Scene, viewport, input & analysis requests:**

| Request | Response / Stream |
|---|---|
| `Open{path, tol}` | `SceneOpened{scene_id, tree: SceneTree}`, then `Progress`, ending with `StreamEnd{request_id}` |
| `AddFile{scene_id, path, transform_f64}` | `SceneUpdated{scene_id, file_id, added_nodes}`, then `Progress`, ending with `StreamEnd{request_id}` |
| `RemoveFile{scene_id, file_id}` | `Ack` |
| `Retessellate{scene_id, part_id, tol}` | `Progress`, then `StreamEnd{request_id}` (re-uploads GPU mesh and emits fresh `Frame`) |
| `CreateViewport{scene_id, width, height, dpr}` | `ViewportCreated{viewport_id}` + initial `Frame` |
| `ResizeViewport{viewport_id, width, height, dpr}` | `Frame` |
| `CameraInput{viewport_id, action}` | coalesced (Orbit / Pan / Zoom / Preset / Projection / Fit / UpAxis) → `Frame` |
| `SetRenderState{viewport_id, mode, show_grid, show_construction, visibility, opacity, isolate}` | `Frame` |
| `SetSection{viewport_id, plane_f64: Option<[f64; 4]>, cap_enabled}` | GPU clip plane + native cap rendered directly in `wgpu` → `Frame` |
| `Pick{viewport_id, x_px, y_px, mode: Hover \| Select}` | `PickResult{pick: Option<PickRef>, world_pos_f64, screen_pos}` (native 1×1 GPU ID-buffer readback + vertex/edge snap) |
| `Measure{scene_id, viewport_id, pick_a: PickRef, pick_b: Option<PickRef>}` | `Measurement{kind, value, unit, secondary_values, anchor_points_f64}` + updated `Frame` (`pick_b: None` handles single-pick cylinder radius/diameter, edge length, face area) |
| `Props{scene_id, node_id}` | `MassProps{bbox_min, bbox_max, volume: Option<f64>, surface_area, center_of_mass: Option<[f64; 3]>, triangle_count, is_closed}` |
| `SaveSnapshot{viewport_id, width, height, path}` | `Ack` (renders full-res offscreen PNG directly to disk) |
| `DestroyViewport{viewport_id}` | `Ack` |
| `Cancel{request_id}` | `Ack` |
| `Close{scene_id}` | `Ack` |

**Frame streaming, backpressure & common frames:**
- Server → Client: `Frame{viewport_id, frame_seq: u64, width, height, quality, format, data, render_ms, overlay_labels}`
- Client → Server: `FrameAck{viewport_id, frame_seq: u64}` (sidecar keeps at most 1–2 frames in flight and drops superseded interactive renders)
- Common: `Progress{request_id, done, total, stage}`, `StreamEnd{request_id}`, `Error{request_id, code, message}`

**Core payload schema (conceptual Rust types):**

```rust
struct SceneTree {
    units: Units,                    // Mm, Inch, Meter, Unknown
    up_axis: UpAxis,                 // Z, Y
    nodes: Vec<SceneNode>,           // UI hierarchy metadata only (no vertex/index buffers)
}

struct SceneNode {
    node_id: u32,
    parent_id: Option<u32>,
    file_id: u32,
    name: String,
    part_id: Option<u32>,            // multiple nodes share one GPU mesh instance (e.g. 300 bolts)
    color: Option<[u8; 4]>,
    is_construction: bool,           // datum planes/axes; hidden or dimmed by toggle
}

struct Frame {
    viewport_id: u32,
    frame_seq: u64,
    width: u32,
    height: u32,
    quality: FrameQuality,           // Interactive | Settled
    format: ImageFormat,             // Jpeg | Webp | Png
    data: Vec<u8>,                   // encoded image bytes (~80–250 KB interactive)
    render_ms: f32,
    overlay_labels: Vec<ScreenLabel>,// vector SVG HUD annotations projected by sidecar
}

struct ScreenLabel {
    id: u32,
    x_px: f32,
    y_px: f32,
    text: String,                    // e.g. "Ø 12.00 mm"
    kind: LabelKind,                 // Dimension | Hover | AxisTriad
}

enum PickRef {
    Face  { node_id: u32, face_id: u32 },
    Edge  { node_id: u32, edge_id: u32 },
    Point { node_id: u32, xyz_local_f64: [f64; 3], snap: Option<SnapKind> },
}
```

On non-B-Rep mesh formats (STL/OBJ/PLY/3MF/glTF), `face_id` maps to the triangle index (or optional coplanar face group) and picking snaps to mesh vertices/edges/triangles so measurement works uniformly across all formats.

**Frame delivery.** The extension sends encoded images through `Webview.postMessage`. This API crosses a process boundary, so the sender cannot assume that transferring an image detaches its buffer. The webview decodes each image with `createImageBitmap` and paints it with `drawImage`. Frame acknowledgments limit how many images can be in flight.

### 4.7 Webview components

| File | Responsibility |
|---|---|
| `webview/main.ts` | bootstrap, message routing, `vscode.setState()` persistence |
| `webview/canvas.ts` | 2D `<canvas>`, off-thread `createImageBitmap` decode & draw, `ResizeObserver` DPR tracking, `FrameAck` |
| `webview/input.ts` | pointer/wheel/touch capture, `requestAnimationFrame` coalescing, sends `CameraInput` & `Pick` |
| `webview/overlay.ts` | **[planned Phase 2b]** crisp HTML/SVG overlay for dimension callouts, hover tooltips, and axis triad |
| `webview/ui.ts` | toolbar, scene tree, section slider, theme variables, GPU/SW adapter badge |

No 3D rendering, mesh parsing, or measurement logic runs in the webview.

## 5. Features

### 5.1 Viewer
- Open via Explorer or Command Palette (`PartScope: Open 3D Model`)
- Orbit, pan, zoom; X/Y/Z views; isometric; perspective/orthographic; fit-to-view
- Shaded, edges, wireframe, X-ray; grid toggle; Z-up / Y-up toggle
- High-resolution PNG snapshot export (`PartScope: Save Snapshot`)

### 5.2 CAD-specific
- Exact B-Rep edges from the kernel (not mesh-angle heuristics)
- Instanced assembly tree with names, colours, transforms, and construction-geometry visibility toggle
- Hybrid section plane in `wgpu`: axis-aligned (X/Y/Z + flip + offset) in v1, GPU clip plane + native per-part cap pass; open/non-watertight geometry skips capping and falls back to two-sided/backface shading
- Tessellation quality presets (draft / normal / fine) with live re-tessellation

### 5.3 Measurement & analysis
- Single-pick measurements (`pick_b: None`): cylinder/hole radius & diameter from analytic surfaces, edge length, face area
- Two-pick measurements: point-to-point, face-to-face distance, angle
- Bounding box, volume (`Option<f64>` for open shells), surface area, centre of mass, triangle count
- mm / inch toggle with unit read from the file where available

### 5.4 Scene management
- Multi-file scenes via `AddFile` / `RemoveFile` inside an open viewer tab; per-node visibility, isolate, transparency
- Debounced live reload (200–300 ms + retry on transient parse error) when local or remote files change on disk (e.g., `build123d` / CadQuery / OpenSCAD outputs), preserving camera pose, section plane, and node visibility

### 5.5 Integration
- Theme-aware UI, status-bar stats + GPU/SW adapter indicator, file icons
- Settings: `partScope.units`, `partScope.tessellation`, `partScope.showGrid`, `partScope.upAxis`, `partScope.interactiveScale`, `partScope.maxRemoteFileMB`, `partScope.sidecarPath`

## 6. Packaging and distribution

The [release workflow](.github/workflows/release.yml) builds native packages for Apple silicon, Linux x64 and ARM64, and Windows x64 and ARM64. The universal fallback has no executable. It uses `partScope.sidecarPath`.

The [packaging script](extension/scripts/package-vsix.mjs) stages the target executable, builds the VSIX and checks its contents. The [release validator](extension/scripts/check-release.py) checks the package set before the Marketplace and Open VSX jobs run independently. A successful upload can still require registry review before users can install the extension.

## 7. Editor registration

The [extension manifest](extension/package.json) defines file patterns, commands and settings. Both custom editors use PartScope by default. Users can reopen text formats such as OBJ in the text editor. The selectors match uppercase and lowercase extensions on case-sensitive filesystems.

## 8. Original development roadmap

The estimates below reflect the original plan. Refer to the [changelog](extension/CHANGELOG.md) for delivered features.

| Phase | Weeks | Deliverables |
|---|---|---|
| 0. Spike | 1 | `Kernel` trait; load STEP via `cadrum` and validate the 4 exit criteria (Section 4.3); verify headless `wgpu` PNG render on macOS/Linux/Windows; compare against `ogeom` and `fascat` on 20 real files; measure stripped `.vsix` size |
| 1. MVP | 2–3 | Sidecar socket/pipe server + `Hello` handshake (with GPU/SW adapter report); STL/OBJ/PLY/3MF/glTF via `meshio`; STEP/BREP via kernel; `crates/render` (`wgpu` shaded + wireframe + async staging ring + progressive JPEG/PNG streaming); thin 2D `<canvas>` webview + `FrameAck`; `vscode.workspace.fs` remote staging cache |
| 2a. CAD structure | 4–5 | Instanced GPU assembly tree, exact B-Rep edges in `wgpu`, construction-geometry toggle, mass properties, multi-file `AddFile` / `RemoveFile` |
| 2b. Inspection & section | 6–7 | Native 1×1 GPU ID-buffer picking (`PickRef`), single- and two-pick analytic measurement, vector SVG HUD overlay, `wgpu` clip plane + native per-part cap pass with non-watertight fallback, `SaveSnapshot` |
| 3. Polish | 8–9 | Debounced live reload preserving view state, tessellation presets, Z-up/Y-up toggle, theme, status-bar GPU/SW badge, software-adapter auto-tuning (WARP/Lavapipe), `vscode.setState()` tab lifecycle, crash recovery + poison-file circuit breaker, cancellation, benchmark optional localhost WebSocket fast-path |
| 4. Ship | 10+ | Native-runner 6-target CI, signing/notarization, platform `.vsix`, Marketplace + Open VSX publish |

## 9. Risks & Mitigations

| Risk | Mitigation |
|---|---|
| Frame streaming latency & Extension Host IPC load | Event-driven (`0 fps` idle), input coalescing, `FrameAck` 1–2 frames in-flight cap, progressive JPEG/WebP (~80–250 KB); optional token-auth localhost WebSocket fast-path if profiling warrants |
| Blurry CAD edges under lossy interactive encoding | Settle to full-HiDPI **4× MSAA** lossless PNG/WebP 100–150 ms after input stops; crisp SVG HUD overlay for dimension text |
| GPU-to-CPU readback stalls | Double/triple-buffered async `wgpu::Buffer` (`MAP_READ`) staging ring + Rayon worker-thread encoding |
| Remote workspace latency | Prefer the local extension host and stage files through `vscode.workspace.fs`. Use a software adapter when a GPU is unavailable. |
| GPU-less hosts (local VMs, VDI, RDP, forced workspace mode) | `wgpu` automatic software adapter fallback (WARP / Lavapipe), lowered interactive scale/FPS cap, `SW` indicator in status bar |
| `cadrum` lacks XCAF trees, open-shell import, or `face_id`/edge access | Gate commitment on Phase 0's 4 exit criteria (Section 4.3); keep `Kernel` trait swappable (`opencascade-rs` / `ogeom`) |
| OCCT `stdout` output corrupting binary framing | Use Unix domain socket / Windows named pipe (fallback: redirect `fd 1` → `stderr` + duplicated IPC fd) |
| Native build complexity (static OCCT, 6 targets) | Use native GitHub Actions runners with caching (not `cross`/`cargo-zigbuild` for C++ OCCT); dynamic link option in dev |
| Binary size & Marketplace 100 MB limit | Strip symbols + LTO; `wgpu` adds minimal overhead over system APIs; `cadrum`'s ~33 MB prebuilt OCCT archive should compress to ~15–40 MB in a per-target `.vsix`. Measure in Phase 0; only request a Marketplace exception if a target exceeds 100 MB |
| Marketplace / AGY-IDE policy on bundled binaries | Open VSX (AGY-IDE / Cursor / VSCodium default) allows 256 MB with platform-specific targets via `ovsx`; VS Marketplace allows 100 MB per `.vsix` (request an exception via `vsmarketplace@microsoft.com` only if exceeded). Keep `partScope.sidecarPath` and manual *"Install from VSIX..."* as fallbacks |
| IGES coverage gaps in some backends | Run `ogeom`/OCCT side-by-side; golden tests; per-format backend routing |
| Import differences between kernels | Keep the kernel interface independent of the backend and compare geometry against the [sample files](test-corpus/). |
| Single-sidecar crash blast radius / poison files | Supervisor restart + auto re-`Open` healthy docs and recreate viewports + per-file crash-count circuit breaker; per-request timeout, cancellation, memory ceiling |
| `.gltf` external `.bin` path traversal (local & remote) | Canonicalize resolved paths and reject anything outside the `.gltf` parent directory (including symlink escapes) for both local loads and remote sibling staging |
| `f64` → `f32` precision jitter far from origin | Keep `f64` in sidecar; render camera-relative / origin-rebased `f32` matrices in `wgpu` |
| Web-only hosts | Document vscode.dev / github.dev as unsupported; optional WASM backend later |
| LGPL obligations (OCCT vs. `ogeom`) | Original PartScope code is **MIT** (extension host isolated by IPC); combined `.vsix` declares **`MIT AND LGPL-2.1-only`**. OCCT Exception 1.0 covers *header inclusion only* — NOT static archive relinking. Bundle verbatim `COPYING.LESSER`, `COPYING`, `OCCT_LGPL_EXCEPTION.txt`, `THIRD_PARTY_NOTICES.md` (with §6(a) source pointer, §6(b) 3-year written offer, and relink instructions with pinned `Cargo.lock`) in every `.vsix` |

## 10. Testing

- Golden corpus (NIST CAD test models, public STEP assemblies, slicer 3MFs, **open-shell / non-watertight STEP & STL**, and **far-from-origin assemblies**): assert volume (where closed), bbox, face count, and `f64` rebasing precision across backends.
- **Headless `wgpu` screenshot diffs** directly in CI (no headless Chromium required) for fixed cameras on reference models, plus a **software-adapter smoke test** (Lavapipe on Linux, WARP on Windows).
- Frame-latency and `FrameAck` backpressure benchmarks (interactive JPEG/WebP drag FPS, settled 4× MSAA PNG time, idle `0 fps` / `0 B/s` verification).
- Fuzz the mesh parsers (`cargo-fuzz`); untrusted files must never crash the extension host.
- Security tests: `.gltf` external `.bin` path traversal (`..` and symlink escape) rejected cleanly in both local loading and remote sibling staging.
- Remote-SSH / `vscode-remote://` tests: LRU cache hit/miss (`mtime` + `size`), cancellation, `maxRemoteFileMB` prompt, and `.gltf` sibling staging.
- Extension lifecycle tests: uppercase extensions (`.STEP`, `.STL`, `.IGS`), tab-switch viewport destroy/recreate via `vscode.setState()`, and poison-file crash-recovery circuit breaker.
- Protocol round-trip tests generated from the shared schema, including `Hello` version-mismatch rejection.

## 11. Design decisions

- Bundle native executables so local viewing works offline. Use the same packages for both registries.
- Render in Rust and send frames to the webview. This avoids a separate WebGL renderer for each editor.
- Watch exported models for changes. Users can regenerate them with CadQuery or build123d without running Python inside the extension.
- Start sectioning with axis-aligned planes and an offset. Reserve the general plane representation for arbitrary orientations.
- Keep the original code under MIT and include the [third-party notices](extension/THIRD_PARTY_NOTICES.md) with the extension.

# Changelog

All notable changes to the PartScope extension are listed here.

## [0.4.0]

### Added
- Native Rust sidecar (`partscope-core`) communicating over Unix domain sockets (macOS/Linux) and Windows named pipes with length-prefixed binary framing and a `Hello` handshake.
- Headless offscreen `wgpu` renderer (Metal, DX12, Vulkan, and software fallback) streaming interactive JPEG and settled PNG frames with `FrameAck` backpressure and deduplicated per-node uniform slots.
- 2D `<canvas>` webview with orbit, pan, zoom, view presets (`F`, `1`–`4`), perspective/orthographic and Z-up/Y-up toggles, Shaded/Edges/Wireframe/X-Ray modes, ground grid, and state persistence across tab switches.
- Multi-file scenes (`PartScope: Add File to Scene` / `PartScope: Remove File from Scene`) and a collapsible Assembly Tree panel with color swatches, per-part visibility, isolate, opacity sliders, and a construction-geometry toggle.
- Dual custom editor registration: default for CAD and binary mesh formats (`step`, `stp`, `iges`, `igs`, `brep`, `brp`, `stl`, `3mf`, `glb`) and optional preview for text formats (`gltf`, `obj`, `ply`).
- CAD import via `ogeom` (primary for STEP, IGES, ASCII BREP) with `cadrum` / OCCT fallback and binary BREP support (excluding `win32-arm64`), plus pure-Rust mesh importers with confined external `.bin` and image URI checks.
- Local LRU staging cache for Remote-SSH, Dev Containers, and WSL via `vscode.workspace.fs`.
- PNG snapshot export (`PartScope: Save Snapshot`) matching current visibility, isolate, and opacity state.
- Bundled MIT, LGPL-2.1, GPL-2.0, and OCCT Exception 1.0 notices (`LICENSE`, `THIRD_PARTY_NOTICES.md`, `COPYING.LESSER`, `COPYING`, `OCCT_LGPL_EXCEPTION.txt`).

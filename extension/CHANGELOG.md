# Changelog

All notable changes to the **PartScope** VS Code extension are documented here.

## [0.4.0] — Unreleased (Phase 1 MVP + Phase 2a)

### Added
- Native Rust sidecar (`partscope-core`) communicating over Unix domain sockets (macOS/Linux) and Windows named pipes with length-prefixed binary framing and `Hello` protocol handshake.
- Headless offscreen `wgpu` renderer (`Metal`, `DX12`, `Vulkan`, plus software adapter fallback) with progressive interactive JPEG / settled 4× MSAA PNG frame streaming, dynamic-offset per-node uniforms, and `FrameAck` backpressure.
- Zero-WebGL 2D `<canvas>` + toolbar webview supporting orbit/pan/zoom, view presets, projection toggle, shaded/edges/wireframe/X-ray render modes, grid toggle, and `vscode.setState()` restoration.
- **Phase 2a multi-file scenes & Assembly Tree:** `AddFile` / `RemoveFile` IPC & Command Palette actions (`PartScope: Add File to Scene`, `PartScope: Remove File from Scene`), per-part kernel geometry extraction, collapsible Assembly Tree drawer with color swatches, per-node visibility (`Hide`/`Show`), isolate (`Iso`), opacity slider (`10%–100%`), construction-geometry toggle, and automatic remote staging for attached files.
- Dual custom editors (`partScope.cadEditor` default for CAD/binary formats; `partScope.meshTextEditor` default for text-editable `.gltf`, `.obj`, `.ply`) with case-insensitive glob matching.
- Pure-Rust mesh importers (`stl`, `obj`, `ply`, `3mf`, `glb`, `gltf` with confined `.bin` and `images[]` resolution) and CAD kernel routing (`ogeom 0.27.0` primary for STEP/IGES/ASCII-BREP; `cadrum 0.9.3` / OCCT `8.0.2` fallback and binary `BinTools` `.brep`).
- `vscode.workspace.fs` remote staging cache for Remote-SSH, Dev Containers, and WSL (`extensionKind: ["ui", "workspace"]`).
- Commands: `PartScope: Open 3D Model`, `PartScope: Add File to Scene`, `PartScope: Remove File from Scene`, and `PartScope: Save Snapshot`.
- Bundled LGPL-2.1 / GPL-2.0 / OCCT Exception 1.0 verbatim license texts, `THIRD_PARTY_NOTICES.md`, `LICENSE`, extension icon, and strict `.vscodeignore` allowlist.

### Changed
- Clarified mixed package licensing (`MIT AND LGPL-2.1-only`) in `package.json`, `LICENSE`, and `THIRD_PARTY_NOTICES.md`.

### Pre-release Checklist
- Replace placeholder `publisher` (`partscope-dev`) and repository URLs (`https://github.com/partscope/partscope`) with verified Marketplace / Open VSX publisher values before publishing.

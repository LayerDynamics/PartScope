# PartScope

Offline CAD and 3D model viewer for VS Code, Antigravity IDE, Cursor, and VSCodium.

PartScope parses and renders models locally using a native Rust sidecar (`partscope-core`) with headless `wgpu` (Metal, DX12, Vulkan, or software fallback) and streams frames to a 2D `<canvas>` editor tab. No files leave your machine, no WebGL contexts are consumed across tabs, and Remote-SSH / Dev Container files are cached locally once so orbiting stays responsive on your local GPU.

## Supported Formats

| Format | Extensions | Opens As | Backend |
|---|---|---|---|
| STEP | `.step`, `.stp` | Default editor | `ogeom` (with OCCT fallback) |
| IGES | `.iges`, `.igs` | Default editor | `ogeom` |
| BREP | `.brep`, `.brp` | Default editor | `ogeom` (ASCII) / OCCT (binary) |
| STL | `.stl` | Default editor | `meshio` |
| 3MF | `.3mf` | Default editor | `meshio` |
| GLB | `.glb` | Default editor | `meshio` |
| glTF | `.gltf` | *Open With → PartScope (3D Preview)* | `meshio` |
| OBJ | `.obj` | *Open With → PartScope (3D Preview)* | `meshio` |
| PLY | `.ply` | *Open With → PartScope (3D Preview)* | `meshio` |

Text-based formats (`.gltf`, `.obj`, `.ply`) are registered as optional previews so opening them normally still opens the text editor.

## Features & Controls

- **Navigation:** Left-drag to orbit, right-drag or middle-drag to pan, scroll to zoom. Keyboard shortcuts: `F` to fit, `1`–`4` for Iso / Front / Right / Top views.
- **Display modes:** Shaded, Edges (B-Rep curves), Wireframe, X-Ray, ground grid toggle, perspective/orthographic projection, and Z-up / Y-up toggle.
- **Assembly tree & multi-file scenes:** Open the **Tree** panel to toggle per-part visibility, isolate parts, adjust opacity, or add and remove additional files in the same scene.
- **Live reload:** Edits to the file on disk reload automatically.

## Commands

- `PartScope: Open 3D Model` (`partScope.openModel`) — open any supported CAD or mesh file.
- `PartScope: Add File to Scene` (`partScope.addFile`) — add another model into the active viewer tab.
- `PartScope: Remove File from Scene` (`partScope.removeFile`) — remove an added file from the active scene.
- `PartScope: Save Snapshot` (`partScope.saveSnapshot`) — export a PNG snapshot of the current view.

## Settings

| Setting | Default | Description |
|---|---|---|
| `partScope.units` | `"mm"` | Display unit label (`"mm"` or `"inch"`). |
| `partScope.tessellation` | `"normal"` | Tessellation quality (`"draft"`, `"normal"`, or `"fine"`). |
| `partScope.showGrid` | `true` | Show the ground reference grid. |
| `partScope.upAxis` | `"auto"` | Default up axis (`"auto"`, `"z"`, or `"y"`). |
| `partScope.interactiveScale` | `0.75` | Render resolution scale (`0.25`–`1.0`) while dragging. |
| `partScope.maxRemoteFileMB` | `250` | Size limit before prompting when caching remote files. |
| `partScope.sidecarPath` | `""` | Optional path to a custom `partscope-core` executable. |

## Supported Platforms

Prebuilt platform `.vsix` packages are built for:
- macOS (`darwin-arm64`, Apple Silicon)
- Linux (`linux-x64`, `linux-arm64`, glibc)
- Windows (`win32-x64`, `win32-arm64` — `win32-arm64` uses `ogeom` only, without binary `.brep` / OCCT fallback)

Browser-only hosts (`vscode.dev`, `github.dev`) and Alpine/musl Linux are not supported.

## License

Original PartScope code is licensed under the MIT License (`LICENSE`). The bundled `partscope-core` executable runs as a separate process and statically links `ogeom` (`LGPL-2.1-only`) and Open CASCADE Technology `8.0.2` (`LGPL-2.1` + `OCCT-exception-1.0`, except on `win32-arm64`).

See `THIRD_PARTY_NOTICES.md`, `COPYING.LESSER`, `COPYING`, and `OCCT_LGPL_EXCEPTION.txt` in this package for full license texts, source links, and relinking instructions.

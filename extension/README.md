# PartScope

**Offline CAD & 3D geometry viewer for VS Code, AGY-IDE, Cursor, and VSCodium** powered by a native Rust geometry kernel and headless offscreen `wgpu` renderer.

- **Fully offline** — no network access at runtime, no multi-MB WASM downloads, no files leave your machine.
- **Native speed & memory ceiling** — parsing, B-Rep tessellation, and 3D rendering all run inside the local `partscope-core` sidecar process (`Metal` / `DX12` / `Vulkan` + automatic software adapter fallback).
- **Thin zero-WebGL webview** — progressive frame streaming to a plain 2D `<canvas>` avoids Chromium's WebGL context limit across many open CAD tabs.
- **Remote-SSH & Dev Containers friendly** — runs UI-first (`extensionKind: ["ui", "workspace"]`), staging remote files once into a bounded local cache so orbiting runs on your local GPU with zero SSH drag latency.

Click a supported file in Explorer to open its 3D view. Use **Reopen Editor With… → Text Editor** to edit the source. **+ Add** combines files in one scene.

## Supported Formats

| Format | Extensions (case-insensitive) | Default Priority | Backend |
|---|---|---|---|
| STEP | `.step`, `.stp` | Default editor | `ogeom` (primary) / `cadrum` OCCT fallback |
| IGES | `.iges`, `.igs` | Default editor | `ogeom` |
| BREP | `.brep`, `.brp` | Default editor | `ogeom` (ASCII) / `cadrum` OCCT (binary `BinTools`) |
| STL | `.stl` | Default editor | Pure-Rust `meshio` |
| 3MF | `.3mf` | Default editor | Pure-Rust `meshio` |
| GLB | `.glb` | Default editor | Pure-Rust `meshio` |
| glTF | `.gltf` | Default editor | Pure-Rust `meshio` (confined local/remote `.bin` siblings) |
| OBJ | `.obj` | Default editor | Pure-Rust `meshio` |
| PLY | `.ply` | Default editor | Pure-Rust `meshio` |

## Commands

- **PartScope: Open 3D Model** (`partScope.openModel`) — pick any supported CAD or mesh file from disk.
- **PartScope: Add File to Scene** (`partScope.addFile`) — append another CAD or mesh file into the active scene (also available via `+ Add` in the Assembly Tree drawer).
- **PartScope: Remove File from Scene** (`partScope.removeFile`) — remove an attached file from a multi-file scene (also available via `×` in the Assembly Tree drawer).
- **PartScope: Save Snapshot** (`partScope.saveSnapshot`) — export a PNG snapshot from the active viewport (respects current visibility, isolate, and opacity overrides).

## Settings

| Setting | Default | Description |
|---|---|---|
| `partScope.units` | `"mm"` | Display unit preference (`"mm"` \| `"inch"`) — reserved for upcoming measurement HUD. |
| `partScope.tessellation` | `"normal"` | Tessellation density (`"draft"` \| `"normal"` \| `"fine"`). |
| `partScope.showGrid` | `true` | Show the reference ground grid in the viewport. |
| `partScope.upAxis` | `"auto"` | Up-axis orientation (`"auto"` \| `"z"` \| `"y"`). |
| `partScope.interactiveScale` | `0.75` | Resolution scale (`0.25–1.0`) during interactive orbit/pan/zoom. |
| `partScope.maxRemoteFileMB` | `250` | Maximum remote file size staged automatically over `vscode-remote://`. |
| `partScope.sidecarPath` | `""` | Optional absolute path overriding the bundled `partscope-core` executable. |

## Platform Support

Platform-specific `.vsix` packages target:
- `darwin-arm64`
- `linux-x64`, `linux-arm64` (glibc; Alpine/musl is not currently supported)
- `win32-x64`, `win32-arm64` (ARM64 only is built with `--no-default-features --features ogeom`, without binary `.brep` / OCCT fallback)

Web-only hosts (`vscode.dev` / `github.dev`) are not supported because a native sidecar cannot run in the browser.

## Licensing

PartScope's original extension host, webview, and PartScope-authored Rust crates are licensed under the **MIT License** (`LICENSE`). The bundled `partscope-core` executable runs as a separate IPC process and statically links **`ogeom 0.27.0`** (`LGPL-2.1-only`) and **Open CASCADE Technology `8.0.2`** (`LGPL-2.1` + `OCCT-exception-1.0`, except on `win32-arm64` `ogeom`-only builds).

See **`THIRD_PARTY_NOTICES.md`**, **`COPYING.LESSER`**, **`COPYING`**, and **`OCCT_LGPL_EXCEPTION.txt`** included in this package for full license texts, OCCT attribution, source-code pointers, the LGPL-2.1 §6(b) 3-year written source offer, and instructions to rebuild and relink `partscope-core`.

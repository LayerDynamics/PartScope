# PartScope

PartScope is an offline CAD and 3D model viewer for VS Code, Antigravity IDE, Cursor, and VSCodium.

Parsing, B-Rep tessellation, and 3D rendering run locally in a native Rust sidecar (`partscope-core`) using `ogeom`, Open CASCADE (`cadrum`), and headless `wgpu` (Metal, DX12, Vulkan, with software fallback). The editor tab is a plain 2D `<canvas>` webview receiving frames over a local socket or named pipe, so you can open multiple CAD files without hitting Chromium's WebGL context limits or shipping multi-megabyte WASM bundles. Over Remote-SSH and Dev Containers, files are cached locally once so orbiting runs on your local GPU.

## Supported Formats

- **CAD (default editor):** `.step`, `.stp`, `.iges`, `.igs`, `.brep`, `.brp`
- **Binary meshes (default editor):** `.stl`, `.3mf`, `.glb`
- **Text meshes (via *Open With → PartScope (3D Preview)* so text editing isn't hijacked):** `.gltf`, `.obj`, `.ply`

## Features

- Orbit, pan, zoom, fit-to-view (`F`), standard view presets (`1`–`4`), perspective/orthographic toggle, and Z-up / Y-up switching
- Shaded, shaded + B-Rep edges, wireframe, and X-ray modes, plus a toggleable ground grid
- Multi-file scenes (`Add File to Scene` / `Remove File from Scene`)
- Assembly tree with per-part visibility, isolate, and opacity sliders
- PNG snapshot export and automatic reload when files change on disk

## Repository Layout

- `partscope-core/` — Rust workspace (`proto`, `meshio`, `kernel`, `render`, `server`)
- `extension/` — VS Code extension host (TypeScript), 2D `<canvas>` webview, E2E tests, and `.vsix` packaging scripts
- `test-corpus/` — STEP, IGES, and BREP test fixtures (excluded from packaged `.vsix` files; see `test-corpus/iges/SOURCES.md`)
- `.github/workflows/` — CI and release workflows

## Building from Source

Requires Rust (stable) and Node.js 20+.

```sh
# Build the native sidecar
cd partscope-core
cargo build --release -p partscope-server --bin partscope-core
cargo test --workspace

# Build and test the extension
cd ../extension
npm ci
npm run typecheck
npm run build
npm test
```

To try the extension in a dev window:

```sh
code --extensionDevelopmentPath="$PWD/extension"
```

## Packaging a `.vsix`

```sh
node extension/scripts/package-vsix.mjs                     # build and package for the current OS/arch
node extension/scripts/package-vsix.mjs --skip-build        # reuse the existing release binary
node extension/scripts/package-vsix.mjs --dry-run           # verify bundle contents without writing a .vsix
node extension/scripts/package-vsix.mjs --universal         # package without a bundled sidecar binary
```

## License

Original PartScope code in `extension/` and `partscope-core/crates/` is licensed under the MIT License ([LICENSE](LICENSE)).

The compiled `partscope-core` binary runs as a separate process and statically links `ogeom` (`LGPL-2.1-only`) and Open CASCADE Technology `8.0.2` (`LGPL-2.1` with `OCCT-exception-1.0`, omitted on `win32-arm64` builds). See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), [extension/COPYING.LESSER](extension/COPYING.LESSER), [extension/COPYING](extension/COPYING), and [extension/OCCT_LGPL_EXCEPTION.txt](extension/OCCT_LGPL_EXCEPTION.txt) for full license texts, attribution, and relinking instructions.

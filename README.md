# PartScope

Offline CAD & 3D geometry viewer for **VS Code**, **AGY-IDE**, **Cursor**, and **VSCodium**, powered by a native Rust geometry kernel (`partscope-core`) and a headless offscreen `wgpu` renderer.

## Repository Layout

| Path | Description |
|---|---|
| `partscope-core/` | Rust workspace (`proto`, `meshio`, `kernel`, `render`, `server`, `spike`) |
| `extension/` | VS Code extension host (TypeScript), 2D `<canvas>` webview, tests, `scripts/` in-process packager, icon, and license bundle |
| `test-corpus/` | Consolidated STEP / IGES / BREP fixtures (see `test-corpus/iges/SOURCES.md`; excluded from `.vsix`) |
| `.github/workflows/` | `ci.yml` (cross-platform checks) and `release.yml` (native-runner `.vsix` matrix + signing/publish) |
| `PartScope-Spec-v0.4.md` | Architecture & phased specification (reconciled with v0.4 Phase 1 MVP + Phase 2a status) |
| `PHASE0-REPORT.md` | Phase 0 kernel & headless `wgpu` spike benchmarks |

## Quick Start (Development)

```sh
# 1. Build the native sidecar (release recommended for size/performance)
cd partscope-core
cargo build --release -p partscope-server --bin partscope-core

# 2. Install, typecheck, build, and test the extension
cd ../extension
npm ci
npm run typecheck
npm run build
npm test
```

Open this repository in VS Code and press **F5** to build the sidecar and launch the Extension Development Host.

## Packaging a Local `.vsix`

```sh
node extension/scripts/package-vsix.mjs                     # current host target
node extension/scripts/package-vsix.mjs --skip-build        # reuse existing release binary
node extension/scripts/package-vsix.mjs --dry-run           # stage + verify bundle + vsce listFiles without writing .vsix
node extension/scripts/package-vsix.mjs --target linux-x64  # explicit target
node extension/scripts/package-vsix.mjs --universal         # binary-free fallback .vsix (or npm --prefix extension run package:universal)
```

> **Note:** Packaging runs entirely in-process via `@vscode/vsce`'s JS API (`listFiles` + `createVSIX`), `yauzl`, and direct `node` calls (`tsc` / `esbuild.mjs`) — with no `vscode:prepublish` hook, no nested `npm`, and no `shell: true`. Always build `partscope-core` via `cargo build --release -p partscope-server --bin partscope-core` (never `crates/spike`).

## Licensing

Original PartScope code (`extension/` and PartScope-authored Rust crates in `partscope-core/crates/`) is licensed under the **MIT License** ([LICENSE](LICENSE)). The compiled `partscope-core` executable statically links **`ogeom 0.27.0`** (`LGPL-2.1-only`) and **Open CASCADE Technology `8.0.2`** (`LGPL-2.1` + `OCCT-exception-1.0`).

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md), [extension/COPYING.LESSER](extension/COPYING.LESSER), [extension/COPYING](extension/COPYING), and [extension/OCCT_LGPL_EXCEPTION.txt](extension/OCCT_LGPL_EXCEPTION.txt) for complete notices, source-code pointers, the LGPL-2.1 §6(b) written offer, and relinking instructions.

## Public Release Checklist

Before publishing v0.4.0 to VS Code Marketplace and Open VSX:

- [ ] Claim and verify the publisher namespace on **Open VSX** (`open-vsx.org`) and **Visual Studio Marketplace** (`marketplace.visualstudio.com`).
- [ ] Confirm the source offer contact in both notices and verify the matching release source is available at [LayerDynamics/PartScope](https://github.com/LayerDynamics/PartScope).
- [ ] Configure GitHub Actions signing secrets:
  - **macOS:** `MACOS_CERT_P12`, `MACOS_CERT_PASSWORD`, `APPLE_ID`, `APPLE_TEAM_ID`, `APPLE_APP_PASSWORD` (Developer ID Application + hardened runtime + `notarytool`).
  - **Windows:** `WINDOWS_CERT_PFX`, `WINDOWS_CERT_PASSWORD` (Authenticode signing).
- [ ] Configure **OIDC Trusted Publishing**:
  - **VS Code Marketplace:** Create a Trusted Publishing policy in the publisher portal matching this repo owner/name and workflow `release.yml`, then set repository variable `VSCE_TRUSTED_PUBLISHING=true`. (Legacy fallback secret: `VSCE_PAT`.)
  - **Open VSX:** Register this repo/workflow under Trusted Publishers on `open-vsx.org`, then set repository variable `OVSX_TRUSTED_PUBLISHING=true`. (Legacy fallback secret: `OVSX_PAT`.)
- [ ] Verify every target `.vsix` passes size checks (`< 100 MB` for VS Marketplace, `< 256 MB` for Open VSX) and contains zero disallowed files (`src/`, `webview/`, `test/`, `out-test/`, `*.map`, `node_modules/`, `spike`, `test-corpus/`).
- [ ] Smoke-test `win32-arm64` build (`--no-default-features --features ogeom`, noting no binary `.brep` / OCCT fallback) and Linux software-adapter fallback (Lavapipe).

## Running a release

1. Set the version in `extension/package.json` and its lockfile. Commit the changes and run **Actions → Release → Run workflow** with **publish** unchecked. This tests the revision and builds unsigned packages without registry credentials.
2. Inspect the six artifacts and their SHA-256 digests in the validation log. The universal fallback requires a separately configured sidecar. Confirm both publisher accounts and the signing credentials in the checklist above.
3. Push a matching version tag such as `v0.4.0` only when ready to publish. Tag pushes start signing and publication automatically. Manual runs with **publish** checked also publish from main or a matching tag. Only tags create a GitHub Release.

Both registries receive the same validated files. Each deployment has its own job and credential. Trusted publishing takes precedence over a PAT. If one upload fails, rerun the failed jobs for that same revision. Check the registry entries before retrying because the CLIs skip existing versions and cannot replace their contents. A GitHub Release waits for both deployments to succeed.

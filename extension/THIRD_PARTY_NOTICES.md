# Third-Party Notices

PartScope is distributed as a combined package containing two distinct components:

1. **VS Code Extension Host & Webview (`extension/`)** — Original PartScope TypeScript/HTML/CSS code licensed under the **MIT License** (see `LICENSE`). It communicates with the native sidecar only over local IPC (Unix domain socket / Windows named pipe) and does not link against LGPL libraries.
2. **Native Sidecar Binary (`partscope-core`)** — PartScope-authored Rust crates (`partscope-proto`, `partscope-meshio`, `partscope-kernel`, `partscope-render`, `partscope-server`) are licensed under the **MIT License**. When compiled into the `partscope-core` executable, the binary statically links third-party LGPL-2.1-licensed CAD geometry libraries described below.

> **Important licensing notice regarding Open CASCADE Exception 1.0:**
> The Open CASCADE Exception 1.0 (`OCCT_LGPL_EXCEPTION.txt`) applies **only** to incorporating material from OCCT *header files* (including CDL generic classes) into object code. It does **not** waive LGPL-2.1 Section 6 requirements for statically linked `.a`/`.lib` archives. Furthermore, `ogeom 0.27.0` is licensed strictly under `LGPL-2.1-only` **with no exception**.

---

## 1. `ogeom` Crates (`0.27.0`) — `LGPL-2.1-only`

- **Source repository:** https://github.com/gilbertorconde/ogeom-rs
- **License:** GNU Lesser General Public License, version 2.1 only (`LGPL-2.1-only`). Full verbatim license texts are bundled as `COPYING.LESSER` (LGPL-2.1) and `COPYING` (GPL-2.0, referenced by LGPL-2.1).
- **Provenance notice:** Per `ogeom-0.27.0/README.md`, `ogeom` is a derivative work of Open CASCADE Technology in the licensing sense (built with OCCT as its reference kernel, following OCCT's public API vocabulary, data-model conventions, and default tolerances). See `PROVENANCE.md` in the upstream `ogeom-rs` repository for full provenance details.

All 17 `ogeom* 0.27.0` crates linked via `partscope-core/Cargo.lock`:

| Crate | Version | License |
|---|---|---|
| `ogeom` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-algo` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-bool` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-core` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-doc` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-fillet` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-fit` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-geom` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-heal` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-hlr` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-intersect` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-io` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-math` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-mesh` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-offset` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-recon` | `0.27.0` | `LGPL-2.1-only` |
| `ogeom-topo` | `0.27.0` | `LGPL-2.1-only` |

---

## 2. `cadrum` (`0.9.3`) — `MIT`

- **Source repository:** https://github.com/lzpel/cadrum
- **License:** MIT License (`Copyright (c) 2026 cadrum Contributors`).
- **Role:** Rust wrapper providing static bindings to Open CASCADE Technology 8.0.2 (used for binary `BinTools` `.brep` files and OCCT fallback). Note: `win32-arm64` builds compiled with `--no-default-features --features ogeom` do not include `cadrum` or OCCT.

```text
MIT License

Copyright (c) 2026 cadrum Contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## 3. Open CASCADE Technology (`8.0.2`) — `LGPL-2.1` with `OCCT-exception-1.0`

- **Source repository:** https://github.com/Open-Cascade-SAS/OCCT (tag `V8_0_2`)
- **Website:** https://dev.opencascade.org/
- **Prebuilt archives:** Downloaded by `cadrum 0.9.3` `build.rs` from `https://github.com/lzpel/cadrum/releases` (or built from OCCT `V8_0_2` source).
- **License:** GNU Lesser General Public License, version 2.1 (`COPYING.LESSER`) with the **Open CASCADE Exception version 1.0** (`OCCT_LGPL_EXCEPTION.txt`, included verbatim in this package).
- **Required OCCT attribution notice:** This software makes use of and is based on facilities provided by the Open CASCADE Technology software (version 8.0.2), statically linked via `cadrum 0.9.3` on targets with the default `cadrum` feature enabled.
- **Exception scope:** `OCCT_LGPL_EXCEPTION.txt` grants permission to incorporate material from OCCT *header files* (including CDL generic classes) into object code under terms of your choice with prominent notice. It does **not** relax LGPL-2.1 Section 6 obligations for statically linked OCCT libraries; users retain the right to rebuild and relink modified versions of OCCT and `ogeom`.

---

## 4. `r-efi` (`5.3.0`, `7.2.0`) — Dual/Tri-License Election

- **Source repository:** https://github.com/r-efi/r-efi
- **Upstream SPDX expression:** `MIT OR Apache-2.0 OR LGPL-2.1-or-later`
- **PartScope election:** Elected under **`MIT OR Apache-2.0`** (permissive terms).

---

## 5. LGPL-2.1 Section 6 Compliance (Source Availability, Written Offer & Relinking)

To satisfy LGPL-2.1 Section 6(a) and Section 6(b) for the statically linked `partscope-core` executable:

### Section 6(a) — Source Code Pointer
Complete corresponding source code for PartScope (including `partscope-core/Cargo.lock`, workspace manifests, and build/packaging scripts) is published at:
- **Repository:** https://github.com/LayerDynamics/PartScope
- **Upstream `ogeom 0.27.0` source:** https://github.com/gilbertorconde/ogeom-rs (matching exact `crates.io` tarballs pinned in `partscope-core/Cargo.lock`)
- **Upstream `cadrum 0.9.3` source:** https://github.com/lzpel/cadrum
- **Upstream OCCT `8.0.2` source:** https://github.com/Open-Cascade-SAS/OCCT/tree/V8_0_2

### Section 6(b) — Three-Year Written Offer
For a period of **at least three (3) years** from the date you received this `.vsix` package, the PartScope maintainers offer to provide any third party, for a charge no more than the cost of physically performing source distribution, a complete machine-readable copy of the corresponding source code for PartScope and the LGPL-licensed libraries (`ogeom 0.27.0` and Open CASCADE Technology `8.0.2`) used to build and relink `partscope-core`. To request a copy, open an issue or contact the publisher listed on the extension's marketplace page (`layerdynamics@proton.me`).

### Rebuilding and Relinking `partscope-core`
Users may modify `ogeom` or OCCT, rebuild `partscope-core`, and run PartScope with their replacement binary without touching the MIT-licensed VS Code extension:

1. Obtain the PartScope repository matching this release tag (pinned `partscope-core/Cargo.lock`).
2. To substitute modified `ogeom*` crates, add a `[patch.crates-io]` section in `partscope-core/Cargo.toml` pointing to your local `ogeom-rs` checkout.
3. To substitute a modified Open CASCADE Technology build, set `OCCT_ROOT=/path/to/your/occt-install` (or enable `--features cadrum/source` with `CADRUM_SOURCE_URL`) before running Cargo.
4. Rebuild the release sidecar binary:
   ```sh
   cd partscope-core
   cargo build --release --locked -p partscope-server --bin partscope-core
   ```
   (On `win32-arm64` without prebuilt OCCT: `cargo build --release --locked -p partscope-server --bin partscope-core --no-default-features --features ogeom`.)
5. Point PartScope to your rebuilt binary using the VS Code setting:
   ```json
   "partScope.sidecarPath": "/absolute/path/to/partscope-core"
   ```
   (or replace `bin/<platform>-<arch>/partscope-core[.exe]` inside the installed extension directory).

---

## 6. Test Fixtures (Excluded from `.vsix`)

The repository's `test-corpus/iges/` directory contains two third-party IGES test files used solely for automated parser testing (`curve_geom_plate.igs` and `surf114.igs`), sourced from `tpaviot/pythonocc-demos` under **LGPL-3.0** (see `test-corpus/iges/SOURCES.md`). **No files from `test-corpus/` are included in any distributed `.vsix` package.**

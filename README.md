<p align="center">
  <img src="extension/icon.png" width="96" height="96" alt="PartScope logo">
</p>

<h1 align="center">PartScope</h1>

<p align="center">Inspect CAD assemblies, meshes and point clouds in VS Code.</p>

<p align="center">
  <a href="extension/README.md">Viewer guide</a> ·
  <a href="test-corpus/">Sample models</a> ·
  <a href="extension/CHANGELOG.md">Changelog</a>
</p>

Click a model in Explorer to open it beside your code. The viewer is read-only. A local Rust process loads the geometry and renders each frame with wgpu, so you can work offline with local files.

| Model type | Formats |
| --- | --- |
| CAD | STEP, IGES, BREP |
| Meshes and scenes | STL, 3MF, OBJ, GLB, glTF |
| Meshes and point clouds | PLY |

## Inspect a sample assembly

1. In VS Code, open [multi_part_colored_assembly.step](test-corpus/step/multi_part_colored_assembly.step) from Explorer.
2. Open **Tree** and click **Iso** beside a part to hide the rest of the assembly. Press **F** to fit the view.
3. Expand **Properties** to inspect the part, then click **Show All** to restore the assembly.

To compare two revisions that share an origin, choose **+ Add** in the assembly panel and lower the opacity of one model. Both revisions stay in the same view as you rotate them.

## Build and install

Install Rust with Cargo and Node.js 22 or later. From the repository root, run

```sh
npm ci --prefix extension
node extension/scripts/package-vsix.mjs
```

In VS Code, run **Extensions: Install from VSIX…** and select the file created in the repository root. Each platform package includes its own renderer. See the [platform requirements](extension/README.md#platforms) for supported systems.

## Development

Open the repository root in VS Code and press **F5** to build the renderer and launch an Extension Development Host. The [extension](extension/) handles editor integration and input. The [Rust workspace](partscope-core/) handles import, tessellation and rendering.

After building the package, run the Rust and extension tests from the repository root.

```sh
(cd partscope-core && cargo test --locked --workspace)
npm run typecheck --prefix extension
npm test --prefix extension
```

## License

PartScope's own code uses the [MIT License](LICENSE). The [third-party notices](THIRD_PARTY_NOTICES.md) cover bundled libraries, source availability and relinking.

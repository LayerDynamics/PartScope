# PartScope

PartScope opens CAD files and meshes in VS Code. Click a model in Explorer to inspect it alongside your code. The Rust renderer runs locally and can open files offline.

## Inspect an assembly

Open [multi_part_colored_assembly.step](test-corpus/step/multi_part_colored_assembly.step) in VS Code. Click **Tree**, then **Iso** beside a part to see it on its own. Expand **Properties** to check its surface area, volume and center of mass. **Show All** restores the assembly.

To compare two models, click **+ Add** in the assembly panel. Adjust the opacity of one model to see where the parts differ.

PartScope reads STEP, IGES, BREP, STL, 3MF, OBJ, PLY, GLB and glTF. See the [viewer guide](extension/README.md) for controls and settings.

## Build from source

Install Rust and Node.js 22 or later. From the repository root, run

```sh
npm ci --prefix extension
node extension/scripts/package-vsix.mjs
```

The build writes a VSIX for your platform to the repository root. In VS Code, run **Extensions: Install from VSIX…** and select that file.

For development, open the repository in VS Code and press **F5**. This builds the extension and renderer and opens an Extension Development Host.

## Tests

```sh
(cd partscope-core && cargo test --locked --workspace)
npm test --prefix extension
```

The extension tests run the native executable built above. Sample models are in [test-corpus](test-corpus/).

## License

PartScope is licensed under the [MIT License](LICENSE). See [third-party notices](THIRD_PARTY_NOTICES.md) for dependency licenses, the source offer and relinking instructions.

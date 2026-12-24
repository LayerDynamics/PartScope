![PartScope logo](https://raw.githubusercontent.com/LayerDynamics/PartScope/main/extension/icon.png)

# PartScope

Open a CAD file, mesh or point cloud from the VS Code Explorer. PartScope opens a read-only 3D view in the editor and renders local files offline.

## Move around the model

| Action | Mouse or keyboard |
| --- | --- |
| Orbit | Drag with the left mouse button |
| Pan | Hold **Shift** and drag, or drag with the middle or right button |
| Zoom | Scroll |
| Fit the model | **F** |
| Isometric, front, right, top | **1**, **2**, **3**, **4** respectively |

Use **Edges** to trace face boundaries or **X-Ray** to see through a solid. Click **PNG** to save a 1920 × 1080 snapshot.

## Inspect an assembly

Open **Tree** to see the parts. **Iso** beside a part isolates it. **Iso** on the main toolbar changes the camera to an isometric view.

- Click **Hide** to move a part out of the way, or use its slider to make it transparent.
- Expand **Properties** to see approximate surface area. For closed solids, PartScope also estimates volume and center of mass assuming uniform density.
- Click **+ Add** to compare another model in the same scene. Click **×** beside an added file to remove it.
- Click **Show All** to clear isolation, visibility and opacity changes.

## Supported files

| Format | Extensions |
| --- | --- |
| STEP, IGES and BREP | `.step`, `.stp`, `.iges`, `.igs`, `.brep`, `.brp` |
| Meshes and point clouds | `.stl`, `.3mf`, `.obj`, `.ply` |
| glTF | `.glb`, `.gltf` |

Keep external glTF buffers and images in the model folder or a subfolder. To edit a text file such as OBJ, choose **Reopen Editor With… → Text Editor**.

## Settings

Search for `PartScope` in VS Code Settings.

| Setting | When to change it |
| --- | --- |
| `partScope.units` | Display part properties in millimeters (`mm`) or inches (`inch`). |
| `partScope.upAxis` | If a model opens sideways, switch between `y` and `z`. |
| `partScope.tessellation` | Try `draft` to reduce detail on large CAD models. |
| `partScope.interactiveScale` | Lower the resolution while moving the camera if rotation feels slow. |

## Platforms

Use desktop VS Code 1.90 or later on Apple silicon, Linux x64 or ARM64, or Windows x64 or ARM64. Windows ARM64 reads ASCII BREP only. The universal package requires a local `partscope-core` executable configured through `partScope.sidecarPath`.

[Source code](https://github.com/LayerDynamics/PartScope) · [Report an issue](https://github.com/LayerDynamics/PartScope/issues) · [Third-party notices](https://github.com/LayerDynamics/PartScope/blob/main/extension/THIRD_PARTY_NOTICES.md)

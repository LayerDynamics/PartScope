# PartScope

Click a CAD file or mesh in the VS Code Explorer to open a 3D view. PartScope renders local files offline.

## Controls

Press **F** to fit the model in the window. Use **1** for an isometric view, **2** for front, **3** for right and **4** for top.

Use **Edges** to see the outline of each face or **X-Ray** to look inside a solid. Click **PNG** to save the current view.

## Assemblies

Click **Tree** to see the parts in the model. **Hide** removes a part from view. **Iso** shows just that part. Use the slider to adjust opacity.

Expand **Properties** for approximate surface area. For closed solids, PartScope also reports volume and center of mass assuming uniform density.

Click **+ Add** to load another file into the same scene. Click **×** beside an added file to remove it. **Show All** clears visibility and opacity changes.

## File formats

- CAD files include STEP (.step, .stp), IGES (.iges, .igs) and BREP (.brep, .brp).
- Meshes and point clouds include STL, 3MF, OBJ, PLY, GLB and glTF.

For glTF, keep external buffers and images in the model folder or its subfolders. To edit a text file such as OBJ, use **Reopen Editor With… → Text Editor**.

## Settings

Search for `PartScope` in VS Code Settings. Set `partScope.units` to `mm` or `inch` for part properties. If a file opens sideways, change `partScope.upAxis` to `y` or `z`.

For large models, try `draft` under `partScope.tessellation`. Lower `partScope.interactiveScale` to reduce rendering resolution while moving the camera.

## Requirements

Use desktop VS Code on Apple silicon, Linux x64 or ARM64, or Windows x64 or ARM64. Windows ARM64 supports ASCII BREP only. The universal package requires a local executable configured through `partScope.sidecarPath`.

PartScope uses the MIT License. The package includes third-party licenses and relinking instructions in THIRD_PARTY_NOTICES.md.

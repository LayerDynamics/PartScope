# Third-Party IGES Test Corpus Sources

| File | Source | License / Attribution | What it verifies |
|---|---|---|---|
| `curve_geom_plate.igs` | https://raw.githubusercontent.com/tpaviot/pythonocc-demos/master/assets/models/curve_geom_plate.igs | `tpaviot/pythonocc-demos` (LGPL-3.0) | Real-world IGES wireframe curve network |
| `surf114.igs` | https://raw.githubusercontent.com/tpaviot/pythonocc-demos/master/assets/models/surf114.igs | `tpaviot/pythonocc-demos` (LGPL-3.0) | Real-world IGES Type 114 parametric spline surface |
| `assembly_subfigures_408.igs` | Hand-authored IGES 5.3 (this repo) | MIT | Type `308` subfigure definition + two Type `408` instances with Type `124` transforms (independent of `ogeom::io::write_iges`) |
| `trimmed_surface_inch_144.igs` | Hand-authored IGES 5.3 (this repo) | MIT | Type `144` trimmed planar B-spline surface with Global Section Unit Flag `1` (`2HIN`, inches → `50.8×25.4 mm`) |

# FreeCFD Mesher

```
███████╗██████╗ ███████╗███████╗ ██████╗███████╗██████╗ 
██╔════╝██╔══██╗██╔════╝██╔════╝██╔════╝██╔════╝██╔══██╗
█████╗  ██████╔╝█████╗  █████╗  ██║     █████╗  ██║  ██║
██╔══╝  ██╔══██╗██╔══╝  ██╔══╝  ██║     ██╔══╝  ██║  ██║
██║     ██║  ██║███████╗███████╗╚██████╗██║     ██████╔╝
╚═╝     ╚═╝  ╚═╝╚══════╝╚══════╝ ╚═════╝╚═╝     ╚═════╝ 
       Mesher 0.0.1-alpha  ·  for open and curious minds
```

![freecfd-mesh intro](docs/intro.gif)

**2D, shell and volume meshes for CFD, FEM and multiphysics – guided, open and free.**
Part of [FreeCFD](https://freecfd.ai): simple but correct tools for learners, teachers and builders.

> [!WARNING]
> **ALPHA for testers.** FreeCFD Mesher is work in progress. The interface, the project file and the
> defaults can still change, and some modules are not tested yet – see [Test status](#test-status).
> Check every mesh before you rely on it, and please [report what breaks](https://github.com/dzky23/freecfd-mesher/issues).
>
> 🇩🇪 **ALPHA für Tester.** Der FreeCFD Mesher ist in Arbeit. Bedienung, Projektdatei und
> Standardwerte können sich noch ändern, und einige Module sind noch nicht getestet – siehe
> [Test status](#test-status). Prüfe jedes Netz, bevor du dich darauf verlässt, und melde bitte,
> [was nicht funktioniert](https://github.com/dzky23/freecfd-mesher/issues).

> 🇩🇪 Ein geführter Vernetzer für Windows (und Linux): STL/OBJ/PLY/3MF, STEP/IGES oder ein Bild
> öffnen, Bereiche anklicken oder in Worten beschreiben, Fragen beantworten, Netz für OpenFOAM,
> SU2, CalculiX/Abaqus, Nastran, Code_Aster, CGNS, VTK oder Gmsh exportieren. Oberfläche auf
> Deutsch und Englisch.

### Why FreeCFD?

<a href="docs/teaser.md"><img src="docs/teaser/poster.webp" width="560" alt="Why FreeCFD?"></a>

*A tool for open and curious minds. To play. To learn. To engineer.*
[▶ Watch the interactive teaser](https://dzky23.github.io/freecfd-mesher/) (about five minutes, best with sound) or read
[what FreeCFD is for](docs/teaser.md).

![status](https://img.shields.io/badge/status-ALPHA%20for%20testers-orange) ![license](https://img.shields.io/badge/license-GPL--3.0--or--later-blue)

## What it does

| | |
|---|---|
| **Inputs** | Triangle surfaces (STL ASCII/binary, OBJ, PLY, 3MF), CAD (STEP, IGES, BREP via OpenCASCADE), images (PNG, JPG, TIFF, BMP): silhouettes, drawings, colour-coded masks |
| **Check & repair** | open edges, holes, non-manifold edges, flipped normals, degenerate and duplicate triangles; automatic repair with before/after report |
| **Regions & patches** | split at sharp edges, click segments to assign inlet/outlet/wall/symmetry/…, rules by position ("the cap on the left is the inlet"), image regions by threshold or colour, brush and polygon correction |
| **Describe it in words** | rule-based, offline parser (German and English): *"Pipe, inlet left, outlet right, water at 1 m/s, y+ 5, export OpenFOAM"* → suggestions you confirm |
| **Physics** | CFD external (virtual wind tunnel) or internal, FEM solids, multiphysics with conformal fluid–solid interfaces (CHT/FSI) |
| **Meshes** | tri/quad (2D, shells), tetrahedra, all-hex by subdivision, hex-dominant (experimental), prism boundary layers from y+, second-order elements, local refinement (box, sphere, near a patch, wake box) |
| **Exports** | OpenFOAM polyMesh (own writer, multi-region with `mappedWall`), SU2, CGNS, Gmsh `.msh` 2.2/4.1, VTU (own writer) and legacy VTK, Abaqus/CalculiX `.inp`, Nastran `.bdf`, MED, UNV, STL |
| **Quality** | scaled-Jacobian/SICN histogram, checkMesh-style figures (non-orthogonality, closed cells, volumes), cut view through the cells |

Meshing runs on the CPU with [Gmsh](https://gmsh.info) (parallel HXT Delaunay, Netgen's frontal
algorithm, boundary layers). The GPU (AMD, Nvidia or Intel through wgpu: DirectX 12/Vulkan) draws
the 3D view; without a GPU a software renderer can take over (WARP on Windows, lavapipe on Linux).

Every case is a small TOML **project file**, so a mesh made in the GUI can be reproduced or
batch-run from the command line.

## Install (Windows)

> **No release is published yet.** Until the first alpha release, the Windows build of every commit
> is attached to its run under [**Actions → build**](https://github.com/dzky23/freecfd-mesher/actions/workflows/build.yml)
> as the artifact `FreeCFD-Mesher-windows` (download needs a GitHub login). It contains the same
> installer and zip, with the version in the file names.

1. Open the latest release: **[github.com/dzky23/freecfd-mesher/releases/latest](https://github.com/dzky23/freecfd-mesher/releases/latest)**
2. Under **Assets**, download **`FreeCFD-Mesher-Setup.exe`**.
3. Run it. The installer is not code-signed yet, so Windows may show *"Windows protected your PC"*:
   click **More info → Run anyway**.
4. Start **FreeCFD Mesher** from the Start menu and drop an STL, STEP or image into the window.

No installation wanted? Download **`FreeCFD-Mesher-windows-x64.zip`** from the same page,
unzip it anywhere and double-click `freecfd-mesher.exe` (keep all files of the folder together).
Everything needed, including `gmsh-4.15.dll`, is inside.

## Command line

```text
freecfd-mesh intro                                   # the intro
freecfd-mesh probe                                   # is Gmsh found?
freecfd-mesh check part.stl --repair                 # report, write part_repaired.stl
freecfd-mesh mesh car.stl --layers 8 -f openfoam     # one-shot: wind tunnel + prism layers
freecfd-mesh mesh pipe.stl --domain internal \
    --describe "inlet left, outlet right, water 1 m/s, y+ 5" -f openfoam -f su2
freecfd-mesh mesh bracket.step --app fem --order 2 -f inp
freecfd-mesh mesh airfoil.png --layers 10 -f su2      # 2D from an image
freecfd-mesh init car.stl -o car.fcm.toml            # write a project file ...
freecfd-mesh run car.fcm.toml                        # ... and run it
freecfd-mesh suggest "Umströmung mit 30 m/s, Nachlauf verfeinern" --apply car.fcm.toml
```

See [`examples/`](examples) for ready-to-run cases.

## Project file

```toml
name = "pipe"
[input]
kind = "surface"
path = "pipe.stl"
scale = 1.0               # 0.001 for a model drawn in mm

[[patches.rules]]
name = "inlet"
kind = "inlet"
[patches.rules.select]
by = "side"               # or "seeds" (clicked points), "group" (STL solid / OBJ group)
side = "x_min"

[physics]
application = "cfd"       # cfd | fem | multiphysics
domain = "internal"       # external = virtual wind tunnel
[physics.flow]
velocity = 1.0
nu = 1.0e-6
yplus = 5.0

[mesh]
dimension = "volume"      # volume | surface | planar
element_3d = "tetra"      # tetra | hex_subdivision | hex_dominant
order = 1
[mesh.boundary_layer]
enabled = true
layers = 10
growth = 1.2              # first height from y+ unless first_height > 0

[export]
formats = ["open_foam", "su2", "msh"]
```

## Build from source

```text
# Rust 1.95+; Gmsh 4.15 shared library, e.g. from `pip install gmsh`
cargo build --release
FCM_GMSH_LIB=/path/to/libgmsh.so.4.15 ./target/release/freecfd-mesher
cargo test --release -p fcm-core -p fcm-engine   # engine tests are skipped without Gmsh
```

The Gmsh library is loaded at runtime (next to the executable, `FCM_GMSH_LIB`, or the system paths),
so building needs no Gmsh SDK.

## Architecture

| Crate | Role |
|---|---|
| `fcm-core` | pure Rust: surface IO, checks/repair, feature-angle segmentation, patches, image → planar geometry with conformal regions, text parser, project format, OpenFOAM and VTU writers, preview format |
| `gmsh-sys` | runtime-loaded bindings to the Gmsh C API (generated with bindgen) |
| `fcm-engine` | meshing pipelines (surface, CAD, image) behind a `MeshBackend` trait; TetGen and Netgen plug in here |
| `fcm-cli` | `freecfd-mesh` command line; also the GUI's worker process |
| `fcm-app` | `freecfd-mesher` desktop app: egui + wgpu, wizard and expert mode, German/English |

The GUI never links Gmsh: it runs `freecfd-mesh run <project> --json` in a child process, so a
crash in a meshing kernel cannot take the application down.

## Test status

FreeCFD Mesher is an alpha. This is what the automated tests cover on every push (GitHub Actions,
Linux and Windows, Gmsh 4.15.2) – and what they do not cover yet.

| Area | Covered by automated tests | Not tested yet |
|---|---|---|
| Surface input | STL (ASCII, binary), OBJ, PLY (ASCII, binary) | 3MF |
| CAD input | STEP (FEM case, second order) | IGES, BREP |
| Image input | PNG silhouette (airfoil), colour regions with a shared interface, threshold detection | JPG, TIFF and BMP files |
| Check & repair | watertightness, orientation, hole filling, feature-angle split, vertex welding | real scanned or broken CAD-export surfaces |
| Regions & patches | rules by side, first layer height from y+ | clicked seeds, brush and polygon correction |
| Text parser | German and English example cases, numbers, applying suggestions to a project | free wording beyond the examples |
| Meshing | tetrahedra with prism layers (external sphere, internal pipe), planar 2D with layers | all-hex by subdivision, hex-dominant (experimental), local refinement, 3D multi-region (CHT/FSI) |
| Export | OpenFOAM (single and multi-region), SU2, Abaqus/CalculiX `.inp`, Gmsh `.msh`, VTU | CGNS, legacy VTK, Nastran `.bdf`, MED, UNV, STL |
| Desktop app | builds on Linux and Windows | no automated tests: wizard, 3D view, image editor |
| 3D view | – | drawing on AMD, Nvidia and Intel GPUs and the software fallback |
| Windows package | portable folder: `probe` and a sphere mesh run from it | installing and uninstalling; the installer is not code-signed |

Meshes in the tests are checked with the built-in checkMesh-style figures (closed cells, invalid
cells, patch names, element types), not yet with OpenFOAM's own `checkMesh` or a solver run.

## Roadmap

**Next (0.0.x):** a simpler interface in three steps (geometry, settings, mesh) that starts from a
template – external flow, internal flow, strength (FEM), 2D from an image – with *New*, undo and a
history of every mesh · external-flow templates for vehicles (ground), aircraft and drones (large
far field, half model with a symmetry plane), buildings and 2D airfoils, with a wake box and a
blockage check · automatic shrink-wrap for broken geometry (CGAL alpha wrapping) with a
before/after preview.

**Phase 2:** TetGen and Netgen backends · polyhedral cells for OpenFOAM · Fluent and Elmer writers ·
boundary layers on CAD geometry and on selected patches only · CT/µCT image stacks (DICOM/TIFF) → 3D ·
AI segmentation (Segment Anything via ONNX/DirectML) · technical drawings · DXF/SVG input ·
shells with thickness · structured hex sweeps · multi-region from several STL files · optional LLM
backend for the text box (local or cloud).

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). FreeCFD Mesher uses Gmsh (GPL-2.0-or-later) by
C. Geuzaine and J.-F. Remacle; Gmsh bundles OpenCASCADE, Netgen's optimiser and HXT.
Contributions are welcome.

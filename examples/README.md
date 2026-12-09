# Examples

| File | What to try |
|---|---|
| `sphere.stl` | External flow: `freecfd-mesh mesh sphere.stl --layers 5 -f openfoam` |
| `pipe.stl` | Internal flow: `freecfd-mesh mesh pipe.stl --domain internal --describe "inlet left, outlet right, water 1 m/s, y+ 5" -f openfoam` |
| `bracket.step` | FEM, second order: `freecfd-mesh mesh bracket.step --app fem --order 2 -f inp` (STEP in mm, converted to m) |
| `airfoil.png` | 2D flow around an airfoil silhouette: `freecfd-mesh mesh airfoil.png --layers 8 -f su2 -f openfoam` |
| `regions.png` | Colour-coded regions, conformal interfaces: `freecfd-mesh mesh regions.png --app multiphysics -f msh` |

All of them also open in the desktop app (drag the file into the window).

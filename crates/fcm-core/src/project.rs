//! Project files: every wizard step stored as TOML so a mesh can be
//! reproduced exactly, from the GUI or the command line.

use crate::trimesh::RepairOptions;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const PROJECT_FORMAT_VERSION: u32 = 1;
pub const PROJECT_EXTENSION: &str = "fcm.toml";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Project {
    pub format_version: u32,
    pub name: String,
    pub input: Input,
    pub repair: RepairOptions,
    pub repair_enabled: bool,
    pub patches: PatchSettings,
    pub image: ImageSettings,
    pub physics: Physics,
    pub mesh: MeshSettings,
    pub export: ExportSettings,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            format_version: PROJECT_FORMAT_VERSION,
            name: "case".into(),
            input: Input::default(),
            repair: RepairOptions::default(),
            repair_enabled: true,
            patches: PatchSettings::default(),
            image: ImageSettings::default(),
            physics: Physics::default(),
            mesh: MeshSettings::default(),
            export: ExportSettings::default(),
        }
    }
}

impl Project {
    pub fn load(path: &Path) -> Result<Self> {
        let s = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let p: Project = toml::from_str(&s).with_context(|| format!("parsing {}", path.display()))?;
        Ok(p)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let s = toml::to_string_pretty(self)?;
        let header = "# FreeCFD Mesher project file. Run with: freecfd-mesh run <this file>\n";
        std::fs::write(path, format!("{header}{s}")).with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    }

    /// Resolve a path stored in the project relative to the project file.
    pub fn resolve(&self, project_file: Option<&Path>, p: &str) -> PathBuf {
        let pb = PathBuf::from(p);
        if pb.is_absolute() {
            return pb;
        }
        match project_file.and_then(|f| f.parent()) {
            Some(dir) if !dir.as_os_str().is_empty() => dir.join(pb),
            _ => pb,
        }
    }

    /// Guess the input kind from the file extension.
    pub fn with_input(mut self, path: &str) -> Self {
        let ext = crate::io::extension(Path::new(path));
        self.input.path = path.into();
        self.input.kind = if crate::io::CAD_EXTENSIONS.contains(&ext.as_str()) {
            InputKind::Cad
        } else if crate::io::IMAGE_EXTENSIONS.contains(&ext.as_str()) {
            InputKind::Image
        } else {
            InputKind::Surface
        };
        if self.input.kind == InputKind::Image {
            self.mesh.dimension = MeshDimension::Planar;
            if let Ok(img) = crate::image2d::load_rgb(Path::new(path)) {
                self.image.mode = crate::image2d::suggest_mode(&img);
                // a sensible physical size: 1 m wide unless told otherwise
                self.image.width = 1.0;
            }
        }
        self.name = Path::new(path).file_stem().and_then(|s| s.to_str()).unwrap_or("case").to_string();
        self
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum InputKind {
    /// Triangle surface: STL, OBJ, PLY, 3MF
    #[default]
    Surface,
    /// CAD via OpenCASCADE: STEP, IGES, BREP
    Cad,
    /// Raster image for planar meshes
    Image,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Input {
    pub kind: InputKind,
    pub path: String,
    /// Factor applied to coordinates, e.g. 0.001 for a model drawn in mm.
    pub scale: f64,
}

impl Default for Input {
    fn default() -> Self {
        Self { kind: InputKind::Surface, path: String::new(), scale: 1.0 }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PatchKind {
    #[default]
    Wall,
    Inlet,
    Outlet,
    Symmetry,
    Farfield,
    /// generic patch without special meaning
    Patch,
    /// boundary between two regions (multiphysics)
    Interface,
    /// front/back of a 2D case in OpenFOAM
    Empty,
}

impl PatchKind {
    pub const ALL: [PatchKind; 8] = [
        PatchKind::Wall,
        PatchKind::Inlet,
        PatchKind::Outlet,
        PatchKind::Symmetry,
        PatchKind::Farfield,
        PatchKind::Patch,
        PatchKind::Interface,
        PatchKind::Empty,
    ];
    pub fn as_str(&self) -> &'static str {
        match self {
            PatchKind::Wall => "wall",
            PatchKind::Inlet => "inlet",
            PatchKind::Outlet => "outlet",
            PatchKind::Symmetry => "symmetry",
            PatchKind::Farfield => "farfield",
            PatchKind::Patch => "patch",
            PatchKind::Interface => "interface",
            PatchKind::Empty => "empty",
        }
    }
    /// OpenFOAM boundary type for this kind.
    pub fn openfoam_type(&self) -> &'static str {
        match self {
            PatchKind::Wall => "wall",
            PatchKind::Symmetry => "symmetryPlane",
            PatchKind::Empty => "empty",
            PatchKind::Interface => "wall",
            _ => "patch",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    XMin,
    XMax,
    YMin,
    YMax,
    ZMin,
    ZMax,
}

impl Side {
    pub const ALL: [Side; 6] = [Side::XMin, Side::XMax, Side::YMin, Side::YMax, Side::ZMin, Side::ZMax];
    pub fn axis(&self) -> usize {
        match self {
            Side::XMin | Side::XMax => 0,
            Side::YMin | Side::YMax => 1,
            Side::ZMin | Side::ZMax => 2,
        }
    }
    pub fn sign(&self) -> f64 {
        match self {
            Side::XMin | Side::YMin | Side::ZMin => -1.0,
            _ => 1.0,
        }
    }
    pub fn as_str(&self) -> &'static str {
        match self {
            Side::XMin => "xmin",
            Side::XMax => "xmax",
            Side::YMin => "ymin",
            Side::YMax => "ymax",
            Side::ZMin => "zmin",
            Side::ZMax => "zmax",
        }
    }
    pub fn opposite(&self) -> Side {
        match self {
            Side::XMin => Side::XMax,
            Side::XMax => Side::XMin,
            Side::YMin => Side::YMax,
            Side::YMax => Side::YMin,
            Side::ZMin => Side::ZMax,
            Side::ZMax => Side::ZMin,
        }
    }
}

/// How a patch rule finds its part of the surface.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case", tag = "by")]
pub enum Selector {
    /// Segments containing the triangles closest to these points (clicks).
    Seeds { points: Vec<[f64; 3]> },
    /// The segment that lies furthest towards a bounding-box side and faces it.
    Side { side: Side },
    /// Every segment that came from this file group (STL solid, OBJ group).
    Group { name: String },
    /// Segments by id from feature-angle segmentation (fragile; prefer seeds).
    Segments { ids: Vec<u32> },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct PatchRule {
    pub name: String,
    pub kind: PatchKind,
    pub select: Selector,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct PatchSettings {
    /// Feature angle for splitting the surface into selectable segments.
    pub feature_angle_deg: f64,
    /// Keep file groups (STL solids, OBJ groups) as separate segments.
    pub respect_file_groups: bool,
    /// Name and kind for every segment no rule claims.
    pub default_name: String,
    pub default_kind: PatchKind,
    pub rules: Vec<PatchRule>,
}

impl Default for PatchSettings {
    fn default() -> Self {
        Self {
            feature_angle_deg: 40.0,
            respect_file_groups: true,
            default_name: "walls".into(),
            default_kind: PatchKind::Wall,
            rules: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Application {
    #[default]
    Cfd,
    Fem,
    Multiphysics,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum FlowDomain {
    /// Virtual wind tunnel around the body; the body becomes a hole.
    #[default]
    External,
    /// The surface encloses the domain (fluid inside a pipe, or a solid part).
    Internal,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    #[default]
    PlusX,
    MinusX,
    PlusY,
    MinusY,
    PlusZ,
    MinusZ,
}

impl Axis {
    /// The tunnel side where the flow enters.
    pub fn inlet_side(&self) -> Side {
        match self {
            Axis::PlusX => Side::XMin,
            Axis::MinusX => Side::XMax,
            Axis::PlusY => Side::YMin,
            Axis::MinusY => Side::YMax,
            Axis::PlusZ => Side::ZMin,
            Axis::MinusZ => Side::ZMax,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tunnel {
    /// Distances from the body in multiples of the body length.
    pub upstream: f64,
    pub downstream: f64,
    pub lateral: f64,
    /// Put the tunnel floor at the body's lowest point (vehicles, buildings).
    pub ground: bool,
}

impl Default for Tunnel {
    fn default() -> Self {
        Self { upstream: 3.0, downstream: 8.0, lateral: 3.0, ground: false }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FlowConditions {
    /// Free-stream velocity in m/s.
    pub velocity: f64,
    /// Reference length in m (0 = largest body extent).
    pub length: f64,
    /// Kinematic viscosity in m^2/s.
    pub nu: f64,
    /// Target y+ for the first cell.
    pub yplus: f64,
}

impl Default for FlowConditions {
    fn default() -> Self {
        Self { velocity: 10.0, length: 0.0, nu: 1.5e-5, yplus: 30.0 }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Physics {
    pub application: Application,
    pub domain: FlowDomain,
    pub flow_direction: Axis,
    pub tunnel: Tunnel,
    pub flow: FlowConditions,
    /// Also mesh the inside of the body as a solid region with a conformal
    /// interface to the fluid (conjugate heat transfer, FSI).
    pub solid_region: bool,
    pub fluid_name: String,
    pub solid_name: String,
}

impl Default for Physics {
    fn default() -> Self {
        Self {
            application: Application::Cfd,
            domain: FlowDomain::External,
            flow_direction: Axis::PlusX,
            tunnel: Tunnel::default(),
            flow: FlowConditions::default(),
            solid_region: false,
            fluid_name: "fluid".into(),
            solid_name: "solid".into(),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MeshDimension {
    /// Shell mesh of the surface only
    Surface,
    /// Volume mesh
    #[default]
    Volume,
    /// Planar 2D mesh (from images)
    Planar,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SurfaceMode {
    /// Use the input triangles as they are (exact, fast).
    KeepInput,
    /// Remesh the surface with the target size (better quality).
    #[default]
    Remesh,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Element2D {
    #[default]
    Triangle,
    /// quad-dominant by recombination
    Quad,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Element3D {
    #[default]
    Tetra,
    /// all-hex by splitting every tetrahedron (robust, lower quality)
    HexSubdivision,
    /// hex-dominant by 3D recombination (experimental in Gmsh)
    HexDominant,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Algorithm3D {
    /// parallel Delaunay (fast, default)
    #[default]
    Hxt,
    Delaunay,
    /// Netgen's frontal algorithm inside Gmsh (often higher quality)
    Frontal,
}

impl Algorithm3D {
    pub fn gmsh_id(&self) -> f64 {
        match self {
            Algorithm3D::Delaunay => 1.0,
            Algorithm3D::Frontal => 4.0,
            Algorithm3D::Hxt => 10.0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BoundaryLayer {
    pub enabled: bool,
    /// First cell height in m. 0 = compute from y+ and flow conditions.
    pub first_height: f64,
    pub layers: u32,
    pub growth: f64,
    /// Patches that get layers. Empty = every wall patch.
    pub patches: Vec<String>,
}

impl Default for BoundaryLayer {
    fn default() -> Self {
        Self { enabled: false, first_height: 0.0, layers: 5, growth: 1.2, patches: Vec::new() }
    }
}

impl BoundaryLayer {
    /// Cumulative heights of the layer tops.
    pub fn heights(&self, first: f64) -> Vec<f64> {
        let mut h = Vec::with_capacity(self.layers as usize);
        let mut t = 0.0;
        let mut d = first;
        for _ in 0..self.layers.max(1) {
            t += d;
            h.push(t);
            d *= self.growth;
        }
        h
    }
    pub fn total(&self, first: f64) -> f64 {
        self.heights(first).last().copied().unwrap_or(0.0)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case", tag = "shape")]
pub enum Refinement {
    Box { min: [f64; 3], max: [f64; 3], size: f64 },
    Sphere { center: [f64; 3], radius: f64, size: f64 },
    /// Finer elements on and near a patch.
    Patch { name: String, size: f64, distance: f64 },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct MeshSettings {
    pub dimension: MeshDimension,
    pub surface_mode: SurfaceMode,
    /// Target element size on the body surface in m (0 = automatic).
    pub size_surface: f64,
    /// Largest element size in the far field in m (0 = automatic).
    pub size_max: f64,
    /// Elements per 2*pi of curvature (0 = off).
    pub curvature_elements: u32,
    pub element_2d: Element2D,
    pub element_3d: Element3D,
    pub algorithm_3d: Algorithm3D,
    /// 1 = linear, 2 = quadratic (FEM)
    pub order: u32,
    pub optimize: bool,
    pub boundary_layer: BoundaryLayer,
    pub refinements: Vec<Refinement>,
    /// 0 = all cores
    pub threads: u32,
}

impl Default for MeshSettings {
    fn default() -> Self {
        Self {
            dimension: MeshDimension::Volume,
            surface_mode: SurfaceMode::Remesh,
            size_surface: 0.0,
            size_max: 0.0,
            curvature_elements: 12,
            element_2d: Element2D::Triangle,
            element_3d: Element3D::Tetra,
            algorithm_3d: Algorithm3D::Hxt,
            order: 1,
            optimize: true,
            boundary_layer: BoundaryLayer::default(),
            refinements: Vec::new(),
            threads: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImageMode {
    /// Dark object on light background (or inverted), Otsu threshold by default.
    #[default]
    Threshold,
    /// Every distinct color is a region (color-coded masks).
    ColorRegions,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RegionRole {
    #[default]
    Fluid,
    Solid,
    /// not meshed (e.g. the body in a flow around it)
    Ignore,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct ColorRole {
    pub color: [u8; 3],
    pub name: String,
    pub role: RegionRole,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ImageSettings {
    pub mode: ImageMode,
    /// Luminance threshold 0..1, None = automatic (Otsu).
    pub threshold: Option<f64>,
    /// Role of the dark part (object) and the light part (background).
    pub object_role: RegionRole,
    pub background_role: RegionRole,
    /// Physical width of the whole image in m.
    pub width: f64,
    /// Contour simplification tolerance in pixels.
    pub simplify_px: f64,
    /// Regions smaller than this many pixels are merged into their surroundings.
    pub min_region_px: usize,
    /// Color tolerance (0..255) when grouping colors into regions.
    pub color_tolerance: u8,
    pub colors: Vec<ColorRole>,
    /// Optional label image (PNG) with manual edits from the GUI. Overrides
    /// threshold/colors when set.
    pub labels_path: Option<String>,
    /// Extrusion thickness for exporting planar meshes to 3D solvers
    /// (OpenFOAM needs one cell in the third direction). 0 = automatic.
    pub extrude_thickness: f64,
}

impl Default for ImageSettings {
    fn default() -> Self {
        Self {
            mode: ImageMode::Threshold,
            threshold: None,
            object_role: RegionRole::Ignore,
            background_role: RegionRole::Fluid,
            width: 1.0,
            simplify_px: 0.75,
            min_region_px: 30,
            color_tolerance: 24,
            colors: Vec::new(),
            labels_path: None,
            extrude_thickness: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum ExportFormat {
    /// Gmsh .msh
    Msh,
    /// legacy VTK (Gmsh writer)
    Vtk,
    /// VTK XML unstructured grid with region/patch ids (own writer)
    Vtu,
    Su2,
    Cgns,
    /// Abaqus / CalculiX .inp
    Inp,
    /// Nastran .bdf
    Bdf,
    /// Code_Aster / Salome MED
    Med,
    /// I-DEAS universal
    Unv,
    /// OpenFOAM polyMesh folder (own writer)
    OpenFoam,
    /// surface triangles as STL
    Stl,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 11] = [
        ExportFormat::Msh,
        ExportFormat::OpenFoam,
        ExportFormat::Su2,
        ExportFormat::Cgns,
        ExportFormat::Vtu,
        ExportFormat::Vtk,
        ExportFormat::Inp,
        ExportFormat::Bdf,
        ExportFormat::Med,
        ExportFormat::Unv,
        ExportFormat::Stl,
    ];
    pub fn extension(&self) -> &'static str {
        match self {
            ExportFormat::Msh => "msh",
            ExportFormat::Vtk => "vtk",
            ExportFormat::Vtu => "vtu",
            ExportFormat::Su2 => "su2",
            ExportFormat::Cgns => "cgns",
            ExportFormat::Inp => "inp",
            ExportFormat::Bdf => "bdf",
            ExportFormat::Med => "med",
            ExportFormat::Unv => "unv",
            ExportFormat::OpenFoam => "openfoam",
            ExportFormat::Stl => "stl",
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            ExportFormat::Msh => "Gmsh (.msh)",
            ExportFormat::Vtk => "VTK legacy (.vtk)",
            ExportFormat::Vtu => "VTK XML (.vtu) + boundary",
            ExportFormat::Su2 => "SU2 (.su2)",
            ExportFormat::Cgns => "CGNS (.cgns)",
            ExportFormat::Inp => "Abaqus / CalculiX (.inp)",
            ExportFormat::Bdf => "Nastran (.bdf)",
            ExportFormat::Med => "Code_Aster / Salome (.med)",
            ExportFormat::Unv => "I-DEAS universal (.unv)",
            ExportFormat::OpenFoam => "OpenFOAM polyMesh",
            ExportFormat::Stl => "STL surface (.stl)",
        }
    }
    /// Formats written by Gmsh itself (the rest by our own writers).
    pub fn written_by_gmsh(&self) -> bool {
        !matches!(self, ExportFormat::OpenFoam | ExportFormat::Vtu)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ExportSettings {
    /// Output folder, relative to the project file.
    pub output_dir: String,
    /// File name stem (empty = project name).
    pub basename: String,
    pub formats: Vec<ExportFormat>,
    /// 4.1 or 2.2
    pub msh_version: f64,
    /// Write ASCII where the format offers a choice.
    pub ascii: bool,
}

impl Default for ExportSettings {
    fn default() -> Self {
        Self {
            output_dir: "mesh".into(),
            basename: String::new(),
            formats: vec![ExportFormat::Msh, ExportFormat::Vtu],
            msh_version: 4.1,
            ascii: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_toml() {
        let mut p = Project::default().with_input("wing.stl");
        p.patches.rules.push(PatchRule {
            name: "inlet".into(),
            kind: PatchKind::Inlet,
            select: Selector::Side { side: Side::XMin },
        });
        p.patches.rules.push(PatchRule {
            name: "flap".into(),
            kind: PatchKind::Wall,
            select: Selector::Seeds { points: vec![[0.1, 0.2, 0.3]] },
        });
        p.mesh.refinements.push(Refinement::Sphere { center: [0.0; 3], radius: 1.0, size: 0.01 });
        p.export.formats.push(ExportFormat::OpenFoam);
        let s = toml::to_string_pretty(&p).unwrap();
        let q: Project = toml::from_str(&s).unwrap();
        assert_eq!(p, q);
        // partial files fill in defaults
        let r: Project = toml::from_str("name = \"x\"\n[input]\npath = \"a.stl\"\n").unwrap();
        assert_eq!(r.mesh, MeshSettings::default());
    }

    #[test]
    fn boundary_layer_heights() {
        let bl = BoundaryLayer { enabled: true, first_height: 0.0, layers: 3, growth: 2.0, patches: vec![] };
        assert_eq!(bl.heights(1.0), vec![1.0, 3.0, 7.0]);
    }
}

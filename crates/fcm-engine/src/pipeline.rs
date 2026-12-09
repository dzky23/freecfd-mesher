//! Meshing pipelines: triangle surfaces, CAD and images, from a project.

use crate::gmsh::{DimTag, Gmsh};
use anyhow::{anyhow, bail, Context, Result};
use fcm_core::image2d::{self, PlanarGeometry};
use fcm_core::openfoam::{write_openfoam, FoamReport};
use fcm_core::patches::{assign_patches, first_cell_height, side_segments, Patch, PatchedSurface};
use fcm_core::project::*;
use fcm_core::trimesh::{segment_infos, SegmentInfo, TriMesh};
use fcm_core::volmesh::{CellType, MeshStats, Preview, PreviewMeta, VolumeMesh};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Progress and log events, sent while a job runs.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Stage { name: String, fraction: f32 },
    Log { message: String },
    Warning { message: String },
}

pub type Reporter<'a> = &'a (dyn Fn(Event) + Sync);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct JobResult {
    pub stats: MeshStats,
    pub exports: Vec<String>,
    pub openfoam: Vec<FoamReport>,
    pub warnings: Vec<String>,
    pub preview: Option<String>,
    pub seconds: f64,
    pub surface: Option<fcm_core::trimesh::SurfaceReport>,
}

/// Backend interface: Gmsh now; TetGen and Netgen plug in here in phase 2.
pub trait MeshBackend: Sync {
    fn name(&self) -> &'static str;
    /// Path or version of the backend library, or why it is unavailable.
    fn probe(&self) -> std::result::Result<String, String>;
    fn run(&self, project: &Project, project_file: Option<&Path>, report: Reporter) -> Result<JobResult>;
}

pub struct GmshBackend;

impl MeshBackend for GmshBackend {
    fn name(&self) -> &'static str {
        "gmsh"
    }
    fn probe(&self) -> std::result::Result<String, String> {
        crate::gmsh::with_gmsh(|g| Ok(format!("Gmsh {} ({})", g.version(), g.path.display()))).map_err(|e| e.to_string())
    }
    fn run(&self, project: &Project, project_file: Option<&Path>, report: Reporter) -> Result<JobResult> {
        run_project(project, project_file, report)
    }
}

pub fn backends() -> Vec<Box<dyn MeshBackend>> {
    vec![Box::new(GmshBackend)]
}

struct Ctx<'a> {
    p: &'a Project,
    report: Reporter<'a>,
    warnings: Vec<String>,
}

impl<'a> Ctx<'a> {
    fn stage(&self, name: &str, f: f32) {
        (self.report)(Event::Stage { name: name.into(), fraction: f });
    }
    fn log(&self, m: impl Into<String>) {
        (self.report)(Event::Log { message: m.into() });
    }
    fn warn(&mut self, m: impl Into<String>) {
        let m = m.into();
        (self.report)(Event::Warning { message: m.clone() });
        self.warnings.push(m);
    }
    fn flush_gmsh(&self, g: &Gmsh) {
        for l in g.logger_take() {
            if l.starts_with("Warning") || l.starts_with("Error") {
                self.log(l);
            }
        }
    }
}

/// Run a whole project: load input, mesh, export, write a preview.
pub fn run_project(p: &Project, project_file: Option<&Path>, report: Reporter) -> Result<JobResult> {
    let t0 = std::time::Instant::now();
    let input = p.resolve(project_file, &p.input.path);
    if p.input.path.is_empty() {
        bail!("no input file set");
    }
    if !input.exists() {
        bail!("input file not found: {}", input.display());
    }
    let out_dir = p.resolve(project_file, &p.export.output_dir);
    std::fs::create_dir_all(&out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let base = if p.export.basename.is_empty() { p.name.clone() } else { p.export.basename.clone() };
    let mut cx = Ctx { p, report, warnings: Vec::new() };

    let mut surface_report = None;
    let mesh = crate::gmsh::with_gmsh(|g| {
        apply_common_options(g, p)?;
        let m = match p.input.kind {
            InputKind::Surface => {
                cx.stage("load", 0.02);
                let mut tm = fcm_core::io::read_surface(&input)?;
                tm.scale(p.input.scale);
                if p.repair_enabled {
                    cx.stage("repair", 0.05);
                    let log = tm.repair(&p.repair);
                    if log.changed() {
                        cx.log(format!("repair: {log:?}"));
                    }
                }
                let rep = tm.check();
                if !rep.watertight() && p.mesh.dimension == MeshDimension::Volume {
                    cx.warn(format!(
                        "surface is not closed ({} open edges, {} non-manifold); volume meshing may fail",
                        rep.boundary_edges, rep.nonmanifold_edges
                    ));
                }
                surface_report = Some(rep);
                cx.stage("patches", 0.08);
                let ps = assign_patches(&tm, &p.patches);
                for (i, h) in ps.rule_hits.iter().enumerate() {
                    if *h == 0 {
                        let r = &p.patches.rules[i];
                        cx.warn(format!("patch rule '{}' matched nothing", r.name));
                    }
                }
                surface_job(g, &mut cx, &tm, &ps)?
            }
            InputKind::Cad => cad_job(g, &mut cx, &input)?,
            InputKind::Image => image_job(g, &mut cx, &input, project_file)?,
        };
        cx.flush_gmsh(g);
        // gmsh-native exports while the model is alive
        cx.stage("export", 0.9);
        let mut exports = Vec::new();
        set_export_options(g, p)?;
        for f in &p.export.formats {
            if !f.written_by_gmsh() {
                continue;
            }
            let path = out_dir.join(format!("{base}.{}", f.extension()));
            match g.write(&path) {
                Ok(()) => exports.push(path.display().to_string()),
                Err(e) => cx.warn(format!("{} export failed: {e}", f.label())),
            }
        }
        Ok((m, exports))
    })?;
    let (mesh, mut exports) = mesh;

    let mut foam = Vec::new();
    for f in &p.export.formats {
        match f {
            ExportFormat::Vtu => {
                let path = out_dir.join(format!("{base}.vtu"));
                for w in mesh.write_vtu(&path)? {
                    exports.push(w.display().to_string());
                }
            }
            ExportFormat::OpenFoam => {
                let case = out_dir.join(format!("{base}_openfoam"));
                let m3;
                let target = if mesh.dim == 2 && p.mesh.dimension == MeshDimension::Planar {
                    let t = if p.image.extrude_thickness > 0.0 { p.image.extrude_thickness } else { p.image.width / 100.0 };
                    m3 = mesh.extrude_planar(t);
                    &m3
                } else if mesh.dim == 2 {
                    cx.warn("OpenFOAM needs a volume mesh; skipped for this surface mesh");
                    continue;
                } else {
                    &mesh
                };
                if target.is_high_order() {
                    cx.warn("OpenFOAM uses linear cells; second-order nodes are dropped in the OpenFOAM export");
                }
                match write_openfoam(target, &case) {
                    Ok(reps) => {
                        for r in &reps {
                            if r.default_faces > 0 {
                                cx.warn(format!("OpenFOAM: {} boundary faces had no patch and went to defaultFaces", r.default_faces));
                            }
                            if r.negative_volumes > 0 {
                                cx.warn(format!("OpenFOAM: {} cells with non-positive volume", r.negative_volumes));
                            }
                        }
                        foam = reps;
                        exports.push(case.display().to_string());
                    }
                    Err(e) => cx.warn(format!("OpenFOAM export failed: {e}")),
                }
            }
            _ => {}
        }
    }

    let stats = mesh.stats();
    if stats.invalid_cells > 0 {
        cx.warn(format!("{} cells have non-positive quality (inverted)", stats.invalid_cells));
    }
    let preview_path = out_dir.join(format!("{base}.fcmview"));
    let meta = PreviewMeta {
        stats: stats.clone(),
        patches: mesh.patches.clone(),
        regions: mesh.regions.clone(),
        exports: exports.clone(),
        warnings: cx.warnings.clone(),
        cells_included: false,
    };
    Preview::from_mesh(&mesh, meta, 4_000_000).write(&preview_path)?;
    cx.stage("done", 1.0);
    Ok(JobResult {
        stats,
        exports,
        openfoam: foam,
        warnings: cx.warnings,
        preview: Some(preview_path.display().to_string()),
        seconds: t0.elapsed().as_secs_f64(),
        surface: surface_report,
    })
}

fn apply_common_options(g: &Gmsh, p: &Project) -> Result<()> {
    g.reset(&p.name)?;
    let threads = if p.mesh.threads == 0 {
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64
    } else {
        p.mesh.threads as f64
    };
    g.set_number("General.NumThreads", threads)?;
    g.set_number("Mesh.MaxNumThreads1D", threads)?;
    g.set_number("Mesh.MaxNumThreads2D", threads)?;
    g.set_number("Mesh.MaxNumThreads3D", threads)?;
    g.set_number("General.Verbosity", 3.0)?;
    for (k, v) in [
        ("Mesh.MeshSizeExtendFromBoundary", 0.0),
        ("Mesh.MeshSizeFromPoints", 0.0),
        ("Mesh.MeshSizeFromCurvature", 0.0),
        ("Mesh.RecombineAll", 0.0),
        ("Mesh.SubdivisionAlgorithm", 0.0),
        ("Mesh.Recombine3DAll", 0.0),
        ("Mesh.ElementOrder", 1.0),
        ("Mesh.SecondOrderLinear", 0.0),
        ("Mesh.Optimize", 1.0),
        ("Mesh.OptimizeNetgen", 0.0),
        ("Mesh.Algorithm", 6.0),
        ("Geometry.Tolerance", 1e-10),
        ("Mesh.SaveAll", 0.0),
    ] {
        g.set_number(k, v)?;
    }
    g.set_string("Geometry.OCCTargetUnit", "M").ok();
    Ok(())
}

fn set_export_options(g: &Gmsh, p: &Project) -> Result<()> {
    g.set_number("Mesh.SaveAll", 0.0)?;
    g.set_number("Mesh.MshFileVersion", p.export.msh_version)?;
    g.set_number("Mesh.Binary", if p.export.ascii { 0.0 } else { 1.0 })?;
    g.set_number("Mesh.SaveGroupsOfNodes", 1.0).ok();
    g.set_number("Mesh.SaveGroupsOfElements", 1.0).ok();
    g.set_number("Mesh.StlOneSolidPerSurface", 2.0).ok();
    Ok(())
}

/// Mesh-size and element options shared by all pipelines.
fn apply_element_options(g: &Gmsh, p: &Project, size_max: f64) -> Result<()> {
    let m = &p.mesh;
    g.set_number("Mesh.MeshSizeMax", size_max)?;
    g.set_number("Mesh.MeshSizeMin", 0.0)?;
    if m.element_2d == Element2D::Quad {
        g.set_number("Mesh.RecombineAll", 1.0)?;
        g.set_number("Mesh.Algorithm", 8.0)?;
        g.set_number("Mesh.RecombinationAlgorithm", 1.0)?;
    }
    g.set_number("Mesh.Algorithm3D", m.algorithm_3d.gmsh_id())?;
    match m.element_3d {
        Element3D::Tetra => {}
        Element3D::HexSubdivision => {
            if m.dimension == MeshDimension::Volume {
                g.set_number("Mesh.SubdivisionAlgorithm", 2.0)?;
            }
        }
        Element3D::HexDominant => {
            g.set_number("Mesh.Recombine3DAll", 1.0)?;
            g.set_number("Mesh.Recombine3DLevel", 0.0)?;
            g.set_number("Mesh.RecombineAll", 1.0)?;
        }
    }
    if m.optimize && m.element_3d == Element3D::Tetra {
        g.set_number("Mesh.OptimizeNetgen", 1.0)?;
    }
    Ok(())
}

/// Algorithm combinations (2D, 3D) to try in order. Surface meshes of curved
/// CAD faces sometimes trip the 3D boundary recovery; MeshAdapt in 2D or the
/// classic Delaunay in 3D usually gets through. Gmsh does not recover well
/// from a failed 3D run, so callers rebuild the model for every attempt.
fn algorithm_tries(p: &Project, dim: i32) -> Vec<(f64, f64)> {
    let alg2d = if p.mesh.element_2d == Element2D::Quad { 8.0 } else { 6.0 };
    let alg3d = p.mesh.algorithm_3d.gmsh_id();
    let mut t = if dim == 3 {
        vec![(alg2d, alg3d), (1.0, alg3d), (1.0, 1.0), (alg2d, 1.0), (5.0, 10.0)]
    } else {
        vec![(alg2d, alg3d), (1.0, alg3d), (5.0, alg3d)]
    };
    let mut seen = Vec::new();
    t.retain(|x| {
        let k = ((x.0 * 10.0) as i64, (x.1 * 10.0) as i64);
        let new = !seen.contains(&k);
        seen.push(k);
        new
    });
    t
}

/// One meshing run with fixed algorithms; checks that no volume stays empty.
fn generate_checked(g: &Gmsh, cx: &mut Ctx, dim: i32, volumes: &[i32], alg: (f64, f64)) -> Result<()> {
    g.set_number("Mesh.Algorithm", alg.0)?;
    g.set_number("Mesh.Algorithm3D", alg.1)?;
    let r = g.generate(dim).and_then(|_| {
        if dim == 3 {
            for &v in volumes {
                let n: usize = g.get_elements(3, v)?.iter().map(|e| e.1.len()).sum();
                if n == 0 {
                    bail!("volume {v} has no cells");
                }
            }
        }
        Ok(())
    });
    cx.flush_gmsh(g);
    r
}

fn finish_mesh(g: &Gmsh, cx: &mut Ctx, dim: i32) -> Result<()> {
    let p = cx.p;
    if p.mesh.order >= 2 {
        cx.stage("second order", 0.8);
        g.set_order(p.mesh.order as i32)?;
        if p.mesh.optimize {
            g.set_number("Mesh.HighOrderOptimize", 2.0).ok();
            if let Err(e) = g.optimize("HighOrderElastic", 1) {
                cx.warn(format!("high-order optimisation failed: {e}"));
            }
        }
    }
    let _ = dim;
    Ok(())
}

/// Read the physical groups back into a [`VolumeMesh`].
fn extract_mesh(g: &Gmsh, dim: i32, patch_kinds: &HashMap<String, PatchKind>, with_quality: bool) -> Result<VolumeMesh> {
    let (tags, xyz) = g.get_nodes()?;
    let mut index: HashMap<usize, u32> = HashMap::with_capacity(tags.len());
    let mut m = VolumeMesh::new(dim as u8);
    m.points.reserve(tags.len());
    for (i, &t) in tags.iter().enumerate() {
        index.insert(t, i as u32);
        m.points.push([xyz[3 * i], xyz[3 * i + 1], xyz[3 * i + 2]]);
    }
    let map_nodes = |v: &[usize]| -> Result<Vec<u32>> {
        v.iter().map(|t| index.get(t).copied().ok_or_else(|| anyhow!("unknown node {t}"))).collect()
    };
    // element tags per type, for type-appropriate quality measures
    let mut cell_tags: Vec<usize> = Vec::new();
    let mut tags_by_type: Vec<(bool, usize)> = Vec::new(); // (simplex, index in cells)
    for (pd, ptag) in g.physical_groups(dim)? {
        let name = g.physical_name(pd, ptag)?;
        let r = m.regions.len() as u16;
        m.regions.push(if name.is_empty() { format!("region{ptag}") } else { name });
        for ent in g.entities_for_physical_group(pd, ptag)? {
            for (ty, etags, ntags) in g.get_elements(dim, ent)? {
                let Some(ct) = CellType::from_gmsh(ty) else { continue };
                if ct.dim() as i32 != dim {
                    continue;
                }
                let k = ct.nodes();
                let nodes = map_nodes(&ntags)?;
                let simplex = matches!(ct.linear(), CellType::Tri3 | CellType::Tet4);
                for (e, chunk) in nodes.chunks_exact(k).enumerate() {
                    tags_by_type.push((simplex, m.n_cells()));
                    m.push_cell(ct, chunk, r);
                    cell_tags.push(etags[e]);
                }
            }
        }
    }
    if dim >= 2 {
        for (pd, ptag) in g.physical_groups(dim - 1)? {
            let name = g.physical_name(pd, ptag)?;
            let kind = patch_kinds.get(&name).copied().unwrap_or(PatchKind::Wall);
            let pi = m.patches.len() as u16;
            m.patches.push(Patch { name, kind });
            for ent in g.entities_for_physical_group(pd, ptag)? {
                for (ty, _etags, ntags) in g.get_elements(dim - 1, ent)? {
                    let Some(ct) = CellType::from_gmsh(ty) else { continue };
                    let k = ct.nodes();
                    let nodes = map_nodes(&ntags)?;
                    for chunk in nodes.chunks_exact(k) {
                        m.push_face(ct, chunk, pi);
                    }
                }
            }
        }
    }
    if with_quality && !cell_tags.is_empty() {
        // Shape quality: simplices by minSICN (penalises slivers), prisms and
        // hexahedra by the scaled Jacobian (distortion, not aspect ratio, so
        // thin but straight boundary-layer cells count as good).
        let mut q = vec![1.0f32; m.n_cells()];
        for simplex in [true, false] {
            let idx: Vec<usize> = tags_by_type.iter().filter(|t| t.0 == simplex).map(|t| t.1).collect();
            if idx.is_empty() {
                continue;
            }
            let tags: Vec<usize> = idx.iter().map(|&i| cell_tags[i]).collect();
            match g.element_qualities(&tags, if simplex { "minSICN" } else { "minSJ" }) {
                Ok(v) => {
                    for (k, &i) in idx.iter().enumerate() {
                        q[i] = v[k] as f32;
                    }
                }
                Err(e) => log::warn!("quality: {e}"),
            }
        }
        m.cell_quality = q;
    }
    if m.n_cells() == 0 {
        bail!("meshing produced no elements");
    }
    Ok(m)
}

fn is_wall_kind(k: PatchKind) -> bool {
    matches!(k, PatchKind::Wall | PatchKind::Interface)
}

fn axis_extent(lo: DVec3, hi: DVec3) -> f64 {
    let d = hi - lo;
    d.x.max(d.y).max(d.z)
}

/// Size parameters from settings or automatic defaults.
fn sizes(p: &Project, body_len: f64, diag: f64) -> (f64, f64) {
    let s = if p.mesh.size_surface > 0.0 { p.mesh.size_surface } else { diag / 50.0 };
    let smax = if p.mesh.size_max > 0.0 {
        p.mesh.size_max
    } else if p.physics.domain == FlowDomain::External && p.mesh.dimension == MeshDimension::Volume {
        (body_len / 3.0).max(4.0 * s)
    } else {
        (4.0 * s).min(diag / 8.0).max(s)
    };
    (s, smax.max(s))
}

// ---------------------------------------------------------------------------
// triangle surfaces

struct BodySurface {
    tag: i32,
    patch: u32,
    component: u32,
}

/// Put the (selected) triangles into Gmsh as discrete surfaces, one per piece.
fn add_discrete_surfaces(
    g: &Gmsh,
    tm: &TriMesh,
    ps: &PatchedSurface,
    comp: &[u32],
    include: &dyn Fn(u32) -> bool,
    remesh: bool,
) -> Result<Vec<BodySurface>> {
    let labels: Vec<u32> = if remesh {
        tm.split_into_disks(&ps.triangle_patch).0
    } else {
        // separate per patch and component so every surface is one connected piece
        let ncomp = comp.iter().copied().max().unwrap_or(0) + 1;
        ps.triangle_patch.iter().zip(comp).map(|(&p, &c)| p * ncomp + c).collect()
    };
    let mut pieces: HashMap<u32, Vec<u32>> = HashMap::new();
    for (t, &l) in labels.iter().enumerate() {
        if include(ps.triangle_patch[t]) {
            pieces.entry(l).or_default().push(t as u32);
        }
    }
    let mut keys: Vec<u32> = pieces.keys().copied().collect();
    keys.sort_unstable();
    let mut owner = vec![false; tm.vertices.len()];
    for k in keys {
        let tris = &pieces[&k];
        let s = g.add_discrete_entity(2)?;
        let mut node_tags = Vec::new();
        let mut coords = Vec::new();
        let mut conn = Vec::with_capacity(tris.len() * 3);
        for &t in tris {
            for &v in &tm.triangles[t as usize] {
                if !owner[v as usize] {
                    owner[v as usize] = true;
                    node_tags.push(v as usize + 1);
                    let p = tm.vertices[v as usize];
                    coords.extend_from_slice(&[p.x, p.y, p.z]);
                }
                conn.push(v as usize + 1);
            }
        }
        g.add_nodes(2, s, &node_tags, &coords)?;
        g.add_elements_by_type(s, 2, &conn)?;
    }
    g.create_topology()?;
    if remesh {
        g.create_geometry(&[])?;
    }
    // map the resulting surfaces back to patches through their triangles
    let mut tri_of: HashMap<[u32; 3], u32> = HashMap::with_capacity(tm.triangles.len());
    for (t, tri) in tm.triangles.iter().enumerate() {
        let mut k = *tri;
        k.sort_unstable();
        tri_of.insert(k, t as u32);
    }
    let mut out = Vec::new();
    for (_, s) in g.get_entities(2)? {
        let mut votes: HashMap<(u32, u32), usize> = HashMap::new();
        for (ty, _, nodes) in g.get_elements(2, s)? {
            if ty != 2 {
                continue;
            }
            for c in nodes.chunks_exact(3) {
                let mut k = [(c[0] - 1) as u32, (c[1] - 1) as u32, (c[2] - 1) as u32];
                k.sort_unstable();
                if let Some(&t) = tri_of.get(&k) {
                    *votes.entry((ps.triangle_patch[t as usize], comp[t as usize])).or_default() += 1;
                }
            }
        }
        if let Some((&(patch, component), _)) = votes.iter().max_by_key(|(_, &n)| n) {
            out.push(BodySurface { tag: s, patch, component });
        }
    }
    Ok(out)
}

/// Box made of six planar geo surfaces with shared edges.
fn add_box(g: &Gmsh, lo: [f64; 3], hi: [f64; 3]) -> Result<(HashMap<Side, i32>, i32)> {
    let mut pts = HashMap::new();
    for i in 0..2 {
        for j in 0..2 {
            for k in 0..2 {
                let x = if i == 0 { lo[0] } else { hi[0] };
                let y = if j == 0 { lo[1] } else { hi[1] };
                let z = if k == 0 { lo[2] } else { hi[2] };
                pts.insert((i, j, k), g.geo_point(x, y, z, 0.0)?);
            }
        }
    }
    let mut lines: HashMap<((i32, i32, i32), (i32, i32, i32)), i32> = HashMap::new();
    let mut line = |a: (i32, i32, i32), b: (i32, i32, i32)| -> Result<i32> {
        if let Some(&l) = lines.get(&(a, b)) {
            return Ok(l);
        }
        if let Some(&l) = lines.get(&(b, a)) {
            return Ok(-l);
        }
        let l = g.geo_line(pts[&a], pts[&b])?;
        lines.insert((a, b), l);
        Ok(l)
    };
    let mut quad = |c: [(i32, i32, i32); 4]| -> Result<i32> {
        let l = [line(c[0], c[1])?, line(c[1], c[2])?, line(c[2], c[3])?, line(c[3], c[0])?];
        let lp = g.geo_curve_loop(&l)?;
        g.geo_plane_surface(&[lp])
    };
    let mut faces = HashMap::new();
    faces.insert(Side::XMin, quad([(0, 0, 0), (0, 1, 0), (0, 1, 1), (0, 0, 1)])?);
    faces.insert(Side::XMax, quad([(1, 0, 0), (1, 1, 0), (1, 1, 1), (1, 0, 1)])?);
    faces.insert(Side::YMin, quad([(0, 0, 0), (1, 0, 0), (1, 0, 1), (0, 0, 1)])?);
    faces.insert(Side::YMax, quad([(0, 1, 0), (1, 1, 0), (1, 1, 1), (0, 1, 1)])?);
    faces.insert(Side::ZMin, quad([(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0)])?);
    faces.insert(Side::ZMax, quad([(0, 0, 1), (1, 0, 1), (1, 1, 1), (0, 1, 1)])?);
    let all: Vec<i32> = Side::ALL.iter().map(|s| faces[s]).collect();
    let lp = g.geo_surface_loop(&all)?;
    Ok((faces, lp))
}

fn tunnel_box(p: &Project, lo: DVec3, hi: DVec3) -> ([f64; 3], [f64; 3]) {
    let len = axis_extent(lo, hi);
    let t = &p.physics.tunnel;
    let mut a = (lo - DVec3::splat(t.lateral * len)).to_array();
    let mut b = (hi + DVec3::splat(t.lateral * len)).to_array();
    let inlet = p.physics.flow_direction.inlet_side();
    let ax = inlet.axis();
    if inlet.sign() < 0.0 {
        a[ax] = lo.to_array()[ax] - t.upstream * len;
        b[ax] = hi.to_array()[ax] + t.downstream * len;
    } else {
        b[ax] = hi.to_array()[ax] + t.upstream * len;
        a[ax] = lo.to_array()[ax] - t.downstream * len;
    }
    if t.ground && ax != 2 {
        a[2] = lo.z - 0.01 * (hi.z - lo.z).max(1e-9);
    }
    (a, b)
}

/// Size fields: distance from the given surfaces plus user refinements.
fn size_fields(g: &Gmsh, p: &Project, surfaces: &[i32], curves: &[i32], s: f64, smax: f64, len: f64, patch_surfaces: &HashMap<String, Vec<i32>>, dim: i32) -> Result<()> {
    let mut fields = Vec::new();
    if !surfaces.is_empty() || !curves.is_empty() {
        let d = g.field_add("Distance")?;
        if !surfaces.is_empty() {
            g.field_numbers(d, "SurfacesList", &surfaces.iter().map(|&t| t as f64).collect::<Vec<_>>())?;
        }
        if !curves.is_empty() {
            g.field_numbers(d, "CurvesList", &curves.iter().map(|&t| t as f64).collect::<Vec<_>>())?;
        }
        g.field_number(d, "Sampling", 40.0).ok();
        let th = g.field_add("Threshold")?;
        g.field_number(th, "InField", d as f64)?;
        g.field_number(th, "SizeMin", s)?;
        g.field_number(th, "SizeMax", smax)?;
        g.field_number(th, "DistMin", 0.5 * s)?;
        // grow by roughly 15% per cell towards the far field
        let dist_max = ((smax - s) / 0.15).max(2.0 * s).min(3.0 * len.max(s));
        g.field_number(th, "DistMax", dist_max)?;
        fields.push(th);
    }
    for r in &p.mesh.refinements {
        match r {
            Refinement::Box { min, max, size } => {
                let b = g.field_add("Box")?;
                g.field_number(b, "VIn", *size)?;
                g.field_number(b, "VOut", smax)?;
                for (k, v) in [("XMin", min[0]), ("YMin", min[1]), ("ZMin", min[2]), ("XMax", max[0]), ("YMax", max[1]), ("ZMax", max[2])] {
                    g.field_number(b, k, v)?;
                }
                g.field_number(b, "Thickness", 3.0 * size).ok();
                fields.push(b);
            }
            Refinement::Sphere { center, radius, size } => {
                let b = g.field_add("Ball")?;
                g.field_number(b, "VIn", *size)?;
                g.field_number(b, "VOut", smax)?;
                g.field_number(b, "Radius", *radius)?;
                g.field_number(b, "XCenter", center[0])?;
                g.field_number(b, "YCenter", center[1])?;
                g.field_number(b, "ZCenter", center[2])?;
                g.field_number(b, "Thickness", 3.0 * size).ok();
                fields.push(b);
            }
            Refinement::Patch { name, size, distance } => {
                if let Some(tags) = patch_surfaces.get(name) {
                    let d = g.field_add("Distance")?;
                    let key = if dim == 2 { "CurvesList" } else { "SurfacesList" };
                    g.field_numbers(d, key, &tags.iter().map(|&t| t as f64).collect::<Vec<_>>())?;
                    let th = g.field_add("Threshold")?;
                    g.field_number(th, "InField", d as f64)?;
                    g.field_number(th, "SizeMin", *size)?;
                    g.field_number(th, "SizeMax", smax)?;
                    g.field_number(th, "DistMin", 0.0)?;
                    g.field_number(th, "DistMax", distance.max(*size))?;
                    fields.push(th);
                }
            }
        }
    }
    if fields.is_empty() {
        return Ok(());
    }
    let f = if fields.len() == 1 {
        fields[0]
    } else {
        let m = g.field_add("Min")?;
        g.field_numbers(m, "FieldsList", &fields.iter().map(|&t| t as f64).collect::<Vec<_>>())?;
        m
    };
    g.field_background(f)
}

/// Centroid and area-weighted normal of a surface entity from its mesh.
fn surface_centroid(g: &Gmsh, nodes: &HashMap<usize, [f64; 3]>, s: i32) -> Result<(DVec3, DVec3, f64)> {
    let mut c = DVec3::ZERO;
    let mut n = DVec3::ZERO;
    let mut area = 0.0;
    for (ty, _, conn) in g.get_elements(2, s)? {
        let Some(ct) = CellType::from_gmsh(ty) else { continue };
        let k = ct.nodes();
        let corners = ct.corners();
        for e in conn.chunks_exact(k) {
            let pts: Vec<DVec3> = e[..corners].iter().filter_map(|t| nodes.get(t)).map(|p| DVec3::from(*p)).collect();
            if pts.len() < 3 {
                continue;
            }
            for i in 1..pts.len() - 1 {
                let cr = (pts[i] - pts[0]).cross(pts[i + 1] - pts[0]);
                let a = 0.5 * cr.length();
                c += (pts[0] + pts[i] + pts[i + 1]) / 3.0 * a;
                n += cr * 0.5;
                area += a;
            }
        }
    }
    if area > 0.0 {
        c /= area;
    }
    Ok((c, n.normalize_or_zero(), area))
}

fn node_map(g: &Gmsh) -> Result<HashMap<usize, [f64; 3]>> {
    let (tags, xyz) = g.get_nodes()?;
    Ok(tags.iter().enumerate().map(|(i, &t)| (t, [xyz[3 * i], xyz[3 * i + 1], xyz[3 * i + 2]])).collect())
}

fn surface_job(g: &Gmsh, cx: &mut Ctx, tm: &TriMesh, ps: &PatchedSurface) -> Result<VolumeMesh> {
    let p = cx.p;
    let (lo, hi) = tm.bbox();
    let diag = (hi - lo).length();
    let len = if p.physics.flow.length > 0.0 { p.physics.flow.length } else { axis_extent(lo, hi) };
    let (s, smax) = sizes(p, len, diag);
    cx.log(format!("element size: surface {s:.4e} m, max {smax:.4e} m"));
    let volume = p.mesh.dimension == MeshDimension::Volume;
    let cfd = p.physics.application != Application::Fem;
    let bl_on = volume && cfd && p.mesh.boundary_layer.enabled;
    let external = p.physics.domain == FlowDomain::External && p.physics.application != Application::Fem;
    let remesh = p.mesh.surface_mode == SurfaceMode::Remesh;

    if !volume {
        // shell mesh: remesh (or keep) the surface and stop
        return match surface_attempt(g, cx, tm, ps, remesh, 1.0, s, smax, len, diag, lo, hi, algorithm_tries(p, 2)[0]) {
            Ok(Some(m)) => Ok(m),
            Ok(None) => bail!("shell meshing failed"),
            Err(e) if remesh => {
                cx.warn(format!("surface remeshing failed ({e:#}); using the input triangles"));
                surface_attempt(g, cx, tm, ps, false, 1.0, s, smax, len, diag, lo, hi, algorithm_tries(p, 2)[0])?.ok_or_else(|| anyhow!("shell meshing failed"))
            }
            Err(e) => Err(e),
        };
    }

    // Volume meshes always start from a fixed triangulation: either the input
    // or a remeshed copy. Gmsh's boundary-layer extrusion is reliable on
    // plain discrete surfaces, less so on reparametrized ones.
    let remeshed;
    let (tm2, ps2) = if remesh {
        match remesh_surface(g, cx, tm, ps, s, len) {
            Ok(r) => {
                remeshed = r;
                (&remeshed.0, &remeshed.1)
            }
            Err(e) => {
                cx.flush_gmsh(g);
                cx.warn(format!("surface remeshing failed ({e:#}); using the input triangles"));
                (tm, ps)
            }
        }
    } else {
        (tm, ps)
    };
    let signs: Vec<f64> = if bl_on { vec![if external { 1.0 } else { -1.0 }, if external { -1.0 } else { 1.0 }] } else { vec![1.0] };
    let mut last_err = None;
    for alg in algorithm_tries(p, 3) {
        for &sign in &signs {
            match surface_attempt(g, cx, tm2, ps2, false, sign, s, smax, len, diag, lo, hi, alg) {
                Ok(Some(m)) => return Ok(m),
                Ok(None) => cx.log("boundary layer grew to the wrong side; retrying in the other direction"),
                Err(e) => {
                    cx.flush_gmsh(g);
                    cx.log(format!("attempt with algorithms {alg:?} failed: {e:#}"));
                    g.reinit()?;
                    last_err = Some(e);
                    if !bl_on {
                        break;
                    }
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow!("meshing failed")))
}

/// Remesh the surface with Gmsh and return it as a new triangulation whose
/// triangles carry the original patch ids.
fn remesh_surface(g: &Gmsh, cx: &mut Ctx, tm: &TriMesh, ps: &PatchedSurface, s: f64, len: f64) -> Result<(TriMesh, PatchedSurface)> {
    let p = cx.p;
    cx.stage("surface remesh", 0.12);
    apply_common_options(g, p)?;
    g.set_number("Mesh.MeshSizeMax", s)?;
    g.set_number("Mesh.MeshSizeMin", s * 0.1)?;
    g.set_number("Mesh.MeshSizeFromCurvature", p.mesh.curvature_elements as f64)?;
    g.set_number("Mesh.Algorithm", 6.0)?;
    let comp = tm.connected_components();
    let body = add_discrete_surfaces(g, tm, ps, &comp, &|_| true, true)?;
    let mut patch_surfaces: HashMap<String, Vec<i32>> = HashMap::new();
    for b in &body {
        patch_surfaces.entry(ps.patches[b.patch as usize].name.clone()).or_default().push(b.tag);
    }
    size_fields(g, p, &[], &[], s, s, len, &patch_surfaces, 3)?;
    g.generate(2)?;
    cx.flush_gmsh(g);
    let (tags, xyz) = g.get_nodes()?;
    let mut index: HashMap<usize, u32> = HashMap::with_capacity(tags.len());
    let mut out = TriMesh::default();
    for (i, &t) in tags.iter().enumerate() {
        index.insert(t, i as u32);
        out.vertices.push(DVec3::new(xyz[3 * i], xyz[3 * i + 1], xyz[3 * i + 2]));
    }
    let mut tri_patch = Vec::new();
    for b in &body {
        for (ty, _, conn) in g.get_elements(2, b.tag)? {
            if ty != 2 {
                continue;
            }
            for c in conn.chunks_exact(3) {
                out.triangles.push([index[&c[0]], index[&c[1]], index[&c[2]]]);
                tri_patch.push(b.patch);
            }
        }
    }
    out.groups = tri_patch.clone();
    out.group_names = ps.patches.iter().map(|q| q.name.clone()).collect();
    out.compact();
    // Gmsh may orient surface elements per surface; make them consistent and outward
    let flipped = out.orient_outward();
    let rep = out.check();
    if !rep.watertight() && tm.check().watertight() {
        bail!("remeshed surface is not closed ({} open edges)", rep.boundary_edges);
    }
    cx.log(format!("remeshed surface: {} triangles (re-oriented {flipped})", out.triangles.len()));
    let info = segment_infos(&out, &tri_patch);
    let n = ps.patches.len();
    let ps2 = PatchedSurface {
        segments: tri_patch.clone(),
        segment_info: info,
        segment_patch: (0..n as u32).collect(),
        triangle_patch: tri_patch,
        patches: ps.patches.clone(),
        rule_hits: ps.rule_hits.clone(),
    };
    Ok((out, ps2))
}

#[allow(clippy::too_many_arguments)]
fn surface_attempt(
    g: &Gmsh,
    cx: &mut Ctx,
    tm: &TriMesh,
    ps: &PatchedSurface,
    remesh: bool,
    bl_sign: f64,
    s: f64,
    smax: f64,
    len: f64,
    diag: f64,
    lo: DVec3,
    hi: DVec3,
    alg: (f64, f64),
) -> Result<Option<VolumeMesh>> {
    let p = cx.p;
    apply_common_options(g, p)?;
    apply_element_options(g, p, smax)?;
    let volume = p.mesh.dimension == MeshDimension::Volume;
    let fem = p.physics.application == Application::Fem;
    let external = p.physics.domain == FlowDomain::External && !fem;
    let bl = &p.mesh.boundary_layer;
    let bl_on = volume && !fem && bl.enabled;
    let comp = tm.connected_components();
    let is_wall = |pid: u32| -> bool { is_wall_kind(ps.patches[pid as usize].kind) };
    // Internal flow with layers: openings (inlet, outlet, ...) get no layers.
    // Their triangles are left out, the walls are extruded inwards and the
    // open ends are closed again with caps over the layer tops.
    let internal_bl = bl_on && !external && ps.patches.iter().any(|q| !is_wall_kind(q.kind));
    let include = |pid: u32| -> bool { !internal_bl || is_wall(pid) };
    cx.stage("surface", 0.15);
    let body = add_discrete_surfaces(g, tm, ps, &comp, &include, remesh)?;
    if body.is_empty() {
        bail!("no surfaces to mesh");
    }
    if remesh {
        g.set_number("Mesh.MeshSizeFromCurvature", p.mesh.curvature_elements as f64)?;
        g.set_number("Mesh.MeshSizeMin", s * 0.2)?;
    }
    let mut patch_surfaces: HashMap<String, Vec<i32>> = HashMap::new();
    for b in &body {
        patch_surfaces.entry(ps.patches[b.patch as usize].name.clone()).or_default().push(b.tag);
    }

    if !volume {
        // shell mesh only
        size_fields(g, p, &body.iter().map(|b| b.tag).collect::<Vec<_>>(), &[], s, s, len, &patch_surfaces, 3)?;
        cx.stage("mesh 2D", 0.4);
        g.generate(2)?;
        finish_mesh(g, cx, 2)?;
        for (name, tags) in &patch_surfaces {
            g.add_physical_group(2, tags, name)?;
        }
        let kinds = ps.patches.iter().map(|q| (q.name.clone(), q.kind)).collect();
        return Ok(Some(extract_mesh(g, 2, &kinds, true)?));
    }

    // body components (closed shells)
    let ncomp = comp.iter().copied().max().unwrap_or(0) as usize + 1;
    let mut comp_surfaces: Vec<Vec<i32>> = vec![Vec::new(); ncomp];
    for b in &body {
        comp_surfaces[b.component as usize].push(b.tag);
    }
    comp_surfaces.retain(|v| !v.is_empty());

    let mut bl_volumes: Vec<i32> = Vec::new();
    let mut bl_laterals: Vec<i32> = Vec::new();
    let mut caps: Vec<i32> = Vec::new();
    let mut fluid_boundary: Vec<Vec<i32>> = comp_surfaces.clone(); // per shell
    let mut first = 0.0;
    if bl_on {
        first = if bl.first_height > 0.0 {
            bl.first_height
        } else {
            let (h, re) = first_cell_height(p.physics.flow.yplus, p.physics.flow.velocity, len, p.physics.flow.nu);
            cx.log(format!("boundary layer: Re = {re:.3e}, first cell {h:.3e} m for y+ = {}", p.physics.flow.yplus));
            h
        };
        let heights: Vec<f64> = bl.heights(first).into_iter().map(|h| h * bl_sign).collect();
        let total = heights.last().copied().unwrap_or(0.0).abs();
        if total > 0.3 * len {
            cx.warn(format!("boundary layer is thick ({total:.3e} m) compared with the body ({len:.3e} m)"));
        }
        if !bl.patches.is_empty() {
            cx.log("3D layers grow from all walls; a per-patch selection applies to 2D meshes only (3D: phase 2)");
        }
        let sources: Vec<DimTag> = body.iter().map(|b| (2, b.tag)).collect();
        if sources.is_empty() {
            cx.warn("boundary layer requested but there is no surface; skipped");
        } else {
            g.set_number("Geometry.ExtrudeReturnLateralEntities", 1.0)?;
            let ext = g.geo_extrude_boundary_layer(&sources, &vec![1; heights.len()], &heights, true)?;
            // pattern per source: top surface, volume, lateral surfaces
            let mut tops: Vec<i32> = Vec::new();
            for i in 0..ext.len() {
                if ext[i].0 == 3 {
                    bl_volumes.push(ext[i].1);
                    if i > 0 && ext[i - 1].0 == 2 {
                        tops.push(ext[i - 1].1);
                    }
                }
            }
            g.geo_sync()?;
            // replace wall surfaces by their layer tops in the fluid boundary
            let src_tags: Vec<i32> = sources.iter().map(|d| d.1).collect();
            let top_of: HashMap<i32, i32> = src_tags.iter().copied().zip(tops.iter().copied()).collect();
            for shell in fluid_boundary.iter_mut() {
                for t in shell.iter_mut() {
                    if let Some(&top) = top_of.get(t) {
                        *t = top;
                    }
                }
            }
            if internal_bl {
                for i in 0..ext.len() {
                    if ext[i].0 == 2 && !tops.contains(&ext[i].1) {
                        bl_laterals.push(ext[i].1);
                    }
                }
                // caps over the open ends of the layer tops
                let topdt: Vec<DimTag> = tops.iter().map(|&t| (2, t)).collect();
                let bnd = g.get_boundary(&topdt, true, true, false)?;
                let curves: Vec<i32> = bnd.iter().map(|d| d.1).collect();
                if !curves.is_empty() {
                    for lp in g.geo_curve_loops(&curves)? {
                        caps.push(g.geo_plane_surface(&[lp])?);
                    }
                }
                g.geo_sync()?;
                if let Some(shell) = fluid_boundary.first_mut() {
                    shell.extend(caps.iter().copied());
                }
            }
        }
    }

    // volumes
    let mut fluid_vols: Vec<i32> = Vec::new();
    let mut solid_vols: Vec<i32> = Vec::new();
    let mut box_faces: HashMap<Side, i32> = HashMap::new();
    if external {
        let (a, b) = tunnel_box(p, lo, hi);
        let (faces, outer) = add_box(g, a, b)?;
        box_faces = faces;
        let mut loops = vec![outer];
        for shell in &fluid_boundary {
            loops.push(g.geo_surface_loop(shell)?);
        }
        fluid_vols.push(g.geo_volume(&loops)?);
        if p.physics.solid_region {
            for shell in &comp_surfaces {
                let lp = g.geo_surface_loop(shell)?;
                solid_vols.push(g.geo_volume(&[lp])?);
            }
        }
    } else {
        // the largest shell encloses the domain, others are holes
        let mut order: Vec<usize> = (0..fluid_boundary.len()).collect();
        let shell_size = |k: usize| -> f64 {
            let tags = &comp_surfaces[k];
            let tri_comp: Vec<u32> = body.iter().filter(|b| tags.contains(&b.tag)).map(|b| b.component).collect();
            let c = tri_comp.first().copied().unwrap_or(0);
            let tris: Vec<usize> = (0..tm.triangles.len()).filter(|&t| comp[t] == c).collect();
            let mut a = DVec3::splat(f64::INFINITY);
            let mut z = DVec3::splat(f64::NEG_INFINITY);
            for t in tris {
                for &v in &tm.triangles[t] {
                    a = a.min(tm.vertices[v as usize]);
                    z = z.max(tm.vertices[v as usize]);
                }
            }
            (z - a).length()
        };
        order.sort_by(|&x, &y| shell_size(y).partial_cmp(&shell_size(x)).unwrap());
        let loops: Vec<i32> = order.iter().map(|&k| g.geo_surface_loop(&fluid_boundary[k])).collect::<Result<_>>()?;
        let v = g.geo_volume(&loops)?;
        if fem {
            solid_vols.push(v);
        } else {
            fluid_vols.push(v);
        }
    }
    g.geo_sync()?;

    let size_surfs: Vec<i32> = if bl_on && !bl_volumes.is_empty() {
        fluid_boundary.iter().flatten().copied().collect()
    } else {
        body.iter().map(|b| b.tag).collect()
    };
    size_fields(g, p, &size_surfs, &[], s, smax, len, &patch_surfaces, 3)?;

    // Generate 3D directly: layer tops and caps get their curve meshes only
    // during the 3D extrusion stage, so a separate 2D pass breaks the caps.
    cx.stage("mesh 3D", 0.35);
    let all_vols: Vec<i32> = fluid_vols.iter().chain(solid_vols.iter()).copied().collect();
    generate_checked(g, cx, 3, &all_vols, alg)?;

    // check the side the boundary layer grew to
    if bl_on && !bl_volumes.is_empty() {
        let nodes = node_map(g)?;
        let mut votes = (0, 0);
        'outer: for &v in &bl_volumes {
            let before = votes;
            for (ty, _, conn) in g.get_elements(3, v)? {
                let Some(ct) = CellType::from_gmsh(ty) else { continue };
                let k = ct.nodes();
                for e in conn.chunks_exact(k).step_by(37).take(24) {
                    let c = e[..ct.corners()].iter().filter_map(|t| nodes.get(t)).map(|q| DVec3::from(*q)).sum::<DVec3>()
                        / ct.corners() as f64;
                    if tm.contains(c) {
                        votes.0 += 1
                    } else {
                        votes.1 += 1
                    }
                    if votes.0 + votes.1 >= 400 {
                        break 'outer;
                    }
                }
            }
            if std::env::var("FCM_DEBUG").is_ok() {
                cx.log(format!("BL volume {v}: inside {} outside {}", votes.0 - before.0, votes.1 - before.1));
            }
        }
        let inside_majority = votes.0 > votes.1;
        if external == inside_majority {
            cx.log(format!("boundary layer side check (inside, outside) = {votes:?}, remesh = {remesh}, sign = {bl_sign}"));
            return Ok(None);
        }
        cx.log(format!("boundary layer: {} layers, first cell {first:.3e} m, outward check {votes:?}", bl.layers));
    }

    // layers extruded against the element orientation come out inverted
    if !bl_volumes.is_empty() {
        let mut tags = Vec::new();
        for &v in &bl_volumes {
            for (_, et, _) in g.get_elements(3, v)? {
                tags.extend(et.into_iter().step_by(17).take(50));
            }
        }
        let q = g.element_qualities(&tags, "minSJ")?;
        let neg = q.iter().filter(|&&x| x < 0.0).count();
        if neg * 2 > q.len() {
            let dt: Vec<DimTag> = bl_volumes.iter().map(|&v| (3, v)).collect();
            g.reverse(&dt)?;
            cx.log("layer cells re-oriented");
        }
    }
    finish_mesh(g, cx, 3)?;

    // physical groups
    let fluid_name = p.physics.fluid_name.clone();
    let solid_name = p.physics.solid_name.clone();
    let mut fv = fluid_vols.clone();
    fv.extend(bl_volumes.iter().copied());
    if !fv.is_empty() {
        g.add_physical_group(3, &fv, &fluid_name)?;
    }
    if !solid_vols.is_empty() {
        g.add_physical_group(3, &solid_vols, &solid_name)?;
    }
    let mut kinds: HashMap<String, PatchKind> = ps.patches.iter().map(|q| (q.name.clone(), q.kind)).collect();
    let mut groups: Vec<(String, Vec<i32>)> = Vec::new();
    let push = |name: String, tag: i32, groups: &mut Vec<(String, Vec<i32>)>| {
        if let Some(gr) = groups.iter_mut().find(|g| g.0 == name) {
            gr.1.push(tag);
        } else {
            groups.push((name, vec![tag]));
        }
    };
    for b in &body {
        push(ps.patches[b.patch as usize].name.clone(), b.tag, &mut groups);
    }
    if external {
        let inlet = p.physics.flow_direction.inlet_side();
        for (side, &tag) in &box_faces {
            let (name, kind) = if *side == inlet {
                ("inlet", PatchKind::Inlet)
            } else if *side == inlet.opposite() {
                ("outlet", PatchKind::Outlet)
            } else if *side == Side::ZMin && p.physics.tunnel.ground {
                ("ground", PatchKind::Wall)
            } else {
                ("farfield", PatchKind::Farfield)
            };
            kinds.entry(name.to_string()).or_insert(kind);
            push(name.to_string(), tag, &mut groups);
        }
    }
    if internal_bl && (!caps.is_empty() || !bl_laterals.is_empty()) {
        // caps and layer side walls belong to the nearest opening patch
        let nodes = node_map(g)?;
        let openings: Vec<&SegmentInfo> =
            ps.segment_info.iter().filter(|si| !is_wall(ps.segment_patch[si.id as usize])).collect();
        for &t in caps.iter().chain(bl_laterals.iter()) {
            let (c, _, area) = surface_centroid(g, &nodes, t)?;
            if area <= 0.0 {
                continue;
            }
            let best = openings.iter().min_by(|a, b| {
                DVec3::from(a.centroid).distance(c).partial_cmp(&DVec3::from(b.centroid).distance(c)).unwrap()
            });
            let name = match best {
                Some(si) => ps.patches[ps.segment_patch[si.id as usize] as usize].name.clone(),
                None => "openings".to_string(),
            };
            kinds.entry(name.clone()).or_insert(PatchKind::Patch);
            push(name, t, &mut groups);
        }
    }
    for (name, tags) in &groups {
        g.add_physical_group(2, tags, name)?;
    }
    let _ = diag;
    cx.stage("extract", 0.85);
    Ok(Some(extract_mesh(g, 3, &kinds, true)?))
}

// ---------------------------------------------------------------------------
// CAD

fn cad_job(g: &Gmsh, cx: &mut Ctx, path: &Path) -> Result<VolumeMesh> {
    let dim = if cx.p.mesh.dimension == MeshDimension::Volume { 3 } else { 2 };
    let mut last = None;
    for (i, alg) in algorithm_tries(cx.p, dim).into_iter().enumerate() {
        if i > 0 {
            cx.log(format!("retrying with 2D algorithm {}, 3D algorithm {}", alg.0, alg.1));
            g.reinit()?;
        }
        match cad_attempt(g, cx, path, alg) {
            Ok(m) => return Ok(m),
            Err(e) => {
                cx.log(format!("meshing attempt failed: {e:#}"));
                last = Some(e);
            }
        }
    }
    Err(last.unwrap_or_else(|| anyhow!("meshing failed")))
}

fn cad_attempt(g: &Gmsh, cx: &mut Ctx, path: &Path, alg: (f64, f64)) -> Result<VolumeMesh> {
    let p = cx.p;
    apply_common_options(g, p)?;
    if p.input.scale != 1.0 {
        cx.warn("CAD files carry their own units (converted to metres); the scale factor is ignored");
    }
    cx.stage("load CAD", 0.05);
    let imported = g.occ_import(path)?;
    g.occ_sync()?;
    let solids: Vec<DimTag> = imported.iter().copied().filter(|d| d.0 == 3).collect();
    let volume = p.mesh.dimension == MeshDimension::Volume;
    let fem = p.physics.application == Application::Fem;
    let external = p.physics.domain == FlowDomain::External && !fem;
    if volume && solids.is_empty() {
        bail!("the CAD file has no solids; volume meshing needs closed solids");
    }
    // bounding box of the geometry
    let mut lo = DVec3::splat(f64::INFINITY);
    let mut hi = DVec3::splat(f64::NEG_INFINITY);
    for d in &imported {
        let (a, b) = g.occ_bbox(d.0, d.1)?;
        lo = lo.min(DVec3::from(a));
        hi = hi.max(DVec3::from(b));
    }
    let diag = (hi - lo).length();
    let len = if p.physics.flow.length > 0.0 { p.physics.flow.length } else { axis_extent(lo, hi) };
    let (s, smax) = sizes(p, len, diag);
    apply_element_options(g, p, smax)?;
    g.set_number("Mesh.MeshSizeFromCurvature", p.mesh.curvature_elements as f64)?;
    if p.mesh.boundary_layer.enabled && volume && !fem {
        cx.warn("3D boundary layers on CAD geometry come in phase 2; export the CAD part as STL to get prism layers now");
    }
    let mut fluid: Vec<i32> = Vec::new();
    let mut solid: Vec<i32> = Vec::new();
    let mut tunnel = None;
    let body_surfaces: Vec<i32>;
    if volume && external {
        let (a, b) = tunnel_box(p, lo, hi);
        let bx = g.occ_box(a, b)?;
        if p.physics.solid_region {
            let (_, map) = g.occ_fragment(&[(3, bx)], &solids)?;
            g.occ_sync()?;
            fluid = map.first().map(|v| v.iter().filter(|d| d.0 == 3).map(|d| d.1).collect()).unwrap_or_default();
            for m in map.iter().skip(1) {
                solid.extend(m.iter().filter(|d| d.0 == 3).map(|d| d.1));
            }
            fluid.retain(|t| !solid.contains(t));
        } else {
            let (out, _) = g.occ_cut(&[(3, bx)], &solids, true)?;
            g.occ_sync()?;
            fluid = out.iter().filter(|d| d.0 == 3).map(|d| d.1).collect();
        }
        tunnel = Some((a, b));
    } else if volume {
        if fem {
            solid = solids.iter().map(|d| d.1).collect();
        } else {
            fluid = solids.iter().map(|d| d.1).collect();
        }
    }
    let all_surfaces: Vec<i32> = g.get_entities(2)?.iter().map(|d| d.1).collect();
    // tunnel faces are the planar surfaces lying on the tunnel box
    let mut tunnel_side: HashMap<i32, Side> = HashMap::new();
    if let Some((a, b)) = tunnel {
        // OpenCASCADE enlarges bounding boxes by its tolerance (about 1e-7)
        let tol = (1e-3 * diag).max(1e-6);
        for &t in &all_surfaces {
            let (sa, sb) = g.occ_bbox(2, t)?;
            for side in Side::ALL {
                let ax = side.axis();
                let target = if side.sign() < 0.0 { a[ax] } else { b[ax] };
                if (sa[ax] - target).abs() < tol && (sb[ax] - target).abs() < tol {
                    tunnel_side.insert(t, side);
                }
            }
        }
    }
    body_surfaces = all_surfaces.iter().copied().filter(|t| !tunnel_side.contains_key(t)).collect();
    size_fields(g, p, &body_surfaces, &[], s, smax, len, &HashMap::new(), 3)?;
    cx.stage("mesh", 0.3);
    let dim = if volume { 3 } else { 2 };
    let vols: Vec<i32> = fluid.iter().chain(solid.iter()).copied().collect();
    if let Ok(d) = std::env::var("FCM_DEBUG_DIR") {
        g.set_number("Mesh.Algorithm", alg.0)?;
        g.set_number("Mesh.Algorithm3D", alg.1)?;
        g.write(&Path::new(&d).join("debug.opt")).ok();
        g.write(&Path::new(&d).join("debug.geo_unrolled")).ok();
    }
    generate_checked(g, cx, dim, &vols, alg)?;
    finish_mesh(g, cx, dim)?;
    cx.flush_gmsh(g);

    // patches: each CAD face is a segment; rules work on centroids/normals
    let nodes = node_map(g)?;
    let mut infos: Vec<SegmentInfo> = Vec::new();
    let mut face_tags: Vec<i32> = Vec::new();
    for &t in &body_surfaces {
        let (c, n, area) = surface_centroid(g, &nodes, t)?;
        infos.push(SegmentInfo {
            id: infos.len() as u32,
            triangles: 1,
            area,
            centroid: c.to_array(),
            normal: n.to_array(),
            bbox_min: lo.to_array(),
            bbox_max: hi.to_array(),
        });
        face_tags.push(t);
    }
    let mut patches = vec![Patch { name: p.patches.default_name.clone(), kind: p.patches.default_kind }];
    let mut face_patch = vec![0u32; face_tags.len()];
    for r in &p.patches.rules {
        let pid = match patches.iter().position(|q| q.name == r.name) {
            Some(i) => i as u32,
            None => {
                patches.push(Patch { name: r.name.clone(), kind: r.kind });
                (patches.len() - 1) as u32
            }
        };
        let hits: Vec<u32> = match &r.select {
            Selector::Side { side } => side_segments(&infos, *side, lo, hi),
            Selector::Seeds { points } => points
                .iter()
                .filter_map(|q| {
                    infos.iter().min_by(|a, b| {
                        DVec3::from(a.centroid).distance(DVec3::from(*q)).partial_cmp(&DVec3::from(b.centroid).distance(DVec3::from(*q))).unwrap()
                    })
                })
                .map(|si| si.id)
                .collect(),
            Selector::Segments { ids } => ids.clone(),
            Selector::Group { .. } => vec![],
        };
        if hits.is_empty() {
            cx.warn(format!("patch rule '{}' matched nothing", r.name));
        }
        for h in hits {
            if let Some(fp) = face_patch.get_mut(h as usize) {
                *fp = pid;
            }
        }
    }
    let mut kinds: HashMap<String, PatchKind> = patches.iter().map(|q| (q.name.clone(), q.kind)).collect();
    let mut groups: HashMap<String, Vec<i32>> = HashMap::new();
    for (i, &t) in face_tags.iter().enumerate() {
        groups.entry(patches[face_patch[i] as usize].name.clone()).or_default().push(t);
    }
    let inlet = p.physics.flow_direction.inlet_side();
    for (t, side) in tunnel_side {
        let (name, kind) = if side == inlet {
            ("inlet", PatchKind::Inlet)
        } else if side == inlet.opposite() {
            ("outlet", PatchKind::Outlet)
        } else {
            ("farfield", PatchKind::Farfield)
        };
        kinds.entry(name.into()).or_insert(kind);
        groups.entry(name.into()).or_default().push(t);
    }
    let mut names: Vec<&String> = groups.keys().collect();
    names.sort();
    for n in names {
        g.add_physical_group(2, &groups[n], n)?;
    }
    if volume {
        if !fluid.is_empty() {
            g.add_physical_group(3, &fluid, &p.physics.fluid_name)?;
        }
        if !solid.is_empty() {
            g.add_physical_group(3, &solid, &p.physics.solid_name)?;
        }
    }
    extract_mesh(g, dim, &kinds, true)
}

// ---------------------------------------------------------------------------
// images

/// Labels and planar geometry for an image project (also used by the GUI).
pub fn image_geometry(p: &Project, project_file: Option<&Path>) -> Result<(image2d::Labels, PlanarGeometry)> {
    let input = p.resolve(project_file, &p.input.path);
    let lab = match &p.image.labels_path {
        Some(lp) if !lp.is_empty() => {
            let img = image2d::load_rgb(&p.resolve(project_file, lp))?;
            let mut s = p.image.clone();
            s.mode = ImageMode::ColorRegions;
            s.color_tolerance = 0;
            image2d::make_labels(&img, &s)
        }
        _ => {
            let img = image2d::load_rgb(&input)?;
            image2d::make_labels(&img, &p.image)
        }
    };
    let pixel = p.image.width / lab.width as f64;
    let mut geom = image2d::planar_geometry(&lab, pixel, p.image.simplify_px, p.physics.flow_direction.inlet_side())?;
    image2d::apply_patch_rules(&mut geom, &p.patches.rules);
    Ok((lab, geom))
}

fn image_job(g: &Gmsh, cx: &mut Ctx, _path: &Path, project_file: Option<&Path>) -> Result<VolumeMesh> {
    let p = cx.p;
    cx.stage("image", 0.05);
    let (_lab, geom) = image_geometry(p, project_file)?;
    cx.log(format!("image geometry: {} boundary chains, {} regions", geom.chains.len(), geom.regions.len()));
    let len = geom.width.max(geom.height);
    let s = if p.mesh.size_surface > 0.0 { p.mesh.size_surface } else { len / 120.0 };
    let smax = if p.mesh.size_max > 0.0 { p.mesh.size_max } else { (len / 25.0).max(s) };
    apply_element_options(g, p, smax)?;

    // points: chain ends shared, interior points per chain
    let mut end_points: HashMap<(i64, i64), i32> = HashMap::new();
    let key = |q: [f64; 2]| ((q[0] * 1e9).round() as i64, (q[1] * 1e9).round() as i64);
    let mut chain_lines: Vec<Vec<i32>> = Vec::with_capacity(geom.chains.len());
    let used_chain: Vec<bool> = {
        let mut u = vec![false; geom.chains.len()];
        for r in &geom.regions {
            for f in &r.faces {
                for &(c, _) in f.outer.iter().chain(f.holes.iter().flatten()) {
                    u[c] = true;
                }
            }
        }
        u
    };
    for (ci, c) in geom.chains.iter().enumerate() {
        if !used_chain[ci] {
            chain_lines.push(Vec::new());
            continue;
        }
        let n = c.points.len();
        let mut ids = Vec::with_capacity(n);
        for (k, q) in c.points.iter().enumerate() {
            let is_end = k == 0 || k == n - 1;
            if is_end {
                let id = match end_points.get(&key(*q)) {
                    Some(&id) => id,
                    None => {
                        let id = g.geo_point(q[0], q[1], 0.0, 0.0)?;
                        end_points.insert(key(*q), id);
                        id
                    }
                };
                ids.push(id);
            } else {
                ids.push(g.geo_point(q[0], q[1], 0.0, 0.0)?);
            }
        }
        let mut lines = Vec::with_capacity(n - 1);
        for w in ids.windows(2) {
            if w[0] != w[1] {
                lines.push(g.geo_line(w[0], w[1])?);
            }
        }
        chain_lines.push(lines);
    }
    let oriented = |c: usize, rev: bool| -> Vec<i32> {
        if rev {
            chain_lines[c].iter().rev().map(|&l| -l).collect()
        } else {
            chain_lines[c].clone()
        }
    };
    let mut region_surfaces: Vec<(String, RegionRole, Vec<i32>)> = Vec::new();
    for r in &geom.regions {
        let mut surfs = Vec::new();
        for f in &r.faces {
            let outer: Vec<i32> = f.outer.iter().flat_map(|&(c, rev)| oriented(c, rev)).collect();
            let mut loops = vec![g.geo_curve_loop(&outer)?];
            for h in &f.holes {
                let hl: Vec<i32> = h.iter().flat_map(|&(c, rev)| oriented(c, rev)).collect();
                loops.push(g.geo_curve_loop(&hl)?);
            }
            surfs.push(g.geo_plane_surface(&loops)?);
        }
        region_surfaces.push((r.name.clone(), r.role, surfs));
    }
    g.geo_sync()?;
    // mesh each chain as one curve regardless of its polyline points
    for lines in &chain_lines {
        if lines.len() > 1 {
            g.set_compound(1, &lines.iter().map(|l| l.abs()).collect::<Vec<_>>()).ok();
        }
    }
    // patches -> curves
    let mut patch_curves: HashMap<String, Vec<i32>> = HashMap::new();
    for (ci, c) in geom.chains.iter().enumerate() {
        if c.patch == u32::MAX || !used_chain[ci] {
            continue;
        }
        let name = geom.patches[c.patch as usize].name.clone();
        patch_curves.entry(name).or_default().extend(chain_lines[ci].iter().map(|l| l.abs()));
    }
    let wall_curves: Vec<i32> = geom
        .chains
        .iter()
        .enumerate()
        .filter(|(ci, c)| used_chain[*ci] && c.patch != u32::MAX && geom.patches[c.patch as usize].kind == PatchKind::Wall)
        .flat_map(|(ci, _)| chain_lines[ci].iter().map(|l| l.abs()))
        .collect();
    // refine near obstacles (walls not on the image border)
    let obstacle_curves: Vec<i32> = geom
        .chains
        .iter()
        .enumerate()
        .filter(|(ci, c)| {
            used_chain[*ci]
                && c.left != image2d::OUTSIDE
                && c.right != image2d::OUTSIDE
                && c.patch != u32::MAX
        })
        .flat_map(|(ci, _)| chain_lines[ci].iter().map(|l| l.abs()))
        .collect();
    size_fields(g, p, &[], &obstacle_curves, s, smax, len, &patch_curves, 2)?;

    let bl = &p.mesh.boundary_layer;
    let fem = p.physics.application == Application::Fem;
    if bl.enabled && !fem {
        let curves: Vec<i32> = if bl.patches.is_empty() {
            obstacle_curves.iter().copied().filter(|c| wall_curves.contains(c)).collect()
        } else {
            bl.patches.iter().filter_map(|n| patch_curves.get(n)).flatten().copied().collect()
        };
        if !curves.is_empty() {
            let first = if bl.first_height > 0.0 {
                bl.first_height
            } else {
                let l = if p.physics.flow.length > 0.0 { p.physics.flow.length } else { len / 4.0 };
                first_cell_height(p.physics.flow.yplus, p.physics.flow.velocity, l, p.physics.flow.nu).0
            };
            let f = g.field_add("BoundaryLayer")?;
            g.field_numbers(f, "CurvesList", &curves.iter().map(|&c| c as f64).collect::<Vec<_>>())?;
            g.field_number(f, "Size", first)?;
            g.field_number(f, "Ratio", bl.growth)?;
            g.field_number(f, "Thickness", bl.total(first))?;
            g.field_number(f, "Quads", 1.0)?;
            g.field_boundary_layer(f)?;
            cx.log(format!("2D boundary layer: first cell {first:.3e} m, {} layers", bl.layers));
        } else {
            cx.warn("boundary layer requested but there are no wall curves around obstacles");
        }
    }
    cx.stage("mesh 2D", 0.3);
    g.generate(2)?;
    finish_mesh(g, cx, 2)?;
    cx.flush_gmsh(g);
    for (name, _, surfs) in &region_surfaces {
        if !surfs.is_empty() {
            g.add_physical_group(2, surfs, name)?;
        }
    }
    let mut kinds = HashMap::new();
    let mut names: Vec<&String> = patch_curves.keys().collect();
    names.sort();
    for n in names {
        g.add_physical_group(1, &patch_curves[n], n)?;
        if let Some(pt) = geom.patches.iter().find(|q| q.name == *n) {
            kinds.insert(n.clone(), pt.kind);
        }
    }
    extract_mesh(g, 2, &kinds, true)
}

/// Inspect a surface for the GUI: check, repair preview and segments.
pub fn segments_for(tm: &TriMesh, s: &PatchSettings) -> (Vec<u32>, Vec<SegmentInfo>) {
    let seg = tm.segment_by_feature_angle(s.feature_angle_deg, s.respect_file_groups);
    let info = segment_infos(tm, &seg);
    (seg, info)
}

pub fn default_output(project_file: Option<&Path>, p: &Project) -> PathBuf {
    p.resolve(project_file, &p.export.output_dir)
}

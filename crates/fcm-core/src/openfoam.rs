//! OpenFOAM polyMesh writer with checkMesh-style quality figures.
//!
//! Faces are built from the cells, matched in a sorted list, oriented from
//! owner to neighbour geometrically, and ordered upper-triangular as OpenFOAM
//! requires. Boundary faces are matched to patches from the boundary
//! elements; anything left over goes to `defaultFaces`. Several regions are
//! written as separate meshes (`constant/<region>/polyMesh`) with
//! `mappedWall` interface patches, the layout `splitMeshRegions` produces.

use crate::project::PatchKind;
use crate::volmesh::VolumeMesh;
use anyhow::{bail, Context, Result};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct FoamReport {
    pub region: String,
    pub path: String,
    pub points: usize,
    pub faces: usize,
    pub internal_faces: usize,
    pub cells: usize,
    /// (name, type, faces)
    pub patches: Vec<(String, String, usize)>,
    pub max_non_orthogonality_deg: f64,
    pub avg_non_orthogonality_deg: f64,
    pub non_ortho_over_70: usize,
    pub min_volume: f64,
    pub total_volume: f64,
    pub negative_volumes: usize,
    /// max |sum of outward face area vectors| / sum |area| over cells
    pub max_open_cell: f64,
    pub default_faces: usize,
}

impl FoamReport {
    pub fn ok(&self) -> bool {
        self.negative_volumes == 0 && self.max_open_cell < 1e-6 && self.default_faces == 0
    }
}

type V3 = [f64; 3];

#[inline]
fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
#[inline]
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
#[inline]
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
#[inline]
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
#[inline]
fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
#[inline]
fn norm(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// Area vector (sum of triangle fan normals / 2) and centroid of a polygon.
fn face_geometry(pts: &[V3], face: &[u32]) -> (V3, V3) {
    let n = face.len();
    let mut c = [0.0; 3];
    for &i in face {
        c = add(c, pts[i as usize]);
    }
    c = scale(c, 1.0 / n as f64);
    let mut s = [0.0; 3];
    for k in 0..n {
        let a = pts[face[k] as usize];
        let b = pts[face[(k + 1) % n] as usize];
        s = add(s, cross(sub(a, c), sub(b, c)));
    }
    (scale(s, 0.5), c)
}

#[inline]
fn face_key(f: &[u32]) -> [u32; 4] {
    let mut k = [u32::MAX; 4];
    k[..f.len()].copy_from_slice(f);
    k.sort_unstable();
    k
}

struct PolyMesh {
    points: Vec<V3>,
    faces: Vec<Vec<u32>>,
    owner: Vec<u32>,
    neighbour: Vec<u32>,
    /// (name, foam type, extra dictionary lines, start, count)
    patches: Vec<(String, String, String, usize, usize)>,
    n_cells: usize,
}

/// Write `constant/polyMesh` (one region) or `constant/<region>/polyMesh`
/// (several regions) below `case_dir`.
pub fn write_openfoam(mesh: &VolumeMesh, case_dir: &Path) -> Result<Vec<FoamReport>> {
    if mesh.dim != 3 {
        bail!("OpenFOAM needs a 3D mesh; extrude planar meshes by one cell first");
    }
    let regions_used: Vec<u16> = {
        let mut r: Vec<u16> = mesh.cell_region.clone();
        r.sort_unstable();
        r.dedup();
        r
    };
    let multi = regions_used.len() > 1;
    let mut reports = Vec::new();
    for &r in &regions_used {
        let mut rname = mesh.regions.get(r as usize).cloned().unwrap_or_else(|| format!("region_{}", r + 1));
        if rname == "region0" {
            // OpenFOAM reserves "region0" for the default mesh
            rname = "region_0".into();
        }
        let dir = if multi {
            case_dir.join("constant").join(&rname).join("polyMesh")
        } else {
            case_dir.join("constant").join("polyMesh")
        };
        let cells: Vec<usize> = (0..mesh.n_cells()).filter(|&c| mesh.cell_region[c] == r).collect();
        let (pm, mut rep) = build_polymesh(mesh, &cells, multi.then_some(r))?;
        write_polymesh(&pm, &dir)?;
        rep.region = rname;
        rep.path = dir.display().to_string();
        reports.push(rep);
    }
    if multi {
        write_region_properties(mesh, &regions_used, case_dir)?;
    }
    Ok(reports)
}

fn build_polymesh(mesh: &VolumeMesh, cells: &[usize], region: Option<u16>) -> Result<(PolyMesh, FoamReport)> {
    // renumber points used by these cells
    let mut pmap = vec![u32::MAX; mesh.points.len()];
    let mut points: Vec<V3> = Vec::new();
    for &c in cells {
        let t = mesh.cell_type[c];
        if t.dim() != 3 {
            bail!("cell {c} is not a volume element");
        }
        for &n in &mesh.cell(c)[..t.corners()] {
            if pmap[n as usize] == u32::MAX {
                pmap[n as usize] = points.len() as u32;
                points.push(mesh.points[n as usize]);
            }
        }
    }
    let n_cells = cells.len();
    // cell corner lists (renumbered) and centroids
    let corners: Vec<Vec<u32>> = cells
        .iter()
        .map(|&c| {
            let t = mesh.cell_type[c];
            mesh.cell(c)[..t.corners()].iter().map(|&n| pmap[n as usize]).collect()
        })
        .collect();
    let centres: Vec<V3> = corners
        .par_iter()
        .map(|cn| {
            let mut s = [0.0; 3];
            for &i in cn {
                s = add(s, points[i as usize]);
            }
            scale(s, 1.0 / cn.len() as f64)
        })
        .collect();

    // all cell faces: (key, cell, local face)
    let mut all: Vec<([u32; 4], u32, u8)> = Vec::new();
    for (ci, &c) in cells.iter().enumerate() {
        let t = mesh.cell_type[c];
        for (lf, cyc) in t.face_cycles().iter().enumerate() {
            let f: Vec<u32> = cyc.iter().map(|&k| corners[ci][k]).collect();
            all.push((face_key(&f), ci as u32, lf as u8));
        }
    }
    all.par_sort_unstable_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));

    let cyc_of = |ci: u32, lf: u8| -> Vec<u32> {
        let t = mesh.cell_type[cells[ci as usize]];
        t.face_cycles()[lf as usize].iter().map(|&k| corners[ci as usize][k]).collect()
    };
    // orient so the area vector points away from `from` cell centre
    let oriented = |mut f: Vec<u32>, from: u32| -> Vec<u32> {
        let (s, c) = face_geometry(&points, &f);
        if dot(s, sub(c, centres[from as usize])) < 0.0 {
            f.reverse();
        }
        f
    };

    let mut internal: Vec<(u32, u32, Vec<u32>)> = Vec::new();
    let mut boundary: Vec<(u32, Vec<u32>, [u32; 4])> = Vec::new();
    let mut i = 0;
    while i < all.len() {
        let mut j = i + 1;
        while j < all.len() && all[j].0 == all[i].0 {
            j += 1;
        }
        match j - i {
            1 => boundary.push((all[i].1, oriented(cyc_of(all[i].1, all[i].2), all[i].1), all[i].0)),
            2 => {
                let (a, b) = (all[i].1, all[i + 1].1);
                let (own, nei, lf) = if a < b { (a, b, all[i].2) } else { (b, a, all[i + 1].2) };
                internal.push((own, nei, oriented(cyc_of(own, lf), own)));
            }
            n => bail!("non-manifold mesh: a face is shared by {n} cells"),
        }
        i = j;
    }
    internal.par_sort_unstable_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));

    // boundary face -> patch, from the mesh boundary elements
    let mut patch_of: HashMap<[u32; 4], u16> = HashMap::with_capacity(mesh.n_faces());
    for f in 0..mesh.n_faces() {
        let t = mesh.face_type[f];
        let nodes: Vec<u32> = mesh.face(f)[..t.corners()].iter().map(|&n| pmap[n as usize]).collect();
        if nodes.iter().any(|&n| n == u32::MAX) {
            continue; // face belongs to another region
        }
        patch_of.insert(face_key(&nodes), mesh.face_patch[f]);
    }
    // cell -> original region for interface naming
    let mut cell_global: HashMap<[u32; 4], u16> = HashMap::new();
    if region.is_some() {
        // faces of cells in other regions, keyed in this region's numbering
        for c in 0..mesh.n_cells() {
            if Some(mesh.cell_region[c]) == region {
                continue;
            }
            let t = mesh.cell_type[c];
            for cyc in t.face_cycles() {
                let f: Vec<u32> = cyc.iter().map(|&k| mesh.cell(c)[k]).map(|n| pmap[n as usize]).collect();
                if f.iter().all(|&n| n != u32::MAX) {
                    cell_global.insert(face_key(&f), mesh.cell_region[c]);
                }
            }
        }
    }

    // group boundary faces: patches in mesh order, then interfaces, then default
    #[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Hash)]
    enum Slot {
        Patch(u16),
        Interface(u16),
        Default,
    }
    let mut slotted: Vec<(Slot, u32, Vec<u32>)> = boundary
        .into_iter()
        .map(|(c, f, key)| {
            let slot = if let Some(&other) = cell_global.get(&key) {
                Slot::Interface(other)
            } else if let Some(&p) = patch_of.get(&key) {
                Slot::Patch(p)
            } else {
                Slot::Default
            };
            (slot, c, f)
        })
        .collect();
    slotted.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));

    let n_internal = internal.len();
    let mut faces: Vec<Vec<u32>> = Vec::with_capacity(n_internal + slotted.len());
    let mut owner: Vec<u32> = Vec::with_capacity(faces.capacity());
    let mut neighbour: Vec<u32> = Vec::with_capacity(n_internal);
    for (o, n, f) in internal {
        faces.push(f);
        owner.push(o);
        neighbour.push(n);
    }
    let rname = |r: u16| mesh.regions.get(r as usize).cloned().unwrap_or_else(|| format!("region{r}"));
    let mut patches = Vec::new();
    let mut default_faces = 0;
    let mut iter = slotted.into_iter().peekable();
    while let Some((slot, c, f)) = iter.next() {
        let start = faces.len();
        faces.push(f);
        owner.push(c);
        while iter.peek().map_or(false, |nx| nx.0 == slot) {
            let (_, c, f) = iter.next().unwrap();
            faces.push(f);
            owner.push(c);
        }
        let count = faces.len() - start;
        let (name, ty, extra) = match slot {
            Slot::Patch(p) => {
                let pt = &mesh.patches[p as usize];
                let extra = match pt.kind {
                    PatchKind::Wall | PatchKind::Interface => "        inGroups        1(wall);\n".to_string(),
                    PatchKind::Symmetry => "        inGroups        1(symmetryPlane);\n".to_string(),
                    PatchKind::Empty => "        inGroups        1(empty);\n".to_string(),
                    _ => String::new(),
                };
                (pt.name.clone(), pt.kind.openfoam_type().to_string(), extra)
            }
            Slot::Interface(other) => {
                let me = rname(region.unwrap_or(0));
                let them = rname(other);
                (
                    format!("{me}_to_{them}"),
                    "mappedWall".to_string(),
                    format!(
                        "        inGroups        1(wall);\n        sampleMode      nearestPatchFace;\n        sampleRegion    {them};\n        samplePatch     {them}_to_{me};\n"
                    ),
                )
            }
            Slot::Default => {
                default_faces += count;
                ("defaultFaces".to_string(), "wall".to_string(), "        inGroups        1(wall);\n".to_string())
            }
        };
        patches.push((name, ty, extra, start, count));
    }

    // checkMesh-style figures
    let mut vol = vec![0.0f64; n_cells];
    let mut sum_s = vec![[0.0f64; 3]; n_cells];
    let mut sum_abs = vec![0.0f64; n_cells];
    let mut max_no: f64 = 0.0;
    let mut sum_no = 0.0;
    let mut over70 = 0;
    for (fi, f) in faces.iter().enumerate() {
        let (s, c) = face_geometry(&points, f);
        let a = norm(s);
        let o = owner[fi] as usize;
        vol[o] += dot(c, s) / 3.0;
        sum_s[o] = add(sum_s[o], s);
        sum_abs[o] += a;
        if fi < n_internal {
            let n = neighbour[fi] as usize;
            vol[n] -= dot(c, s) / 3.0;
            sum_s[n] = sub(sum_s[n], s);
            sum_abs[n] += a;
            let d = sub(centres[n], centres[o]);
            let cosang = (dot(s, d) / (a * norm(d)).max(1e-300)).clamp(-1.0, 1.0);
            let ang = cosang.acos().to_degrees();
            max_no = max_no.max(ang);
            sum_no += ang;
            if ang > 70.0 {
                over70 += 1;
            }
        }
    }
    let max_open = (0..n_cells).map(|c| norm(sum_s[c]) / sum_abs[c].max(1e-300)).fold(0.0, f64::max);
    let report = FoamReport {
        region: String::new(),
        path: String::new(),
        points: points.len(),
        faces: faces.len(),
        internal_faces: n_internal,
        cells: n_cells,
        patches: patches.iter().map(|p| (p.0.clone(), p.1.clone(), p.4)).collect(),
        max_non_orthogonality_deg: max_no,
        avg_non_orthogonality_deg: if n_internal > 0 { sum_no / n_internal as f64 } else { 0.0 },
        non_ortho_over_70: over70,
        min_volume: vol.iter().copied().fold(f64::INFINITY, f64::min),
        total_volume: vol.iter().sum(),
        negative_volumes: vol.iter().filter(|&&v| v <= 0.0).count(),
        max_open_cell: max_open,
        default_faces,
    };
    Ok((PolyMesh { points, faces, owner, neighbour, patches, n_cells }, report))
}

fn header(class: &str, object: &str, note: Option<&str>) -> String {
    let mut s = String::new();
    s.push_str("/*--------------------------------*- C++ -*----------------------------------*\\\n");
    s.push_str("  Written by FreeCFD Mesher (https://github.com/dzky23/freecfd-mesher)\n");
    s.push_str("\\*---------------------------------------------------------------------------*/\n");
    s.push_str("FoamFile\n{\n    version     2.0;\n    format      ascii;\n");
    let _ = writeln!(s, "    class       {class};");
    if let Some(n) = note {
        let _ = writeln!(s, "    note        \"{n}\";");
    }
    s.push_str("    location    \"constant/polyMesh\";\n");
    let _ = writeln!(s, "    object      {object};\n}}\n// * * * * * * * * * * * * * * * * * * * * * * * * * * * * * * * * * * * * //\n");
    s
}

fn write_polymesh(pm: &PolyMesh, dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    let note = format!(
        "nPoints:{} nCells:{} nFaces:{} nInternalFaces:{}",
        pm.points.len(),
        pm.n_cells,
        pm.faces.len(),
        pm.neighbour.len()
    );
    let open = |name: &str| -> Result<std::io::BufWriter<std::fs::File>> {
        Ok(std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(dir.join(name))?))
    };
    {
        let mut f = open("points")?;
        f.write_all(header("vectorField", "points", None).as_bytes())?;
        writeln!(f, "{}\n(", pm.points.len())?;
        for p in &pm.points {
            writeln!(f, "({:.12e} {:.12e} {:.12e})", p[0], p[1], p[2])?;
        }
        writeln!(f, ")\n")?;
    }
    {
        let mut f = open("faces")?;
        f.write_all(header("faceList", "faces", None).as_bytes())?;
        writeln!(f, "{}\n(", pm.faces.len())?;
        let mut line = String::new();
        for face in &pm.faces {
            line.clear();
            let _ = write!(line, "{}(", face.len());
            for (k, n) in face.iter().enumerate() {
                if k > 0 {
                    line.push(' ');
                }
                let _ = write!(line, "{n}");
            }
            line.push_str(")\n");
            f.write_all(line.as_bytes())?;
        }
        writeln!(f, ")\n")?;
    }
    for (name, data) in [("owner", &pm.owner), ("neighbour", &pm.neighbour)] {
        let mut f = open(name)?;
        f.write_all(header("labelList", name, Some(&note)).as_bytes())?;
        writeln!(f, "{}\n(", data.len())?;
        for v in data.iter() {
            writeln!(f, "{v}")?;
        }
        writeln!(f, ")\n")?;
    }
    {
        let mut f = open("boundary")?;
        f.write_all(header("polyBoundaryMesh", "boundary", None).as_bytes())?;
        writeln!(f, "{}\n(", pm.patches.len())?;
        for (name, ty, extra, start, count) in &pm.patches {
            writeln!(f, "    {name}\n    {{\n        type            {ty};\n{extra}        nFaces          {count};\n        startFace       {start};\n    }}")?;
        }
        writeln!(f, ")\n")?;
    }
    Ok(())
}

fn write_region_properties(mesh: &VolumeMesh, regions: &[u16], case_dir: &Path) -> Result<()> {
    let (mut fluids, mut solids) = (Vec::new(), Vec::new());
    for &r in regions {
        let n = mesh.regions.get(r as usize).cloned().unwrap_or_else(|| format!("region{r}"));
        if n.to_lowercase().contains("solid") {
            solids.push(n)
        } else {
            fluids.push(n)
        }
    }
    let mut s = header("dictionary", "regionProperties", None).replace("\"constant/polyMesh\"", "\"constant\"");
    let _ = writeln!(s, "regions\n(\n    fluid       ({})\n    solid       ({})\n);", fluids.join(" "), solids.join(" "));
    let dir = case_dir.join("constant");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("regionProperties"), s)?;
    Ok(())
}

/// Where the polyMesh of a case lives.
pub fn polymesh_dirs(case_dir: &Path, reports: &[FoamReport]) -> Vec<PathBuf> {
    reports.iter().map(|r| PathBuf::from(&r.path)).filter(|p| p.starts_with(case_dir)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patches::Patch;
    use crate::volmesh::{CellType, VolumeMesh};

    /// Two hexes side by side, split into regions optionally.
    fn two_hex(regions: bool) -> VolumeMesh {
        let mut m = VolumeMesh::new(3);
        // points: index = x*4 + y*2 + z
        for x in 0..3 {
            for y in 0..2 {
                for z in 0..2 {
                    m.points.push([x as f64, y as f64, z as f64]);
                }
            }
        }
        let id = |x: u32, y: u32, z: u32| x * 4 + y * 2 + z;
        for x in 0..2u32 {
            // gmsh hex ordering: bottom (z=0) 0,1,2,3 counter-clockwise, then top
            let n = [
                id(x, 0, 0),
                id(x + 1, 0, 0),
                id(x + 1, 1, 0),
                id(x, 1, 0),
                id(x, 0, 1),
                id(x + 1, 0, 1),
                id(x + 1, 1, 1),
                id(x, 1, 1),
            ];
            m.push_cell(CellType::Hex8, &n, if regions { x as u16 } else { 0 });
        }
        m.regions = vec!["fluid".into(), "solid".into()];
        m.patches = vec![
            Patch { name: "inlet".into(), kind: PatchKind::Inlet },
            Patch { name: "walls".into(), kind: PatchKind::Wall },
        ];
        m.push_face(CellType::Quad4, &[id(0, 0, 0), id(0, 1, 0), id(0, 1, 1), id(0, 0, 1)], 0);
        // the rest of the outer faces as walls
        let quads: Vec<[u32; 4]> = vec![
            [id(2, 0, 0), id(2, 1, 0), id(2, 1, 1), id(2, 0, 1)],
            [id(0, 0, 0), id(1, 0, 0), id(1, 0, 1), id(0, 0, 1)],
            [id(1, 0, 0), id(2, 0, 0), id(2, 0, 1), id(1, 0, 1)],
            [id(0, 1, 0), id(1, 1, 0), id(1, 1, 1), id(0, 1, 1)],
            [id(1, 1, 0), id(2, 1, 0), id(2, 1, 1), id(1, 1, 1)],
            [id(0, 0, 0), id(1, 0, 0), id(1, 1, 0), id(0, 1, 0)],
            [id(1, 0, 0), id(2, 0, 0), id(2, 1, 0), id(1, 1, 0)],
            [id(0, 0, 1), id(1, 0, 1), id(1, 1, 1), id(0, 1, 1)],
            [id(1, 0, 1), id(2, 0, 1), id(2, 1, 1), id(1, 1, 1)],
        ];
        for q in quads {
            m.push_face(CellType::Quad4, &q, 1);
        }
        m
    }

    #[test]
    fn two_hexes_single_region() {
        let m = two_hex(false);
        let dir = tempfile::tempdir().unwrap();
        let r = write_openfoam(&m, dir.path()).unwrap();
        assert_eq!(r.len(), 1);
        let r = &r[0];
        assert_eq!(r.cells, 2);
        assert_eq!(r.internal_faces, 1);
        assert_eq!(r.faces, 11);
        assert_eq!(r.default_faces, 0);
        assert!((r.total_volume - 2.0).abs() < 1e-12, "{r:?}");
        assert!(r.max_open_cell < 1e-12);
        assert!(r.max_non_orthogonality_deg < 1e-6);
        assert!(r.ok());
        let owner = std::fs::read_to_string(dir.path().join("constant/polyMesh/owner")).unwrap();
        assert!(owner.contains("nPoints:12 nCells:2 nFaces:11 nInternalFaces:1"));
        let b = std::fs::read_to_string(dir.path().join("constant/polyMesh/boundary")).unwrap();
        assert!(b.contains("inlet") && b.contains("type            patch;") && b.contains("nFaces          1;"));
    }

    #[test]
    fn two_regions_get_mapped_interfaces() {
        let m = two_hex(true);
        let dir = tempfile::tempdir().unwrap();
        let r = write_openfoam(&m, dir.path()).unwrap();
        assert_eq!(r.len(), 2);
        for rep in &r {
            assert_eq!(rep.cells, 1);
            assert_eq!(rep.default_faces, 0, "{rep:?}");
            assert!(rep.patches.iter().any(|p| p.1 == "mappedWall"));
            assert!((rep.total_volume - 1.0).abs() < 1e-12);
        }
        assert!(dir.path().join("constant/solid/polyMesh/boundary").exists());
        assert!(dir.path().join("constant/regionProperties").exists());
    }
}

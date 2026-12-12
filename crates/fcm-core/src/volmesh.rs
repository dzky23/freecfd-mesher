//! Solver-neutral mesh container filled from Gmsh, plus our own writers that
//! need it: VTU and the compact preview file the GUI reads.

use crate::patches::Patch;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::Path;

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CellType {
    Line2 = 1,
    Tri3 = 2,
    Quad4 = 3,
    Tet4 = 4,
    Hex8 = 5,
    Prism6 = 6,
    Pyramid5 = 7,
    Line3 = 8,
    Tri6 = 9,
    Quad9 = 10,
    Tet10 = 11,
    Hex27 = 12,
    Prism18 = 13,
    Pyramid14 = 14,
    Quad8 = 16,
    Hex20 = 17,
    Prism15 = 18,
    Pyramid13 = 19,
}

impl CellType {
    /// From the Gmsh element type number.
    pub fn from_gmsh(t: i32) -> Option<Self> {
        use CellType::*;
        Some(match t {
            1 => Line2,
            2 => Tri3,
            3 => Quad4,
            4 => Tet4,
            5 => Hex8,
            6 => Prism6,
            7 => Pyramid5,
            8 => Line3,
            9 => Tri6,
            10 => Quad9,
            11 => Tet10,
            12 => Hex27,
            13 => Prism18,
            14 => Pyramid14,
            16 => Quad8,
            17 => Hex20,
            18 => Prism15,
            19 => Pyramid13,
            _ => return None,
        })
    }
    pub fn from_u8(v: u8) -> Option<Self> {
        Self::from_gmsh(v as i32)
    }
    pub fn gmsh_id(&self) -> i32 {
        *self as u8 as i32
    }
    pub fn nodes(&self) -> usize {
        use CellType::*;
        match self {
            Line2 => 2,
            Tri3 => 3,
            Quad4 => 4,
            Tet4 => 4,
            Hex8 => 8,
            Prism6 => 6,
            Pyramid5 => 5,
            Line3 => 3,
            Tri6 => 6,
            Quad9 => 9,
            Tet10 => 10,
            Hex27 => 27,
            Prism18 => 18,
            Pyramid14 => 14,
            Quad8 => 8,
            Hex20 => 20,
            Prism15 => 15,
            Pyramid13 => 13,
        }
    }
    /// The linear element with the same shape.
    pub fn linear(&self) -> CellType {
        use CellType::*;
        match self {
            Line2 | Line3 => Line2,
            Tri3 | Tri6 => Tri3,
            Quad4 | Quad8 | Quad9 => Quad4,
            Tet4 | Tet10 => Tet4,
            Hex8 | Hex20 | Hex27 => Hex8,
            Prism6 | Prism15 | Prism18 => Prism6,
            Pyramid5 | Pyramid13 | Pyramid14 => Pyramid5,
        }
    }
    pub fn corners(&self) -> usize {
        self.linear().nodes()
    }
    pub fn dim(&self) -> u8 {
        use CellType::*;
        match self.linear() {
            Line2 => 1,
            Tri3 | Quad4 => 2,
            _ => 3,
        }
    }
    pub fn is_high_order(&self) -> bool {
        self.linear() != *self
    }
    pub fn name(&self) -> &'static str {
        use CellType::*;
        match self.linear() {
            Line2 => "line",
            Tri3 => "triangle",
            Quad4 => "quadrilateral",
            Tet4 => "tetrahedron",
            Hex8 => "hexahedron",
            Prism6 => "prism",
            _ => "pyramid",
        }
    }
    /// Corner-node cycles of the faces of a linear 3D cell (Gmsh ordering).
    /// Orientation is not guaranteed; writers orient faces geometrically.
    pub fn face_cycles(&self) -> &'static [&'static [usize]] {
        use CellType::*;
        match self.linear() {
            Tet4 => &[&[0, 2, 1], &[0, 1, 3], &[0, 3, 2], &[1, 2, 3]],
            Hex8 => &[&[0, 3, 2, 1], &[4, 5, 6, 7], &[0, 1, 5, 4], &[1, 2, 6, 5], &[2, 3, 7, 6], &[3, 0, 4, 7]],
            Prism6 => &[&[0, 2, 1], &[3, 4, 5], &[0, 1, 4, 3], &[1, 2, 5, 4], &[2, 0, 3, 5]],
            Pyramid5 => &[&[0, 3, 2, 1], &[0, 1, 4], &[1, 2, 4], &[2, 3, 4], &[3, 0, 4]],
            Tri3 => &[&[0, 1], &[1, 2], &[2, 0]],
            Quad4 => &[&[0, 1], &[1, 2], &[2, 3], &[3, 0]],
            Line2 => &[],
            _ => &[],
        }
    }
    /// VTK cell type id and the Gmsh-to-VTK node permutation.
    pub fn vtk(&self) -> (u8, Option<&'static [usize]>) {
        use CellType::*;
        match self {
            Line2 => (3, None),
            Tri3 => (5, None),
            Quad4 => (9, None),
            Tet4 => (10, None),
            Hex8 => (12, None),
            Prism6 => (13, None),
            Pyramid5 => (14, None),
            Line3 => (21, None),
            Tri6 => (22, None),
            Quad8 => (23, None),
            Tet10 => (24, Some(&[0, 1, 2, 3, 4, 5, 6, 7, 9, 8])),
            // other high-order types are written with their corners only
            _ => (self.linear().vtk().0, None),
        }
    }
}

/// A mesh as solver writers need it: cells of the top dimension with a region
/// id, and boundary elements one dimension lower with a patch id.
#[derive(Clone, Debug, Default)]
pub struct VolumeMesh {
    /// 2 for planar meshes, 3 for volume meshes (surface meshes use 2 as well)
    pub dim: u8,
    pub points: Vec<[f64; 3]>,
    pub cell_type: Vec<CellType>,
    pub cell_offsets: Vec<u64>,
    pub cell_nodes: Vec<u32>,
    pub cell_region: Vec<u16>,
    pub regions: Vec<String>,
    pub face_type: Vec<CellType>,
    pub face_offsets: Vec<u64>,
    pub face_nodes: Vec<u32>,
    pub face_patch: Vec<u16>,
    pub patches: Vec<Patch>,
    /// per-cell quality (Gmsh scaled Jacobian minSJ, 1 = ideal, <= 0 = invalid); may be empty
    pub cell_quality: Vec<f32>,
}

impl VolumeMesh {
    pub fn new(dim: u8) -> Self {
        Self { dim, cell_offsets: vec![0], face_offsets: vec![0], ..Default::default() }
    }
    pub fn n_cells(&self) -> usize {
        self.cell_type.len()
    }
    pub fn n_faces(&self) -> usize {
        self.face_type.len()
    }
    #[inline]
    pub fn cell(&self, c: usize) -> &[u32] {
        &self.cell_nodes[self.cell_offsets[c] as usize..self.cell_offsets[c + 1] as usize]
    }
    #[inline]
    pub fn face(&self, f: usize) -> &[u32] {
        &self.face_nodes[self.face_offsets[f] as usize..self.face_offsets[f + 1] as usize]
    }
    pub fn push_cell(&mut self, t: CellType, nodes: &[u32], region: u16) {
        self.cell_type.push(t);
        self.cell_nodes.extend_from_slice(nodes);
        self.cell_offsets.push(self.cell_nodes.len() as u64);
        self.cell_region.push(region);
    }
    pub fn push_face(&mut self, t: CellType, nodes: &[u32], patch: u16) {
        self.face_type.push(t);
        self.face_nodes.extend_from_slice(nodes);
        self.face_offsets.push(self.face_nodes.len() as u64);
        self.face_patch.push(patch);
    }
    pub fn is_high_order(&self) -> bool {
        self.cell_type.iter().any(|t| t.is_high_order())
    }

    /// Count of cells per type name.
    pub fn type_counts(&self) -> Vec<(String, usize)> {
        let mut m: std::collections::BTreeMap<String, usize> = Default::default();
        for t in &self.cell_type {
            let n = if t.is_high_order() { format!("{} (order 2)", t.name()) } else { t.name().to_string() };
            *m.entry(n).or_default() += 1;
        }
        m.into_iter().collect()
    }

    pub fn stats(&self) -> MeshStats {
        let q: Vec<f32> = self.cell_quality.iter().copied().filter(|q| q.is_finite()).collect();
        let mut hist = vec![0usize; 10];
        for &v in &q {
            let b = ((v.clamp(0.0, 0.999_999)) * 10.0) as usize;
            hist[b] += 1;
        }
        let mut patch_faces = vec![0usize; self.patches.len()];
        for &p in &self.face_patch {
            if let Some(c) = patch_faces.get_mut(p as usize) {
                *c += 1;
            }
        }
        MeshStats {
            dim: self.dim,
            points: self.points.len(),
            cells: self.n_cells(),
            boundary_faces: self.n_faces(),
            cell_types: self.type_counts(),
            regions: self.regions.clone(),
            patches: self.patches.iter().zip(patch_faces).map(|(p, n)| (p.name.clone(), p.kind.as_str().into(), n)).collect(),
            quality_min: q.iter().copied().fold(f32::INFINITY, f32::min).min(1.0),
            quality_mean: if q.is_empty() { 0.0 } else { q.iter().sum::<f32>() / q.len() as f32 },
            quality_histogram: hist,
            invalid_cells: q.iter().filter(|&&v| v <= 0.0).count(),
            poor_cells: q.iter().filter(|&&v| v > 0.0 && v < 0.1).count(),
        }
    }

    /// Turn a planar mesh (z = 0) into one layer of prisms/hexes of the given
    /// thickness, with front and back faces in an `empty` patch, as OpenFOAM
    /// expects for 2D cases. Only corner nodes are used.
    pub fn extrude_planar(&self, thickness: f64) -> VolumeMesh {
        let np = self.points.len() as u32;
        let mut m = VolumeMesh::new(3);
        m.points = self.points.clone();
        for p in &self.points {
            m.points.push([p[0], p[1], p[2] + thickness]);
        }
        m.regions = self.regions.clone();
        m.patches = self.patches.clone();
        let fb = m.patches.len() as u16;
        m.patches.push(Patch { name: "frontAndBack".into(), kind: crate::project::PatchKind::Empty });
        for c in 0..self.n_cells() {
            let t = self.cell_type[c];
            let n = &self.cell(c)[..t.corners()];
            let top: Vec<u32> = n.iter().map(|&i| i + np).collect();
            let mut nodes = n.to_vec();
            nodes.extend_from_slice(&top);
            let ct = match t.linear() {
                CellType::Tri3 => CellType::Prism6,
                CellType::Quad4 => CellType::Hex8,
                _ => continue,
            };
            m.push_cell(ct, &nodes, self.cell_region[c]);
            m.push_face(t.linear(), n, fb);
            m.push_face(t.linear(), &top, fb);
        }
        for f in 0..self.n_faces() {
            let t = self.face_type[f];
            if t.linear() != CellType::Line2 {
                continue;
            }
            let n = self.face(f);
            m.push_face(CellType::Quad4, &[n[0], n[1], n[1] + np, n[0] + np], self.face_patch[f]);
        }
        m
    }

    /// Write a VTK XML unstructured grid with the cells and a second file
    /// `<stem>_boundary.vtu` with the boundary faces and patch ids.
    pub fn write_vtu(&self, path: &Path) -> Result<Vec<std::path::PathBuf>> {
        let mut written = vec![path.to_path_buf()];
        write_vtu_cells(
            path,
            &self.points,
            &self.cell_type,
            &self.cell_offsets,
            &self.cell_nodes,
            &[("region", self.cell_region.iter().map(|&r| r as i32).collect()), ("quality_x1000", self.quality_i32())],
        )?;
        if !self.face_type.is_empty() {
            let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("mesh");
            let bpath = path.with_file_name(format!("{stem}_boundary.vtu"));
            write_vtu_cells(
                &bpath,
                &self.points,
                &self.face_type,
                &self.face_offsets,
                &self.face_nodes,
                &[("patch", self.face_patch.iter().map(|&r| r as i32).collect())],
            )?;
            written.push(bpath);
        }
        Ok(written)
    }

    fn quality_i32(&self) -> Vec<i32> {
        if self.cell_quality.len() == self.n_cells() {
            self.cell_quality.iter().map(|q| (q * 1000.0).round() as i32).collect()
        } else {
            vec![0; self.n_cells()]
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MeshStats {
    pub dim: u8,
    pub points: usize,
    pub cells: usize,
    pub boundary_faces: usize,
    pub cell_types: Vec<(String, usize)>,
    pub regions: Vec<String>,
    /// (name, kind, face count)
    pub patches: Vec<(String, String, usize)>,
    pub quality_min: f32,
    pub quality_mean: f32,
    /// 10 bins over quality 0..1
    pub quality_histogram: Vec<usize>,
    pub invalid_cells: usize,
    pub poor_cells: usize,
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = ((b[0] as u32) << 16) | ((b[1] as u32) << 8) | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

fn vtk_array(name: &str, ty: &str, comps: usize, bytes: &[u8]) -> String {
    let mut payload = Vec::with_capacity(bytes.len() + 8);
    payload.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
    payload.extend_from_slice(bytes);
    format!(
        "<DataArray type=\"{ty}\" Name=\"{name}\" NumberOfComponents=\"{comps}\" format=\"binary\">{}</DataArray>\n",
        base64(&payload)
    )
}

fn write_vtu_cells(
    path: &Path,
    points: &[[f64; 3]],
    types: &[CellType],
    offsets: &[u64],
    nodes: &[u32],
    cell_data: &[(&str, Vec<i32>)],
) -> Result<()> {
    // only points used by these cells, to keep boundary files small
    let mut map = vec![u32::MAX; points.len()];
    let mut pts: Vec<u8> = Vec::new();
    let mut np = 0u32;
    let mut conn: Vec<u8> = Vec::with_capacity(nodes.len() * 8);
    let mut offs: Vec<u8> = Vec::with_capacity(types.len() * 8);
    let mut tys: Vec<u8> = Vec::with_capacity(types.len());
    let mut acc = 0i64;
    for (c, t) in types.iter().enumerate() {
        let cell = &nodes[offsets[c] as usize..offsets[c + 1] as usize];
        let (vt, perm) = t.vtk();
        let n_out = if t.vtk().0 == t.linear().vtk().0 && t.is_high_order() { t.corners() } else { cell.len() };
        for k in 0..n_out {
            let src = perm.map(|p| p[k]).unwrap_or(k);
            let g = cell[src] as usize;
            if map[g] == u32::MAX {
                map[g] = np;
                np += 1;
                for v in points[g] {
                    pts.extend_from_slice(&v.to_le_bytes());
                }
            }
            conn.extend_from_slice(&(map[g] as i64).to_le_bytes());
        }
        acc += n_out as i64;
        offs.extend_from_slice(&acc.to_le_bytes());
        tys.push(vt);
    }
    let mut s = String::new();
    s.push_str("<?xml version=\"1.0\"?>\n<VTKFile type=\"UnstructuredGrid\" version=\"1.0\" byte_order=\"LittleEndian\" header_type=\"UInt64\">\n<UnstructuredGrid>\n");
    s.push_str(&format!("<Piece NumberOfPoints=\"{np}\" NumberOfCells=\"{}\">\n<Points>\n", types.len()));
    s.push_str(&vtk_array("Points", "Float64", 3, &pts));
    s.push_str("</Points>\n<Cells>\n");
    s.push_str(&vtk_array("connectivity", "Int64", 1, &conn));
    s.push_str(&vtk_array("offsets", "Int64", 1, &offs));
    s.push_str(&vtk_array("types", "UInt8", 1, &tys));
    s.push_str("</Cells>\n<CellData>\n");
    for (name, vals) in cell_data {
        let b: Vec<u8> = vals.iter().flat_map(|v| v.to_le_bytes()).collect();
        s.push_str(&vtk_array(name, "Int32", 1, &b));
    }
    s.push_str("</CellData>\n</Piece>\n</UnstructuredGrid>\n</VTKFile>\n");
    std::fs::write(path, s).with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Preview file: what the GUI shows after meshing (boundary triangles, and the
// cells for clipping when the mesh is small enough).

const PREVIEW_MAGIC: &[u8; 8] = b"FCMV0002";

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PreviewMeta {
    pub stats: MeshStats,
    pub patches: Vec<Patch>,
    pub regions: Vec<String>,
    pub exports: Vec<String>,
    pub warnings: Vec<String>,
    pub cells_included: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Preview {
    pub meta: PreviewMeta,
    pub points: Vec<[f32; 3]>,
    /// boundary faces split into triangles
    pub tris: Vec<[u32; 3]>,
    pub tri_patch: Vec<u16>,
    /// unique polygon edges of the shown faces (wireframe without diagonals)
    pub edges: Vec<[u32; 2]>,
    /// corner connectivity of cells (if included)
    pub cell_type: Vec<u8>,
    pub cell_offsets: Vec<u32>,
    pub cell_nodes: Vec<u32>,
    pub cell_region: Vec<u16>,
    pub cell_quality: Vec<f32>,
}

impl Preview {
    pub fn from_mesh(m: &VolumeMesh, meta: PreviewMeta, max_cells: usize) -> Self {
        let mut p = Preview { meta, ..Default::default() };
        p.points = m.points.iter().map(|q| [q[0] as f32, q[1] as f32, q[2] as f32]).collect();
        let add_poly = |nodes: &[u32], patch: u16, tris: &mut Vec<[u32; 3]>, tp: &mut Vec<u16>| {
            for k in 1..nodes.len().saturating_sub(1) {
                tris.push([nodes[0], nodes[k], nodes[k + 1]]);
                tp.push(patch);
            }
        };
        if m.dim == 3 {
            for f in 0..m.n_faces() {
                let t = m.face_type[f];
                let n = &m.face(f)[..t.corners()];
                add_poly(n, m.face_patch[f], &mut p.tris, &mut p.tri_patch);
            }
        } else {
            // planar / surface meshes: show the elements themselves, coloured by region
            for c in 0..m.n_cells() {
                let t = m.cell_type[c];
                let n = &m.cell(c)[..t.corners()];
                add_poly(n, m.cell_region[c], &mut p.tris, &mut p.tri_patch);
            }
        }
        // wireframe: polygon edges of the shown faces
        let mut seen = std::collections::HashSet::new();
        let mut add_edges = |n: &[u32], edges: &mut Vec<[u32; 2]>| {
            for k in 0..n.len() {
                let (a, b) = (n[k], n[(k + 1) % n.len()]);
                if seen.insert((a.min(b), a.max(b))) {
                    edges.push([a, b]);
                }
            }
        };
        if m.dim == 3 {
            for f in 0..m.n_faces() {
                let t = m.face_type[f];
                add_edges(&m.face(f)[..t.corners()], &mut p.edges);
            }
        } else {
            for c in 0..m.n_cells() {
                let t = m.cell_type[c];
                add_edges(&m.cell(c)[..t.corners()], &mut p.edges);
            }
        }
        let include = m.dim == 3 && m.n_cells() <= max_cells;
        p.meta.cells_included = include;
        if include {
            p.cell_offsets.push(0);
            for c in 0..m.n_cells() {
                let t = m.cell_type[c];
                p.cell_type.push(t.linear() as u8);
                p.cell_nodes.extend_from_slice(&m.cell(c)[..t.corners()]);
                p.cell_offsets.push(p.cell_nodes.len() as u32);
                p.cell_region.push(m.cell_region[c]);
            }
            p.cell_quality = if m.cell_quality.len() == m.n_cells() { m.cell_quality.clone() } else { vec![1.0; m.n_cells()] };
        }
        p
    }

    pub fn write(&self, path: &Path) -> Result<()> {
        let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
        f.write_all(PREVIEW_MAGIC)?;
        let json = serde_json::to_vec(&self.meta)?;
        f.write_all(&(json.len() as u64).to_le_bytes())?;
        f.write_all(&json)?;
        fn arr<W: Write, T: Copy>(f: &mut W, v: &[T]) -> std::io::Result<()> {
            f.write_all(&(v.len() as u64).to_le_bytes())?;
            let bytes = unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, std::mem::size_of_val(v)) };
            f.write_all(bytes)
        }
        arr(&mut f, &self.points)?;
        arr(&mut f, &self.tris)?;
        arr(&mut f, &self.tri_patch)?;
        arr(&mut f, &self.edges)?;
        arr(&mut f, &self.cell_type)?;
        arr(&mut f, &self.cell_offsets)?;
        arr(&mut f, &self.cell_nodes)?;
        arr(&mut f, &self.cell_region)?;
        arr(&mut f, &self.cell_quality)?;
        Ok(())
    }

    pub fn read(path: &Path) -> Result<Self> {
        let mut f = std::io::BufReader::new(std::fs::File::open(path)?);
        let mut magic = [0u8; 8];
        f.read_exact(&mut magic)?;
        if &magic != PREVIEW_MAGIC {
            bail!("not a FreeCFD Mesher preview file");
        }
        let mut n8 = [0u8; 8];
        f.read_exact(&mut n8)?;
        let mut json = vec![0u8; u64::from_le_bytes(n8) as usize];
        f.read_exact(&mut json)?;
        let meta: PreviewMeta = serde_json::from_slice(&json)?;
        fn arr<R: Read, T: Copy + Default>(f: &mut R) -> Result<Vec<T>> {
            let mut n8 = [0u8; 8];
            f.read_exact(&mut n8)?;
            let n = u64::from_le_bytes(n8) as usize;
            let mut v = vec![T::default(); n];
            let bytes = unsafe { std::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, std::mem::size_of_val(v.as_slice())) };
            f.read_exact(bytes)?;
            Ok(v)
        }
        Ok(Preview {
            meta,
            points: arr::<_, [f32; 3]>(&mut f)?,
            tris: arr::<_, [u32; 3]>(&mut f)?,
            tri_patch: arr(&mut f)?,
            edges: arr::<_, [u32; 2]>(&mut f)?,
            cell_type: arr(&mut f)?,
            cell_offsets: arr(&mut f)?,
            cell_nodes: arr(&mut f)?,
            cell_region: arr(&mut f)?,
            cell_quality: arr(&mut f)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_known() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }

    #[test]
    fn preview_roundtrip() {
        let mut m = VolumeMesh::new(3);
        m.points = vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
        m.push_cell(CellType::Tet4, &[0, 1, 2, 3], 0);
        m.push_face(CellType::Tri3, &[0, 2, 1], 0);
        m.regions = vec!["fluid".into()];
        m.patches = vec![Patch { name: "w".into(), kind: crate::project::PatchKind::Wall }];
        m.cell_quality = vec![0.9];
        let p = Preview::from_mesh(&m, PreviewMeta { stats: m.stats(), ..Default::default() }, 100);
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("a.fcmview");
        p.write(&f).unwrap();
        let q = Preview::read(&f).unwrap();
        assert_eq!(q.tris, vec![[0, 2, 1]]);
        assert_eq!(q.cell_nodes, vec![0, 1, 2, 3]);
        assert_eq!(q.meta.stats.cells, 1);
        let v = dir.path().join("a.vtu");
        let w = m.write_vtu(&v).unwrap();
        assert_eq!(w.len(), 2);
        assert!(std::fs::read_to_string(&v).unwrap().contains("NumberOfCells=\"1\""));
    }
}

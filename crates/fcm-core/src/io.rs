//! Reading and writing triangle surfaces: STL (ASCII/binary), OBJ, PLY, 3MF.

use crate::trimesh::TriMesh;
use anyhow::{anyhow, bail, Context, Result};
use glam::DVec3;
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;

/// Surface formats recognised by extension.
pub const SURFACE_EXTENSIONS: &[&str] = &["stl", "obj", "ply", "3mf"];
/// CAD formats handed to Gmsh/OpenCASCADE.
pub const CAD_EXTENSIONS: &[&str] = &["step", "stp", "iges", "igs", "brep"];
/// Image formats for the 2D image pipeline.
pub const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "bmp", "tif", "tiff"];

pub fn extension(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

/// Builds an indexed mesh while merging bit-identical vertices.
struct Builder {
    mesh: TriMesh,
    index: HashMap<[u64; 3], u32>,
    current_group: u32,
}

impl Builder {
    fn new() -> Self {
        Self { mesh: TriMesh::default(), index: HashMap::new(), current_group: 0 }
    }
    fn group(&mut self, name: &str) {
        let name = if name.trim().is_empty() { format!("group{}", self.mesh.group_names.len()) } else { name.trim().to_string() };
        if let Some(i) = self.mesh.group_names.iter().position(|g| *g == name) {
            self.current_group = i as u32;
        } else {
            self.current_group = self.mesh.group_names.len() as u32;
            self.mesh.group_names.push(name);
        }
    }
    fn vertex(&mut self, p: DVec3) -> u32 {
        let key = [p.x.to_bits(), p.y.to_bits(), p.z.to_bits()];
        if let Some(&i) = self.index.get(&key) {
            return i;
        }
        let i = self.mesh.vertices.len() as u32;
        self.mesh.vertices.push(p);
        self.index.insert(key, i);
        i
    }
    fn tri(&mut self, a: u32, b: u32, c: u32) {
        if self.mesh.group_names.is_empty() {
            self.group("surface");
        }
        self.mesh.triangles.push([a, b, c]);
        self.mesh.groups.push(self.current_group);
    }
    fn finish(mut self) -> TriMesh {
        self.mesh.ensure_groups();
        self.mesh
    }
}

/// Read any supported surface file.
pub fn read_surface(path: &Path) -> Result<TriMesh> {
    let ext = extension(path);
    let mesh = match ext.as_str() {
        "stl" => read_stl(path),
        "obj" => read_obj(path),
        "ply" => read_ply(path),
        "3mf" => read_3mf(path),
        _ => bail!("unsupported surface format '.{ext}' (supported: {})", SURFACE_EXTENSIONS.join(", ")),
    }
    .with_context(|| format!("reading {}", path.display()))?;
    if mesh.triangles.is_empty() {
        bail!("{} contains no triangles", path.display());
    }
    Ok(mesh)
}

pub fn read_stl(path: &Path) -> Result<TriMesh> {
    let data = std::fs::read(path)?;
    let binary = data.len() >= 84 && {
        let n = u32::from_le_bytes([data[80], data[81], data[82], data[83]]) as usize;
        84 + 50 * n == data.len()
    };
    if binary {
        read_stl_binary(&data)
    } else {
        read_stl_ascii(&data)
    }
}

fn read_stl_binary(data: &[u8]) -> Result<TriMesh> {
    let n = u32::from_le_bytes([data[80], data[81], data[82], data[83]]) as usize;
    let mut b = Builder::new();
    let header = String::from_utf8_lossy(&data[..80]).trim_matches(char::from(0)).trim().to_string();
    let name = header.strip_prefix("solid").unwrap_or("surface").trim();
    b.group(if name.is_empty() || name.len() > 40 { "surface" } else { name });
    for i in 0..n {
        let o = 84 + 50 * i + 12;
        let mut ids = [0u32; 3];
        for (k, id) in ids.iter_mut().enumerate() {
            let q = o + 12 * k;
            let f = |j: usize| f32::from_le_bytes([data[q + j], data[q + j + 1], data[q + j + 2], data[q + j + 3]]) as f64;
            *id = b.vertex(DVec3::new(f(0), f(4), f(8)));
        }
        b.tri(ids[0], ids[1], ids[2]);
    }
    Ok(b.finish())
}

fn read_stl_ascii(data: &[u8]) -> Result<TriMesh> {
    let text = String::from_utf8_lossy(data);
    let mut b = Builder::new();
    let mut verts: Vec<u32> = Vec::with_capacity(3);
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("solid") {
            b.group(rest);
        } else if let Some(rest) = line.strip_prefix("vertex") {
            let mut it = rest.split_whitespace().map(|s| s.parse::<f64>());
            let (x, y, z) = match (it.next(), it.next(), it.next()) {
                (Some(Ok(x)), Some(Ok(y)), Some(Ok(z))) => (x, y, z),
                _ => bail!("bad vertex line: {line}"),
            };
            verts.push(b.vertex(DVec3::new(x, y, z)));
        } else if line.starts_with("endloop") {
            if verts.len() >= 3 {
                for k in 1..verts.len() - 1 {
                    b.tri(verts[0], verts[k], verts[k + 1]);
                }
            }
            verts.clear();
        }
    }
    Ok(b.finish())
}

pub fn read_obj(path: &Path) -> Result<TriMesh> {
    let f = BufReader::new(std::fs::File::open(path)?);
    let mut b = Builder::new();
    let mut ids: Vec<u32> = Vec::new(); // obj vertex index -> mesh vertex
    for line in f.lines() {
        let line = line?;
        let line = line.trim();
        let mut it = line.split_whitespace();
        match it.next() {
            Some("v") => {
                let c: Vec<f64> = it.take(3).map(|s| s.parse().unwrap_or(0.0)).collect();
                if c.len() < 3 {
                    bail!("bad vertex: {line}");
                }
                ids.push(b.vertex(DVec3::new(c[0], c[1], c[2])));
            }
            Some("g") | Some("o") => b.group(&it.collect::<Vec<_>>().join(" ")),
            Some("f") => {
                let mut poly = Vec::new();
                for tok in it {
                    let idx: i64 = tok.split('/').next().unwrap_or("0").parse().map_err(|_| anyhow!("bad face: {line}"))?;
                    let i = if idx < 0 { ids.len() as i64 + idx } else { idx - 1 };
                    let v = *ids.get(i as usize).ok_or_else(|| anyhow!("face index out of range: {line}"))?;
                    poly.push(v);
                }
                for k in 1..poly.len().saturating_sub(1) {
                    b.tri(poly[0], poly[k], poly[k + 1]);
                }
            }
            _ => {}
        }
    }
    Ok(b.finish())
}

#[derive(Clone, Copy, PartialEq)]
enum PlyFormat {
    Ascii,
    Le,
    Be,
}

fn ply_size(t: &str) -> Result<usize> {
    Ok(match t {
        "char" | "uchar" | "int8" | "uint8" => 1,
        "short" | "ushort" | "int16" | "uint16" => 2,
        "int" | "uint" | "int32" | "uint32" | "float" | "float32" => 4,
        "double" | "float64" => 8,
        _ => bail!("unknown PLY type {t}"),
    })
}

fn ply_read_num(data: &[u8], pos: &mut usize, t: &str, fmt: PlyFormat) -> Result<f64> {
    let n = ply_size(t)?;
    if *pos + n > data.len() {
        bail!("PLY file truncated");
    }
    let s = &data[*pos..*pos + n];
    *pos += n;
    let mut a = [0u8; 8];
    a[..n].copy_from_slice(s);
    if fmt == PlyFormat::Be {
        a[..n].reverse();
    }
    Ok(match t {
        "char" | "int8" => a[0] as i8 as f64,
        "uchar" | "uint8" => a[0] as f64,
        "short" | "int16" => i16::from_le_bytes([a[0], a[1]]) as f64,
        "ushort" | "uint16" => u16::from_le_bytes([a[0], a[1]]) as f64,
        "int" | "int32" => i32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
        "uint" | "uint32" => u32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
        "float" | "float32" => f32::from_le_bytes([a[0], a[1], a[2], a[3]]) as f64,
        _ => f64::from_le_bytes(a),
    })
}

pub fn read_ply(path: &Path) -> Result<TriMesh> {
    let data = std::fs::read(path)?;
    let end = data.windows(10).position(|w| w == b"end_header").ok_or_else(|| anyhow!("no PLY header"))?;
    let header = String::from_utf8_lossy(&data[..end]).to_string();
    let mut body = end + 10;
    while body < data.len() && data[body] != b'\n' {
        body += 1;
    }
    body += 1;
    let mut fmt = PlyFormat::Ascii;
    // elements: (name, count, props: (name, type, list_count_type))
    let mut elements: Vec<(String, usize, Vec<(String, String, Option<String>)>)> = Vec::new();
    for line in header.lines() {
        let t: Vec<&str> = line.split_whitespace().collect();
        match t.as_slice() {
            ["format", f, ..] => {
                fmt = match *f {
                    "ascii" => PlyFormat::Ascii,
                    "binary_little_endian" => PlyFormat::Le,
                    "binary_big_endian" => PlyFormat::Be,
                    _ => bail!("unknown PLY format {f}"),
                }
            }
            ["element", name, n] => elements.push((name.to_string(), n.parse()?, Vec::new())),
            ["property", "list", ct, it, name] => {
                if let Some(e) = elements.last_mut() {
                    e.2.push((name.to_string(), it.to_string(), Some(ct.to_string())))
                }
            }
            ["property", ty, name] => {
                if let Some(e) = elements.last_mut() {
                    e.2.push((name.to_string(), ty.to_string(), None))
                }
            }
            _ => {}
        }
    }
    let mut b = Builder::new();
    let mut vids: Vec<u32> = Vec::new();
    let text = if fmt == PlyFormat::Ascii { String::from_utf8_lossy(&data[body..]).to_string() } else { String::new() };
    let mut tokens = text.split_whitespace();
    let mut pos = body;
    for (name, count, props) in &elements {
        for _ in 0..*count {
            let mut xyz = [0.0f64; 3];
            let mut face: Vec<u32> = Vec::new();
            for (pname, ty, list) in props {
                if let Some(ct) = list {
                    let n = if fmt == PlyFormat::Ascii {
                        tokens.next().ok_or_else(|| anyhow!("PLY truncated"))?.parse::<f64>()? as usize
                    } else {
                        ply_read_num(&data, &mut pos, ct, fmt)? as usize
                    };
                    for _ in 0..n {
                        let v = if fmt == PlyFormat::Ascii {
                            tokens.next().ok_or_else(|| anyhow!("PLY truncated"))?.parse::<f64>()?
                        } else {
                            ply_read_num(&data, &mut pos, ty, fmt)?
                        };
                        if name == "face" && (pname == "vertex_indices" || pname == "vertex_index") {
                            face.push(*vids.get(v as usize).ok_or_else(|| anyhow!("PLY face index out of range"))?);
                        }
                    }
                } else {
                    let v = if fmt == PlyFormat::Ascii {
                        tokens.next().ok_or_else(|| anyhow!("PLY truncated"))?.parse::<f64>()?
                    } else {
                        ply_read_num(&data, &mut pos, ty, fmt)?
                    };
                    if name == "vertex" {
                        match pname.as_str() {
                            "x" => xyz[0] = v,
                            "y" => xyz[1] = v,
                            "z" => xyz[2] = v,
                            _ => {}
                        }
                    }
                }
            }
            if name == "vertex" {
                vids.push(b.vertex(DVec3::from(xyz)));
            } else if name == "face" {
                for k in 1..face.len().saturating_sub(1) {
                    b.tri(face[0], face[k], face[k + 1]);
                }
            }
        }
    }
    Ok(b.finish())
}

pub fn read_3mf(path: &Path) -> Result<TriMesh> {
    use quick_xml::events::Event;
    let file = std::fs::File::open(path)?;
    let mut zip = zip::ZipArchive::new(file)?;
    let mut model_name = None;
    for i in 0..zip.len() {
        let n = zip.by_index(i)?.name().to_string();
        if n.to_ascii_lowercase().ends_with(".model") {
            model_name = Some(n);
            break;
        }
    }
    let model_name = model_name.ok_or_else(|| anyhow!("no .model part in 3MF"))?;
    let mut xml = String::new();
    zip.by_name(&model_name)?.read_to_string(&mut xml)?;

    // object id -> (name, vertices, triangles)
    struct Obj {
        name: String,
        v: Vec<DVec3>,
        t: Vec<[u32; 3]>,
    }
    let mut objects: HashMap<String, Obj> = HashMap::new();
    let mut items: Vec<(String, Option<[f64; 12]>)> = Vec::new();
    let mut cur: Option<String> = None;
    let mut reader = quick_xml::Reader::from_str(&xml);
    let attr = |e: &quick_xml::events::BytesStart, k: &str| -> Option<String> {
        e.attributes().flatten().find(|a| {
            let key = a.key.as_ref();
            key == k.as_bytes() || key.ends_with(format!(":{k}").as_bytes())
        }).map(|a| String::from_utf8_lossy(&a.value).to_string())
    };
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let tag = String::from_utf8_lossy(e.local_name().as_ref()).to_string();
                match tag.as_str() {
                    "object" => {
                        let id = attr(&e, "id").unwrap_or_default();
                        let name = attr(&e, "name").unwrap_or_else(|| format!("object{id}"));
                        objects.insert(id.clone(), Obj { name, v: Vec::new(), t: Vec::new() });
                        cur = Some(id);
                    }
                    "vertex" => {
                        if let Some(o) = cur.as_ref().and_then(|c| objects.get_mut(c)) {
                            let g = |k| attr(&e, k).and_then(|s| s.parse::<f64>().ok()).unwrap_or(0.0);
                            o.v.push(DVec3::new(g("x"), g("y"), g("z")));
                        }
                    }
                    "triangle" => {
                        if let Some(o) = cur.as_ref().and_then(|c| objects.get_mut(c)) {
                            let g = |k| attr(&e, k).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
                            o.t.push([g("v1"), g("v2"), g("v3")]);
                        }
                    }
                    "item" => {
                        let id = attr(&e, "objectid").unwrap_or_default();
                        let tr = attr(&e, "transform").and_then(|s| {
                            let v: Vec<f64> = s.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                            (v.len() == 12).then(|| {
                                let mut a = [0.0; 12];
                                a.copy_from_slice(&v);
                                a
                            })
                        });
                        items.push((id, tr));
                    }
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                if e.local_name().as_ref() == b"object" {
                    cur = None;
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => bail!("3MF XML error: {e}"),
            _ => {}
        }
    }
    if items.is_empty() {
        let mut keys: Vec<String> = objects.keys().cloned().collect();
        keys.sort();
        items = keys.into_iter().map(|k| (k, None)).collect();
    }
    let mut b = Builder::new();
    for (id, tr) in items {
        let Some(o) = objects.get(&id) else { continue };
        if o.t.is_empty() {
            continue;
        }
        b.group(&o.name);
        let ids: Vec<u32> = o
            .v
            .iter()
            .map(|p| {
                let q = match tr {
                    // 3MF: row vector times 4x3 matrix
                    Some(m) => DVec3::new(
                        p.x * m[0] + p.y * m[3] + p.z * m[6] + m[9],
                        p.x * m[1] + p.y * m[4] + p.z * m[7] + m[10],
                        p.x * m[2] + p.y * m[5] + p.z * m[8] + m[11],
                    ),
                    None => *p,
                };
                b.vertex(q)
            })
            .collect();
        for t in &o.t {
            let g = |i: u32| ids.get(i as usize).copied().ok_or_else(|| anyhow!("3MF triangle index out of range"));
            b.tri(g(t[0])?, g(t[1])?, g(t[2])?);
        }
    }
    Ok(b.finish())
}

/// Binary STL, all groups in one solid.
pub fn write_stl_binary(mesh: &TriMesh, path: &Path) -> Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    let mut header = [0u8; 80];
    let h = b"binary STL written by FreeCFD Mesher";
    header[..h.len()].copy_from_slice(h);
    f.write_all(&header)?;
    f.write_all(&(mesh.triangles.len() as u32).to_le_bytes())?;
    for t in 0..mesh.triangles.len() {
        let n = mesh.tri_normal(t);
        for c in [n.x, n.y, n.z] {
            f.write_all(&(c as f32).to_le_bytes())?;
        }
        for &i in &mesh.triangles[t] {
            let p = mesh.vertices[i as usize];
            for c in [p.x, p.y, p.z] {
                f.write_all(&(c as f32).to_le_bytes())?;
            }
        }
        f.write_all(&[0, 0])?;
    }
    Ok(())
}

/// ASCII STL with one solid per label (patch names preserved).
pub fn write_stl_ascii_labeled(mesh: &TriMesh, labels: &[u32], names: &[String], path: &Path) -> Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    for (l, name) in names.iter().enumerate() {
        let tris: Vec<usize> = (0..mesh.triangles.len()).filter(|&t| labels[t] == l as u32).collect();
        if tris.is_empty() {
            continue;
        }
        writeln!(f, "solid {name}")?;
        for t in tris {
            let n = mesh.tri_normal(t);
            writeln!(f, "  facet normal {:e} {:e} {:e}\n    outer loop", n.x, n.y, n.z)?;
            for &i in &mesh.triangles[t] {
                let p = mesh.vertices[i as usize];
                writeln!(f, "      vertex {:.12e} {:.12e} {:.12e}", p.x, p.y, p.z)?;
            }
            writeln!(f, "    endloop\n  endfacet")?;
        }
        writeln!(f, "endsolid {name}")?;
    }
    Ok(())
}

/// OBJ with one group per label.
pub fn write_obj_labeled(mesh: &TriMesh, labels: &[u32], names: &[String], path: &Path) -> Result<()> {
    let mut f = std::io::BufWriter::new(std::fs::File::create(path)?);
    writeln!(f, "# written by FreeCFD Mesher")?;
    for v in &mesh.vertices {
        writeln!(f, "v {:.12e} {:.12e} {:.12e}", v.x, v.y, v.z)?;
    }
    for (l, name) in names.iter().enumerate() {
        writeln!(f, "g {name}")?;
        for (t, tri) in mesh.triangles.iter().enumerate() {
            if labels[t] == l as u32 {
                writeln!(f, "f {} {} {}", tri[0] + 1, tri[1] + 1, tri[2] + 1)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::trimesh::TriMesh;

    fn tetra() -> TriMesh {
        TriMesh {
            vertices: vec![DVec3::ZERO, DVec3::X, DVec3::Y, DVec3::Z],
            triangles: vec![[0, 2, 1], [0, 1, 3], [1, 2, 3], [0, 3, 2]],
            groups: vec![0, 0, 1, 1],
            group_names: vec!["a".into(), "b".into()],
        }
    }

    #[test]
    fn stl_roundtrip_binary_and_ascii() {
        let dir = tempfile::tempdir().unwrap();
        let m = tetra();
        let p = dir.path().join("t.stl");
        write_stl_binary(&m, &p).unwrap();
        let r = read_surface(&p).unwrap();
        assert_eq!(r.triangles.len(), 4);
        assert_eq!(r.vertices.len(), 4);
        assert!(r.check().watertight());
        let p2 = dir.path().join("t2.stl");
        write_stl_ascii_labeled(&m, &m.groups, &m.group_names, &p2).unwrap();
        let r2 = read_surface(&p2).unwrap();
        assert_eq!(r2.group_names, vec!["a", "b"]);
        assert_eq!(r2.groups, vec![0, 0, 1, 1]);
        assert!(r2.check().watertight());
    }

    #[test]
    fn obj_and_ply_ascii() {
        let dir = tempfile::tempdir().unwrap();
        let m = tetra();
        let p = dir.path().join("t.obj");
        write_obj_labeled(&m, &m.groups, &m.group_names, &p).unwrap();
        let r = read_surface(&p).unwrap();
        assert_eq!(r.triangles.len(), 4);
        assert_eq!(r.group_names, vec!["a", "b"]);
        let ply = "ply\nformat ascii 1.0\nelement vertex 4\nproperty float x\nproperty float y\nproperty float z\nelement face 4\nproperty list uchar int vertex_indices\nend_header\n0 0 0\n1 0 0\n0 1 0\n0 0 1\n3 0 2 1\n3 0 1 3\n3 1 2 3\n3 0 3 2\n";
        let pp = dir.path().join("t.ply");
        std::fs::write(&pp, ply).unwrap();
        let r = read_surface(&pp).unwrap();
        assert_eq!(r.triangles.len(), 4);
        assert!(r.check().watertight());
    }

    #[test]
    fn ply_binary_le() {
        let dir = tempfile::tempdir().unwrap();
        let mut d = b"ply\nformat binary_little_endian 1.0\nelement vertex 4\nproperty float x\nproperty float y\nproperty float z\nelement face 4\nproperty list uchar int vertex_indices\nend_header\n".to_vec();
        for v in [[0f32, 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.]] {
            for c in v {
                d.extend_from_slice(&c.to_le_bytes());
            }
        }
        for f in [[0i32, 2, 1], [0, 1, 3], [1, 2, 3], [0, 3, 2]] {
            d.push(3);
            for i in f {
                d.extend_from_slice(&i.to_le_bytes());
            }
        }
        let p = dir.path().join("b.ply");
        std::fs::write(&p, d).unwrap();
        let r = read_surface(&p).unwrap();
        assert!(r.check().watertight());
        assert!((r.signed_volume() - 1.0 / 6.0).abs() < 1e-7);
    }
}

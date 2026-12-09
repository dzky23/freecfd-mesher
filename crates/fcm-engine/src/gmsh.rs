//! Safe, minimal wrapper around the runtime-loaded Gmsh C API.
//!
//! Gmsh keeps global state, so there is exactly one [`Gmsh`] per process,
//! guarded by a mutex: use [`with_gmsh`].

use anyhow::{anyhow, bail, Result};
use gmsh_sys::GmshLib;
use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

pub type DimTag = (i32, i32);

pub struct Gmsh {
    lib: GmshLib,
    pub path: PathBuf,
}

static GMSH: OnceLock<std::result::Result<Mutex<Gmsh>, String>> = OnceLock::new();

/// Run `f` with the process-wide Gmsh instance (loaded and initialised on
/// first use).
pub fn with_gmsh<R>(f: impl FnOnce(&Gmsh) -> Result<R>) -> Result<R> {
    let cell = GMSH.get_or_init(|| {
        let (lib, path) = gmsh_sys::load()?;
        let g = Gmsh { lib, path };
        g.initialize().map_err(|e| e.to_string())?;
        Ok(Mutex::new(g))
    });
    let m = cell.as_ref().map_err(|e| anyhow!("{e}"))?;
    let g = m.lock().map_err(|_| anyhow!("Gmsh state poisoned by an earlier panic"))?;
    f(&g)
}

/// Is a usable Gmsh library available? Returns its path or the reason.
pub fn probe() -> std::result::Result<PathBuf, String> {
    with_gmsh(|g| Ok(g.path.clone())).map_err(|e| e.to_string())
}

fn cstr(s: &str) -> CString {
    CString::new(s).unwrap_or_else(|_| CString::new(s.replace('\0', "")).unwrap())
}

fn flat(dt: &[DimTag]) -> Vec<c_int> {
    dt.iter().flat_map(|&(d, t)| [d, t]).collect()
}

fn pairs(v: Vec<c_int>) -> Vec<DimTag> {
    v.chunks_exact(2).map(|c| (c[0], c[1])).collect()
}

impl Gmsh {
    fn check(&self, ierr: c_int) -> Result<()> {
        if ierr == 0 {
            return Ok(());
        }
        let mut msg: *mut c_char = std::ptr::null_mut();
        let mut e2 = 0;
        unsafe { self.lib.gmshLoggerGetLastError(&mut msg, &mut e2) };
        let text = if msg.is_null() {
            String::new()
        } else {
            let s = unsafe { CStr::from_ptr(msg) }.to_string_lossy().to_string();
            unsafe { self.lib.gmshFree(msg as *mut c_void) };
            s
        };
        bail!("Gmsh: {}", if text.is_empty() { format!("error code {ierr}") } else { text })
    }

    unsafe fn take<T: Copy>(&self, p: *mut T, n: usize) -> Vec<T> {
        if p.is_null() {
            return Vec::new();
        }
        let v = std::slice::from_raw_parts(p, n).to_vec();
        self.lib.gmshFree(p as *mut c_void);
        v
    }

    fn initialize(&self) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshInitialize(0, std::ptr::null_mut(), 0, 0, &mut e) };
        self.check(e)?;
        self.set_number("General.Terminal", 0.0)?;
        self.logger_start()?;
        Ok(())
    }

    /// Finalize and initialize again. Gmsh does not always recover from a
    /// failed 3D run inside the same session, so retries start clean.
    pub fn reinit(&self) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshFinalize(&mut e) };
        self.initialize()
    }

    pub fn version(&self) -> String {
        self.get_string("General.Version").unwrap_or_default()
    }

    // ----- options ---------------------------------------------------------
    pub fn set_number(&self, name: &str, v: f64) -> Result<()> {
        let mut e = 0;
        let n = cstr(name);
        unsafe { self.lib.gmshOptionSetNumber(n.as_ptr(), v, &mut e) };
        self.check(e)
    }
    pub fn set_string(&self, name: &str, v: &str) -> Result<()> {
        let mut e = 0;
        let (n, s) = (cstr(name), cstr(v));
        unsafe { self.lib.gmshOptionSetString(n.as_ptr(), s.as_ptr(), &mut e) };
        self.check(e)
    }
    pub fn get_number(&self, name: &str) -> Result<f64> {
        let mut e = 0;
        let mut v = 0.0;
        let n = cstr(name);
        unsafe { self.lib.gmshOptionGetNumber(n.as_ptr(), &mut v, &mut e) };
        self.check(e)?;
        Ok(v)
    }
    pub fn get_string(&self, name: &str) -> Result<String> {
        let mut e = 0;
        let mut p: *mut c_char = std::ptr::null_mut();
        let n = cstr(name);
        unsafe { self.lib.gmshOptionGetString(n.as_ptr(), &mut p, &mut e) };
        self.check(e)?;
        if p.is_null() {
            return Ok(String::new());
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().to_string();
        unsafe { self.lib.gmshFree(p as *mut c_void) };
        Ok(s)
    }

    // ----- model -----------------------------------------------------------
    pub fn clear(&self) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshClear(&mut e) };
        self.check(e)
    }
    pub fn model_add(&self, name: &str) -> Result<()> {
        let mut e = 0;
        let n = cstr(name);
        unsafe { self.lib.gmshModelAdd(n.as_ptr(), &mut e) };
        self.check(e)
    }
    /// Start from an empty model.
    pub fn reset(&self, name: &str) -> Result<()> {
        self.clear()?;
        self.model_add(name)
    }
    pub fn write(&self, path: &Path) -> Result<()> {
        let mut e = 0;
        let p = cstr(&path.to_string_lossy());
        unsafe { self.lib.gmshWrite(p.as_ptr(), &mut e) };
        self.check(e)
    }
    pub fn merge(&self, path: &Path) -> Result<()> {
        let mut e = 0;
        let p = cstr(&path.to_string_lossy());
        unsafe { self.lib.gmshMerge(p.as_ptr(), &mut e) };
        self.check(e)
    }
    pub fn get_entities(&self, dim: i32) -> Result<Vec<DimTag>> {
        let mut e = 0;
        let (mut p, mut n) = (std::ptr::null_mut(), 0usize);
        unsafe { self.lib.gmshModelGetEntities(&mut p, &mut n, dim, &mut e) };
        self.check(e)?;
        Ok(pairs(unsafe { self.take(p, n) }))
    }
    pub fn add_discrete_entity(&self, dim: i32) -> Result<i32> {
        let mut e = 0;
        let t = unsafe { self.lib.gmshModelAddDiscreteEntity(dim, -1, std::ptr::null(), 0, &mut e) };
        self.check(e)?;
        Ok(t)
    }
    pub fn add_physical_group(&self, dim: i32, tags: &[i32], name: &str) -> Result<i32> {
        let mut e = 0;
        let n = cstr(name);
        let t = unsafe { self.lib.gmshModelAddPhysicalGroup(dim, tags.as_ptr(), tags.len(), -1, n.as_ptr(), &mut e) };
        self.check(e)?;
        Ok(t)
    }
    pub fn physical_groups(&self, dim: i32) -> Result<Vec<DimTag>> {
        let mut e = 0;
        let (mut p, mut n) = (std::ptr::null_mut(), 0usize);
        unsafe { self.lib.gmshModelGetPhysicalGroups(&mut p, &mut n, dim, &mut e) };
        self.check(e)?;
        Ok(pairs(unsafe { self.take(p, n) }))
    }
    pub fn entities_for_physical_group(&self, dim: i32, tag: i32) -> Result<Vec<i32>> {
        let mut e = 0;
        let (mut p, mut n) = (std::ptr::null_mut(), 0usize);
        unsafe { self.lib.gmshModelGetEntitiesForPhysicalGroup(dim, tag, &mut p, &mut n, &mut e) };
        self.check(e)?;
        Ok(unsafe { self.take(p, n) })
    }
    pub fn physical_name(&self, dim: i32, tag: i32) -> Result<String> {
        let mut e = 0;
        let mut p: *mut c_char = std::ptr::null_mut();
        unsafe { self.lib.gmshModelGetPhysicalName(dim, tag, &mut p, &mut e) };
        self.check(e)?;
        if p.is_null() {
            return Ok(String::new());
        }
        let s = unsafe { CStr::from_ptr(p) }.to_string_lossy().to_string();
        unsafe { self.lib.gmshFree(p as *mut c_void) };
        Ok(s)
    }
    pub fn get_boundary(&self, dt: &[DimTag], combined: bool, oriented: bool, recursive: bool) -> Result<Vec<DimTag>> {
        let mut e = 0;
        let f = flat(dt);
        let (mut p, mut n) = (std::ptr::null_mut(), 0usize);
        unsafe {
            self.lib.gmshModelGetBoundary(
                f.as_ptr(),
                f.len(),
                &mut p,
                &mut n,
                combined as c_int,
                oriented as c_int,
                recursive as c_int,
                &mut e,
            )
        };
        self.check(e)?;
        Ok(pairs(unsafe { self.take(p, n) }))
    }
    pub fn bounding_box(&self, dim: i32, tag: i32) -> Result<([f64; 3], [f64; 3])> {
        let mut e = 0;
        let mut b = [0.0f64; 6];
        unsafe {
            let [x0, y0, z0, x1, y1, z1] = &mut b;
            self.lib.gmshModelGetBoundingBox(dim, tag, x0, y0, z0, x1, y1, z1, &mut e)
        };
        self.check(e)?;
        Ok(([b[0], b[1], b[2]], [b[3], b[4], b[5]]))
    }
    pub fn adjacencies(&self, dim: i32, tag: i32) -> Result<(Vec<i32>, Vec<i32>)> {
        let mut e = 0;
        let (mut up, mut nu, mut down, mut nd) = (std::ptr::null_mut(), 0usize, std::ptr::null_mut(), 0usize);
        unsafe { self.lib.gmshModelGetAdjacencies(dim, tag, &mut up, &mut nu, &mut down, &mut nd, &mut e) };
        self.check(e)?;
        Ok(unsafe { (self.take(up, nu), self.take(down, nd)) })
    }

    // ----- mesh data -------------------------------------------------------
    pub fn add_nodes(&self, dim: i32, tag: i32, node_tags: &[usize], coords: &[f64]) -> Result<()> {
        let mut e = 0;
        unsafe {
            self.lib.gmshModelMeshAddNodes(
                dim,
                tag,
                node_tags.as_ptr(),
                node_tags.len(),
                coords.as_ptr(),
                coords.len(),
                std::ptr::null(),
                0,
                &mut e,
            )
        };
        self.check(e)
    }
    pub fn add_elements_by_type(&self, tag: i32, etype: i32, node_tags: &[usize]) -> Result<()> {
        let mut e = 0;
        unsafe {
            self.lib.gmshModelMeshAddElementsByType(tag, etype, std::ptr::null(), 0, node_tags.as_ptr(), node_tags.len(), &mut e)
        };
        self.check(e)
    }
    pub fn create_topology(&self) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelMeshCreateTopology(1, 1, &mut e) };
        self.check(e)
    }
    pub fn create_geometry(&self, dt: &[DimTag]) -> Result<()> {
        let mut e = 0;
        let f = flat(dt);
        unsafe { self.lib.gmshModelMeshCreateGeometry(f.as_ptr(), f.len(), &mut e) };
        self.check(e)
    }
    pub fn classify_surfaces(&self, angle: f64, boundary: bool, for_reparam: bool, curve_angle: f64) -> Result<()> {
        let mut e = 0;
        unsafe {
            self.lib.gmshModelMeshClassifySurfaces(angle, boundary as c_int, for_reparam as c_int, curve_angle, 0, &mut e)
        };
        self.check(e)
    }
    pub fn generate(&self, dim: i32) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelMeshGenerate(dim, &mut e) };
        self.check(e)
    }
    pub fn set_order(&self, order: i32) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelMeshSetOrder(order, &mut e) };
        self.check(e)
    }
    pub fn optimize(&self, method: &str, niter: i32) -> Result<()> {
        let mut e = 0;
        let m = cstr(method);
        unsafe { self.lib.gmshModelMeshOptimize(m.as_ptr(), 0, niter, std::ptr::null(), 0, &mut e) };
        self.check(e)
    }
    pub fn recombine(&self) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelMeshRecombine(&mut e) };
        self.check(e)
    }
    pub fn mesh_set_recombine(&self, dim: i32, tag: i32, angle: f64) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelMeshSetRecombine(dim, tag, angle, &mut e) };
        self.check(e)
    }
    pub fn set_compound(&self, dim: i32, tags: &[i32]) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelMeshSetCompound(dim, tags.as_ptr(), tags.len(), &mut e) };
        self.check(e)
    }
    /// Delete the mesh of all entities.
    pub fn mesh_clear(&self) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelMeshClear(std::ptr::null(), 0, &mut e) };
        self.check(e)
    }
    /// Reverse the orientation of the elements in these entities.
    pub fn reverse(&self, dt: &[DimTag]) -> Result<()> {
        let mut e = 0;
        let f = flat(dt);
        unsafe { self.lib.gmshModelMeshReverse(f.as_ptr(), f.len(), &mut e) };
        self.check(e)
    }
    pub fn remove_duplicate_nodes(&self) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelMeshRemoveDuplicateNodes(std::ptr::null(), 0, &mut e) };
        self.check(e)
    }
    /// All nodes: (tags, xyz).
    pub fn get_nodes(&self) -> Result<(Vec<usize>, Vec<f64>)> {
        let mut e = 0;
        let (mut t, mut nt, mut c, mut nc, mut pc, mut npc) =
            (std::ptr::null_mut(), 0usize, std::ptr::null_mut(), 0usize, std::ptr::null_mut(), 0usize);
        unsafe { self.lib.gmshModelMeshGetNodes(&mut t, &mut nt, &mut c, &mut nc, &mut pc, &mut npc, -1, -1, 0, 0, &mut e) };
        self.check(e)?;
        let r = unsafe { (self.take(t, nt), self.take(c, nc)) };
        unsafe { self.take::<f64>(pc, npc) };
        Ok(r)
    }
    /// Elements of one entity (or all of `dim` with tag -1): per element type
    /// (type, element tags, node tags).
    pub fn get_elements(&self, dim: i32, tag: i32) -> Result<Vec<(i32, Vec<usize>, Vec<usize>)>> {
        let mut e = 0;
        let mut types: *mut c_int = std::ptr::null_mut();
        let mut ntypes = 0usize;
        let mut etags: *mut *mut usize = std::ptr::null_mut();
        let mut etags_n: *mut usize = std::ptr::null_mut();
        let mut etags_nn = 0usize;
        let mut ntags: *mut *mut usize = std::ptr::null_mut();
        let mut ntags_n: *mut usize = std::ptr::null_mut();
        let mut ntags_nn = 0usize;
        unsafe {
            self.lib.gmshModelMeshGetElements(
                &mut types,
                &mut ntypes,
                &mut etags,
                &mut etags_n,
                &mut etags_nn,
                &mut ntags,
                &mut ntags_n,
                &mut ntags_nn,
                dim,
                tag,
                &mut e,
            )
        };
        self.check(e)?;
        let mut out = Vec::with_capacity(ntypes);
        unsafe {
            let ty = self.take(types, ntypes);
            let en = self.take(etags_n, etags_nn);
            let nn = self.take(ntags_n, ntags_nn);
            let ep = self.take(etags, etags_nn);
            let np = self.take(ntags, ntags_nn);
            for i in 0..ntypes {
                out.push((ty[i], self.take(ep[i], en[i]), self.take(np[i], nn[i])));
            }
        }
        Ok(out)
    }
    pub fn element_qualities(&self, tags: &[usize], name: &str) -> Result<Vec<f64>> {
        let mut e = 0;
        let n = cstr(name);
        let (mut q, mut nq) = (std::ptr::null_mut(), 0usize);
        unsafe { self.lib.gmshModelMeshGetElementQualities(tags.as_ptr(), tags.len(), &mut q, &mut nq, n.as_ptr(), 0, 1, &mut e) };
        self.check(e)?;
        Ok(unsafe { self.take(q, nq) })
    }

    // ----- size fields -----------------------------------------------------
    pub fn field_add(&self, kind: &str) -> Result<i32> {
        let mut e = 0;
        let k = cstr(kind);
        let t = unsafe { self.lib.gmshModelMeshFieldAdd(k.as_ptr(), -1, &mut e) };
        self.check(e)?;
        Ok(t)
    }
    pub fn field_number(&self, tag: i32, opt: &str, v: f64) -> Result<()> {
        let mut e = 0;
        let o = cstr(opt);
        unsafe { self.lib.gmshModelMeshFieldSetNumber(tag, o.as_ptr(), v, &mut e) };
        self.check(e)
    }
    pub fn field_numbers(&self, tag: i32, opt: &str, v: &[f64]) -> Result<()> {
        let mut e = 0;
        let o = cstr(opt);
        unsafe { self.lib.gmshModelMeshFieldSetNumbers(tag, o.as_ptr(), v.as_ptr(), v.len(), &mut e) };
        self.check(e)
    }
    pub fn field_background(&self, tag: i32) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelMeshFieldSetAsBackgroundMesh(tag, &mut e) };
        self.check(e)
    }
    pub fn field_boundary_layer(&self, tag: i32) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelMeshFieldSetAsBoundaryLayer(tag, &mut e) };
        self.check(e)
    }

    // ----- built-in geometry kernel ---------------------------------------
    pub fn geo_point(&self, x: f64, y: f64, z: f64, lc: f64) -> Result<i32> {
        let mut e = 0;
        let t = unsafe { self.lib.gmshModelGeoAddPoint(x, y, z, lc, -1, &mut e) };
        self.check(e)?;
        Ok(t)
    }
    pub fn geo_line(&self, a: i32, b: i32) -> Result<i32> {
        let mut e = 0;
        let t = unsafe { self.lib.gmshModelGeoAddLine(a, b, -1, &mut e) };
        self.check(e)?;
        Ok(t)
    }
    pub fn geo_curve_loop(&self, curves: &[i32]) -> Result<i32> {
        let mut e = 0;
        let t = unsafe { self.lib.gmshModelGeoAddCurveLoop(curves.as_ptr(), curves.len(), -1, 0, &mut e) };
        self.check(e)?;
        Ok(t)
    }
    pub fn geo_curve_loops(&self, curves: &[i32]) -> Result<Vec<i32>> {
        let mut e = 0;
        let (mut p, mut n) = (std::ptr::null_mut(), 0usize);
        unsafe { self.lib.gmshModelGeoAddCurveLoops(curves.as_ptr(), curves.len(), &mut p, &mut n, &mut e) };
        self.check(e)?;
        Ok(unsafe { self.take(p, n) })
    }
    pub fn geo_plane_surface(&self, loops: &[i32]) -> Result<i32> {
        let mut e = 0;
        let t = unsafe { self.lib.gmshModelGeoAddPlaneSurface(loops.as_ptr(), loops.len(), -1, &mut e) };
        self.check(e)?;
        Ok(t)
    }
    pub fn geo_surface_filling(&self, loops: &[i32]) -> Result<i32> {
        let mut e = 0;
        let t = unsafe { self.lib.gmshModelGeoAddSurfaceFilling(loops.as_ptr(), loops.len(), -1, -1, &mut e) };
        self.check(e)?;
        Ok(t)
    }
    pub fn geo_surface_loop(&self, surfaces: &[i32]) -> Result<i32> {
        let mut e = 0;
        let t = unsafe { self.lib.gmshModelGeoAddSurfaceLoop(surfaces.as_ptr(), surfaces.len(), -1, &mut e) };
        self.check(e)?;
        Ok(t)
    }
    pub fn geo_volume(&self, shells: &[i32]) -> Result<i32> {
        let mut e = 0;
        let t = unsafe { self.lib.gmshModelGeoAddVolume(shells.as_ptr(), shells.len(), -1, &mut e) };
        self.check(e)?;
        Ok(t)
    }
    pub fn geo_sync(&self) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelGeoSynchronize(&mut e) };
        self.check(e)
    }
    pub fn geo_set_recombine(&self, dim: i32, tag: i32) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelGeoMeshSetRecombine(dim, tag, 45.0, &mut e) };
        self.check(e)
    }
    pub fn geo_extrude(&self, dt: &[DimTag], d: [f64; 3], layers: &[i32], heights: &[f64], recombine: bool) -> Result<Vec<DimTag>> {
        let mut e = 0;
        let f = flat(dt);
        let (mut p, mut n) = (std::ptr::null_mut(), 0usize);
        unsafe {
            self.lib.gmshModelGeoExtrude(
                f.as_ptr(),
                f.len(),
                d[0],
                d[1],
                d[2],
                &mut p,
                &mut n,
                layers.as_ptr(),
                layers.len(),
                heights.as_ptr(),
                heights.len(),
                recombine as c_int,
                &mut e,
            )
        };
        self.check(e)?;
        Ok(pairs(unsafe { self.take(p, n) }))
    }
    pub fn geo_extrude_boundary_layer(&self, dt: &[DimTag], layers: &[i32], heights: &[f64], recombine: bool) -> Result<Vec<DimTag>> {
        let mut e = 0;
        let f = flat(dt);
        let (mut p, mut n) = (std::ptr::null_mut(), 0usize);
        unsafe {
            self.lib.gmshModelGeoExtrudeBoundaryLayer(
                f.as_ptr(),
                f.len(),
                &mut p,
                &mut n,
                layers.as_ptr(),
                layers.len(),
                heights.as_ptr(),
                heights.len(),
                recombine as c_int,
                0,
                -1,
                &mut e,
            )
        };
        self.check(e)?;
        Ok(pairs(unsafe { self.take(p, n) }))
    }

    // ----- OpenCASCADE kernel ---------------------------------------------
    pub fn occ_import(&self, path: &Path) -> Result<Vec<DimTag>> {
        let mut e = 0;
        let p = cstr(&path.to_string_lossy());
        let fmt = cstr("");
        let (mut o, mut n) = (std::ptr::null_mut(), 0usize);
        unsafe { self.lib.gmshModelOccImportShapes(p.as_ptr(), &mut o, &mut n, 1, fmt.as_ptr(), &mut e) };
        self.check(e)?;
        Ok(pairs(unsafe { self.take(o, n) }))
    }
    pub fn occ_sync(&self) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshModelOccSynchronize(&mut e) };
        self.check(e)
    }
    pub fn occ_box(&self, lo: [f64; 3], hi: [f64; 3]) -> Result<i32> {
        let mut e = 0;
        let t = unsafe {
            self.lib.gmshModelOccAddBox(lo[0], lo[1], lo[2], hi[0] - lo[0], hi[1] - lo[1], hi[2] - lo[2], -1, &mut e)
        };
        self.check(e)?;
        Ok(t)
    }
    pub fn occ_bbox(&self, dim: i32, tag: i32) -> Result<([f64; 3], [f64; 3])> {
        let mut e = 0;
        let mut b = [0.0f64; 6];
        unsafe {
            let [x0, y0, z0, x1, y1, z1] = &mut b;
            self.lib.gmshModelOccGetBoundingBox(dim, tag, x0, y0, z0, x1, y1, z1, &mut e)
        };
        self.check(e)?;
        Ok(([b[0], b[1], b[2]], [b[3], b[4], b[5]]))
    }
    fn occ_boolean(&self, op: &str, obj: &[DimTag], tool: &[DimTag], remove_tool: bool) -> Result<(Vec<DimTag>, Vec<Vec<DimTag>>)> {
        let mut e = 0;
        let (fo, ft) = (flat(obj), flat(tool));
        let (mut out, mut nout) = (std::ptr::null_mut(), 0usize);
        let mut map: *mut *mut c_int = std::ptr::null_mut();
        let mut map_n: *mut usize = std::ptr::null_mut();
        let mut map_nn = 0usize;
        unsafe {
            let f = match op {
                "fragment" => self.lib.gmshModelOccFragment.as_ref().map_err(|e| anyhow!("{e}"))?,
                _ => self.lib.gmshModelOccCut.as_ref().map_err(|e| anyhow!("{e}"))?,
            };
            f(
                fo.as_ptr(),
                fo.len(),
                ft.as_ptr(),
                ft.len(),
                &mut out,
                &mut nout,
                &mut map,
                &mut map_n,
                &mut map_nn,
                -1,
                1,
                remove_tool as c_int,
                &mut e,
            )
        };
        self.check(e)?;
        unsafe {
            let o = pairs(self.take(out, nout));
            let ns = self.take(map_n, map_nn);
            let ps = self.take(map, map_nn);
            let m = (0..map_nn).map(|i| pairs(self.take(ps[i], ns[i]))).collect();
            Ok((o, m))
        }
    }
    pub fn occ_fragment(&self, obj: &[DimTag], tool: &[DimTag]) -> Result<(Vec<DimTag>, Vec<Vec<DimTag>>)> {
        self.occ_boolean("fragment", obj, tool, true)
    }
    pub fn occ_cut(&self, obj: &[DimTag], tool: &[DimTag], remove_tool: bool) -> Result<(Vec<DimTag>, Vec<Vec<DimTag>>)> {
        self.occ_boolean("cut", obj, tool, remove_tool)
    }

    // ----- logging ---------------------------------------------------------
    pub fn logger_start(&self) -> Result<()> {
        let mut e = 0;
        unsafe { self.lib.gmshLoggerStart(&mut e) };
        self.check(e)
    }
    /// Messages collected since the last call (the log is cleared).
    pub fn logger_take(&self) -> Vec<String> {
        let mut e = 0;
        let (mut p, mut n): (*mut *mut c_char, usize) = (std::ptr::null_mut(), 0);
        unsafe { self.lib.gmshLoggerGet(&mut p, &mut n, &mut e) };
        if e != 0 || p.is_null() {
            return vec![];
        }
        let ptrs = unsafe { self.take(p, n) };
        let out: Vec<String> = ptrs
            .into_iter()
            .map(|s| unsafe {
                let t = CStr::from_ptr(s).to_string_lossy().to_string();
                self.lib.gmshFree(s as *mut c_void);
                t
            })
            .collect();
        // restart to clear the buffer
        unsafe {
            let mut e2 = 0;
            self.lib.gmshLoggerStop(&mut e2);
            self.lib.gmshLoggerStart(&mut e2);
        }
        out
    }
}

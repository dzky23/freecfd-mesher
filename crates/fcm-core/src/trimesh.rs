//! Triangle surface meshes: checks, repair, feature-angle segmentation and
//! splitting of patches into disk-like pieces that Gmsh can reparametrize.

use glam::DVec3;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

/// An indexed triangle surface. `groups` holds one group id per triangle
/// (STL solids, OBJ groups, 3MF objects), named in `group_names`.
#[derive(Clone, Debug, Default)]
pub struct TriMesh {
    pub vertices: Vec<DVec3>,
    pub triangles: Vec<[u32; 3]>,
    pub groups: Vec<u32>,
    pub group_names: Vec<String>,
}

/// Result of [`TriMesh::check`].
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SurfaceReport {
    pub vertices: usize,
    pub triangles: usize,
    pub degenerate: usize,
    pub duplicates: usize,
    pub boundary_edges: usize,
    pub nonmanifold_edges: usize,
    pub inconsistent_edges: usize,
    pub holes: usize,
    pub components: usize,
    pub area: f64,
    pub volume: f64,
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
}

impl SurfaceReport {
    /// True if the surface is closed, manifold and consistently oriented.
    pub fn watertight(&self) -> bool {
        self.boundary_edges == 0 && self.nonmanifold_edges == 0 && self.inconsistent_edges == 0
    }
    pub fn has_problems(&self) -> bool {
        !self.watertight() || self.degenerate > 0 || self.duplicates > 0 || self.volume < 0.0
    }
    pub fn diagonal(&self) -> f64 {
        let a = DVec3::from(self.bbox_min);
        let b = DVec3::from(self.bbox_max);
        (b - a).length()
    }
}

/// What [`TriMesh::repair`] did.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RepairLog {
    pub welded_vertices: usize,
    pub removed_degenerate: usize,
    pub removed_duplicates: usize,
    pub flipped_triangles: usize,
    pub filled_holes: usize,
    pub unfilled_holes: usize,
}

impl RepairLog {
    pub fn changed(&self) -> bool {
        self.welded_vertices + self.removed_degenerate + self.removed_duplicates + self.flipped_triangles + self.filled_holes
            > 0
    }
}

/// Options for [`TriMesh::repair`].
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct RepairOptions {
    /// Merge vertices closer than this fraction of the bounding-box diagonal.
    pub weld_tolerance_rel: f64,
    pub remove_degenerate: bool,
    pub remove_duplicates: bool,
    /// Make orientation consistent and every closed shell point outward.
    pub orient_outward: bool,
    /// Close boundary loops with at most this many edges (0 = never).
    pub fill_holes_max_edges: usize,
}

impl Default for RepairOptions {
    fn default() -> Self {
        Self {
            weld_tolerance_rel: 1e-7,
            remove_degenerate: true,
            remove_duplicates: true,
            orient_outward: true,
            fill_holes_max_edges: 200,
        }
    }
}

#[inline]
fn ekey(a: u32, b: u32) -> (u32, u32) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

impl TriMesh {
    pub fn is_empty(&self) -> bool {
        self.triangles.is_empty()
    }

    pub fn bbox(&self) -> (DVec3, DVec3) {
        let mut lo = DVec3::splat(f64::INFINITY);
        let mut hi = DVec3::splat(f64::NEG_INFINITY);
        for t in &self.triangles {
            for &i in t {
                let p = self.vertices[i as usize];
                lo = lo.min(p);
                hi = hi.max(p);
            }
        }
        if self.triangles.is_empty() {
            (DVec3::ZERO, DVec3::ZERO)
        } else {
            (lo, hi)
        }
    }

    pub fn diagonal(&self) -> f64 {
        let (a, b) = self.bbox();
        (b - a).length()
    }

    /// Unnormalized triangle normal (length = 2 x area).
    #[inline]
    pub fn tri_cross(&self, t: usize) -> DVec3 {
        let [a, b, c] = self.triangles[t];
        let (a, b, c) = (self.vertices[a as usize], self.vertices[b as usize], self.vertices[c as usize]);
        (b - a).cross(c - a)
    }

    #[inline]
    pub fn tri_normal(&self, t: usize) -> DVec3 {
        self.tri_cross(t).normalize_or_zero()
    }

    #[inline]
    pub fn tri_centroid(&self, t: usize) -> DVec3 {
        let [a, b, c] = self.triangles[t];
        (self.vertices[a as usize] + self.vertices[b as usize] + self.vertices[c as usize]) / 3.0
    }

    pub fn area(&self) -> f64 {
        (0..self.triangles.len()).map(|t| 0.5 * self.tri_cross(t).length()).sum()
    }

    /// Signed enclosed volume (positive for outward-oriented closed shells).
    pub fn signed_volume(&self) -> f64 {
        self.signed_volume_of(0..self.triangles.len())
    }

    fn signed_volume_of(&self, tris: impl Iterator<Item = usize>) -> f64 {
        let mut v = 0.0;
        for t in tris {
            let [a, b, c] = self.triangles[t];
            let (a, b, c) = (self.vertices[a as usize], self.vertices[b as usize], self.vertices[c as usize]);
            v += a.dot(b.cross(c));
        }
        v / 6.0
    }

    /// Scale all coordinates (unit conversion, e.g. mm to m = 0.001).
    pub fn scale(&mut self, s: f64) {
        if s != 1.0 {
            for v in &mut self.vertices {
                *v *= s;
            }
        }
    }

    /// Map from undirected edge to the triangles using it, with the local
    /// direction (true if the triangle traverses the edge from low to high id).
    pub fn edge_map(&self) -> HashMap<(u32, u32), Vec<(u32, bool)>> {
        let mut m: HashMap<(u32, u32), Vec<(u32, bool)>> = HashMap::with_capacity(self.triangles.len() * 2);
        for (t, tri) in self.triangles.iter().enumerate() {
            for k in 0..3 {
                let a = tri[k];
                let b = tri[(k + 1) % 3];
                if a == b {
                    continue;
                }
                m.entry(ekey(a, b)).or_default().push((t as u32, a < b));
            }
        }
        m
    }

    fn is_degenerate(&self, t: usize, area_eps: f64) -> bool {
        let [a, b, c] = self.triangles[t];
        a == b || b == c || a == c || self.tri_cross(t).length() <= area_eps
    }

    fn area_eps(&self) -> f64 {
        let d = self.diagonal();
        (d * 1e-12).powi(2).max(f64::MIN_POSITIVE)
    }

    /// Analyse the surface without changing it.
    pub fn check(&self) -> SurfaceReport {
        let (lo, hi) = self.bbox();
        let eps = self.area_eps();
        let degenerate = (0..self.triangles.len()).filter(|&t| self.is_degenerate(t, eps)).count();
        let mut seen = std::collections::HashSet::with_capacity(self.triangles.len());
        let mut duplicates = 0;
        for t in &self.triangles {
            let mut k = *t;
            k.sort_unstable();
            if !seen.insert(k) {
                duplicates += 1;
            }
        }
        let em = self.edge_map();
        let mut boundary = 0;
        let mut nonmanifold = 0;
        let mut inconsistent = 0;
        for uses in em.values() {
            match uses.len() {
                1 => boundary += 1,
                2 => {
                    if uses[0].1 == uses[1].1 {
                        inconsistent += 1
                    }
                }
                _ => nonmanifold += 1,
            }
        }
        let holes = self.boundary_loops(&em).len();
        let comps = self.connected_components();
        let n_comp = comps.iter().copied().max().map(|m| m as usize + 1).unwrap_or(0);
        SurfaceReport {
            vertices: self.used_vertex_count(),
            triangles: self.triangles.len(),
            degenerate,
            duplicates,
            boundary_edges: boundary,
            nonmanifold_edges: nonmanifold,
            inconsistent_edges: inconsistent,
            holes,
            components: n_comp,
            area: self.area(),
            volume: self.signed_volume(),
            bbox_min: lo.to_array(),
            bbox_max: hi.to_array(),
        }
    }

    pub fn used_vertex_count(&self) -> usize {
        let mut used = vec![false; self.vertices.len()];
        for t in &self.triangles {
            for &i in t {
                used[i as usize] = true;
            }
        }
        used.iter().filter(|&&u| u).count()
    }

    /// Merge vertices closer than `tol`. Returns the number of merged vertices.
    pub fn weld(&mut self, tol: f64) -> usize {
        if self.vertices.is_empty() {
            return 0;
        }
        let tol = tol.max(f64::MIN_POSITIVE);
        let inv = 1.0 / tol;
        let cell = |p: DVec3| ((p.x * inv).floor() as i64, (p.y * inv).floor() as i64, (p.z * inv).floor() as i64);
        let mut grid: HashMap<(i64, i64, i64), Vec<u32>> = HashMap::with_capacity(self.vertices.len());
        let mut remap = vec![u32::MAX; self.vertices.len()];
        let mut new_verts: Vec<DVec3> = Vec::with_capacity(self.vertices.len());
        let tol2 = tol * tol;
        for (i, &p) in self.vertices.iter().enumerate() {
            let (cx, cy, cz) = cell(p);
            let mut found = None;
            'outer: for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(list) = grid.get(&(cx + dx, cy + dy, cz + dz)) {
                            for &j in list {
                                if new_verts[j as usize].distance_squared(p) <= tol2 {
                                    found = Some(j);
                                    break 'outer;
                                }
                            }
                        }
                    }
                }
            }
            let id = match found {
                Some(j) => j,
                None => {
                    let j = new_verts.len() as u32;
                    new_verts.push(p);
                    grid.entry((cx, cy, cz)).or_default().push(j);
                    j
                }
            };
            remap[i] = id;
        }
        let merged = self.vertices.len() - new_verts.len();
        for t in &mut self.triangles {
            for i in t.iter_mut() {
                *i = remap[*i as usize];
            }
        }
        self.vertices = new_verts;
        merged
    }

    fn retain_triangles(&mut self, keep: &[bool]) -> usize {
        let before = self.triangles.len();
        let mut tris = Vec::with_capacity(before);
        let mut groups = Vec::with_capacity(before);
        for (t, &k) in keep.iter().enumerate() {
            if k {
                tris.push(self.triangles[t]);
                groups.push(self.groups.get(t).copied().unwrap_or(0));
            }
        }
        self.triangles = tris;
        self.groups = groups;
        before - self.triangles.len()
    }

    pub fn remove_degenerate(&mut self) -> usize {
        let eps = self.area_eps();
        let keep: Vec<bool> = (0..self.triangles.len()).map(|t| !self.is_degenerate(t, eps)).collect();
        self.retain_triangles(&keep)
    }

    pub fn remove_duplicates(&mut self) -> usize {
        let mut seen = std::collections::HashSet::with_capacity(self.triangles.len());
        let keep: Vec<bool> = self
            .triangles
            .iter()
            .map(|t| {
                let mut k = *t;
                k.sort_unstable();
                seen.insert(k)
            })
            .collect();
        self.retain_triangles(&keep)
    }

    /// Connected components over shared edges; one id per triangle.
    pub fn connected_components(&self) -> Vec<u32> {
        let em = self.edge_map();
        self.flood(&em, |_, _| true)
    }

    /// Generic flood fill over manifold-or-not shared edges. `can_cross(t, u)`
    /// decides whether the fill may step from triangle t to neighbour u.
    fn flood(&self, em: &HashMap<(u32, u32), Vec<(u32, bool)>>, can_cross: impl Fn(u32, u32) -> bool) -> Vec<u32> {
        let n = self.triangles.len();
        let mut label = vec![u32::MAX; n];
        let mut next = 0u32;
        let mut queue = VecDeque::new();
        for seed in 0..n {
            if label[seed] != u32::MAX {
                continue;
            }
            label[seed] = next;
            queue.push_back(seed as u32);
            while let Some(t) = queue.pop_front() {
                let tri = self.triangles[t as usize];
                for k in 0..3 {
                    let e = ekey(tri[k], tri[(k + 1) % 3]);
                    if let Some(uses) = em.get(&e) {
                        for &(u, _) in uses {
                            if label[u as usize] == u32::MAX && can_cross(t, u) {
                                label[u as usize] = next;
                                queue.push_back(u);
                            }
                        }
                    }
                }
            }
            next += 1;
        }
        label
    }

    /// Make orientation consistent across manifold edges, then flip every
    /// closed component with negative volume so normals point outward.
    /// Returns the number of flipped triangles.
    pub fn orient_outward(&mut self) -> usize {
        let em = self.edge_map();
        let n = self.triangles.len();
        let mut visited = vec![false; n];
        let mut flip = vec![false; n];
        let mut comp_of = vec![0u32; n];
        let mut ncomp = 0u32;
        let mut queue = VecDeque::new();
        for seed in 0..n {
            if visited[seed] {
                continue;
            }
            visited[seed] = true;
            comp_of[seed] = ncomp;
            queue.push_back(seed);
            while let Some(t) = queue.pop_front() {
                let tri = self.triangles[t];
                for k in 0..3 {
                    let (a, b) = (tri[k], tri[(k + 1) % 3]);
                    let uses = match em.get(&ekey(a, b)) {
                        Some(u) if u.len() == 2 => u,
                        _ => continue, // only propagate over manifold edges
                    };
                    // direction of this edge in t, after t's own flip
                    let dir_t = (a < b) ^ flip[t];
                    for &(u, dir_u) in uses {
                        let u = u as usize;
                        if u == t || visited[u] {
                            continue;
                        }
                        visited[u] = true;
                        comp_of[u] = ncomp;
                        // consistent neighbours traverse the shared edge in opposite directions
                        flip[u] = dir_u == dir_t;
                        queue.push_back(u);
                    }
                }
            }
            ncomp += 1;
        }
        for t in 0..n {
            if flip[t] {
                self.triangles[t].swap(1, 2);
            }
        }
        // outward: per component signed volume
        let mut vol = vec![0.0f64; ncomp as usize];
        for t in 0..n {
            vol[comp_of[t] as usize] += self.signed_volume_of(std::iter::once(t));
        }
        let mut flipped = flip.iter().filter(|&&f| f).count();
        for t in 0..n {
            if vol[comp_of[t] as usize] < 0.0 {
                self.triangles[t].swap(1, 2);
                flipped += 1;
            }
        }
        flipped
    }

    /// Closed loops of boundary edges, each as an ordered vertex list that
    /// follows the direction of the adjacent triangle's edge.
    pub fn boundary_loops(&self, em: &HashMap<(u32, u32), Vec<(u32, bool)>>) -> Vec<Vec<u32>> {
        // directed boundary edges a->b as used by their only triangle
        let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
        for (&(lo, hi), uses) in em {
            if uses.len() == 1 {
                let (a, b) = if uses[0].1 { (lo, hi) } else { (hi, lo) };
                next.entry(a).or_default().push(b);
            }
        }
        let mut loops = Vec::new();
        let starts: Vec<u32> = next.keys().copied().collect();
        for s in starts {
            while let Some(list) = next.get_mut(&s) {
                let Some(first) = list.pop() else { break };
                let mut lp = vec![s];
                let mut cur = first;
                let mut ok = true;
                let mut guard = 0usize;
                while cur != s {
                    lp.push(cur);
                    guard += 1;
                    let nx = next.get_mut(&cur).and_then(|l| l.pop());
                    match nx {
                        Some(n) if guard < 10_000_000 => cur = n,
                        _ => {
                            ok = false;
                            break;
                        }
                    }
                }
                if ok && lp.len() >= 3 {
                    loops.push(lp);
                }
            }
        }
        loops
    }

    /// Close boundary loops with at most `max_edges` edges by a fan around the
    /// loop centroid. Returns (filled, left open).
    pub fn fill_holes(&mut self, max_edges: usize) -> (usize, usize) {
        let em = self.edge_map();
        let loops = self.boundary_loops(&em);
        let mut filled = 0;
        let mut open = 0;
        for lp in loops {
            if max_edges == 0 || lp.len() > max_edges {
                open += 1;
                continue;
            }
            let c = lp.iter().map(|&i| self.vertices[i as usize]).sum::<DVec3>() / lp.len() as f64;
            let ci = self.vertices.len() as u32;
            self.vertices.push(c);
            let g = self.group_names.len() as u32;
            // the loop follows the existing triangles' edge direction, so the
            // patch must traverse each edge backwards: (b, a, c)
            for k in 0..lp.len() {
                let a = lp[k];
                let b = lp[(k + 1) % lp.len()];
                self.triangles.push([b, a, ci]);
                self.groups.push(g);
            }
            filled += 1;
        }
        if filled > 0 {
            self.group_names.push("filled_holes".into());
        }
        (filled, open)
    }

    /// Run the configured repair steps.
    pub fn repair(&mut self, opt: &RepairOptions) -> RepairLog {
        self.ensure_groups();
        let mut log = RepairLog::default();
        let tol = opt.weld_tolerance_rel * self.diagonal();
        if opt.weld_tolerance_rel > 0.0 {
            log.welded_vertices = self.weld(tol);
        }
        if opt.remove_degenerate {
            log.removed_degenerate = self.remove_degenerate();
        }
        if opt.remove_duplicates {
            log.removed_duplicates = self.remove_duplicates();
        }
        if opt.fill_holes_max_edges > 0 {
            let (f, o) = self.fill_holes(opt.fill_holes_max_edges);
            log.filled_holes = f;
            log.unfilled_holes = o;
        }
        if opt.orient_outward {
            log.flipped_triangles = self.orient_outward();
        }
        self.compact();
        log
    }

    pub fn ensure_groups(&mut self) {
        if self.groups.len() != self.triangles.len() {
            self.groups = vec![0; self.triangles.len()];
        }
        if self.group_names.is_empty() {
            self.group_names.push("surface".into());
        }
    }

    /// Drop unused vertices and renumber.
    pub fn compact(&mut self) {
        let mut map = vec![u32::MAX; self.vertices.len()];
        let mut verts = Vec::new();
        for t in &mut self.triangles {
            for i in t.iter_mut() {
                let m = &mut map[*i as usize];
                if *m == u32::MAX {
                    *m = verts.len() as u32;
                    verts.push(self.vertices[*i as usize]);
                }
                *i = *m;
            }
        }
        self.vertices = verts;
    }

    /// Split the surface into smooth segments: neighbouring triangles join the
    /// same segment if the angle between their normals is below
    /// `feature_angle_deg` and they share a manifold edge. If `respect_groups`
    /// is set, file groups (STL solids, OBJ groups) also separate segments.
    pub fn segment_by_feature_angle(&self, feature_angle_deg: f64, respect_groups: bool) -> Vec<u32> {
        let em = self.edge_map();
        let cos_lim = feature_angle_deg.to_radians().cos();
        let normals: Vec<DVec3> = (0..self.triangles.len()).map(|t| self.tri_normal(t)).collect();
        let groups = &self.groups;
        // Crossing is allowed only over manifold edges; check via the edge map.
        let tri_edges_manifold = |t: u32, u: u32| -> bool {
            let a = self.triangles[t as usize];
            for k in 0..3 {
                let e = ekey(a[k], a[(k + 1) % 3]);
                if let Some(uses) = em.get(&e) {
                    if uses.iter().any(|x| x.0 == u) {
                        return uses.len() == 2;
                    }
                }
            }
            false
        };
        self.flood(&em, |t, u| {
            if respect_groups && groups.get(t as usize) != groups.get(u as usize) {
                return false;
            }
            normals[t as usize].dot(normals[u as usize]) >= cos_lim && tri_edges_manifold(t, u)
        })
    }

    /// Topology of a set of triangles: (Euler characteristic, boundary loops).
    pub fn patch_topology(&self, tris: &[u32]) -> (i64, usize) {
        let mut verts = std::collections::HashSet::new();
        let mut edges: HashMap<(u32, u32), (u32, u32, u32)> = HashMap::new(); // count, a, b (directed of first use)
        for &t in tris {
            let tri = self.triangles[t as usize];
            for k in 0..3 {
                verts.insert(tri[k]);
                let (a, b) = (tri[k], tri[(k + 1) % 3]);
                let e = edges.entry(ekey(a, b)).or_insert((0, a, b));
                e.0 += 1;
            }
        }
        let chi = verts.len() as i64 - edges.len() as i64 + tris.len() as i64;
        // count boundary loops by walking boundary edges
        let mut next: HashMap<u32, Vec<u32>> = HashMap::new();
        for &(c, a, b) in edges.values() {
            if c == 1 {
                next.entry(a).or_default().push(b);
            }
        }
        let mut loops = 0;
        let keys: Vec<u32> = next.keys().copied().collect();
        for s in keys {
            while let Some(first) = next.get_mut(&s).and_then(|l| l.pop()) {
                let mut cur = first;
                let mut guard = 0;
                while cur != s && guard < 10_000_000 {
                    guard += 1;
                    match next.get_mut(&cur).and_then(|l| l.pop()) {
                        Some(n) => cur = n,
                        None => break,
                    }
                }
                loops += 1;
            }
        }
        (chi, loops)
    }

    /// Split every label region into pieces that are topological disks
    /// (one boundary loop, Euler characteristic 1), which Gmsh needs to
    /// reparametrize and remesh a discrete surface. Returns a piece id per
    /// triangle and, per piece, the label it came from.
    pub fn split_into_disks(&self, labels: &[u32]) -> (Vec<u32>, Vec<u32>) {
        let em = self.edge_map();
        let mut piece = vec![u32::MAX; self.triangles.len()];
        let mut piece_label = Vec::new();
        // connected components of each label
        let comp = self.flood(&em, |t, u| labels[t as usize] == labels[u as usize]);
        let ncomp = comp.iter().copied().max().map(|m| m + 1).unwrap_or(0) as usize;
        let mut members: Vec<Vec<u32>> = vec![Vec::new(); ncomp];
        for (t, &c) in comp.iter().enumerate() {
            members[c as usize].push(t as u32);
        }
        let mut stack: Vec<(Vec<u32>, u32)> = members.into_iter().filter(|m| !m.is_empty()).map(|m| (m, 0)).collect();
        while let Some((tris, depth)) = stack.pop() {
            let (chi, loops) = self.patch_topology(&tris);
            let is_disk = chi == 1 && loops == 1;
            if is_disk || depth >= 12 || tris.len() < 4 {
                let id = piece_label.len() as u32;
                piece_label.push(labels[tris[0] as usize]);
                for &t in &tris {
                    piece[t as usize] = id;
                }
                continue;
            }
            // split along the longest principal extent through the median
            let cents: Vec<DVec3> = tris.iter().map(|&t| self.tri_centroid(t as usize)).collect();
            let axis = principal_axis(&cents);
            let mut proj: Vec<f64> = cents.iter().map(|c| c.dot(axis)).collect();
            let mut sorted = proj.clone();
            sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let median = sorted[sorted.len() / 2];
            let side: HashMap<u32, bool> = tris.iter().zip(proj.drain(..)).map(|(&t, p)| (t, p < median)).collect();
            // components of each side
            let in_set: HashMap<u32, bool> = side.clone();
            let sub = self.flood_subset(&em, &tris, |t, u| in_set.get(&u).is_some() && side[&t] == side[&u]);
            for s in sub {
                if s.len() == tris.len() {
                    // could not split (degenerate); accept as is
                    let id = piece_label.len() as u32;
                    piece_label.push(labels[s[0] as usize]);
                    for &t in &s {
                        piece[t as usize] = id;
                    }
                } else {
                    stack.push((s, depth + 1));
                }
            }
        }
        (piece, piece_label)
    }

    fn flood_subset(
        &self,
        em: &HashMap<(u32, u32), Vec<(u32, bool)>>,
        tris: &[u32],
        can_cross: impl Fn(u32, u32) -> bool,
    ) -> Vec<Vec<u32>> {
        let mut seen: HashMap<u32, bool> = tris.iter().map(|&t| (t, false)).collect();
        let mut out = Vec::new();
        let mut queue = VecDeque::new();
        for &seed in tris {
            if seen[&seed] {
                continue;
            }
            seen.insert(seed, true);
            let mut comp = vec![seed];
            queue.push_back(seed);
            while let Some(t) = queue.pop_front() {
                let tri = self.triangles[t as usize];
                for k in 0..3 {
                    if let Some(uses) = em.get(&ekey(tri[k], tri[(k + 1) % 3])) {
                        for &(u, _) in uses {
                            if let Some(s) = seen.get_mut(&u) {
                                if !*s && can_cross(t, u) {
                                    *s = true;
                                    comp.push(u);
                                    queue.push_back(u);
                                }
                            }
                        }
                    }
                }
            }
            out.push(comp);
        }
        out
    }

    /// Point-in-closed-surface test by ray parity (three skewed rays, majority).
    pub fn contains(&self, p: DVec3) -> bool {
        let dirs = [
            DVec3::new(0.577_215, 0.612_345, 0.540_101).normalize(),
            DVec3::new(-0.301_2, 0.812_7, -0.498_9).normalize(),
            DVec3::new(0.705_1, -0.302_3, -0.641_7).normalize(),
        ];
        let mut inside_votes = 0;
        for d in dirs {
            let mut hits = 0;
            for tri in &self.triangles {
                let (a, b, c) = (self.vertices[tri[0] as usize], self.vertices[tri[1] as usize], self.vertices[tri[2] as usize]);
                if ray_triangle(p, d, a, b, c).is_some() {
                    hits += 1;
                }
            }
            if hits % 2 == 1 {
                inside_votes += 1;
            }
        }
        inside_votes >= 2
    }

    /// Index of the triangle whose centroid is closest to `p`.
    pub fn nearest_triangle(&self, p: DVec3) -> Option<usize> {
        (0..self.triangles.len()).min_by(|&a, &b| {
            self.tri_centroid(a).distance_squared(p).partial_cmp(&self.tri_centroid(b).distance_squared(p)).unwrap()
        })
    }

    /// Ray-triangle picking (Moller-Trumbore). Returns (triangle, distance).
    pub fn pick(&self, origin: DVec3, dir: DVec3) -> Option<(usize, f64)> {
        let mut best: Option<(usize, f64)> = None;
        for (t, tri) in self.triangles.iter().enumerate() {
            let (a, b, c) =
                (self.vertices[tri[0] as usize], self.vertices[tri[1] as usize], self.vertices[tri[2] as usize]);
            if let Some(d) = ray_triangle(origin, dir, a, b, c) {
                if best.map_or(true, |(_, bd)| d < bd) {
                    best = Some((t, d));
                }
            }
        }
        best
    }
}

/// Moller-Trumbore ray/triangle intersection, two-sided.
pub fn ray_triangle(o: DVec3, d: DVec3, a: DVec3, b: DVec3, c: DVec3) -> Option<f64> {
    let e1 = b - a;
    let e2 = c - a;
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-18 {
        return None;
    }
    let inv = 1.0 / det;
    let s = o - a;
    let u = s.dot(p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t > 0.0).then_some(t)
}

/// Direction of largest spread of a point set (power iteration on covariance).
pub fn principal_axis(pts: &[DVec3]) -> DVec3 {
    if pts.is_empty() {
        return DVec3::X;
    }
    let c = pts.iter().copied().sum::<DVec3>() / pts.len() as f64;
    let mut m = [[0.0f64; 3]; 3];
    for p in pts {
        let d = (*p - c).to_array();
        for i in 0..3 {
            for j in 0..3 {
                m[i][j] += d[i] * d[j];
            }
        }
    }
    // start from the axis of largest variance for robust convergence
    let mut v = if m[0][0] >= m[1][1] && m[0][0] >= m[2][2] {
        DVec3::X
    } else if m[1][1] >= m[2][2] {
        DVec3::Y
    } else {
        DVec3::Z
    };
    v += DVec3::new(1e-3, 2e-3, 3e-3);
    for _ in 0..50 {
        let a = v.to_array();
        let w = DVec3::new(
            m[0][0] * a[0] + m[0][1] * a[1] + m[0][2] * a[2],
            m[1][0] * a[0] + m[1][1] * a[1] + m[1][2] * a[2],
            m[2][0] * a[0] + m[2][1] * a[1] + m[2][2] * a[2],
        );
        let l = w.length();
        if l < 1e-300 {
            return DVec3::X;
        }
        v = w / l;
    }
    v
}

/// Per-segment summary used for UI lists and rule-based patch selection.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SegmentInfo {
    pub id: u32,
    pub triangles: usize,
    pub area: f64,
    pub centroid: [f64; 3],
    pub normal: [f64; 3],
    pub bbox_min: [f64; 3],
    pub bbox_max: [f64; 3],
}

pub fn segment_infos(mesh: &TriMesh, seg: &[u32]) -> Vec<SegmentInfo> {
    let n = seg.iter().copied().max().map(|m| m as usize + 1).unwrap_or(0);
    let mut area = vec![0.0; n];
    let mut cent = vec![DVec3::ZERO; n];
    let mut nrm = vec![DVec3::ZERO; n];
    let mut cnt = vec![0usize; n];
    let mut lo = vec![DVec3::splat(f64::INFINITY); n];
    let mut hi = vec![DVec3::splat(f64::NEG_INFINITY); n];
    for (t, &s) in seg.iter().enumerate() {
        let s = s as usize;
        let cr = mesh.tri_cross(t);
        let a = 0.5 * cr.length();
        area[s] += a;
        cent[s] += mesh.tri_centroid(t) * a;
        nrm[s] += cr * 0.5;
        cnt[s] += 1;
        for &i in &mesh.triangles[t] {
            let p = mesh.vertices[i as usize];
            lo[s] = lo[s].min(p);
            hi[s] = hi[s].max(p);
        }
    }
    (0..n)
        .map(|s| SegmentInfo {
            id: s as u32,
            triangles: cnt[s],
            area: area[s],
            centroid: if area[s] > 0.0 { (cent[s] / area[s]).to_array() } else { lo[s].to_array() },
            normal: nrm[s].normalize_or_zero().to_array(),
            bbox_min: lo[s].to_array(),
            bbox_max: hi[s].to_array(),
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests_support {
    use super::*;

    pub fn cube() -> TriMesh {
        let v = [
            [0., 0., 0.],
            [1., 0., 0.],
            [1., 1., 0.],
            [0., 1., 0.],
            [0., 0., 1.],
            [1., 0., 1.],
            [1., 1., 1.],
            [0., 1., 1.],
        ];
        // outward oriented
        let t = [
            [0, 2, 1],
            [0, 3, 2],
            [4, 5, 6],
            [4, 6, 7],
            [0, 1, 5],
            [0, 5, 4],
            [1, 2, 6],
            [1, 6, 5],
            [2, 3, 7],
            [2, 7, 6],
            [3, 0, 4],
            [3, 4, 7],
        ];
        TriMesh {
            vertices: v.iter().map(|a| DVec3::from(*a)).collect(),
            triangles: t.to_vec(),
            groups: vec![0; 12],
            group_names: vec!["cube".into()],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::tests_support::cube;
    use super::*;

    #[test]
    fn cube_is_watertight_with_unit_volume() {
        let m = cube();
        let r = m.check();
        assert!(r.watertight(), "{r:?}");
        assert!((r.volume - 1.0).abs() < 1e-12);
        assert_eq!(r.components, 1);
    }

    #[test]
    fn orient_fixes_flipped_and_inverted() {
        let mut m = cube();
        m.triangles[3].swap(1, 2);
        assert_eq!(m.check().inconsistent_edges, 3);
        m.orient_outward();
        let r = m.check();
        assert!(r.watertight());
        assert!(r.volume > 0.0);
        // fully inverted
        for t in &mut m.triangles {
            t.swap(1, 2);
        }
        assert!(m.check().volume < 0.0);
        m.orient_outward();
        assert!(m.check().volume > 0.0);
    }

    #[test]
    fn hole_fill_closes_cube() {
        let mut m = cube();
        m.triangles.truncate(10); // remove +y? removes last two triangles (x=0 face)
        m.groups.truncate(10);
        let r = m.check();
        assert_eq!(r.holes, 1);
        let (f, o) = m.fill_holes(10);
        assert_eq!((f, o), (1, 0));
        let r = m.check();
        assert!(r.watertight(), "{r:?}");
        assert!((r.volume - 1.0).abs() < 1e-12);
    }

    #[test]
    fn feature_angle_splits_cube_faces() {
        let m = cube();
        let seg = m.segment_by_feature_angle(30.0, false);
        assert_eq!(seg.iter().copied().max().unwrap() + 1, 6);
        let (piece, _) = m.split_into_disks(&seg);
        assert_eq!(piece.iter().copied().max().unwrap() + 1, 6);
    }

    #[test]
    fn closed_surface_is_split_into_disks() {
        let m = cube();
        let labels = vec![0u32; 12];
        let (piece, plabel) = m.split_into_disks(&labels);
        assert!(plabel.len() >= 2);
        let np = plabel.len();
        for p in 0..np as u32 {
            let tris: Vec<u32> = (0..12).filter(|&t| piece[t as usize] == p).collect();
            let (chi, loops) = m.patch_topology(&tris);
            assert_eq!((chi, loops), (1, 1));
        }
    }

    #[test]
    fn contains_point() {
        let m = cube();
        assert!(m.contains(DVec3::splat(0.5)));
        assert!(!m.contains(DVec3::new(1.5, 0.5, 0.5)));
    }

    #[test]
    fn weld_merges_close_vertices() {
        let mut m = cube();
        // duplicate vertex 6 slightly displaced, used by one triangle
        m.vertices.push(DVec3::new(1.0 + 1e-10, 1.0, 1.0));
        m.triangles[2][2] = 8;
        assert!(!m.check().watertight());
        assert_eq!(m.weld(1e-8), 1);
        assert!(m.check().watertight());
    }
}

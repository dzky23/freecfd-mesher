//! From a raster image to planar geometry: labels per pixel (threshold or
//! colours), clean-up, a shared boundary graph between labels (so regions meet
//! conformally), smoothed and simplified chains, and closed loops per region.

use crate::patches::Patch;
use crate::project::{ImageMode, ImageSettings, PatchKind, PatchRule, RegionRole, Selector, Side};
use anyhow::{bail, Context, Result};
use image::RgbImage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

pub const OUTSIDE: u16 = u16::MAX;

/// One label per pixel, row-major, row 0 at the top of the image.
#[derive(Clone, Debug)]
pub struct Labels {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u16>,
    /// representative colour per label
    pub colors: Vec<[u8; 3]>,
    pub names: Vec<String>,
    pub roles: Vec<RegionRole>,
}

impl Labels {
    #[inline]
    pub fn at(&self, x: i64, y: i64) -> u16 {
        if x < 0 || y < 0 || x >= self.width as i64 || y >= self.height as i64 {
            OUTSIDE
        } else {
            self.data[y as usize * self.width + x as usize]
        }
    }
    pub fn n_labels(&self) -> usize {
        self.colors.len()
    }
    pub fn pixel_counts(&self) -> Vec<usize> {
        let mut c = vec![0; self.n_labels()];
        for &l in &self.data {
            if (l as usize) < c.len() {
                c[l as usize] += 1;
            }
        }
        c
    }
    /// Save as a colour PNG (the GUI's manual edits are stored this way).
    pub fn save_png(&self, path: &Path) -> Result<()> {
        let mut img = RgbImage::new(self.width as u32, self.height as u32);
        for (i, &l) in self.data.iter().enumerate() {
            let c = self.colors.get(l as usize).copied().unwrap_or([0, 0, 0]);
            img.put_pixel((i % self.width) as u32, (i / self.width) as u32, image::Rgb(c));
        }
        img.save(path).with_context(|| format!("writing {}", path.display()))?;
        Ok(())
    }
}

pub fn load_rgb(path: &Path) -> Result<RgbImage> {
    Ok(image::open(path).with_context(|| format!("opening image {}", path.display()))?.to_rgb8())
}

#[inline]
pub fn luminance(p: [u8; 3]) -> u8 {
    ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8
}

/// Otsu's threshold on 8-bit luminance.
pub fn otsu(img: &RgbImage) -> u8 {
    let mut hist = [0u64; 256];
    for p in img.pixels() {
        hist[luminance(p.0) as usize] += 1;
    }
    let total: u64 = hist.iter().sum();
    let sum: f64 = hist.iter().enumerate().map(|(i, &h)| i as f64 * h as f64).sum();
    let (mut sum_b, mut w_b) = (0.0, 0u64);
    let (mut best, mut best_t) = (0.0, 127u8);
    for t in 0..256 {
        w_b += hist[t];
        if w_b == 0 {
            continue;
        }
        let w_f = total - w_b;
        if w_f == 0 {
            break;
        }
        sum_b += t as f64 * hist[t] as f64;
        let m_b = sum_b / w_b as f64;
        let m_f = (sum - sum_b) / w_f as f64;
        let between = w_b as f64 * w_f as f64 * (m_b - m_f).powi(2);
        if between > best {
            best = between;
            best_t = t as u8;
        }
    }
    best_t
}

/// Guess whether an image is a colour-coded mask (several saturated colours)
/// or a silhouette/drawing to threshold.
pub fn suggest_mode(img: &RgbImage) -> ImageMode {
    let n = (img.width() * img.height()).max(1) as f64;
    let mut buckets: HashMap<[u8; 3], usize> = HashMap::new();
    let mut saturated = 0usize;
    for p in img.pixels() {
        let [r, g, b] = p.0;
        let sat = r.max(g).max(b) - r.min(g).min(b);
        if sat > 60 {
            saturated += 1;
        }
        *buckets.entry([r >> 5, g >> 5, b >> 5]).or_default() += 1;
    }
    let big = buckets.values().filter(|&&c| c as f64 > 0.01 * n).count();
    if saturated as f64 > 0.05 * n && big >= 2 {
        ImageMode::ColorRegions
    } else {
        ImageMode::Threshold
    }
}

/// Labels from the image settings: threshold (object/background), colour
/// regions, or a saved label PNG. Small specks are merged afterwards.
pub fn make_labels(img: &RgbImage, s: &ImageSettings) -> Labels {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut lab = match s.mode {
        ImageMode::Threshold => {
            let t = s.threshold.map(|t| (t.clamp(0.0, 1.0) * 255.0) as u8).unwrap_or_else(|| otsu(img));
            let data = img.pixels().map(|p| if luminance(p.0) <= t { 0u16 } else { 1u16 }).collect();
            Labels {
                width: w,
                height: h,
                data,
                colors: vec![[40, 40, 40], [235, 235, 235]],
                names: vec!["object".into(), "background".into()],
                roles: vec![s.object_role, s.background_role],
            }
        }
        ImageMode::ColorRegions => color_labels(img, s.color_tolerance, &s.colors),
    };
    merge_small_regions(&mut lab, s.min_region_px);
    lab
}

fn color_labels(img: &RgbImage, tol: u8, roles: &[crate::project::ColorRole]) -> Labels {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut cache: HashMap<[u8; 3], u16> = HashMap::new();
    let mut data = Vec::with_capacity(w * h);
    // pre-seed palette with the configured colours so their labels are stable
    for r in roles {
        palette.push(r.color);
    }
    for p in img.pixels() {
        let c = p.0;
        let l = *cache.entry(c).or_insert_with(|| {
            let near = palette.iter().position(|q| {
                (q[0] as i16 - c[0] as i16).abs() <= tol as i16
                    && (q[1] as i16 - c[1] as i16).abs() <= tol as i16
                    && (q[2] as i16 - c[2] as i16).abs() <= tol as i16
            });
            match near {
                Some(i) => i as u16,
                None => {
                    palette.push(c);
                    (palette.len() - 1) as u16
                }
            }
        });
        data.push(l);
    }
    let names = (0..palette.len())
        .map(|i| roles.get(i).map(|r| r.name.clone()).unwrap_or_else(|| format!("region_{}", i + 1)))
        .collect();
    let rl = (0..palette.len()).map(|i| roles.get(i).map(|r| r.role).unwrap_or(RegionRole::Fluid)).collect();
    Labels { width: w, height: h, data, colors: palette, names, roles: rl }
}

/// Reassign 4-connected components smaller than `min_px` to the most common
/// neighbouring label, then drop labels that became empty.
pub fn merge_small_regions(lab: &mut Labels, min_px: usize) {
    if min_px == 0 {
        return;
    }
    let (w, h) = (lab.width, lab.height);
    for _round in 0..4 {
        let mut comp = vec![u32::MAX; w * h];
        let mut changed = false;
        let mut stack = Vec::new();
        let mut members = Vec::new();
        for start in 0..w * h {
            if comp[start] != u32::MAX {
                continue;
            }
            let l = lab.data[start];
            comp[start] = start as u32;
            stack.push(start);
            members.clear();
            let mut neigh: HashMap<u16, usize> = HashMap::new();
            while let Some(i) = stack.pop() {
                members.push(i);
                let (x, y) = ((i % w) as i64, (i / w) as i64);
                for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
                    let (nx, ny) = (x + dx, y + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = ny as usize * w + nx as usize;
                    if lab.data[j] == l {
                        if comp[j] == u32::MAX {
                            comp[j] = start as u32;
                            stack.push(j);
                        }
                    } else {
                        *neigh.entry(lab.data[j]).or_default() += 1;
                    }
                }
            }
            if members.len() < min_px {
                if let Some((&nl, _)) = neigh.iter().max_by_key(|(_, &c)| c) {
                    for &i in &members {
                        lab.data[i] = nl;
                    }
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    // compact labels
    let counts = lab.pixel_counts();
    let mut remap = vec![u16::MAX; counts.len()];
    let mut colors = Vec::new();
    let mut names = Vec::new();
    let mut roles = Vec::new();
    for (i, &c) in counts.iter().enumerate() {
        if c > 0 {
            remap[i] = colors.len() as u16;
            colors.push(lab.colors[i]);
            names.push(lab.names[i].clone());
            roles.push(lab.roles[i]);
        }
    }
    for l in &mut lab.data {
        *l = remap[*l as usize];
    }
    lab.colors = colors;
    lab.names = names;
    lab.roles = roles;
}

/// A boundary polyline between two labels. `left` lies to the left when
/// walking from the first to the last point (y up, physical frame).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Chain {
    pub points: Vec<[f64; 2]>,
    pub left: u16,
    pub right: u16,
    pub closed: bool,
    /// boundary patch index into `PlanarGeometry::patches`
    pub patch: u32,
}

/// One planar face of a region: outer loop and holes, as (chain, reversed).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Face {
    pub outer: Vec<(usize, bool)>,
    pub holes: Vec<Vec<(usize, bool)>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Region {
    pub label: u16,
    pub name: String,
    pub role: RegionRole,
    pub faces: Vec<Face>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PlanarGeometry {
    pub width: f64,
    pub height: f64,
    pub chains: Vec<Chain>,
    pub regions: Vec<Region>,
    pub patches: Vec<Patch>,
}

/// Build the planar geometry from labels.
/// `pixel` = physical size of one pixel; `inlet_side` names the inflow border.
pub fn planar_geometry(lab: &Labels, pixel: f64, simplify_px: f64, inlet_side: Side) -> Result<PlanarGeometry> {
    let (w, h) = (lab.width as i64, lab.height as i64);
    let cw = w + 1;
    let corner = |x: i64, y: i64| (y * cw + x) as u32;
    // directed canonical edges: (from corner, to corner, left label, right label)
    let mut edges: Vec<(u32, u32, u16, u16)> = Vec::new();
    for y in 0..=h {
        for x in 0..w {
            let up = lab.at(x, y - 1);
            let down = lab.at(x, y);
            if up != down {
                edges.push((corner(x, y), corner(x + 1, y), up, down));
            }
        }
    }
    for y in 0..h {
        for x in 0..=w {
            let l = lab.at(x, y); // left of a downward walk is +x
            let r = lab.at(x - 1, y);
            if l != r {
                edges.push((corner(x, y), corner(x, y + 1), l, r));
            }
        }
    }
    if edges.is_empty() {
        bail!("the image has no boundaries");
    }
    // incidence
    let mut inc: HashMap<u32, Vec<usize>> = HashMap::new();
    for (i, e) in edges.iter().enumerate() {
        inc.entry(e.0).or_default().push(i);
        inc.entry(e.1).or_default().push(i);
    }
    let image_corners = [corner(0, 0), corner(w, 0), corner(0, h), corner(w, h)];
    let is_junction = |c: u32| -> bool { inc.get(&c).map_or(0, |v| v.len()) != 2 || image_corners.contains(&c) };
    let mut used = vec![false; edges.len()];
    let mut raw_chains: Vec<(Vec<u32>, u16, u16, bool)> = Vec::new();
    let walk = |start: u32, first: usize, used: &mut Vec<bool>| -> (Vec<u32>, u16, u16) {
        let e = edges[first];
        let forward = e.0 == start;
        let (left, right) = if forward { (e.2, e.3) } else { (e.3, e.2) };
        let mut pts = vec![start];
        let mut cur_edge = first;
        let mut cur = start;
        loop {
            used[cur_edge] = true;
            let e = edges[cur_edge];
            let next = if e.0 == cur { e.1 } else { e.0 };
            pts.push(next);
            cur = next;
            if is_junction(cur) || cur == start {
                break;
            }
            let Some(&ne) = inc[&cur].iter().find(|&&k| !used[k]) else { break };
            cur_edge = ne;
        }
        (pts, left, right)
    };
    let mut junctions: Vec<u32> = inc.keys().copied().filter(|&c| is_junction(c)).collect();
    junctions.sort_unstable();
    for j in junctions {
        for k in 0..inc[&j].len() {
            let ei = inc[&j][k];
            if !used[ei] {
                let (pts, l, r) = walk(j, ei, &mut used);
                raw_chains.push((pts, l, r, false));
            }
        }
    }
    for ei in 0..edges.len() {
        if !used[ei] {
            let start = edges[ei].0;
            let (pts, l, r) = walk(start, ei, &mut used);
            raw_chains.push((pts, l, r, true));
        }
    }

    // to physical coordinates (y up), smooth, simplify
    let to_xy = |c: u32| -> [f64; 2] {
        let x = (c as i64 % cw) as f64;
        let y = (c as i64 / cw) as f64;
        [x, h as f64 - y]
    };
    let mut chains: Vec<Chain> = Vec::with_capacity(raw_chains.len());
    for (pts, left, right, closed) in raw_chains {
        let mut p: Vec<[f64; 2]> = pts.iter().map(|&c| to_xy(c)).collect();
        let on_border = left == OUTSIDE || right == OUTSIDE;
        if !on_border {
            smooth(&mut p, closed, 2);
        }
        let mut p = simplify(&p, simplify_px.max(0.05), closed);
        for q in &mut p {
            q[0] *= pixel;
            q[1] *= pixel;
        }
        chains.push(Chain { points: p, left, right, closed, patch: u32::MAX });
    }

    // regions: loops of chains with the label on the left
    let mut regions = Vec::new();
    for (l, name) in lab.names.iter().enumerate() {
        let role = lab.roles[l];
        if role == RegionRole::Ignore {
            continue;
        }
        let l = l as u16;
        let oriented: Vec<(usize, bool)> = chains
            .iter()
            .enumerate()
            .filter_map(|(i, c)| {
                if c.left == l {
                    Some((i, false))
                } else if c.right == l {
                    Some((i, true))
                } else {
                    None
                }
            })
            .collect();
        if oriented.is_empty() {
            continue;
        }
        let loops = link_loops(&chains, &oriented)?;
        let faces = nest_loops(&chains, loops);
        regions.push(Region { label: l, name: name.clone(), role, faces });
    }
    if regions.is_empty() {
        bail!("no region is set to be meshed (all are 'ignore')");
    }

    // default boundary patches
    let width = w as f64 * pixel;
    let height = h as f64 * pixel;
    let meshed = |lbl: u16| lbl != OUTSIDE && lab.roles.get(lbl as usize).map_or(false, |r| *r != RegionRole::Ignore);
    let mut patches: Vec<Patch> = Vec::new();
    let patch_id = |name: String, kind: PatchKind, patches: &mut Vec<Patch>| -> u32 {
        if let Some(i) = patches.iter().position(|p| p.name == name) {
            i as u32
        } else {
            patches.push(Patch { name, kind });
            (patches.len() - 1) as u32
        }
    };
    for c in chains.iter_mut() {
        let (a, b) = (c.left, c.right);
        let (ma, mb) = (meshed(a), meshed(b));
        if !ma && !mb {
            continue; // not part of the mesh
        }
        let (name, kind) = if a == OUTSIDE || b == OUTSIDE {
            let side = border_side(&c.points, width, height);
            let kind = if side == inlet_side {
                PatchKind::Inlet
            } else if side == inlet_side.opposite() {
                PatchKind::Outlet
            } else {
                PatchKind::Wall
            };
            (side_name(side).to_string(), kind)
        } else if ma && mb {
            let (x, y) = if a < b { (a, b) } else { (b, a) };
            (format!("{}_{}", lab.names[x as usize], lab.names[y as usize]), PatchKind::Interface)
        } else {
            let other = if ma { b } else { a };
            (lab.names[other as usize].clone(), PatchKind::Wall)
        };
        c.patch = patch_id(name, kind, &mut patches);
    }
    Ok(PlanarGeometry { width, height, chains, regions, patches })
}

pub fn side_name(s: Side) -> &'static str {
    match s {
        Side::XMin => "left",
        Side::XMax => "right",
        Side::YMin => "bottom",
        Side::YMax => "top",
        Side::ZMin => "back",
        Side::ZMax => "front",
    }
}

fn border_side(p: &[[f64; 2]], w: f64, h: f64) -> Side {
    let mid = p[p.len() / 2];
    let m = [(p[0][0] + p[p.len() - 1][0] + mid[0]) / 3.0, (p[0][1] + p[p.len() - 1][1] + mid[1]) / 3.0];
    let d = [(m[0], Side::XMin), (w - m[0], Side::XMax), (m[1], Side::YMin), (h - m[1], Side::YMax)];
    d.iter().min_by(|a, b| a.0.partial_cmp(&b.0).unwrap()).unwrap().1
}

fn smooth(p: &mut [[f64; 2]], closed: bool, iters: usize) {
    let n = p.len();
    if n < 3 {
        return;
    }
    for _ in 0..iters {
        let q = p.to_vec();
        let range: Box<dyn Iterator<Item = usize>> = if closed { Box::new(0..n - 1) } else { Box::new(1..n - 1) };
        for i in range {
            let prev = if i == 0 { q[n - 2] } else { q[i - 1] };
            let next = q[i + 1];
            p[i] = [0.25 * prev[0] + 0.5 * q[i][0] + 0.25 * next[0], 0.25 * prev[1] + 0.5 * q[i][1] + 0.25 * next[1]];
        }
        if closed {
            p[n - 1] = p[0];
        }
    }
}

/// Douglas-Peucker, endpoints kept. Closed chains (first == last) are split at
/// the point farthest from the start.
pub fn simplify(p: &[[f64; 2]], tol: f64, closed: bool) -> Vec<[f64; 2]> {
    if p.len() <= 2 {
        return p.to_vec();
    }
    if closed {
        let far = (1..p.len() - 1)
            .max_by(|&a, &b| d2(p[a], p[0]).partial_cmp(&d2(p[b], p[0])).unwrap())
            .unwrap_or(p.len() / 2);
        let mut a = dp(&p[..=far], tol);
        let b = dp(&p[far..], tol);
        a.pop();
        a.extend(b);
        // a closed loop needs at least 3 distinct points
        if a.len() < 4 {
            let n = p.len() - 1;
            return vec![p[0], p[n / 3], p[2 * n / 3], p[0]];
        }
        return a;
    }
    dp(p, tol)
}

fn d2(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

fn dp(p: &[[f64; 2]], tol: f64) -> Vec<[f64; 2]> {
    let n = p.len();
    if n <= 2 {
        return p.to_vec();
    }
    let mut keep = vec![false; n];
    keep[0] = true;
    keep[n - 1] = true;
    let mut stack = vec![(0usize, n - 1)];
    while let Some((a, b)) = stack.pop() {
        if b <= a + 1 {
            continue;
        }
        let (pa, pb) = (p[a], p[b]);
        let (dx, dy) = (pb[0] - pa[0], pb[1] - pa[1]);
        let len = (dx * dx + dy * dy).sqrt();
        let mut best = (0.0, a);
        for i in a + 1..b {
            let d = if len < 1e-12 {
                d2(p[i], pa).sqrt()
            } else {
                ((p[i][0] - pa[0]) * dy - (p[i][1] - pa[1]) * dx).abs() / len
            };
            if d > best.0 {
                best = (d, i);
            }
        }
        if best.0 > tol {
            keep[best.1] = true;
            stack.push((a, best.1));
            stack.push((best.1, b));
        }
    }
    p.iter().zip(keep).filter(|(_, k)| *k).map(|(q, _)| *q).collect()
}

fn chain_ends(c: &Chain, rev: bool) -> ([f64; 2], [f64; 2]) {
    let (a, b) = (c.points[0], *c.points.last().unwrap());
    if rev {
        (b, a)
    } else {
        (a, b)
    }
}

fn key(p: [f64; 2]) -> (i64, i64) {
    ((p[0] * 1e9).round() as i64, (p[1] * 1e9).round() as i64)
}

/// Link oriented chains into closed loops.
fn link_loops(chains: &[Chain], oriented: &[(usize, bool)]) -> Result<Vec<Vec<(usize, bool)>>> {
    let mut by_start: HashMap<(i64, i64), Vec<usize>> = HashMap::new();
    for (k, &(c, rev)) in oriented.iter().enumerate() {
        by_start.entry(key(chain_ends(&chains[c], rev).0)).or_default().push(k);
    }
    let mut used = vec![false; oriented.len()];
    let mut loops = Vec::new();
    for s in 0..oriented.len() {
        if used[s] {
            continue;
        }
        used[s] = true;
        let mut lp = vec![oriented[s]];
        let start = key(chain_ends(&chains[oriented[s].0], oriented[s].1).0);
        let mut end = key(chain_ends(&chains[oriented[s].0], oriented[s].1).1);
        let mut guard = 0;
        while end != start {
            guard += 1;
            if guard > oriented.len() + 1 {
                bail!("could not close a boundary loop");
            }
            let next = by_start.get(&end).and_then(|v| v.iter().copied().find(|&k| !used[k]));
            let Some(k) = next else { bail!("open boundary loop in image geometry") };
            used[k] = true;
            lp.push(oriented[k]);
            end = key(chain_ends(&chains[oriented[k].0], oriented[k].1).1);
        }
        loops.push(lp);
    }
    Ok(loops)
}

fn loop_points(chains: &[Chain], lp: &[(usize, bool)]) -> Vec<[f64; 2]> {
    let mut out = Vec::new();
    for &(c, rev) in lp {
        let pts = &chains[c].points;
        if rev {
            out.extend(pts.iter().rev().skip(1));
        } else {
            out.extend(pts.iter().skip(1));
        }
    }
    out
}

pub fn signed_area(p: &[[f64; 2]]) -> f64 {
    let n = p.len();
    (0..n).map(|i| p[i][0] * p[(i + 1) % n][1] - p[(i + 1) % n][0] * p[i][1]).sum::<f64>() * 0.5
}

pub fn point_in_polygon(q: [f64; 2], poly: &[[f64; 2]]) -> bool {
    let mut inside = false;
    let n = poly.len();
    let mut j = n - 1;
    for i in 0..n {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > q[1]) != (b[1] > q[1]) && q[0] < (b[0] - a[0]) * (q[1] - a[1]) / (b[1] - a[1]) + a[0] {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Outer loops are counter-clockwise (label on the left), holes clockwise.
fn nest_loops(chains: &[Chain], loops: Vec<Vec<(usize, bool)>>) -> Vec<Face> {
    let polys: Vec<Vec<[f64; 2]>> = loops.iter().map(|l| loop_points(chains, l)).collect();
    let areas: Vec<f64> = polys.iter().map(|p| signed_area(p)).collect();
    let mut faces: Vec<(usize, Face)> = Vec::new();
    for (i, a) in areas.iter().enumerate() {
        if *a > 0.0 {
            faces.push((i, Face { outer: loops[i].clone(), holes: vec![] }));
        }
    }
    for (i, a) in areas.iter().enumerate() {
        if *a <= 0.0 {
            // smallest outer loop containing the hole
            let q = polys[i][0];
            let q2 = polys[i][polys[i].len() / 2];
            let probe = [(q[0] + q2[0]) * 0.5, (q[1] + q2[1]) * 0.5];
            let host = faces
                .iter_mut()
                .filter(|(o, _)| point_in_polygon(q, &polys[*o]) || point_in_polygon(probe, &polys[*o]))
                .min_by(|a, b| areas[a.0].partial_cmp(&areas[b.0]).unwrap());
            if let Some((_, f)) = host {
                f.holes.push(loops[i].clone());
            }
        }
    }
    faces.into_iter().map(|(_, f)| f).collect()
}

/// Apply patch rules to planar chains: seeds pick the nearest chain, sides
/// pick border chains, groups match default patch names.
pub fn apply_patch_rules(g: &mut PlanarGeometry, rules: &[PatchRule]) -> Vec<usize> {
    let mut hits = Vec::new();
    for r in rules {
        let pid = match g.patches.iter().position(|p| p.name == r.name) {
            Some(i) => {
                g.patches[i].kind = r.kind;
                i as u32
            }
            None => {
                g.patches.push(Patch { name: r.name.clone(), kind: r.kind });
                (g.patches.len() - 1) as u32
            }
        };
        let targets: Vec<usize> = match &r.select {
            Selector::Seeds { points } => points
                .iter()
                .filter_map(|p| {
                    (0..g.chains.len())
                        .filter(|&c| g.chains[c].patch != u32::MAX)
                        .min_by(|&a, &b| chain_dist(&g.chains[a], *p).partial_cmp(&chain_dist(&g.chains[b], *p)).unwrap())
                })
                .collect(),
            Selector::Side { side } => {
                let n = side_name(*side);
                let idx = g.patches.iter().position(|p| p.name == n);
                (0..g.chains.len()).filter(|&c| idx.map_or(false, |i| g.chains[c].patch == i as u32)).collect()
            }
            Selector::Group { name } => {
                let idx = g.patches.iter().position(|p| p.name == *name);
                (0..g.chains.len()).filter(|&c| idx.map_or(false, |i| g.chains[c].patch == i as u32)).collect()
            }
            Selector::Segments { ids } => ids.iter().map(|&i| i as usize).filter(|&i| i < g.chains.len()).collect(),
        };
        hits.push(targets.len());
        for c in targets {
            g.chains[c].patch = pid;
        }
    }
    hits
}

fn chain_dist(c: &Chain, p: [f64; 3]) -> f64 {
    let q = [p[0], p[1]];
    c.points
        .windows(2)
        .map(|w| seg_dist(q, w[0], w[1]))
        .fold(f64::INFINITY, f64::min)
}

fn seg_dist(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let l2 = dx * dx + dy * dy;
    let t = if l2 > 0.0 { (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / l2).clamp(0.0, 1.0) } else { 0.0 };
    d2(p, [a[0] + t * dx, a[1] + t * dy]).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk_image(n: u32) -> RgbImage {
        let mut img = RgbImage::from_pixel(n, n / 2, image::Rgb([250, 250, 250]));
        let (cx, cy, r) = (n as f64 * 0.4, n as f64 * 0.25, n as f64 * 0.1);
        for y in 0..n / 2 {
            for x in 0..n {
                if ((x as f64 + 0.5 - cx).powi(2) + (y as f64 + 0.5 - cy).powi(2)).sqrt() < r {
                    img.put_pixel(x, y, image::Rgb([10, 10, 10]));
                }
            }
        }
        img
    }

    #[test]
    fn cylinder_in_channel() {
        let img = disk_image(200);
        let s = ImageSettings { width: 2.0, ..Default::default() };
        let lab = make_labels(&img, &s);
        assert_eq!(lab.n_labels(), 2);
        let g = planar_geometry(&lab, s.width / 200.0, s.simplify_px, Side::XMin).unwrap();
        // background is meshed with the disk as a hole
        assert_eq!(g.regions.len(), 1);
        assert_eq!(g.regions[0].faces.len(), 1);
        assert_eq!(g.regions[0].faces[0].holes.len(), 1);
        let names: Vec<&str> = g.patches.iter().map(|p| p.name.as_str()).collect();
        for n in ["left", "right", "top", "bottom", "object"] {
            assert!(names.contains(&n), "{names:?}");
        }
        assert_eq!(g.patches.iter().find(|p| p.name == "left").unwrap().kind, PatchKind::Inlet);
        // hole area close to the disk area
        let hole = loop_points(&g.chains, &g.regions[0].faces[0].holes[0]);
        let a = signed_area(&hole).abs();
        let expect = std::f64::consts::PI * 0.2f64.powi(2);
        assert!((a - expect).abs() / expect < 0.03, "{a} vs {expect}");
    }

    #[test]
    fn two_color_regions_share_interface() {
        let mut img = RgbImage::from_pixel(60, 40, image::Rgb([255, 0, 0]));
        for y in 0..40 {
            for x in 30..60 {
                img.put_pixel(x, y, image::Rgb([0, 0, 255]));
            }
        }
        let s = ImageSettings { mode: ImageMode::ColorRegions, min_region_px: 5, ..Default::default() };
        let lab = make_labels(&img, &s);
        assert_eq!(lab.n_labels(), 2);
        let g = planar_geometry(&lab, 0.01, 0.5, Side::XMin).unwrap();
        assert_eq!(g.regions.len(), 2);
        let n_if = g.patches.iter().filter(|p| p.kind == PatchKind::Interface).count();
        assert_eq!(n_if, 1);
        // the interface chain is used by both regions, in opposite directions
        let ic = g.chains.iter().position(|c| g.patches[c.patch as usize].kind == PatchKind::Interface).unwrap();
        let mut uses = vec![];
        for r in &g.regions {
            for f in &r.faces {
                for &(c, rev) in &f.outer {
                    if c == ic {
                        uses.push(rev);
                    }
                }
            }
        }
        uses.sort();
        assert_eq!(uses, vec![false, true]);
    }

    #[test]
    fn mode_detection() {
        assert_eq!(suggest_mode(&disk_image(100)), ImageMode::Threshold);
        let mut img = RgbImage::from_pixel(60, 40, image::Rgb([255, 0, 0]));
        for y in 0..40 {
            for x in 30..60 {
                img.put_pixel(x, y, image::Rgb([0, 0, 255]));
            }
        }
        assert_eq!(suggest_mode(&img), ImageMode::ColorRegions);
    }

    #[test]
    fn otsu_separates() {
        let img = disk_image(100);
        let t = otsu(&img);
        assert!((10..250).contains(&t));
    }
}

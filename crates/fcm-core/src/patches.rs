//! Turning a triangle surface into named boundary patches, and boundary-layer
//! sizing from y+.

use crate::project::{PatchKind, PatchSettings, Selector, Side};
use crate::trimesh::{segment_infos, SegmentInfo, TriMesh};
use glam::DVec3;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Patch {
    pub name: String,
    pub kind: PatchKind,
}

/// A surface split into patches: one patch id per triangle.
#[derive(Clone, Debug)]
pub struct PatchedSurface {
    pub segments: Vec<u32>,
    pub segment_info: Vec<SegmentInfo>,
    /// patch id per segment
    pub segment_patch: Vec<u32>,
    /// patch id per triangle
    pub triangle_patch: Vec<u32>,
    pub patches: Vec<Patch>,
    /// rule index -> number of segments it claimed (0 = rule matched nothing)
    pub rule_hits: Vec<usize>,
}

/// Segment the surface by feature angle and apply the patch rules. Later rules
/// win over earlier ones; unclaimed segments go to the default patch.
pub fn assign_patches(mesh: &TriMesh, settings: &PatchSettings) -> PatchedSurface {
    let segments = mesh.segment_by_feature_angle(settings.feature_angle_deg, settings.respect_file_groups);
    let info = segment_infos(mesh, &segments);
    let mut patches: Vec<Patch> = vec![Patch { name: settings.default_name.clone(), kind: settings.default_kind }];
    let mut segment_patch = vec![0u32; info.len()];
    let mut rule_hits = Vec::with_capacity(settings.rules.len());
    let (lo, hi) = mesh.bbox();
    for rule in &settings.rules {
        let pid = match patches.iter().position(|p| p.name == rule.name) {
            Some(i) => {
                patches[i].kind = rule.kind;
                i as u32
            }
            None => {
                patches.push(Patch { name: rule.name.clone(), kind: rule.kind });
                (patches.len() - 1) as u32
            }
        };
        let segs = select_segments(mesh, &segments, &info, &rule.select, lo, hi);
        rule_hits.push(segs.len());
        for s in segs {
            segment_patch[s as usize] = pid;
        }
    }
    // drop patches that ended up empty (except when nothing at all is left)
    let mut used = vec![false; patches.len()];
    for &p in &segment_patch {
        used[p as usize] = true;
    }
    let mut remap = vec![u32::MAX; patches.len()];
    let mut kept = Vec::new();
    for (i, p) in patches.into_iter().enumerate() {
        if used[i] {
            remap[i] = kept.len() as u32;
            kept.push(p);
        }
    }
    for p in &mut segment_patch {
        *p = remap[*p as usize];
    }
    let triangle_patch = segments.iter().map(|&s| segment_patch[s as usize]).collect();
    PatchedSurface { segments, segment_info: info, segment_patch, triangle_patch, patches: kept, rule_hits }
}

/// Segments a selector refers to.
pub fn select_segments(
    mesh: &TriMesh,
    segments: &[u32],
    info: &[SegmentInfo],
    sel: &Selector,
    lo: DVec3,
    hi: DVec3,
) -> Vec<u32> {
    match sel {
        Selector::Seeds { points } => {
            let mut out: Vec<u32> = points
                .iter()
                .filter_map(|p| mesh.nearest_triangle(DVec3::from(*p)))
                .map(|t| segments[t])
                .collect();
            out.sort_unstable();
            out.dedup();
            out
        }
        Selector::Segments { ids } => ids.iter().copied().filter(|&i| (i as usize) < info.len()).collect(),
        Selector::Group { name } => {
            let Some(g) = mesh.group_names.iter().position(|n| n == name) else { return vec![] };
            let mut out: Vec<u32> =
                (0..mesh.triangles.len()).filter(|&t| mesh.groups[t] == g as u32).map(|t| segments[t]).collect();
            out.sort_unstable();
            out.dedup();
            out
        }
        Selector::Side { side } => side_segments(info, *side, lo, hi),
    }
}

/// Segments that lie at the bounding-box side and face outward through it.
/// For an internal pipe, "inlet on the left" is the cap at xmin.
pub fn side_segments(info: &[SegmentInfo], side: Side, lo: DVec3, hi: DVec3) -> Vec<u32> {
    let ax = side.axis();
    let sgn = side.sign();
    let extent = (hi - lo).to_array()[ax].max(1e-300);
    let target = if sgn < 0.0 { lo.to_array()[ax] } else { hi.to_array()[ax] };
    let tol = 0.02 * extent;
    let mut facing: Vec<u32> = info
        .iter()
        .filter(|s| s.triangles > 0)
        .filter(|s| s.normal[ax] * sgn > 0.7)
        .filter(|s| (s.centroid[ax] - target).abs() <= tol)
        .map(|s| s.id)
        .collect();
    if facing.is_empty() {
        // fall back to the most extreme segment facing that way at all
        if let Some(best) = info
            .iter()
            .filter(|s| s.normal[ax] * sgn > 0.3)
            .max_by(|a, b| (a.centroid[ax] * sgn).partial_cmp(&(b.centroid[ax] * sgn)).unwrap())
        {
            facing.push(best.id);
        }
    }
    facing
}

/// First cell height for a target y+ using the flat-plate skin-friction
/// correlation Cf = 0.026 Re^(-1/7) (White). Returns (height, Reynolds).
pub fn first_cell_height(yplus: f64, velocity: f64, length: f64, nu: f64) -> (f64, f64) {
    let re = (velocity * length / nu).max(1.0);
    let cf = 0.026 * re.powf(-1.0 / 7.0);
    let u_tau = velocity * (0.5 * cf).sqrt();
    let h = yplus * nu / u_tau.max(1e-300);
    (h, re)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::PatchRule;

    #[test]
    fn yplus_reference_value() {
        // air, 10 m/s, 1 m, y+ = 1 -> about 3.3e-5 m (common online calculators: ~3e-5)
        let (h, re) = first_cell_height(1.0, 10.0, 1.0, 1.5e-5);
        assert!((re - 666_666.7).abs() < 1.0);
        assert!(h > 2.5e-5 && h < 4.0e-5, "{h}");
    }

    #[test]
    fn side_rules_on_box() {
        // unit cube: each face its own segment
        let m = crate::trimesh::tests_support::cube();
        let mut s = PatchSettings::default();
        s.rules.push(PatchRule { name: "inlet".into(), kind: PatchKind::Inlet, select: Selector::Side { side: Side::XMin } });
        s.rules.push(PatchRule { name: "outlet".into(), kind: PatchKind::Outlet, select: Selector::Side { side: Side::XMax } });
        let ps = assign_patches(&m, &s);
        assert_eq!(ps.patches.len(), 3);
        assert_eq!(ps.rule_hits, vec![1, 1]);
        let n_in = ps.triangle_patch.iter().filter(|&&p| ps.patches[p as usize].name == "inlet").count();
        assert_eq!(n_in, 2);
        // centroids of inlet triangles are at x = 0
        for (t, &p) in ps.triangle_patch.iter().enumerate() {
            if ps.patches[p as usize].name == "inlet" {
                assert!(m.tri_centroid(t).x.abs() < 1e-12);
            }
        }
    }
}

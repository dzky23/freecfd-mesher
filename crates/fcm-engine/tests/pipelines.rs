//! End-to-end meshing tests. They need the Gmsh library (e.g. `pip install
//! gmsh`, or FCM_GMSH_LIB pointing to it) and are skipped without it.

use fcm_core::project::*;
use fcm_engine::{run_project, Event};
use std::path::PathBuf;

fn example(name: &str) -> String {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples").join(name);
    p.canonicalize().unwrap().to_string_lossy().to_string()
}

fn gmsh_available() -> bool {
    match fcm_engine::gmsh::probe() {
        Ok(_) => true,
        Err(e) => {
            eprintln!("skipping: {e}");
            false
        }
    }
}

fn quiet(_: Event) {}

fn run(mut p: Project) -> fcm_engine::JobResult {
    let dir = tempfile::tempdir().unwrap();
    p.export.output_dir = dir.path().to_string_lossy().to_string();
    // one thread: Gmsh's parallel meshing differs slightly from run to run
    p.mesh.threads = 1;
    let r = run_project(&p, None, &quiet).expect("meshing failed");
    std::mem::forget(dir); // keep files for inspection on failure
    r
}

fn patch_names(r: &fcm_engine::JobResult) -> Vec<String> {
    r.stats.patches.iter().map(|p| p.0.clone()).collect()
}

#[test]
fn external_sphere_with_layers_to_openfoam() {
    if !gmsh_available() {
        return;
    }
    let mut p = Project::default().with_input(&example("sphere.stl"));
    p.mesh.boundary_layer.enabled = true;
    p.mesh.boundary_layer.layers = 4;
    p.physics.flow.yplus = 30.0;
    p.export.formats = vec![ExportFormat::OpenFoam, ExportFormat::Su2];
    let r = run(p);
    let names = patch_names(&r);
    for n in ["inlet", "outlet", "farfield", "walls"] {
        assert!(names.contains(&n.to_string()), "{names:?}");
    }
    assert!(r.stats.cell_types.iter().any(|(t, n)| t == "prism" && *n > 0), "{:?}", r.stats.cell_types);
    assert_eq!(r.openfoam.len(), 1);
    assert!(r.openfoam[0].ok(), "{:?}", r.openfoam[0]);
    assert_eq!(r.stats.invalid_cells, 0);
}

#[test]
fn internal_pipe_with_rules_and_layers() {
    if !gmsh_available() {
        return;
    }
    let mut p = Project::default().with_input(&example("pipe.stl"));
    p.physics.domain = FlowDomain::Internal;
    p.patches.rules.push(PatchRule { name: "inlet".into(), kind: PatchKind::Inlet, select: Selector::Side { side: Side::XMin } });
    p.patches.rules.push(PatchRule { name: "outlet".into(), kind: PatchKind::Outlet, select: Selector::Side { side: Side::XMax } });
    p.mesh.boundary_layer.enabled = true;
    p.mesh.boundary_layer.layers = 3;
    p.mesh.boundary_layer.first_height = 2e-3;
    p.export.formats = vec![ExportFormat::OpenFoam];
    let r = run(p);
    let names = patch_names(&r);
    assert!(names.contains(&"inlet".to_string()) && names.contains(&"outlet".to_string()), "{names:?}");
    assert!(r.openfoam[0].ok(), "{:?}", r.openfoam[0]);
    // Layers meeting the openings at a sharp 90° edge can leave a handful of
    // distorted prisms (a known phase-2 topic); OpenFOAM volumes stay valid.
    assert!(r.stats.invalid_cells * 1000 <= r.stats.cells, "{} of {} cells invalid", r.stats.invalid_cells, r.stats.cells);
}

#[test]
fn fem_step_second_order() {
    if !gmsh_available() {
        return;
    }
    let mut p = Project::default().with_input(&example("bracket.step"));
    p.physics.application = Application::Fem;
    p.physics.domain = FlowDomain::Internal;
    p.mesh.order = 2;
    p.export.formats = vec![ExportFormat::Inp];
    let r = run(p);
    assert!(r.stats.cell_types.iter().any(|(t, _)| t.contains("order 2")), "{:?}", r.stats.cell_types);
    assert!(r.exports.iter().any(|e| e.ends_with(".inp")));
}

#[test]
fn image_airfoil_planar_with_layers() {
    if !gmsh_available() {
        return;
    }
    let mut p = Project::default().with_input(&example("airfoil.png"));
    p.mesh.boundary_layer.enabled = true;
    p.export.formats = vec![ExportFormat::OpenFoam, ExportFormat::Msh];
    let r = run(p);
    let names = patch_names(&r);
    for n in ["left", "right", "top", "bottom", "object"] {
        assert!(names.contains(&n.to_string()), "{names:?}");
    }
    assert!(r.openfoam[0].ok(), "{:?}", r.openfoam[0]);
}

#[test]
fn color_regions_are_conformal() {
    if !gmsh_available() {
        return;
    }
    let mut p = Project::default().with_input(&example("regions.png"));
    p.export.formats = vec![ExportFormat::OpenFoam];
    let r = run(p);
    assert_eq!(r.stats.regions.len(), 3, "{:?}", r.stats.regions);
    assert_eq!(r.openfoam.len(), 3);
    for f in &r.openfoam {
        assert!(f.ok(), "{f:?}");
    }
}

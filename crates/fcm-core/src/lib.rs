//! FreeCFD Mesher core library (pure Rust, no Gmsh dependency).
//!
//! * [`io`] reads STL, OBJ, PLY and 3MF surfaces
//! * [`trimesh`] checks and repairs surfaces and splits them into segments
//! * [`patches`] turns segments into named boundary patches
//! * [`image2d`] turns images into planar geometry with conformal regions
//! * [`intent`] proposes settings from a free-text description
//! * [`project`] is the project file format
//! * [`volmesh`] and [`openfoam`] hold meshes and write VTU, OpenFOAM and previews

pub mod image2d;
pub mod intent;
pub mod io;
pub mod openfoam;
pub mod patches;
pub mod project;
pub mod trimesh;
pub mod volmesh;

pub use glam::DVec3;

/// Version string shown in the GUI and CLI.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

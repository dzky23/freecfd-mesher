//! FreeCFD Mesher engine: meshing pipelines on top of Gmsh.
//!
//! The engine runs a [`fcm_core::project::Project`] end to end. The GUI
//! starts it in a separate process (`freecfd-mesh run --json`) so a crash in
//! a meshing kernel never takes the application down.

pub mod gmsh;
pub mod pipeline;

pub use pipeline::{backends, run_project, Event, GmshBackend, JobResult, MeshBackend};

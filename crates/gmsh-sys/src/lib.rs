//! Raw bindings to the Gmsh C API, loaded at runtime.
//!
//! The bindings in `bindings.rs` are generated with
//! `bindgen gmshc.h --dynamic-loading GmshLib --allowlist-function 'gmsh.*'`
//! from the Gmsh 4.15 SDK header. Loading the library at runtime means the
//! application builds without the Gmsh SDK and can show a helpful message if
//! the DLL is missing, instead of failing to start.

#![allow(non_upper_case_globals, non_camel_case_types, non_snake_case, dead_code, clippy::all)]

mod bindings;
pub use bindings::GmshLib;

use std::path::{Path, PathBuf};

/// Gmsh version the bindings were generated against.
pub const GMSH_API_VERSION: &str = "4.15";

/// File names the Gmsh shared library is commonly shipped under.
pub fn library_names() -> &'static [&'static str] {
    if cfg!(windows) {
        &["gmsh-4.15.dll", "gmsh.dll", "libgmsh.dll", "gmsh-4.14.dll", "gmsh-4.13.dll"]
    } else if cfg!(target_os = "macos") {
        &["libgmsh.4.15.dylib", "libgmsh.dylib"]
    } else {
        &["libgmsh.so.4.15", "libgmsh.so", "libgmsh.so.4.14", "libgmsh.so.4.13"]
    }
}

/// Candidate locations for the Gmsh library, in search order:
/// `FCM_GMSH_LIB` (a file or a folder), the executable's folder and its
/// `gmsh/` and `lib/` subfolders, the current folder, then common install
/// prefixes (including where `pip install gmsh` puts it).
pub fn candidate_paths() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut files: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("FCM_GMSH_LIB") {
        let p = PathBuf::from(p);
        if p.is_file() {
            files.push(p);
        } else {
            dirs.push(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(d) = exe.parent() {
            dirs.push(d.to_path_buf());
            dirs.push(d.join("gmsh"));
            dirs.push(d.join("lib"));
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.clone());
        dirs.push(cwd.join("lib"));
    }
    if !cfg!(windows) {
        for d in ["/usr/local/lib", "/usr/lib", "/usr/lib/x86_64-linux-gnu", "/opt/homebrew/lib"] {
            dirs.push(PathBuf::from(d));
        }
    }
    for d in dirs {
        for n in library_names() {
            files.push(d.join(n));
        }
    }
    files
}

/// Load the Gmsh library from the first candidate path that works.
/// Returns the library and the path it was loaded from.
pub fn load() -> Result<(GmshLib, PathBuf), String> {
    let mut tried = Vec::new();
    for p in candidate_paths() {
        if !p.exists() {
            continue;
        }
        match load_from(&p) {
            Ok(lib) => return Ok((lib, p)),
            Err(e) => tried.push(format!("{}: {e}", p.display())),
        }
    }
    // Last resort: let the OS loader search its default paths.
    for n in library_names() {
        if let Ok(lib) = unsafe { GmshLib::new(n) } {
            return Ok((lib, PathBuf::from(n)));
        }
    }
    Err(format!(
        "Gmsh library not found. Put {} next to the executable or set FCM_GMSH_LIB. Tried: {}",
        library_names()[0],
        if tried.is_empty() { "no existing candidates".to_string() } else { tried.join("; ") }
    ))
}

/// Load the Gmsh library from an explicit path.
pub fn load_from(path: &Path) -> Result<GmshLib, String> {
    #[cfg(windows)]
    {
        // Resolve the DLL's own dependencies from its folder too.
        use libloading::os::windows::{Library, LOAD_WITH_ALTERED_SEARCH_PATH};
        let lib = unsafe { Library::load_with_flags(path, LOAD_WITH_ALTERED_SEARCH_PATH) }.map_err(|e| e.to_string())?;
        return unsafe { GmshLib::from_library(lib) }.map_err(|e| e.to_string());
    }
    #[cfg(not(windows))]
    unsafe { GmshLib::new(path) }.map_err(|e| e.to_string())
}

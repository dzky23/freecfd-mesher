// Embed the application icon and version info into the Windows executable.
fn main() {
    #[cfg(windows)]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icon.ico");
        res.set("ProductName", "FreeCFD Mesher");
        res.set("FileDescription", "FreeCFD Mesher - 2D, shell and volume meshes for CFD, FEM and multiphysics");
        if let Err(e) = res.compile() {
            println!("cargo:warning=could not embed the icon: {e}");
        }
    }
    println!("cargo:rerun-if-changed=assets/icon.ico");
}

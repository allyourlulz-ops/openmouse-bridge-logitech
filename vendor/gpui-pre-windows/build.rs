// OpenMouse Bridge (Logitech build) patch: shaders are compiled at run time
// (see `shader_resources` in src/directx_renderer.rs), so the build no longer
// runs fxc.exe.
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
}

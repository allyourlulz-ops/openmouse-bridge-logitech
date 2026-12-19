use std::{
    fmt::Write as _,
    path::{Path, PathBuf},
};

fn main() {
    println!("cargo:rerun-if-changed=assets/openmouse-windows.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let result = winresource::WindowsResource::new()
            .set_icon("assets/openmouse-windows.ico")
            .compile();
        if let Err(error) = result {
            if std::env::var("HOST").is_ok_and(|host| host.contains("windows")) {
                panic!("could not embed the OpenMouse icon in the Windows executable: {error}");
            }
            println!(
                "cargo:warning=skipping Windows icon embedding while cross-checking without a resource compiler: {error}"
            );
        }
    }
    embed_panel();
}

/// Embeds the built local control panel (`web-panel/dist`, built by
/// `web-panel/local/build.sh`) as `PANEL_FILES`. Without a built panel the
/// list is empty and the tray opens the hosted panel; set
/// `OPENMOUSE_REQUIRE_PANEL=1` (CI does) to fail instead.
fn embed_panel() {
    println!("cargo:rerun-if-env-changed=OPENMOUSE_PANEL_DIST");
    println!("cargo:rerun-if-env-changed=OPENMOUSE_REQUIRE_PANEL");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let dist = std::env::var_os("OPENMOUSE_PANEL_DIST")
        .map(PathBuf::from)
        .unwrap_or_else(|| manifest.join("web-panel").join("dist"));
    println!("cargo:rerun-if-changed={}", dist.display());
    let mut files = Vec::new();
    if dist.join("index.html").is_file() {
        collect(&dist, &dist, &mut files);
    } else if std::env::var("OPENMOUSE_REQUIRE_PANEL").is_ok_and(|value| value == "1") {
        panic!(
            "OPENMOUSE_REQUIRE_PANEL=1 but {} has no index.html; run web-panel/local/build.sh first",
            dist.display()
        );
    } else {
        println!(
            "cargo:warning=no built control panel in {}; the binary will open the hosted panel (run web-panel/local/build.sh)",
            dist.display()
        );
    }
    files.sort();
    let mut source = String::from("pub static PANEL_FILES: &[(&str, &[u8])] = &[\n");
    for (key, path) in &files {
        println!("cargo:rerun-if-changed={}", path.display());
        writeln!(
            source,
            "    ({key:?}, include_bytes!({:?})),",
            path.display().to_string()
        )
        .unwrap();
    }
    source.push_str("];\n");
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("out dir")).join("panel_assets.rs");
    std::fs::write(out, source).expect("write panel_assets.rs");
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            // Cloudflare's Worker shim is not part of the panel.
            if path.file_name().is_some_and(|name| name == "server") && dir == root {
                continue;
            }
            collect(root, &path, files);
        } else if let Ok(relative) = path.strip_prefix(root) {
            let key = relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if key == "_headers" || key.ends_with(".map") {
                continue;
            }
            files.push((key, path));
        }
    }
}

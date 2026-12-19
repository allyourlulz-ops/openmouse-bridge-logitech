//! The OpenMouse control panel, served by Bridge itself on its loopback port
//! (`http://127.0.0.1:17846/`), so the Logitech build does not depend on
//! control.openmouse.app.
//!
//! The panel is the OpenMouse web panel (`web-panel/`, AGPL-3.0-or-later),
//! built for local use (`web-panel/local/build.sh`) and embedded in the
//! binary at compile time (see `build.rs`), so a self-update carries the
//! panel with it. `OPENMOUSE_PANEL_DIR` serves a built panel from a folder
//! instead (development). `OPENMOUSE_PANEL_URL` makes the tray open another
//! panel, e.g. the hosted one (`hosted` is a shortcut for it).

use std::{
    borrow::Cow,
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
};

use axum::{
    body::Body,
    http::{HeaderValue, Method, Request, Response, StatusCode, header},
};

use crate::BRIDGE_PORT;

mod embedded {
    include!(concat!(env!("OUT_DIR"), "/panel_assets.rs"));
}

/// The hosted panel, the tray's target before this build served its own.
pub const HOSTED_PANEL_URL: &str = "https://control.openmouse.app/?from=bridge";
/// Points the tray at another panel. `hosted` means [`HOSTED_PANEL_URL`].
pub const PANEL_URL_ENV: &str = "OPENMOUSE_PANEL_URL";
/// Serves the panel from this folder (a `web-panel/dist`) instead of the
/// copy built into the binary.
pub const PANEL_DIR_ENV: &str = "OPENMOUSE_PANEL_DIR";

/// The origins the local panel is served from. Only Bridge listens on this
/// port, so no other site can claim them.
pub fn local_origins() -> Vec<String> {
    vec![
        format!("http://127.0.0.1:{BRIDGE_PORT}"),
        format!("http://localhost:{BRIDGE_PORT}"),
    ]
}

/// The local panel's address.
pub fn local_panel_url() -> String {
    format!("http://127.0.0.1:{BRIDGE_PORT}/?from=bridge")
}

/// What the tray opens: [`PANEL_URL_ENV`] when it holds an http(s) URL (or
/// `hosted`), else the local panel when one is built in, else the hosted one.
pub fn panel_url() -> String {
    panel_url_from(
        std::env::var(PANEL_URL_ENV).ok().as_deref(),
        PanelAssets::load().is_available(),
    )
}

pub fn panel_url_from(setting: Option<&str>, local_available: bool) -> String {
    match setting.map(str::trim).filter(|value| !value.is_empty()) {
        Some(value) if value.eq_ignore_ascii_case("hosted") => HOSTED_PANEL_URL.to_owned(),
        Some(value) if value.eq_ignore_ascii_case("local") => local_panel_url(),
        Some(value) if value.starts_with("https://") || value.starts_with("http://") => {
            value.to_owned()
        }
        _ if local_available => local_panel_url(),
        _ => HOSTED_PANEL_URL.to_owned(),
    }
}

/// Whether the binary carries a built panel.
pub fn embedded_available() -> bool {
    embedded::PANEL_FILES
        .iter()
        .any(|(path, _)| *path == "index.html")
}

/// The panel's files, by path relative to its root (`index.html`,
/// `assets/main-….js`).
#[derive(Clone, Default)]
pub struct PanelAssets {
    files: Arc<HashMap<String, Cow<'static, [u8]>>>,
}

impl PanelAssets {
    /// The panel in [`PANEL_DIR_ENV`]'s folder when set, else the built-in one.
    pub fn load() -> Self {
        if let Some(dir) = std::env::var_os(PANEL_DIR_ENV).map(PathBuf::from) {
            match Self::from_dir(&dir) {
                Ok(assets) if assets.is_available() => return assets,
                Ok(_) => tracing::warn!(dir = %dir.display(), "No index.html in OPENMOUSE_PANEL_DIR; using the built-in panel"),
                Err(error) => tracing::warn!(%error, "Could not read OPENMOUSE_PANEL_DIR; using the built-in panel"),
            }
        }
        Self::embedded()
    }

    pub fn embedded() -> Self {
        Self::from_files(
            embedded::PANEL_FILES
                .iter()
                .map(|(path, bytes)| ((*path).to_owned(), Cow::Borrowed(*bytes))),
        )
    }

    pub fn from_files(files: impl IntoIterator<Item = (String, Cow<'static, [u8]>)>) -> Self {
        Self {
            files: Arc::new(files.into_iter().collect()),
        }
    }

    pub fn from_dir(dir: &Path) -> std::io::Result<Self> {
        let mut files = Vec::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(current) = pending.pop() {
            for entry in std::fs::read_dir(&current)? {
                let entry = entry?;
                let path = entry.path();
                if entry.file_type()?.is_dir() {
                    pending.push(path);
                } else if let Ok(relative) = path.strip_prefix(dir) {
                    let key = relative
                        .components()
                        .map(|part| part.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/");
                    files.push((key, Cow::Owned(std::fs::read(&path)?)));
                }
            }
        }
        Ok(Self::from_files(files))
    }

    pub fn is_available(&self) -> bool {
        self.files.contains_key("index.html")
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    fn get(&self, path: &str) -> Option<&[u8]> {
        self.files.get(path).map(|bytes| bytes.as_ref())
    }
}

/// The Content-Security-Policy the local panel is served with: the hosted
/// panel's policy (public/_headers) for a loopback origin, without the
/// analytics, Google Fonts and GitHub hosts the local build does not use.
/// Remote device art (img.openmouse.app), game artwork, the games catalog
/// (jsDelivr) and VIA keyboard definitions stay reachable.
pub const CONTENT_SECURITY_POLICY: &str = concat!(
    "default-src 'self'; ",
    "script-src 'self'; script-src-attr 'none'; ",
    "style-src 'self'; style-src-attr 'none'; ",
    "font-src 'self' data:; ",
    "img-src 'self' data: blob: https://img.openmouse.app https://cdn.cloudflare.steamstatic.com https://shared.akamai.steamstatic.com https://store-images.s-microsoft.com http://127.0.0.1:17846 http://localhost:17846; ",
    "media-src 'self'; ",
    "connect-src 'self' http://127.0.0.1:17846 ws://127.0.0.1:17846 http://localhost:17846 ws://localhost:17846 https://cdn.jsdelivr.net https://usevia.app; ",
    "worker-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; ",
    "require-trusted-types-for 'script'; trusted-types openmouse"
);

fn content_type(path: &str) -> &'static str {
    let extension = path.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase());
    match extension.as_deref() {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        Some("gif") => "image/gif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("txt") => "text/plain; charset=utf-8",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Security headers on every panel response.
pub fn apply_security_headers(headers: &mut axum::http::HeaderMap) {
    let set = |headers: &mut axum::http::HeaderMap, name: &'static str, value: &'static str| {
        headers.insert(
            header::HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    };
    set(headers, "content-security-policy", CONTENT_SECURITY_POLICY);
    set(headers, "x-content-type-options", "nosniff");
    set(headers, "x-frame-options", "DENY");
    set(headers, "referrer-policy", "no-referrer");
    set(headers, "cross-origin-opener-policy", "same-origin");
    set(headers, "cross-origin-resource-policy", "same-origin");
    set(
        headers,
        "permissions-policy",
        "accelerometer=(), camera=(), geolocation=(), gyroscope=(), magnetometer=(), microphone=(), payment=(), usb=(), serial=(), browsing-topics=(), interest-cohort=()",
    );
}

/// Serves a GET or HEAD for the panel: the file at the path, `index.html`
/// for `/` and for app routes (paths without an extension). API paths are
/// never answered with the panel.
pub async fn serve(assets: PanelAssets, request: Request<Body>) -> Response<Body> {
    let method = request.method().clone();
    if method != Method::GET && method != Method::HEAD {
        return status(StatusCode::METHOD_NOT_ALLOWED);
    }
    let path = request.uri().path();
    if path == "/v1" || path.starts_with("/v1/") {
        return status(StatusCode::NOT_FOUND);
    }
    if !assets.is_available() {
        return status(StatusCode::NOT_FOUND);
    }
    let relative = path.trim_start_matches('/');
    if relative.split('/').any(|part| part == ".." || part.starts_with('.') && !part.is_empty() && part != ".well-known")
        || relative.contains('\\')
        || relative.contains('\0')
    {
        return status(StatusCode::NOT_FOUND);
    }
    let (file, bytes) = match assets.get(relative).filter(|_| !relative.is_empty()) {
        Some(bytes) => (relative, bytes),
        None => {
            let last = relative.rsplit('/').next().unwrap_or_default();
            if !relative.is_empty() && last.contains('.') {
                return status(StatusCode::NOT_FOUND);
            }
            match assets.get("index.html") {
                Some(bytes) => ("index.html", bytes),
                None => return status(StatusCode::NOT_FOUND),
            }
        }
    };
    let cache = if file.starts_with("assets/") {
        "public, max-age=31536000, immutable"
    } else {
        "no-cache"
    };
    let body = if method == Method::HEAD {
        Body::empty()
    } else {
        Body::from(bytes.to_vec())
    };
    let mut response = Response::new(body);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(content_type(file)));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if let Ok(length) = HeaderValue::from_str(&bytes.len().to_string()) {
        headers.insert(header::CONTENT_LENGTH, length);
    }
    apply_security_headers(headers);
    response
}

fn status(code: StatusCode) -> Response<Body> {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = code;
    apply_security_headers(response.headers_mut());
    response
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tray_opens_the_local_panel_unless_told_otherwise() {
        let local = local_panel_url();
        assert_eq!(local, "http://127.0.0.1:17846/?from=bridge");
        assert_eq!(panel_url_from(None, true), local);
        assert_eq!(panel_url_from(Some(""), true), local);
        assert_eq!(panel_url_from(None, false), HOSTED_PANEL_URL);
        assert_eq!(panel_url_from(Some("hosted"), true), HOSTED_PANEL_URL);
        assert_eq!(panel_url_from(Some(" HOSTED "), true), HOSTED_PANEL_URL);
        assert_eq!(panel_url_from(Some("local"), false), local);
        assert_eq!(
            panel_url_from(Some("https://dev.openmouse.app/"), true),
            "https://dev.openmouse.app/"
        );
        // Anything that is not an http(s) URL is ignored.
        assert_eq!(panel_url_from(Some("file:///etc/passwd"), true), local);
        assert_eq!(panel_url_from(Some("javascript:alert(1)"), false), HOSTED_PANEL_URL);
    }

    #[test]
    fn local_origins_are_the_loopback_port_only() {
        assert_eq!(
            local_origins(),
            ["http://127.0.0.1:17846", "http://localhost:17846"]
        );
    }

    #[test]
    fn content_types() {
        assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
        assert_eq!(content_type("assets/main-x.js"), "text/javascript; charset=utf-8");
        assert_eq!(content_type("fonts/a.woff2"), "font/woff2");
        assert_eq!(content_type("manifest.webmanifest"), "application/manifest+json");
        assert_eq!(content_type("noext"), "application/octet-stream");
    }

    #[test]
    fn a_folder_loads_with_forward_slash_keys() {
        let dir = std::env::temp_dir().join(format!("bridge-panel-dir-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("assets")).unwrap();
        std::fs::write(dir.join("index.html"), b"<html>").unwrap();
        std::fs::write(dir.join("assets/app.js"), b"js").unwrap();
        let assets = PanelAssets::from_dir(&dir).unwrap();
        assert!(assets.is_available());
        assert_eq!(assets.get("assets/app.js"), Some(&b"js"[..]));
        std::fs::remove_dir_all(dir).unwrap();
    }
}

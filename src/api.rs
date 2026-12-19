use std::{
    collections::HashSet,
    sync::{Arc, OnceLock},
    time::Duration,
};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{Path, Query, Request, State, rejection::JsonRejection, ws::WebSocketUpgrade},
    http::{HeaderMap, HeaderValue, Method, Response, StatusCode, header},
    middleware::{self, Next},
    response::IntoResponse,
    routing::{delete, get, put},
};
use serde::{Deserialize, Serialize};
use tower_http::{cors::CorsLayer, set_header::SetResponseHeaderLayer, trace::TraceLayer};

use crate::{
    config::{ApplicationProfile, GameConfig, LocalApplication},
    drivers, platform,
    service::{BatteryReading, BridgeService},
};

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ApiResult {
    ok: bool,
}
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AutostartPayload {
    enabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfilesPayload {
    profiles: Vec<ApplicationProfile>,
}

#[derive(Debug, Deserialize)]
struct LocalApplicationsPayload {
    applications: Vec<LocalApplication>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeSettingsPayload {
    brand: String,
    dpi: Option<u32>,
    polling_rate_hz: Option<u32>,
}

pub fn router(service: BridgeService, origins: &[String]) -> Router {
    router_with_panel(service, origins, crate::local_panel::PanelAssets::load())
}

/// [`router`] with the control panel it serves at `/` given (tests pass their
/// own). The panel's loopback origins are always allowed: only Bridge listens
/// on its port, so no other site can send them.
pub fn router_with_panel(
    service: BridgeService,
    origins: &[String],
    panel: crate::local_panel::PanelAssets,
) -> Router {
    let mut origins = origins.to_vec();
    for origin in crate::local_panel::local_origins() {
        if !origins.contains(&origin) {
            origins.push(origin);
        }
    }
    let origins = origins.as_slice();
    let allowed: Vec<HeaderValue> = origins
        .iter()
        .filter_map(|origin| origin.parse().ok())
        .collect();
    let request_origins = Arc::new(origins.iter().cloned().collect::<HashSet<_>>());
    let hid_origins = Arc::clone(&request_origins);
    let hid_route = Router::new().route(
        "/v1/hid",
        get(move |websocket, headers| hid_upgrade(websocket, headers, Arc::clone(&hid_origins))),
    );
    let cors = CorsLayer::new()
        .allow_origin(allowed)
        .allow_methods([Method::GET, Method::PUT, Method::DELETE])
        .allow_headers([axum::http::header::CONTENT_TYPE])
        .max_age(Duration::from_secs(3600));
    Router::new()
        .route("/v1/status", get(status))
        .route("/v1/handshake", put(handshake))
        .route("/v1/games", get(games))
        .route(
            "/v1/custom-games",
            get(custom_games).put(replace_custom_games),
        )
        .route(
            "/v1/custom-games/image",
            get(custom_game_image).put(set_custom_game_image),
        )
        .route("/v1/custom-games/image-from-url", get(image_from_link))
        .route(
            "/v1/local-applications",
            get(local_applications).put(replace_local_applications),
        )
        .route("/v1/applications", get(applications))
        .route("/v1/applications/{icon_id}/icon", get(application_icon))
        .route("/v1/running-applications", get(running_applications))
        .route("/v1/profiles", get(profiles).put(replace_profiles))
        .route(
            "/v1/default-profile",
            get(default_profile).put(set_default_profile),
        )
        .route("/v1/native/settings", put(apply_native_settings))
        .route("/v1/battery", put(record_battery))
        .route("/v1/battery/{device_id}", delete(forget_battery))
        .route("/v1/autostart", put(set_autostart))
        .route("/v1/panel", put(show_panel))
        .route("/v1/logitech/devices", get(logitech_devices))
        .route("/v1/logitech/diagnostics", get(logitech_diagnostics))
        .route("/v1/logitech/devices/{device_id}", get(logitech_device))
        .route("/v1/logitech/devices/{device_id}/dpi", put(set_logitech_dpi))
        .route(
            "/v1/logitech/devices/{device_id}/report-rate",
            put(set_logitech_report_rate),
        )
        .route("/v1/logitech/devices/{device_id}/image", get(logitech_image))
        .merge(hid_route)
        .fallback(move |request: Request| crate::local_panel::serve(panel.clone(), request))
        .layer(SetResponseHeaderLayer::if_not_present(
            axum::http::HeaderName::from_static("access-control-allow-private-network"),
            HeaderValue::from_static("true"),
        ))
        .layer(cors)
        .layer(middleware::from_fn(move |request: Request, next: Next| {
            request_gate(request, next, Arc::clone(&request_origins))
        }))
        .layer(TraceLayer::new_for_http())
        .with_state(service)
}

fn single_header(headers: &HeaderMap, name: header::HeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    if values.next().is_some() {
        return None;
    }
    Some(value)
}

fn loopback_authority(host: &str) -> bool {
    let Ok(authority) = host.parse::<axum::http::uri::Authority>() else {
        return false;
    };
    let name = authority.host();
    if !matches!(name, "localhost" | "127.0.0.1" | "[::1]") {
        return false;
    }
    if host == name {
        return true;
    }
    let Some(port) = host
        .strip_prefix(name)
        .and_then(|value| value.strip_prefix(':'))
    else {
        return false;
    };
    !port.is_empty()
        && port.bytes().all(|value| value.is_ascii_digit())
        && port.parse::<u16>().is_ok_and(|value| value != 0)
}

async fn request_gate(
    request: Request,
    next: Next,
    allowed: Arc<HashSet<String>>,
) -> axum::response::Response {
    let headers = request.headers();
    let Some(host) = single_header(headers, header::HOST).filter(|host| loopback_authority(host))
    else {
        return StatusCode::FORBIDDEN.into_response();
    };
    if request
        .uri()
        .authority()
        .is_some_and(|authority| authority.as_str() != host)
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    if headers.contains_key(header::ORIGIN)
        && !single_header(headers, header::ORIGIN)
            .is_some_and(|origin| origin != "null" && allowed.contains(origin))
    {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(request).await
}

async fn hid_upgrade(
    websocket: WebSocketUpgrade,
    headers: HeaderMap,
    allowed_origins: Arc<HashSet<String>>,
) -> Result<Response<Body>, StatusCode> {
    let Some(origin) = headers
        .get(header::ORIGIN)
        .and_then(|value| value.to_str().ok())
    else {
        tracing::warn!("Rejected native HID WebSocket without an Origin header");
        return Err(StatusCode::FORBIDDEN);
    };
    if !allowed_origins.contains(origin) {
        tracing::warn!(%origin, "Rejected native HID WebSocket from an unapproved origin");
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(websocket
        .max_message_size(64 * 1024)
        .max_frame_size(64 * 1024)
        .on_upgrade(crate::hid::serve))
}

async fn status(State(service): State<BridgeService>) -> Json<crate::service::BridgeSnapshot> {
    Json(service.snapshot().await)
}

async fn show_panel(State(service): State<BridgeService>) -> Json<ApiResult> {
    service.request_show_panel();
    Json(ApiResult { ok: true })
}

async fn handshake(State(service): State<BridgeService>) -> Json<ApiResult> {
    service.record_client_heartbeat().await;
    Json(ApiResult { ok: true })
}

async fn applications(
    State(service): State<BridgeService>,
) -> Json<Vec<crate::applications::ApplicationInfo>> {
    Json(service.applications().await)
}

async fn running_applications(
    State(service): State<BridgeService>,
) -> Json<Vec<crate::applications::ApplicationInfo>> {
    Json(service.running_applications().await)
}

async fn application_icon(
    State(service): State<BridgeService>,
    Path(icon_id): Path<String>,
) -> Result<Response<Body>, StatusCode> {
    let icon = service
        .application_icon(&icon_id)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    Response::builder()
        .header(header::CONTENT_TYPE, "image/png")
        .header(header::CACHE_CONTROL, "private, max-age=86400")
        .body(Body::from(icon))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

async fn profiles(State(service): State<BridgeService>) -> Json<Vec<ApplicationProfile>> {
    Json(service.profiles().await)
}

async fn games(State(service): State<BridgeService>) -> Json<Vec<serde_json::Value>> {
    Json(service.games().await)
}

async fn custom_games(State(service): State<BridgeService>) -> Json<Vec<GameConfig>> {
    Json(service.custom_games().await)
}

async fn replace_custom_games(
    State(service): State<BridgeService>,
    Json(games): Json<Vec<GameConfig>>,
) -> Result<Json<Vec<GameConfig>>, (StatusCode, String)> {
    service
        .set_custom_games(games)
        .await
        .map(Json)
        .map_err(internal_error)
}

#[derive(Debug, Deserialize)]
struct GameImageQuery {
    name: String,
}

async fn custom_game_image(
    State(service): State<BridgeService>,
    Query(query): Query<GameImageQuery>,
) -> Result<Response<Body>, StatusCode> {
    let (image, kind) = service
        .custom_game_image(&query.name)
        .await
        .ok_or(StatusCode::NOT_FOUND)?;
    Response::builder()
        .header(header::CONTENT_TYPE, kind)
        // Revalidated every time: an image can be replaced under the same name.
        .header(header::CACHE_CONTROL, "private, no-cache")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(image))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

#[derive(Debug, Deserialize)]
struct ImageLinkQuery {
    url: String,
}

async fn image_from_link(
    Query(query): Query<ImageLinkQuery>,
) -> Result<Response<Body>, (StatusCode, String)> {
    let (image, kind) = crate::remote_image::fetch(&query.url)
        .await
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    Response::builder()
        .header(header::CONTENT_TYPE, kind)
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .body(Body::from(image))
        .map_err(|error| (StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))
}

async fn set_custom_game_image(
    State(service): State<BridgeService>,
    Query(query): Query<GameImageQuery>,
    body: Bytes,
) -> Result<Json<ApiResult>, (StatusCode, String)> {
    service
        .set_custom_game_image(&query.name, &body)
        .await
        .map_err(|error| (StatusCode::BAD_REQUEST, error.to_string()))?;
    Ok(Json(ApiResult { ok: true }))
}

/// A saved local application as the API serves it, with the id its icon is
/// served under. The id is never read back from a saved list.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LocalApplicationEntry {
    #[serde(flatten)]
    application: LocalApplication,
    icon_id: String,
}

fn local_application_entries(applications: Vec<LocalApplication>) -> Vec<LocalApplicationEntry> {
    applications
        .into_iter()
        .map(|application| LocalApplicationEntry {
            icon_id: crate::applications::icon_id(&application.path),
            application,
        })
        .collect()
}

async fn local_applications(
    State(service): State<BridgeService>,
) -> Json<Vec<LocalApplicationEntry>> {
    Json(local_application_entries(
        service.local_applications().await,
    ))
}

async fn replace_local_applications(
    State(service): State<BridgeService>,
    payload: Result<Json<LocalApplicationsPayload>, JsonRejection>,
) -> Result<Json<serde_json::Value>, (StatusCode, String)> {
    let Json(payload) = payload.map_err(invalid_json)?;
    let applications = service
        .replace_local_applications(payload.applications)
        .await
        .map_err(profile_error)?;
    Ok(Json(
        serde_json::json!({"ok":true,"applications":local_application_entries(applications)}),
    ))
}

async fn replace_profiles(
    State(service): State<BridgeService>,
    payload: Result<Json<ProfilesPayload>, JsonRejection>,
) -> Result<Json<ApiResult>, (StatusCode, String)> {
    let Json(payload) = payload.map_err(invalid_json)?;
    service
        .replace_profiles(payload.profiles)
        .await
        .map_err(profile_error)?;
    Ok(Json(ApiResult { ok: true }))
}

async fn default_profile(State(service): State<BridgeService>) -> Json<Option<ApplicationProfile>> {
    Json(service.default_profile().await)
}

async fn set_default_profile(
    State(service): State<BridgeService>,
    payload: Result<Json<ApplicationProfile>, JsonRejection>,
) -> Result<Json<ApiResult>, (StatusCode, String)> {
    let Json(profile) = payload.map_err(invalid_json)?;
    service
        .set_default_profile(profile)
        .await
        .map_err(profile_error)?;
    Ok(Json(ApiResult { ok: true }))
}

async fn record_battery(
    State(service): State<BridgeService>,
    Json(reading): Json<BatteryReading>,
) -> Result<Json<ApiResult>, (StatusCode, String)> {
    service
        .record_panel_battery(reading)
        .await
        .map_err(profile_error)?;
    Ok(Json(ApiResult { ok: true }))
}

async fn forget_battery(
    State(service): State<BridgeService>,
    Path(device_id): Path<String>,
) -> Json<ApiResult> {
    service.forget_battery(&device_id).await;
    Json(ApiResult { ok: true })
}

async fn set_autostart(
    Json(payload): Json<AutostartPayload>,
) -> Result<Json<ApiResult>, (StatusCode, String)> {
    platform::set_autostart(payload.enabled).map_err(internal_error)?;
    Ok(Json(ApiResult { ok: true }))
}

static NATIVE_SETTINGS_ADMISSION: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();

async fn apply_native_settings(
    Json(payload): Json<NativeSettingsPayload>,
) -> Result<Json<ApiResult>, (StatusCode, String)> {
    if payload.dpi.is_none() && payload.polling_rate_hz.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            "at least one of dpi or pollingRateHz is required".into(),
        ));
    }

    let permit = NATIVE_SETTINGS_ADMISSION
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(1)))
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            (
                StatusCode::TOO_MANY_REQUESTS,
                "native settings are busy".into(),
            )
        })?;
    if crate::hid::client_session_active() {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "native HID is owned by an active WebSocket session".into(),
        ));
    }
    let NativeSettingsPayload {
        brand,
        dpi,
        polling_rate_hz,
    } = payload;
    let error_brand = brand.clone();
    let applied = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        drivers::apply_settings(&brand, dpi, polling_rate_hz)
    })
    .await
    .map_err(|error| internal_error(anyhow::anyhow!(error)))?
    .map_err(|error| {
        if error
            .downcast_ref::<std::io::Error>()
            .is_some_and(|error| error.kind() == std::io::ErrorKind::WouldBlock)
        {
            (StatusCode::TOO_MANY_REQUESTS, error.to_string())
        } else {
            internal_error(error)
        }
    })?;

    if !applied {
        return Err((
            StatusCode::NOT_FOUND,
            format!("no native driver is registered for {error_brand}"),
        ));
    }
    Ok(Json(ApiResult { ok: true }))
}

// ---------------------------------------------------------------------------
// Native Logitech devices for the local control panel.

#[derive(Debug, Deserialize)]
struct LogitechListQuery {
    #[serde(default)]
    refresh: Option<String>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct LogitechDeviceList {
    /// False when the native driver is turned off (OPENMOUSE_LOGITECH_NATIVE=0).
    enabled: bool,
    devices: Vec<drivers::LogitechDeviceInfo>,
    /// The `(vendorId, productId)` of every HID++ node these devices are
    /// reached through, then every receiver Bridge's tables name, found or
    /// not: the panel leaves all of them to Bridge. Without the static part
    /// the panel opened a receiver Bridge had not listed yet, and Bridge then
    /// stayed off it because the panel held it.
    covered_products: Vec<CoveredProduct>,
    /// Product id ranges (inclusive) Bridge treats as receivers.
    covered_ranges: Vec<CoveredRange>,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CoveredRange {
    vendor_id: u16,
    product_id_min: u16,
    product_id_max: u16,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
struct CoveredProduct {
    vendor_id: u16,
    product_id: u16,
}

fn covered_products(
    devices: &[drivers::LogitechDeviceInfo],
    receivers: &[u16],
) -> Vec<CoveredProduct> {
    let mut covered: Vec<CoveredProduct> = Vec::new();
    for device in devices {
        let product_id = device
            .receiver
            .as_ref()
            .and_then(|receiver| u16::from_str_radix(&receiver.product_id, 16).ok())
            .unwrap_or(device.product_id);
        let entry = CoveredProduct {
            vendor_id: device.vendor_id,
            product_id,
        };
        if !covered.contains(&entry) {
            covered.push(entry);
        }
    }
    for product_id in receivers {
        let entry = CoveredProduct {
            vendor_id: LOGITECH_VENDOR_ID,
            product_id: *product_id,
        };
        if !covered.contains(&entry) {
            covered.push(entry);
        }
    }
    covered
}

const LOGITECH_VENDOR_ID: u16 = 0x046d;

fn logitech_driver_enabled() -> bool {
    std::env::var("OPENMOUSE_LOGITECH_NATIVE").map_or(true, |value| {
        !matches!(value.trim(), "0" | "false" | "off" | "no")
    })
}

async fn logitech_devices(
    Query(query): Query<LogitechListQuery>,
) -> Result<Json<LogitechDeviceList>, (StatusCode, String)> {
    let refresh = query
        .refresh
        .as_deref()
        .is_some_and(|value| matches!(value, "1" | "true" | "yes"));
    let devices = tokio::task::spawn_blocking(move || drivers::logitech_devices(refresh))
        .await
        .map_err(|error| internal_error(anyhow::anyhow!(error)))?;
    let (receivers, range) = drivers::logitech_covered_receivers();
    Ok(Json(LogitechDeviceList {
        enabled: logitech_driver_enabled(),
        covered_products: covered_products(&devices, &receivers),
        covered_ranges: range
            .map(|(min, max)| CoveredRange {
                vendor_id: LOGITECH_VENDOR_ID,
                product_id_min: min,
                product_id_max: max,
            })
            .into_iter()
            .collect(),
        devices,
    }))
}

/// Every Logitech HID interface the OS reports, what Bridge makes of each,
/// whether the panel holds it, and the last detection's outcome. Read-only:
/// enumeration, no device is opened. Paths appear only as hashes.
async fn logitech_diagnostics() -> Result<Json<drivers::LogitechDiagnostics>, (StatusCode, String)>
{
    tokio::task::spawn_blocking(drivers::logitech_diagnostics)
        .await
        .map(Json)
        .map_err(|error| internal_error(anyhow::anyhow!(error)))
}

fn logitech_error(error: anyhow::Error) -> (StatusCode, String) {
    if let Some(set) = error.downcast_ref::<drivers::LogitechSetError>() {
        let status = match set {
            drivers::LogitechSetError::UnknownDevice(_) => StatusCode::NOT_FOUND,
            drivers::LogitechSetError::Unsupported(_) | drivers::LogitechSetError::Rejected(_) => {
                StatusCode::UNPROCESSABLE_ENTITY
            }
            drivers::LogitechSetError::Unanswered => StatusCode::GATEWAY_TIMEOUT,
        };
        return (status, set.to_string());
    }
    if error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|io| io.kind() == std::io::ErrorKind::WouldBlock)
    {
        return (StatusCode::CONFLICT, error.to_string());
    }
    internal_error(error)
}

async fn logitech_device(
    Path(device_id): Path<String>,
) -> Result<Json<drivers::LogitechDeviceInfo>, (StatusCode, String)> {
    let id = device_id.clone();
    tokio::task::spawn_blocking(move || drivers::logitech_device(&id))
        .await
        .map_err(|error| internal_error(anyhow::anyhow!(error)))?
        .map_err(logitech_error)?
        .map(Json)
        .ok_or((
            StatusCode::NOT_FOUND,
            format!("no Logitech device {device_id} is listed"),
        ))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogitechDpiPayload {
    dpi: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogitechRatePayload {
    #[serde(alias = "pollingRateHz")]
    hz: u32,
}

async fn apply_logitech(
    device_id: String,
    dpi: Option<u32>,
    hz: Option<u32>,
) -> Result<Json<drivers::LogitechDeviceInfo>, (StatusCode, String)> {
    let permit = NATIVE_SETTINGS_ADMISSION
        .get_or_init(|| Arc::new(tokio::sync::Semaphore::new(1)))
        .clone()
        .try_acquire_owned()
        .map_err(|_| (StatusCode::TOO_MANY_REQUESTS, "native settings are busy".to_owned()))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        drivers::set_logitech_settings(&device_id, dpi, hz)
    })
    .await
    .map_err(|error| internal_error(anyhow::anyhow!(error)))?
    .map(Json)
    .map_err(logitech_error)
}

async fn set_logitech_dpi(
    Path(device_id): Path<String>,
    payload: Result<Json<LogitechDpiPayload>, JsonRejection>,
) -> Result<Json<drivers::LogitechDeviceInfo>, (StatusCode, String)> {
    let Json(payload) = payload.map_err(invalid_json)?;
    if payload.dpi == 0 || payload.dpi > 100_000 {
        return Err((StatusCode::BAD_REQUEST, "dpi is out of range".into()));
    }
    apply_logitech(device_id, Some(payload.dpi), None).await
}

async fn set_logitech_report_rate(
    Path(device_id): Path<String>,
    payload: Result<Json<LogitechRatePayload>, JsonRejection>,
) -> Result<Json<drivers::LogitechDeviceInfo>, (StatusCode, String)> {
    let Json(payload) = payload.map_err(invalid_json)?;
    if payload.hz == 0 || payload.hz > 8_000 {
        return Err((StatusCode::BAD_REQUEST, "hz is out of range".into()));
    }
    apply_logitech(device_id, None, Some(payload.hz)).await
}

/// The generic device icons (assets/device-icons, Bridge's own drawings).
fn generic_icon(kind: crate::device_images::GenericKind) -> &'static [u8] {
    use crate::device_images::GenericKind;
    match kind {
        GenericKind::Mouse => include_bytes!("../assets/device-icons/mouse.svg"),
        GenericKind::Keyboard => include_bytes!("../assets/device-icons/keyboard.svg"),
        GenericKind::Receiver => include_bytes!("../assets/device-icons/receiver.svg"),
        GenericKind::Headset => include_bytes!("../assets/device-icons/headset.svg"),
    }
}

async fn logitech_image(Path(device_id): Path<String>) -> Result<Response<Body>, StatusCode> {
    let image = tokio::task::spawn_blocking(move || drivers::logitech_device_image(&device_id))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::NOT_FOUND)?;
    let (bytes, kind, cache) = match image {
        crate::device_images::DeviceImage::Render(path) => match tokio::fs::read(&path).await {
            Ok(bytes) if bytes.starts_with(&crate::remote_image::PNG_SIGNATURE) => {
                (bytes, "image/png", "private, max-age=3600")
            }
            _ => (
                generic_icon(crate::device_images::GenericKind::Mouse).to_vec(),
                "image/svg+xml",
                "no-cache",
            ),
        },
        // Generic for now; the render may arrive once the background lookup
        // finishes, so the panel asks again later.
        crate::device_images::DeviceImage::Generic(kind) => {
            (generic_icon(kind).to_vec(), "image/svg+xml", "no-cache")
        }
    };
    Response::builder()
        .header(header::CONTENT_TYPE, kind)
        .header(header::CACHE_CONTROL, cache)
        .header(header::X_CONTENT_TYPE_OPTIONS, "nosniff")
        .header(
            header::CONTENT_SECURITY_POLICY,
            "default-src 'none'; style-src 'unsafe-inline'; sandbox",
        )
        .body(Body::from(bytes))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn invalid_json(error: JsonRejection) -> (StatusCode, String) {
    (StatusCode::BAD_REQUEST, error.body_text())
}

fn profile_error(error: anyhow::Error) -> (StatusCode, String) {
    if error
        .downcast_ref::<crate::local_targets::InvalidInput>()
        .is_some()
    {
        (StatusCode::BAD_REQUEST, error.to_string())
    } else {
        internal_error(error)
    }
}

fn internal_error(error: anyhow::Error) -> (StatusCode, String) {
    tracing::error!(%error, "Bridge request failed");
    (StatusCode::INTERNAL_SERVER_ERROR, error.to_string())
}

#[cfg(test)]
mod tests {
    use axum::{
        body::to_bytes,
        http::{Method, Request},
    };
    use tower::ServiceExt;

    use super::*;
    use crate::{config::BridgeConfig, remote_image::PNG_SIGNATURE};

    fn app() -> (Router, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "bridge-api-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let service = BridgeService::new(BridgeConfig::default(), dir.join("config.json"));
        (router(service, &[]), dir)
    }

    async fn call(
        app: &Router,
        method: Method,
        uri: &str,
        content_type: &str,
        body: Vec<u8>,
    ) -> (StatusCode, Vec<u8>, Option<String>) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            // The request gate only serves loopback hosts.
            .header(header::HOST, "127.0.0.1:43821")
            .header(header::CONTENT_TYPE, content_type)
            .body(Body::from(body))
            .expect("request");
        let response = app.clone().oneshot(request).await.expect("response");
        let status = response.status();
        let kind = response
            .headers()
            .get(header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body")
            .to_vec();
        (status, bytes, kind)
    }

    #[tokio::test]
    async fn saved_local_applications_carry_their_icon_id() {
        let (app, dir) = app();
        let path = r"C:\Apps\Editor.exe";
        let icon_id = crate::applications::icon_id(path);
        let entry = serde_json::json!({"id":"local:editor","name":"Editor","executable":"Editor.exe","path":path,"kind":"app"});
        let (status, saved, _) = call(
            &app,
            Method::PUT,
            "/v1/local-applications",
            "application/json",
            serde_json::to_vec(&serde_json::json!({"applications":[entry]})).unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let saved: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        assert_eq!(saved["applications"][0]["iconId"], icon_id.as_str());

        let (status, listed, _) =
            call(&app, Method::GET, "/v1/local-applications", "", vec![]).await;
        assert_eq!(status, StatusCode::OK);
        let listed: serde_json::Value = serde_json::from_slice(&listed).unwrap();
        assert_eq!(listed[0]["iconId"], icon_id.as_str());

        // A client may send back the list it was served, icon ids included.
        let (status, ..) = call(
            &app,
            Method::PUT,
            "/v1/local-applications",
            "application/json",
            serde_json::to_vec(&serde_json::json!({"applications":listed})).unwrap(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[tokio::test]
    async fn a_custom_game_keeps_the_image_saved_for_it() {
        let (app, dir) = app();
        let games = br#"[{"name":"My Game","executables":["MyGame.exe"]}]"#.to_vec();
        let (status, saved, _) = call(
            &app,
            Method::PUT,
            "/v1/custom-games",
            "application/json",
            games,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            String::from_utf8_lossy(&saved).contains("mygame.exe"),
            "the list comes back normalized"
        );

        let mut png = PNG_SIGNATURE.to_vec();
        png.extend_from_slice(&[1, 2, 3]);
        let (status, ..) = call(
            &app,
            Method::PUT,
            "/v1/custom-games/image?name=My%20Game",
            "image/png",
            png.clone(),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, bytes, kind) = call(
            &app,
            Method::GET,
            "/v1/custom-games/image?name=my%20game",
            "",
            vec![],
        )
        .await;
        assert_eq!(
            (status, bytes, kind.as_deref()),
            (StatusCode::OK, png, Some("image/png"))
        );
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[tokio::test]
    async fn an_image_is_refused_for_an_unknown_game_or_a_file_that_is_not_an_image() {
        let (app, dir) = app();
        let (status, ..) = call(
            &app,
            Method::PUT,
            "/v1/custom-games/image?name=Nope",
            "image/png",
            PNG_SIGNATURE.to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "the game must exist");
        let games = br#"[{"name":"Game","executables":["game.exe"]}]"#.to_vec();
        call(
            &app,
            Method::PUT,
            "/v1/custom-games",
            "application/json",
            games,
        )
        .await;
        let (status, ..) = call(
            &app,
            Method::PUT,
            "/v1/custom-games/image?name=Game",
            "image/png",
            b"<html>".to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "only real images are kept");
        let (status, ..) = call(
            &app,
            Method::GET,
            "/v1/custom-games/image?name=Game",
            "",
            vec![],
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[tokio::test]
    async fn a_link_into_the_local_network_is_refused() {
        let (app, dir) = app();
        let (status, message, _) = call(
            &app,
            Method::GET,
            "/v1/custom-games/image-from-url?url=http%3A%2F%2F192.168.1.1%2Flogo.png",
            "",
            vec![],
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(String::from_utf8_lossy(&message).contains("cannot be reached"));
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    // --- the local control panel and the Logitech API ----------------------

    fn panel_app() -> (Router, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "bridge-api-panel-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let service = BridgeService::new(BridgeConfig::default(), dir.join("config.json"));
        let panel = crate::local_panel::PanelAssets::from_files([
            (
                "index.html".to_owned(),
                std::borrow::Cow::Borrowed(&b"<!doctype html><title>OpenMouse Control</title>"[..]),
            ),
            (
                "assets/main-abc.js".to_owned(),
                std::borrow::Cow::Borrowed(&b"console.log(1)"[..]),
            ),
            (
                "fonts/JetBrainsMono-400.woff2".to_owned(),
                std::borrow::Cow::Borrowed(&b"wOF2"[..]),
            ),
        ]);
        (
            router_with_panel(
                service,
                &["https://control.openmouse.app".to_owned()],
                panel,
            ),
            dir,
        )
    }

    async fn send(
        app: &Router,
        method: Method,
        uri: &str,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut request = Request::builder().method(method).uri(uri);
        let mut has_host = false;
        for (name, value) in headers {
            has_host |= name.eq_ignore_ascii_case("host");
            request = request.header(*name, *value);
        }
        if !has_host {
            request = request.header(header::HOST, "127.0.0.1:17846");
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::from(body)).expect("request"))
            .await
            .expect("response");
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("body")
            .to_vec();
        (status, headers, bytes)
    }

    #[tokio::test]
    async fn bridge_serves_the_panel_same_origin_with_security_headers() {
        let (app, dir) = panel_app();
        let (status, headers, body) = send(&app, Method::GET, "/", &[], vec![]).await;
        assert_eq!(status, StatusCode::OK);
        assert!(String::from_utf8_lossy(&body).contains("OpenMouse Control"));
        assert_eq!(headers[header::CONTENT_TYPE], "text/html; charset=utf-8");
        assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
        let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.contains("default-src 'self'"));
        assert!(csp.contains("frame-ancestors 'none'"));
        assert!(csp.contains("ws://127.0.0.1:17846"));
        assert!(!csp.contains("posthog"), "no analytics host in the local policy");
        assert!(!csp.contains("fonts.googleapis.com"), "fonts are bundled");
        assert_eq!(headers[header::X_FRAME_OPTIONS], "DENY");
        assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");

        let (status, headers, body) =
            send(&app, Method::GET, "/assets/main-abc.js", &[], vec![]).await;
        assert_eq!((status, body.as_slice()), (StatusCode::OK, &b"console.log(1)"[..]));
        assert_eq!(headers[header::CONTENT_TYPE], "text/javascript; charset=utf-8");
        assert!(headers[header::CACHE_CONTROL].to_str().unwrap().contains("immutable"));

        let (status, headers, _) =
            send(&app, Method::GET, "/fonts/JetBrainsMono-400.woff2", &[], vec![]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "font/woff2");

        // App routes get the app; missing files and API paths do not.
        let (status, _, body) = send(&app, Method::GET, "/games?tab=1", &[], vec![]).await;
        assert_eq!(status, StatusCode::OK);
        assert!(String::from_utf8_lossy(&body).contains("OpenMouse Control"));
        let (status, ..) = send(&app, Method::GET, "/assets/missing.js", &[], vec![]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _, body) = send(&app, Method::GET, "/v1/unknown", &[], vec![]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body.is_empty());
        let (status, ..) = send(&app, Method::GET, "/../config.json", &[], vec![]).await;
        assert_ne!(status, StatusCode::OK);
        let (status, ..) = send(&app, Method::GET, "/.env", &[], vec![]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, ..) = send(&app, Method::POST, "/", &[], vec![]).await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        let (status, headers, body) = send(&app, Method::HEAD, "/", &[], vec![]).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.is_empty());
        assert!(headers.contains_key(header::CONTENT_SECURITY_POLICY));
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[tokio::test]
    async fn without_a_built_panel_the_root_is_not_found() {
        let dir = std::env::temp_dir().join(format!("bridge-api-nopanel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let service = BridgeService::new(BridgeConfig::default(), dir.join("config.json"));
        let app = router_with_panel(service, &[], crate::local_panel::PanelAssets::default());
        let (status, ..) = send(&app, Method::GET, "/", &[], vec![]).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[tokio::test]
    async fn the_local_origin_is_allowed_and_other_sites_are_not() {
        let (app, dir) = panel_app();
        for origin in ["http://127.0.0.1:17846", "http://localhost:17846", "https://control.openmouse.app"] {
            let (status, headers, _) = send(
                &app,
                Method::GET,
                "/v1/logitech/devices",
                &[("origin", origin)],
                vec![],
            )
            .await;
            assert_eq!(status, StatusCode::OK, "{origin}");
            assert_eq!(headers[header::ACCESS_CONTROL_ALLOW_ORIGIN], origin);
        }
        for origin in [
            "https://evil.example",
            "http://127.0.0.1:17847",
            "http://127.0.0.1",
            "http://localhost:17846.evil.example",
            "null",
        ] {
            let (status, headers, _) = send(
                &app,
                Method::GET,
                "/v1/logitech/devices",
                &[("origin", origin)],
                vec![],
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{origin}");
            assert!(!headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
            // Nor may another site write through the new endpoints.
            let (status, ..) = send(
                &app,
                Method::PUT,
                "/v1/logitech/devices/Logitech%3Ax/dpi",
                &[("origin", origin), ("content-type", "application/json")],
                br#"{"dpi":800}"#.to_vec(),
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{origin}");
        }
        // A preflight from another site gets no CORS grant.
        let (_, headers, _) = send(
            &app,
            Method::OPTIONS,
            "/v1/logitech/devices/x/dpi",
            &[
                ("origin", "https://evil.example"),
                ("access-control-request-method", "PUT"),
            ],
            vec![],
        )
        .await;
        assert!(!headers.contains_key(header::ACCESS_CONTROL_ALLOW_ORIGIN));
        // DNS rebinding: a page served under another host name gets nothing,
        // the panel included.
        for host in ["evil.example", "evil.example:17846", "127.0.0.1.nip.io:17846"] {
            let (status, ..) = send(&app, Method::GET, "/", &[("host", host)], vec![]).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{host}");
            let (status, ..) =
                send(&app, Method::GET, "/v1/logitech/devices", &[("host", host)], vec![]).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{host}");
        }
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[tokio::test]
    async fn the_hid_socket_accepts_the_local_origin() {
        let (app, dir) = panel_app();
        // Not a real upgrade, so the socket itself refuses (not 403): the
        // origin check passed.
        let (status, ..) = send(
            &app,
            Method::GET,
            "/v1/hid",
            &[("origin", "http://127.0.0.1:17846")],
            vec![],
        )
        .await;
        assert_ne!(status, StatusCode::FORBIDDEN);
        let (status, ..) = send(
            &app,
            Method::GET,
            "/v1/hid",
            &[("origin", "https://evil.example")],
            vec![],
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[tokio::test]
    async fn logitech_receivers_are_covered_before_anything_is_detected() {
        let _serial = crate::drivers::TEST_NATIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        crate::drivers::logitech_test_support::clear();
        let (app, dir) = panel_app();
        let (status, _, body) = send(&app, Method::GET, "/v1/logitech/devices", &[], vec![]).await;
        assert_eq!(status, StatusCode::OK);
        let list: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(list["devices"], serde_json::json!([]));
        let covered = list["coveredProducts"].as_array().unwrap();
        for product in [0xc534, 0xc52f, 0xc52b, 0xc548, 0xc539] {
            assert!(
                covered.contains(&serde_json::json!({"vendorId": 0x046d, "productId": product})),
                "{product:04x} not covered"
            );
        }
        assert_eq!(list["coveredRanges"][0]["productIdMin"], 0xc500);

        // The diagnostics endpoint answers without opening anything.
        let (status, headers, body) =
            send(&app, Method::GET, "/v1/logitech/diagnostics", &[], vec![]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "application/json");
        let diagnostics: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(diagnostics["enabled"], true);
        assert!(diagnostics["interfaces"].is_array());
        assert!(diagnostics["heldByPanel"].is_array());
        assert!(diagnostics.get("lastDetection").is_some());
        assert!(diagnostics.get("lastError").is_some());
        std::fs::remove_dir_all(dir).ok();
    }

    #[tokio::test]
    async fn logitech_devices_are_listed_with_their_settings_and_pictures() {
        let _serial = crate::drivers::TEST_NATIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (mx, g502) = crate::drivers::logitech_test_support::test_device();
        crate::drivers::logitech_test_support::set_live_for_test(&mx, 85, 1600, 1000);
        let (app, dir) = panel_app();
        let (status, headers, body) = send(
            &app,
            Method::GET,
            "/v1/logitech/devices",
            &[("origin", "http://127.0.0.1:17846")],
            vec![],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "application/json");
        let list: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(list["enabled"], true);
        let devices = list["devices"].as_array().unwrap();
        assert_eq!(devices.len(), 2);
        let first = &devices[0];
        assert_eq!(first["id"], mx.as_str());
        assert_eq!(first["name"], "Logitech MX Master 3");
        assert_eq!(first["kind"], "mouse");
        assert_eq!(first["pointer"], true);
        assert_eq!(first["vendorId"], 0x046d);
        assert_eq!(first["productId"], 0x4082);
        assert_eq!(first["modelId"], "0b023");
        assert_eq!(first["connection"], "receiver");
        assert_eq!(first["receiver"]["name"], "Unifying Receiver");
        assert_eq!(first["receiver"]["productId"], "c52b");
        assert_eq!(first["battery"]["percent"], 85);
        assert_eq!(first["dpi"]["current"], 1600);
        assert_eq!(first["dpi"]["ranges"][0]["step"], 50);
        assert_eq!(first["dpi"]["min"], 200);
        assert_eq!(first["dpi"]["max"], 8000);
        assert_eq!(first["dpi"]["writable"], true);
        assert_eq!(first["reportRate"]["current"], 1000);
        assert_eq!(first["reportRate"]["options"], serde_json::json!([125, 500, 1000]));
        assert_eq!(first["switchMode"], serde_json::Value::Null);
        assert_eq!(first["online"], true);
        assert_eq!(devices[1]["id"], g502.as_str());
        assert_eq!(devices[1]["connection"], "usb");
        assert_eq!(devices[1]["dpi"], serde_json::Value::Null);
        let covered = list["coveredProducts"].as_array().unwrap();
        assert_eq!(
            covered[..2],
            [
                serde_json::json!({"vendorId": 0x046d, "productId": 0xc52b}),
                serde_json::json!({"vendorId": 0x046d, "productId": 0xc08b})
            ]
        );
        // Every receiver in Bridge's tables, found or not, once each.
        assert!(covered.contains(&serde_json::json!({"vendorId": 0x046d, "productId": 0xc534})));
        assert_eq!(
            covered.iter().filter(|entry| entry["productId"] == 0xc52b).count(),
            1
        );
        assert_eq!(
            list["coveredRanges"],
            serde_json::json!([{"vendorId": 0x046d, "productIdMin": 0xc500, "productIdMax": 0xc5ff}])
        );

        // The picture: the generic icon here (tests never download renders).
        let image = first["imageUrl"].as_str().unwrap().to_owned();
        let (status, headers, body) = send(&app, Method::GET, &image, &[], vec![]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/svg+xml");
        assert!(String::from_utf8_lossy(&body).contains("<svg"));
        let (status, ..) = send(
            &app,
            Method::GET,
            "/v1/logitech/devices/Logitech%3Anope/image",
            &[],
            vec![],
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // Unknown devices and bad values are refused before any hardware.
        let (status, ..) = send(
            &app,
            Method::GET,
            "/v1/logitech/devices/Logitech%3Anope",
            &[],
            vec![],
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let json = [("content-type", "application/json")];
        let (status, _, message) = send(
            &app,
            Method::PUT,
            "/v1/logitech/devices/Logitech%3Anope/dpi",
            &json,
            br#"{"dpi":800}"#.to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{}", String::from_utf8_lossy(&message));
        let (status, ..) = send(
            &app,
            Method::PUT,
            "/v1/logitech/devices/Logitech%3Anope/report-rate",
            &json,
            br#"{"hz":1000}"#.to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        for (path, payload) in [
            ("dpi", r#"{"dpi":0}"#),
            ("dpi", r#"{"dpi":"fast"}"#),
            ("report-rate", r#"{"hz":0}"#),
            ("report-rate", r#"{"hz":9000}"#),
        ] {
            let (status, ..) = send(
                &app,
                Method::PUT,
                &format!("/v1/logitech/devices/{}/{path}", crate::drivers::logitech_test_support::encode(&mx)),
                &json,
                payload.as_bytes().to_vec(),
            )
            .await;
            assert!(
                matches!(status, StatusCode::BAD_REQUEST | StatusCode::UNPROCESSABLE_ENTITY),
                "{path} {payload}: {status}"
            );
        }
        crate::drivers::logitech_test_support::clear();
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

    #[tokio::test]
    async fn an_open_panel_session_on_the_same_receiver_keeps_bridge_off_it() {
        let _serial = crate::drivers::TEST_NATIVE
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let (mx, _) = crate::drivers::logitech_test_support::test_device();
        let _session = crate::drivers::logitech_test_support::hold_open(0x046d, 0xc52b);
        let (app, dir) = panel_app();
        let (status, _, message) = send(
            &app,
            Method::PUT,
            &format!("/v1/logitech/devices/{}/dpi", crate::drivers::logitech_test_support::encode(&mx)),
            &[("content-type", "application/json")],
            br#"{"dpi":800}"#.to_vec(),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(String::from_utf8_lossy(&message).contains("open over WebHID"));
        drop(_session);
        crate::drivers::logitech_test_support::clear();
        std::fs::remove_dir_all(dir).expect("cleanup");
    }

}

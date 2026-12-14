//! Browser download handoff and native task creation.
pub mod category;
pub mod contracts;
mod handoff;
mod native;
pub(crate) mod preferences;
mod unreachable;
mod verified;

use crate::aria2::types::Aria2Probe;
use crate::{
    error::AppError,
    services::tasks::{TaskService, TaskServiceState},
};
use contracts::{Ack, AddRequest, AddResponse, FallbackReason};
pub use handoff::Handoffs;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

/// How long a confirmation dialog may hold a browser download. After that
/// the browser keeps the download and the dialog drops it.
const CONFIRMATION_TIMEOUT: Duration = Duration::from_secs(120);
/// The browser keeps its download while the engine checks it, and Chromium
/// names a download after 15 s whatever the extension says: an answer must
/// come well before.
const VERIFY_TIMEOUT: Duration = Duration::from_secs(8);

/// The desktop filename field never grants permission to select a directory.
pub fn validate_filename(name: &str) -> Result<(), AppError> {
    if name.is_empty() {
        return Ok(());
    }
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && matches!(stem.as_bytes()[3], b'1'..=b'9'));
    if name == "."
        || name == ".."
        || reserved
        || name.ends_with(['.', ' '])
        || name
            .chars()
            .any(|ch| ch.is_control() || "\\/:<>\"|?*".contains(ch))
    {
        return Err(AppError::InvalidInput(
            "Enter a filename without a path or reserved characters".into(),
        ));
    }
    Ok(())
}

pub async fn dispatch(app: &AppHandle, mut request: AddRequest) -> Result<AddResponse, AppError> {
    let url = request.url.as_str();
    let parsed = url::Url::parse(url).ok();
    let engine_link = ["ed2k://", "thunder://"]
        .iter()
        .any(|prefix| url.to_ascii_lowercase().starts_with(prefix));
    if !engine_link
        && !parsed
            .as_ref()
            .is_some_and(|url| matches!(url.scheme(), "http" | "https" | "sftp" | "magnet"))
    {
        return Err(AppError::InvalidInput("Unsupported download URL".into()));
    }
    let prefs = preferences::load(app)?;
    crate::commands::database_initialize(app.clone()).await?;
    let mut options = preferences::options(&prefs, &request)?;
    preferences::apply_system_proxy(&prefs, std::slice::from_ref(&request.url), &mut options);
    // Shown in the add dialog next to the free space of the chosen folder.
    let mut size = request
        .size
        .and_then(|size| u64::try_from(size).ok())
        .filter(|size| *size > 0);
    let checks = request.verify
        && parsed
            .as_ref()
            .is_some_and(|url| matches!(url.scheme(), "http" | "https"));
    // Torrent files need native metainfo inspection and a file-selection dialog.
    let dialog = prefs.extension_download_behavior
        == preferences::ExtensionDownloadBehavior::Confirm
        || parsed
            .as_ref()
            .is_some_and(|url| url.path().to_ascii_lowercase().ends_with(".torrent"));
    if checks && dialog {
        return confirm_while_checking(app, request, options, &prefs, size).await;
    }
    if checks {
        match verify(app, &mut request, &mut options, &prefs).await? {
            Ok(verified) => size = verified.or(size),
            Err(reason) => return Ok(AddResponse::fallback(reason)),
        }
    }
    if dialog {
        return confirm(app, &request, size).await;
    }
    let gid = submit(
        app,
        TaskInput::Uris(vec![request.url.clone()]),
        options,
        None,
    )
    .await?;
    if prefs.extension_download_behavior == preferences::ExtensionDownloadBehavior::Show {
        super::frontend_action::dispatch_frontend_action(
            app,
            super::frontend_action::FrontendActionChannel::TrayMenuAction,
            super::frontend_action::FrontendActionKind::ShowDownloads,
            "http-api",
        );
    }
    Ok(AddResponse::added(gid))
}

/// Checks that the engine receives the file the browser is downloading and
/// gives its size, or why the browser keeps the download. A link the engine
/// cannot fetch itself, such as one behind a CDN challenge the browser got
/// through (rayburst-connect#104) or one that refuses a second request
/// (#790), is fetched from the address the browser's download landed on;
/// `request` and `options` then name that address.
async fn verify(
    app: &AppHandle,
    request: &mut AddRequest,
    options: &mut serde_json::Value,
    prefs: &preferences::Preferences,
) -> Result<Result<Option<u64>, FallbackReason>, AppError> {
    let engine = app.state::<TaskServiceState>().0.clone();
    let mut checked = check(&engine, &request.url, options.clone(), request).await?;
    if let (Err(_), Some(landed)) = (&checked, landed(request)) {
        let landed = landed.to_owned();
        let landed_options = for_landed(&request.url, &landed, options.clone());
        if let Ok(probe) = check(&engine, &landed, landed_options.clone(), request).await? {
            log::info!("downloads: the engine takes the download from where the browser landed");
            request.url = landed;
            *options = landed_options;
            checked = Ok(probe);
        }
    }
    let probe = match checked {
        Ok(probe) => probe,
        Err(reason) => {
            log::info!("downloads: browser keeps the download ({reason:?})");
            if reason == FallbackReason::Unreachable {
                unreachable::tell(app, &request.url, preferences::proxy_on(prefs));
            }
            return Ok(Err(reason));
        }
    };
    verified::remember(&request.url, &probe, previewed_size(&probe));
    log::info!(
        "downloads: engine verified the download: status={} size={:?} resumable={} redirected={}",
        probe.status,
        probe.total_length,
        probe.resumable,
        probe.final_url != request.url
    );
    Ok(Ok(probe
        .total_length
        .as_deref()
        .and_then(|length| length.parse().ok())
        .filter(|size| *size > 0)))
}

/// Shows the add dialog at once and checks the download meanwhile (#863).
/// The item can be added once the check passes and leaves the dialog for the
/// browser when it fails; the browser holds its download until then.
async fn confirm_while_checking(
    app: &AppHandle,
    mut request: AddRequest,
    mut options: serde_json::Value,
    prefs: &preferences::Preferences,
    size: Option<u64>,
) -> Result<AddResponse, AppError> {
    let handoffs = app.state::<Handoffs>();
    let emitter = app.clone();
    let checked = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let passed = checked.clone();
    let mut pending = handoffs.open(Box::new(move |id| {
        // Before the check passed, the engine could not take the download.
        let reason = if passed.load(std::sync::atomic::Ordering::Acquire) {
            "unconfirmed"
        } else {
            "check-failed"
        };
        let _ = emitter.emit(
            handoff::EXPIRED_EVENT,
            serde_json::json!({ "id": id, "reason": reason }),
        );
    }));
    let shown = request.url.clone();
    show_confirmation(app, &request, Some(pending.id()), size, true);
    // Returning drops `pending`, which takes the item out of the dialog.
    let size = match verify(app, &mut request, &mut options, prefs).await? {
        Ok(verified) => verified.or(size),
        Err(reason) => return Ok(AddResponse::fallback(reason)),
    };
    if let Some(answer) = pending.answered() {
        return Ok(match answer {
            handoff::Outcome::Added(gid) => AddResponse::added(gid),
            handoff::Outcome::Cancelled => AddResponse::cancelled(),
        });
    }
    checked.store(true, std::sync::atomic::Ordering::Release);
    let early = request.ack == Ack::Early;
    let verified = serde_json::json!({
        "id": pending.id(),
        "url": shown,
        "verifiedUrl": request.url,
        "size": size,
        // An early answer hands the download over now; the dialog then
        // adds it like any other link.
        "held": !early,
    });
    // Kept first: a dialog still loading asks for it once it listens.
    handoffs.record_verified(pending.id(), verified.clone());
    let _ = app.emit(handoff::VERIFIED_EVENT, verified);
    if early {
        pending.release();
        return Ok(AddResponse::accepted());
    }
    Ok(match pending.wait(CONFIRMATION_TIMEOUT).await {
        Some(handoff::Outcome::Added(gid)) => AddResponse::added(gid),
        Some(handoff::Outcome::Cancelled) => AddResponse::cancelled(),
        None => AddResponse::fallback(FallbackReason::Unconfirmed),
    })
}

fn page(mime: &str) -> bool {
    let essence = mime.split(';').next().unwrap_or_default().trim();
    essence.eq_ignore_ascii_case("text/html")
        || essence.eq_ignore_ascii_case("application/xhtml+xml")
}

/// What a download from a URL would receive, as the add dialog shows it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Preview {
    /// Bytes the download would write; unknown for pages and stream playlists,
    /// which the engine does not save as they come.
    pub size: Option<u64>,
    /// The name the engine would give the file.
    pub filename: String,
}

/// The size a successful probe promises, if the download would be that body.
fn previewed_size(probe: &Aria2Probe) -> Option<u64> {
    let essence = probe
        .content_type
        .split(';')
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase();
    if page(&essence) || essence.ends_with("mpegurl") || essence == "application/dash+xml" {
        return None;
    }
    probe.total_length.as_deref()?.parse().ok()
}

/// Requests the first byte of `url` the way a task with `options` would,
/// after the site rules and saved credentials that task would get.
pub async fn preview(
    app: &AppHandle,
    url: &str,
    mut options: serde_json::Value,
) -> Result<Preview, AppError> {
    let prefs = preferences::load(app)?;
    let uris = [url.to_owned()];
    preferences::apply_system_proxy(&prefs, &uris, &mut options);
    preferences::apply_site_rules(&prefs, &uris, &mut options);
    native::apply_saved_credentials(
        &app.state::<crate::database::DatabaseState>().0,
        &uris,
        &mut options,
    )
    .await?;
    let engine = app.state::<TaskServiceState>().0.clone();
    let probe = engine.probe(url, options).await?;
    if !probe.status.starts_with('2') || probe.error.is_some() {
        return Err(AppError::Io(match (probe.status.as_str(), &probe.error) {
            ("0", Some(error)) => format!("No response: {error}"),
            ("0", None) => "No response".into(),
            (status, _) => format!("The server answered HTTP {status}"),
        }));
    }
    let disposition = probe
        .filename
        .as_deref()
        .map(|name| format!("attachment; filename*=UTF-8''{}", urlencoding::encode(name)))
        .unwrap_or_default();
    let filename = engine
        .resolve_filename(&probe.final_url, disposition.into_bytes())
        .await?;
    Ok(Preview {
        size: previewed_size(&probe),
        filename,
    })
}

/// Why the engine must not take over what the browser is downloading.
/// Requests the first byte of `url` the way the task would, or names why the
/// browser should keep the download.
async fn check(
    engine: &TaskService,
    url: &str,
    options: serde_json::Value,
    request: &AddRequest,
) -> Result<Result<Aria2Probe, FallbackReason>, AppError> {
    let Ok(probe) = tokio::time::timeout(VERIFY_TIMEOUT, engine.probe(url, options)).await else {
        log::info!("downloads: the engine check took too long");
        return Ok(Err(FallbackReason::Unreachable));
    };
    let probe = probe?;
    Ok(match refusal(&probe, request) {
        None => Ok(probe),
        Some(reason) => {
            log::info!(
                "downloads: the engine check failed ({reason:?}): status={} type={:?} size={:?} error={:?}",
                probe.status,
                probe.content_type,
                probe.total_length,
                probe.error
            );
            Err(reason)
        }
    })
}

/// The web address the browser's download ended at, when it is not the link.
fn landed(request: &AddRequest) -> Option<&str> {
    request.final_url.as_deref().filter(|landed| {
        *landed != request.url
            && url::Url::parse(landed).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
    })
}

/// Options for fetching `landed` directly: the cookie the browser read for the
/// link's site is not sent to another site.
fn for_landed(link: &str, landed: &str, mut options: serde_json::Value) -> serde_json::Value {
    let host = |url: &str| url::Url::parse(url).ok()?.host_str().map(str::to_owned);
    if host(link) != host(landed) {
        if let Some(headers) = options["header"].as_array_mut() {
            headers.retain(|header| {
                !header.as_str().is_some_and(|header| {
                    header
                        .split_once(':')
                        .is_some_and(|(name, _)| name.trim().eq_ignore_ascii_case("cookie"))
                })
            });
        }
    }
    options
}

fn refusal(probe: &Aria2Probe, request: &AddRequest) -> Option<FallbackReason> {
    if probe.status == "0" {
        return Some(FallbackReason::Unreachable);
    }
    if probe.error.is_some() || !probe.status.starts_with('2') {
        return Some(FallbackReason::Rejected);
    }
    if page(&probe.content_type) && !request.mime.as_deref().is_some_and(page) {
        return Some(FallbackReason::WebPage);
    }
    let size = probe
        .total_length
        .as_deref()
        .and_then(|length| length.parse::<i64>().ok());
    match (request.size.filter(|size| *size > 0), size) {
        (Some(expected), Some(actual)) if expected != actual => Some(FallbackReason::SizeMismatch),
        _ => None,
    }
}

/// Holds the browser download while the user decides in the add dialog, or,
/// with an early acknowledgement, hands it to the dialog at once.
async fn confirm(
    app: &AppHandle,
    request: &AddRequest,
    size: Option<u64>,
) -> Result<AddResponse, AppError> {
    if request.ack == Ack::Early {
        show_confirmation(app, request, None, size, false);
        return Ok(AddResponse::accepted());
    }
    let handoffs = app.state::<Handoffs>();
    let emitter = app.clone();
    let pending = handoffs.open(Box::new(move |id| {
        let _ = emitter.emit(handoff::EXPIRED_EVENT, serde_json::json!({ "id": id }));
    }));
    show_confirmation(app, request, Some(pending.id()), size, false);
    Ok(match pending.wait(CONFIRMATION_TIMEOUT).await {
        Some(handoff::Outcome::Added(gid)) => AddResponse::added(gid),
        Some(handoff::Outcome::Cancelled) => AddResponse::cancelled(),
        None => AddResponse::fallback(FallbackReason::Unconfirmed),
    })
}

pub enum TaskInput {
    Uris(Vec<String>),
    Torrent(String),
}
impl TaskInput {
    fn is_bittorrent(&self) -> bool {
        match self {
            Self::Torrent(_) => true,
            Self::Uris(uris) => uris.iter().any(|uri| {
                uri.get(..7)
                    .is_some_and(|scheme| scheme.eq_ignore_ascii_case("magnet:"))
            }),
        }
    }

    async fn create(
        self,
        engine: &crate::services::tasks::TaskService,
        mut options: serde_json::Value,
    ) -> Result<String, AppError> {
        let options_map = options
            .as_object_mut()
            .ok_or_else(|| AppError::InvalidInput("Download options must be an object".into()))?;
        let gid = options_map
            .entry("gid")
            .or_insert_with(|| {
                uuid::Uuid::new_v4().simple().to_string()[..16]
                    .to_string()
                    .into()
            })
            .as_str()
            .ok_or_else(|| AppError::InvalidInput("Invalid task ID".into()))?
            .to_string();
        engine.tasks.expect_start(&gid).await;
        let result = match self {
            Self::Uris(uris) => engine.add_uri(uris, options).await,
            Self::Torrent(torrent) => engine.add_torrent(&torrent, options).await,
        };
        if matches!(
            result,
            Err(AppError::Rpc { .. } | AppError::InvalidInput(_))
        ) {
            engine.tasks.take_start(&gid).await;
        }
        result
    }
}

/// Creates a task. `request_id` names the browser download the add dialog
/// confirms; it answers that download once the task exists.
pub async fn submit(
    app: &AppHandle,
    mut input: TaskInput,
    mut options: serde_json::Value,
    request_id: Option<&str>,
) -> Result<String, AppError> {
    let engine = app.state::<TaskServiceState>().0.clone();
    let handoffs = app.state::<Handoffs>();
    let claim = request_id.map(|id| handoffs.claim(id)).transpose()?;
    preferences::validate_save_location(app, &mut options)?;
    let prefs = preferences::load(app)?;
    if !prefs.bittorrent_enabled && input.is_bittorrent() {
        return Err(AppError::InvalidInput(
            "BitTorrent is turned off in preferences".into(),
        ));
    }
    if let TaskInput::Uris(uris) = &mut input {
        verified::apply(uris, &mut options);
        preferences::apply_system_proxy(&prefs, uris, &mut options);
        preferences::apply_site_rules(&prefs, uris, &mut options);
    }
    let automatic = if let TaskInput::Uris(uris) = &input {
        native::prepare(app, &engine, uris, &mut options).await?
    } else {
        None
    };
    let generation = engine.generation();
    let selection_gid = options
        .get("gid")
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let _mutation = engine.mutation.lock().await;
    let result = input.create(&engine, options).await;
    match &result {
        Ok(gid) => {
            if let Some(claim) = claim {
                claim.finish(gid.clone());
            }
            super::pump::wake(app);
        }
        Err(AppError::Rpc { .. } | AppError::InvalidInput(_)) => {
            if let Some(gid) = selection_gid {
                app.state::<crate::database::DatabaseState>()
                    .0
                    .remove_bt_selection(&gid)
                    .await?;
            }
        }
        Err(_) => {}
    }
    drop(_mutation);
    native::finish(app.clone(), engine, automatic, generation).await;
    result
}

/// Shows the download in the add dialog; `id` holds it for the browser
/// until the dialog decides.
fn show_confirmation(
    app: &AppHandle,
    request: &AddRequest,
    id: Option<&str>,
    size: Option<u64>,
    checking: bool,
) {
    let input = crate::services::external_input::ExternalDownloadInput {
        request_id: id.map(str::to_owned),
        filename_source: Some(request.filename_source),
        url: request.url.clone(),
        final_url: request.final_url.clone(),
        referer: request.referer.clone(),
        cookie: request.cookie.clone(),
        filename: request.filename.clone(),
        user_agent: request.user_agent.clone(),
        request_headers: request.request_headers.clone(),
        source: Some("http-api".into()),
        size,
        checking,
    };
    crate::services::external_input::route_external_inputs(app, vec![input], "http-api", false);
}

/// The user declined a browser download in the add dialog.
pub fn cancel(app: &AppHandle, id: &str) {
    app.state::<Handoffs>().cancel(id);
}

/// Where held downloads the add dialog shows as being checked stand.
pub fn handoff_states(app: &AppHandle, ids: &[String]) -> Vec<serde_json::Value> {
    app.state::<Handoffs>().states(ids)
}

#[cfg(test)]
mod tests;

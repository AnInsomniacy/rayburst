use crate::error::AppError;
use crate::services::engine_fetch::{self, FetchRequest};
use semver::Version;
use serde::Serialize;
use std::cmp::Ordering;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering as AtomicOrdering};
use std::sync::Arc;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::UpdaterExt;
use tokio::sync::Mutex;
use url::Url;

/// Base URL for update JSON files on the fixed `updater` GitHub Release tag.
const METADATA_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
/// Largest accepted update metadata file.
const METADATA_MAX_SIZE: u64 = 1024 * 1024;
/// Largest accepted update package.
const PACKAGE_MAX_SIZE: u64 = 1024 * 1024 * 1024;
const UPDATER_BASE_URL: &str = "https://github.com/AnInsomniacy/rayburst/releases/download/updater";

/// Serializable update metadata returned to the frontend.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateMetadata {
    pub version: String,
    pub body: Option<String>,
    pub date: Option<String>,
    pub channel: String,
    pub requested_channel: String,
}

/// Progress event emitted to the frontend during update download.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", content = "data")]
pub enum UpdateProgressEvent {
    Started {
        content_length: u64,
    },
    Progress {
        chunk_length: usize,
        downloaded: u64,
    },
    Finished,
}

/// Shared state for coordinating update cancellation between commands.
pub struct UpdateCancelState {
    /// Set to `true` when the user requests cancellation.
    cancelled: AtomicBool,
}

impl UpdateCancelState {
    pub fn new() -> Self {
        Self {
            cancelled: AtomicBool::new(false),
        }
    }

    /// Arms the cancel state for a new download (resets the flag).
    fn reset(&self) {
        self.cancelled.store(false, AtomicOrdering::SeqCst);
    }

    /// Signals cancellation.
    fn cancel(&self) {
        self.cancelled.store(true, AtomicOrdering::SeqCst);
    }

    /// Returns `true` if cancellation has been requested.
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(AtomicOrdering::SeqCst)
    }
}

/// Keep Tauri's verified artifact and installation metadata together.
pub struct DownloadedPackage {
    update: tauri_plugin_updater::Update,
    bytes: Vec<u8>,
}

pub struct DownloadedUpdate {
    download: Mutex<()>,
    check_generation: AtomicU64,
    selected: Mutex<Option<SelectedUpdate>>,
    package: Mutex<Option<DownloadedPackage>>,
}

impl DownloadedUpdate {
    pub fn new() -> Self {
        Self {
            download: Mutex::new(()),
            check_generation: AtomicU64::new(0),
            selected: Mutex::new(None),
            package: Mutex::new(None),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReleaseChannel {
    Stable,
    Beta,
}

impl ReleaseChannel {
    fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }

    fn endpoint_file(self) -> &'static str {
        match self {
            Self::Stable => "latest.json",
            Self::Beta => "beta.json",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UpdatePolicy {
    Stable,
    Beta,
}

impl UpdatePolicy {
    fn from_input(input: &str) -> Self {
        match input {
            "beta" => Self::Beta,
            _ => Self::Stable,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CandidateVersion {
    channel: ReleaseChannel,
    version: String,
}

impl CandidateVersion {
    fn new(channel: ReleaseChannel, version: impl Into<String>) -> Self {
        Self {
            channel,
            version: version.into(),
        }
    }
}

#[derive(Clone)]
struct SelectedUpdate {
    channel: ReleaseChannel,
    requested_policy: UpdatePolicy,
    update: tauri_plugin_updater::Update,
    /// The proxy the check used; the package is downloaded the same way.
    proxy: Option<String>,
}

/// Returns the update endpoint URL for the given release channel.
fn endpoint_for_channel(channel: ReleaseChannel) -> String {
    let file = channel.endpoint_file();
    format!("{}/{}", UPDATER_BASE_URL, file)
}

fn candidate_channels_for_policy(policy: UpdatePolicy) -> Vec<ReleaseChannel> {
    match policy {
        UpdatePolicy::Stable => vec![ReleaseChannel::Stable],
        UpdatePolicy::Beta => vec![ReleaseChannel::Stable, ReleaseChannel::Beta],
    }
}

fn parse_semver(version: &str) -> Option<Version> {
    Version::parse(version.trim_start_matches('v')).ok()
}

fn compare_candidate_versions(a: &CandidateVersion, b: &CandidateVersion) -> Ordering {
    match (parse_semver(&a.version), parse_semver(&b.version)) {
        (Some(a_version), Some(b_version)) => {
            a_version.cmp_precedence(&b_version).then_with(|| {
                release_channel_priority(a.channel).cmp(&release_channel_priority(b.channel))
            })
        }
        _ => Ordering::Equal,
    }
}

fn release_channel_priority(channel: ReleaseChannel) -> u8 {
    match channel {
        ReleaseChannel::Stable => 1,
        ReleaseChannel::Beta => 0,
    }
}

fn is_strict_semver_upgrade(current: &str, target: &str) -> bool {
    match (parse_semver(current), parse_semver(target)) {
        (Some(current), Some(target)) => target.cmp_precedence(&current).is_gt(),
        _ => false,
    }
}

fn select_latest_candidate(
    current_version: &str,
    candidates: Vec<CandidateVersion>,
) -> Option<CandidateVersion> {
    candidates
        .into_iter()
        .filter(|candidate| is_strict_semver_upgrade(current_version, &candidate.version))
        .max_by(compare_candidate_versions)
}

fn redact_proxy_for_log(proxy: &Option<String>) -> String {
    let Some(proxy) = proxy.as_deref() else {
        return "disabled".into();
    };
    if proxy.is_empty() {
        return "disabled".into();
    }
    match Url::parse(proxy) {
        Ok(url) => {
            let host = url.host_str().unwrap_or("invalid-host");
            let port = url.port().map(|p| format!(":{p}")).unwrap_or_default();
            let has_auth = !url.username().is_empty() || url.password().is_some();
            if has_auth {
                format!("{}://[REDACTED]@{host}{port}", url.scheme())
            } else {
                format!("{}://{host}{port}", url.scheme())
            }
        }
        Err(_) => "invalid".into(),
    }
}

/// Builds the updater that turns downloaded metadata into an update for
/// this platform and installs its verified package. It makes no requests.
fn build_updater(
    app: &AppHandle,
    channel: ReleaseChannel,
) -> Result<tauri_plugin_updater::Updater, AppError> {
    if app
        .config()
        .plugins
        .0
        .get("updater")
        .and_then(|config| config.get("pubkey"))
        .and_then(serde_json::Value::as_str)
        .is_none_or(str::is_empty)
    {
        return Err(AppError::Updater(
            "Rayburst update signing is not configured".into(),
        ));
    }
    let endpoint =
        Url::parse(&endpoint_for_channel(channel)).map_err(|e| AppError::Updater(e.to_string()))?;
    let builder = app
        .updater_builder()
        .endpoints(vec![endpoint])
        .map_err(|e| AppError::Updater(e.to_string()))?;
    // The installer finds the previous location in the registry. After a
    // system reinstall that entry is gone and the update would land in the
    // default folder while the old copy stays (#847), so it is told where the
    // running app lives. The installer honours `/D=` over the registry from
    // Tauri CLI 2.13 (bundler 2.11) on. Development builds run from the
    // target folder.
    #[cfg(windows)]
    let builder = match std::env::current_exe()
        .ok()
        .filter(|_| !cfg!(debug_assertions))
        .and_then(|exe| nsis_install_dir_arg(&exe))
    {
        Some(arg) => builder.installer_arg(arg),
        None => builder,
    };
    builder
        .build()
        .map_err(|e| AppError::Updater(e.to_string()))
}

/// `/D=<folder of the executable>` for the NSIS installer. NSIS reads the
/// value unquoted up to the end of the command line, so it must come last;
/// it is the only argument added after the updater's own.
#[cfg_attr(not(windows), allow(dead_code))]
fn nsis_install_dir_arg(exe: &std::path::Path) -> Option<String> {
    let dir = exe.parent()?.to_str()?;
    (!dir.is_empty()).then(|| format!("/D={dir}"))
}

/// Reads a channel's metadata through the engine.
async fn check_release_channel(
    app: &AppHandle,
    channel: ReleaseChannel,
    proxy: &Option<String>,
) -> Result<Option<tauri_plugin_updater::Update>, AppError> {
    let failed = |e: String| {
        AppError::Updater(format!(
            "Update metadata ({}) failed: {e}",
            channel.as_str()
        ))
    };
    let mut request = FetchRequest::small(
        endpoint_for_channel(channel),
        proxy.clone(),
        METADATA_MAX_SIZE,
    );
    request.deadline = Some(METADATA_TIMEOUT);
    let bytes = engine_fetch::fetch(app, &request)
        .await
        .map_err(|e| failed(e.to_string()))?;
    let metadata: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|e| failed(e.to_string()))?;
    build_updater(app, channel)?
        .restore_update(metadata)
        .map_err(|e| failed(e.to_string()))
}

async fn resolve_update(
    app: &AppHandle,
    requested_policy: UpdatePolicy,
    proxy: &Option<String>,
) -> Result<Option<SelectedUpdate>, AppError> {
    let mut current_version: Option<String> = None;
    let mut updates: Vec<(CandidateVersion, tauri_plugin_updater::Update)> = Vec::new();
    let channels = candidate_channels_for_policy(requested_policy);
    // A failed channel must not drop the other fetch before it removes its engine result.
    let results = futures_util::future::join_all(
        channels
            .iter()
            .map(|channel| check_release_channel(app, *channel, proxy)),
    )
    .await;
    for (channel, update) in channels.into_iter().zip(results) {
        let Some(update) = update? else {
            continue;
        };
        current_version.get_or_insert_with(|| update.current_version.clone());
        let candidate = CandidateVersion::new(channel, update.version.clone());
        updates.push((candidate, update));
    }

    let Some(best_candidate) = select_latest_candidate(
        current_version.as_deref().unwrap_or_default(),
        updates
            .iter()
            .map(|(candidate, _)| candidate.clone())
            .collect(),
    ) else {
        return Ok(None);
    };

    let Some(index) = updates
        .iter()
        .position(|(candidate, _)| candidate == &best_candidate)
    else {
        return Ok(None);
    };
    let (candidate, update) = updates.swap_remove(index);

    Ok(Some(SelectedUpdate {
        channel: candidate.channel,
        requested_policy,
        update,
        proxy: proxy.clone(),
    }))
}

/// Checks for available updates on the specified channel.
///
/// Returns `Some(UpdateMetadata)` if an update is available, or `None`
/// if the application is already on the latest version for that channel.
#[tauri::command]
pub async fn check_for_update(
    app: AppHandle,
    channel: String,
    proxy: Option<String>,
) -> Result<Option<UpdateMetadata>, AppError> {
    log::info!(
        "updater:check channel={channel} proxy={}",
        redact_proxy_for_log(&proxy)
    );
    let proxy = crate::commands::proxy::resolve(proxy);
    let state = app.state::<Arc<DownloadedUpdate>>();
    let generation = state.check_generation.fetch_add(1, AtomicOrdering::SeqCst) + 1;
    let requested_policy = UpdatePolicy::from_input(&channel);
    let selected = resolve_update(&app, requested_policy, &proxy).await?;

    let metadata = match &selected {
        Some(selected) => {
            let u = &selected.update;
            log::info!(
                "updater:check result=found version={} channel={} requested={}",
                u.version,
                selected.channel.as_str(),
                selected.requested_policy.as_str()
            );
            Some(UpdateMetadata {
                version: u.version.clone(),
                body: u.body.clone(),
                date: u.date.map(|d| d.to_string()),
                channel: selected.channel.as_str().into(),
                requested_channel: selected.requested_policy.as_str().into(),
            })
        }
        None => {
            log::info!("updater:check result=up-to-date");
            None
        }
    };
    let mut current = state.selected.lock().await;
    if state.check_generation.load(AtomicOrdering::SeqCst) != generation {
        return Err(AppError::Conflict(
            "A newer update check superseded this result".into(),
        ));
    }
    *current = selected;
    Ok(metadata)
}

/// Download the selected update without another metadata request or installation.
///
/// The Aria2 Next engine keeps running during download — user tasks are unaffected.
/// Downloaded bytes are stored in `DownloadedUpdate` shared state for later
/// installation via `apply_update`.
///
/// Emits `update-progress` events to the frontend with download progress.
/// The download can be cancelled by calling `cancel_update`.
#[tauri::command]
pub async fn download_update(app: AppHandle, version: String) -> Result<(), AppError> {
    let state = app.state::<Arc<DownloadedUpdate>>();
    let _download = state
        .download
        .try_lock()
        .map_err(|_| AppError::Conflict("An update download is already running".into()))?;
    let cancel_state = app.state::<Arc<UpdateCancelState>>();
    cancel_state.reset();
    let selected = app
        .state::<Arc<DownloadedUpdate>>()
        .selected
        .lock()
        .await
        .clone()
        .filter(|selected| selected.update.version == version)
        .ok_or_else(|| AppError::Updater("Check for updates again before downloading".into()))?;
    let update = selected.update;

    // The engine downloads the package; it keeps serving the user's tasks.
    let app_handle = app.clone();
    let cancel = cancel_state.inner().clone();
    let mut started = false;
    let mut last = 0;
    let mut progress = |downloaded: u64, total: Option<u64>| {
        if !started {
            if let Some(total) = total {
                started = true;
                let _ = app_handle.emit(
                    "update-progress",
                    UpdateProgressEvent::Started {
                        content_length: total,
                    },
                );
            }
        }
        let _ = app_handle.emit(
            "update-progress",
            UpdateProgressEvent::Progress {
                chunk_length: downloaded.saturating_sub(last) as usize,
                downloaded,
            },
        );
        last = downloaded;
    };
    let request = FetchRequest {
        url: update.download_url.to_string(),
        proxy: selected.proxy.clone(),
        headers: Vec::new(),
        user_agent: None,
        max_size: PACKAGE_MAX_SIZE,
        deadline: None,
        single_connection: false,
    };
    let result =
        engine_fetch::fetch_with(&app, &request, &mut progress, &|| cancel.is_cancelled()).await;
    if cancel_state.is_cancelled() {
        log::warn!("updater:download cancelled by user");
        return Err(AppError::Updater("Update cancelled by user".into()));
    }
    let bytes = result.map_err(|e| AppError::Updater(format!("Update download failed: {e}")))?;
    update
        .verify(&bytes)
        .map_err(|e| AppError::Updater(format!("Update signature verification failed: {e}")))?;

    // Installation must not depend on a second network request.
    let dl_state = app.state::<Arc<DownloadedUpdate>>();
    let byte_count = bytes.len();
    *dl_state.package.lock().await = Some(DownloadedPackage {
        update: update.clone(),
        bytes,
    });
    log::info!(
        "updater:download complete version={} channel={} requested={} bytes={byte_count}",
        update.version,
        selected.channel.as_str(),
        selected.requested_policy.as_str()
    );

    // Emit download-finished (NOT Finished — that signals post-install)
    if !cancel_state.is_cancelled() {
        let _ = app.emit("update-progress", UpdateProgressEvent::Finished);
    }

    Ok(())
}

/// Installs a previously downloaded update.
///
/// Uses a two-phase approach:
///   1. **Stop engine** — kill the Aria2 Next sidecar so NSIS can overwrite it.
///   2. **Install** — run the platform installer (NSIS / tar.gz replacement).
///
/// The caller (frontend) should invoke this only after `download_update`
/// succeeds and the user confirms installation.
#[tauri::command]
pub async fn apply_update(app: AppHandle) -> Result<(), AppError> {
    let dl_state = app.state::<Arc<DownloadedUpdate>>();
    let mut package = dl_state.package.lock().await;
    if package.is_none() {
        return Err(AppError::Updater("No downloaded update available".into()));
    }
    // ── Phase 1: Stop Aria2 Next engine BEFORE installation ─────────────
    // On Windows, NSIS cannot overwrite a running .exe binary.
    // On macOS/Linux this prevents session file corruption.
    let supervisor = app
        .try_state::<crate::engine::supervisor::EngineSupervisor>()
        .ok_or_else(|| AppError::Engine("EngineSupervisor is not managed".into()))?;
    supervisor
        .stop(
            &app,
            crate::engine::supervisor::EngineOperationCause::UpdateInstall,
            false,
        )
        .await?;
    log::info!("updater:apply phase=engine-stopped");

    let cached = package
        .as_ref()
        .ok_or_else(|| AppError::Updater("No downloaded update available".into()))?;
    let update = &cached.update;
    let bytes = &cached.bytes;

    // ── Phase 2: Install (NSIS / tar.gz replacement) ────────────────
    // On install failure, restore download functionality through the sole
    // engine lifecycle owner.
    if let Err(e) = update.install(bytes) {
        log::warn!("updater:apply install failed, attempting engine recovery: {e}");
        supervisor
            .ensure_running(
                &app,
                crate::engine::supervisor::EngineOperationCause::UpdateInstallFailed,
            )
            .await
            .map_err(|engine_error| {
                AppError::Updater(format!("{e}; engine recovery also failed: {engine_error}"))
            })?;
        return Err(AppError::Updater(format!(
            "Update installation failed: {e}"
        )));
    }
    *package = None;
    log::info!("updater:apply phase=installed");

    // macOS: flush icon cache after OTA bundle replacement.
    #[cfg(target_os = "macos")]
    {
        use std::process::Command;
        if let Ok(exe) = std::env::current_exe() {
            if let Some(app_bundle) = exe
                .parent()
                .and_then(|p| p.parent())
                .and_then(|p| p.parent())
            {
                let _ = Command::new("touch").arg(app_bundle).output();
                let _ = Command::new("/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister")
                    .args(["-f", &app_bundle.to_string_lossy()])
                    .output();
            }
        }
    }

    Ok(())
}

/// Cancels an in-progress update download.
#[tauri::command]
pub fn cancel_update(app: AppHandle) -> Result<(), AppError> {
    log::info!("updater:cancel");
    let cancel_state = app.state::<Arc<UpdateCancelState>>();
    cancel_state.cancel();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── UpdateCancelState ───────────────────────────────────────────

    #[test]
    fn cancellation_can_be_reset_for_the_next_download() {
        let state = UpdateCancelState::new();
        assert!(!state.is_cancelled());
        state.cancel();
        state.cancel();
        assert!(state.is_cancelled());
        state.reset();
        assert!(!state.is_cancelled());
        state.cancel();
        assert!(state.is_cancelled());
    }

    // ── nsis_install_dir_arg ────────────────────────────────────────

    #[test]
    fn install_dir_argument_names_the_running_app_folder() {
        let exe = std::path::Path::new(r"D:\Apps\Rayburst Next\rayburst.exe");
        let expected = if cfg!(windows) {
            Some(r"/D=D:\Apps\Rayburst Next".to_string())
        } else {
            // Backslashes are no separators off Windows: no parent folder.
            None
        };
        assert_eq!(nsis_install_dir_arg(exe), expected);
        assert_eq!(
            nsis_install_dir_arg(std::path::Path::new("rayburst.exe")),
            None
        );
    }

    // ── endpoint_for_channel ────────────────────────────────────────

    #[test]
    fn endpoint_for_stable_channel_returns_latest_json() {
        let url = endpoint_for_channel(ReleaseChannel::Stable);
        assert!(url.ends_with("/latest.json"));
        assert!(url.starts_with(UPDATER_BASE_URL));
    }

    #[test]
    fn endpoint_for_beta_channel_returns_beta_json() {
        let url = endpoint_for_channel(ReleaseChannel::Beta);
        assert!(url.ends_with("/beta.json"));
        assert!(url.starts_with(UPDATER_BASE_URL));
    }

    #[test]
    fn unknown_policy_falls_back_to_stable() {
        assert_eq!(UpdatePolicy::from_input("nightly"), UpdatePolicy::Stable);
    }

    #[test]
    fn preview_policy_checks_stable_and_beta_channels() {
        assert_eq!(
            candidate_channels_for_policy(UpdatePolicy::Beta),
            vec![ReleaseChannel::Stable, ReleaseChannel::Beta]
        );
    }

    #[test]
    fn preview_policy_selects_highest_semver_candidate() {
        let candidates = vec![
            CandidateVersion::new(ReleaseChannel::Stable, "3.8.7"),
            CandidateVersion::new(ReleaseChannel::Beta, "3.8.8-beta.1"),
        ];

        assert_eq!(
            select_latest_candidate("3.8.6", candidates).map(|candidate| candidate.channel),
            Some(ReleaseChannel::Beta)
        );
    }

    #[test]
    fn preview_policy_selects_stable_when_stable_is_newer_than_beta() {
        let candidates = vec![
            CandidateVersion::new(ReleaseChannel::Stable, "3.8.8"),
            CandidateVersion::new(ReleaseChannel::Beta, "3.8.8-beta.4"),
        ];

        assert_eq!(
            select_latest_candidate("3.8.7", candidates).map(|candidate| candidate.channel),
            Some(ReleaseChannel::Stable)
        );
    }

    #[test]
    fn preview_policy_ignores_candidates_that_are_not_newer_than_current() {
        let candidates = vec![
            CandidateVersion::new(ReleaseChannel::Stable, "3.8.6"),
            CandidateVersion::new(ReleaseChannel::Beta, "3.8.7-beta.4"),
        ];

        assert!(select_latest_candidate("3.8.7-beta.4", candidates).is_none());
    }

    #[test]
    fn upgrade_comparison_ignores_build_metadata_and_rejects_invalid_versions() {
        assert!(!is_strict_semver_upgrade("4.0.1-beta.3", "4.0.0"));
        assert!(!is_strict_semver_upgrade("4.0.1+old", "4.0.1+new"));
        assert!(!is_strict_semver_upgrade("4.0.1", "invalid"));
        assert!(is_strict_semver_upgrade("4.0.1-beta.3", "4.0.1"));
        assert!(is_strict_semver_upgrade("4.0.1", "4.0.2-beta.1"));
    }

    #[test]
    fn redact_proxy_for_log_hides_credentials() {
        let proxy = Some("http://user:pass@example.com:8080".to_string());
        assert_eq!(
            redact_proxy_for_log(&proxy),
            "http://[REDACTED]@example.com:8080"
        );
    }

    #[test]
    fn redact_proxy_for_log_marks_invalid_proxy() {
        let proxy = Some("://not-a-url".to_string());
        assert_eq!(redact_proxy_for_log(&proxy), "invalid");
    }
}

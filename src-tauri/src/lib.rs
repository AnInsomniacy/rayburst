rust_i18n::i18n!("locales", fallback = "en-US");

pub(crate) const APP_ID: &str = env!("DESKTOP_APP_ID");

mod appimage;
mod aria2;
mod commands;
mod database;
mod diagnostics;
mod engine;
mod error;
mod i18n;
mod log_policy;
#[cfg(target_os = "macos")]
mod menu;
mod native_messaging;
mod navigation;
mod proxy_bypass;
mod services;
mod tray;
mod webkit;

#[cfg(windows)]
pub use engine::windows_process::prepare_install;

#[cfg(windows)]
mod association_cleanup;

use crate::commands::power::ShutdownCancelState;
use crate::commands::updater::{DownloadedUpdate, UpdateCancelState};
use engine::EngineState;
use engine::DEFAULT_RPC_PORT;
use tauri::{Emitter, Manager};
#[cfg(target_os = "macos")]
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_store::StoreExt;

/// Reads a preference from the raw config.json file, for decisions made before
/// `tauri-plugin-store` is available.
pub(crate) fn startup_preference(key: &str) -> Option<serde_json::Value> {
    let path = dirs::data_dir()?.join(APP_ID).join("config.json");
    let mut json: serde_json::Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    Some(json.get_mut("preferences")?.get_mut(key)?.take())
}

/// The user's log level, `Info` until one is saved.
pub(crate) fn read_log_level() -> log::LevelFilter {
    match startup_preference("logLevel")
        .as_ref()
        .and_then(|value| value.as_str())
    {
        Some("error") => log::LevelFilter::Error,
        Some("warn") => log::LevelFilter::Warn,
        Some("debug") => log::LevelFilter::Debug,
        _ => log::LevelFilter::Info,
    }
}

/// Tracks the application lifecycle phase for window visibility decisions.
///
/// During the cold-start phase (`is_cold_start = true`), the autostart
/// silent-mode guard may hide the window.  Once the user first dismisses
/// the window (via close button, Cmd+W, or any minimize-to-tray path),
/// the phase transitions to runtime (`is_cold_start = false`).
/// This transition is **irreversible** within the process lifetime.
///
/// After the transition, `is_autostart_launch()` always returns `false`
/// so that window recreations in lightweight mode correctly show the
/// window instead of re-applying autostart-hide logic.
///
/// Fixes issue #206: without this, `is_autostart_launch()` reads process
/// argv (which never changes), causing recreated windows to incorrectly
/// call `window.hide()` via the frontend's MainLayout.windowVisibility
/// defence-in-depth check.
pub struct AppLifecycleState {
    is_cold_start: std::sync::atomic::AtomicBool,
}

impl Default for AppLifecycleState {
    fn default() -> Self {
        Self::new()
    }
}

impl AppLifecycleState {
    pub fn new() -> Self {
        Self {
            is_cold_start: std::sync::atomic::AtomicBool::new(true),
        }
    }

    /// Returns `true` during the initial cold-start phase (before the
    /// user first dismisses the window).
    pub fn is_cold_start(&self) -> bool {
        self.is_cold_start.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Ends the cold-start phase.  Called once by `handle_minimize_to_tray()`
    /// when the user first dismisses the window.  Irreversible.
    pub fn end_cold_start(&self) {
        self.is_cold_start
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Persist geometry only; platform config owns decorations and startup owns visibility.
fn window_state_flags() -> tauri_plugin_window_state::StateFlags {
    use tauri_plugin_window_state::StateFlags;

    let flags = StateFlags::SIZE | StateFlags::POSITION | StateFlags::FULLSCREEN;
    // Preserve the macOS maximization workaround (tauri-apps/tauri#5812).
    #[cfg(target_os = "macos")]
    {
        flags
    }
    #[cfg(not(target_os = "macos"))]
    {
        flags | StateFlags::MAXIMIZED
    }
}

/// Reads a boolean preference straight from the persistent `config.json`
/// store, without an IPC round-trip. Returns `default` when the store is
/// unavailable or the key is absent / not a boolean.
///
/// This is the single reader for the many Rust-side window/exit/lightweight
/// decisions that must run before (or without) a live WebView.
pub(crate) fn read_pref_bool(app: &tauri::AppHandle, key: &str, default: bool) -> bool {
    app.store("config.json")
        .ok()
        .and_then(|s| s.get("preferences"))
        .and_then(|p| p.get(key)?.as_bool())
        .unwrap_or(default)
}

fn keep_window_state_enabled(app: &tauri::AppHandle) -> bool {
    read_pref_bool(app, "keepWindowState", false)
}

/// Restores window geometry when the user has opted into window-state restore.
///
/// Visibility is intentionally excluded. The app owns visibility through the
/// autostart silent-mode guard and the frontend show-on-ready flow, so restoring
/// visibility here would reintroduce startup flashes.
pub(crate) fn restore_window_state_if_enabled(
    app: &tauri::AppHandle,
    window: &tauri::WebviewWindow,
) {
    use tauri_plugin_window_state::WindowExt;

    if !keep_window_state_enabled(app) {
        return;
    }

    if let Err(e) = window.restore_state(window_state_flags()) {
        log::warn!(
            "window-state:restore-failed label={} error={}",
            window.label(),
            e
        );
    }
    keep_on_screen(window);
}

/// The window-state plugin keeps a saved position that overlaps any display,
/// so a window saved on a monitor that has since changed (a closed lid, another
/// resolution) can return with its title bar out of reach (#826). The page draws
/// the title bar, so its strip must lie inside a display's work area; otherwise
/// the window is fitted to the primary display and centered.
fn keep_on_screen(window: &tauri::WebviewWindow) {
    if window.is_maximized().unwrap_or(false)
        || window.is_fullscreen().unwrap_or(false)
        || window.is_minimized().unwrap_or(false)
    {
        return;
    }
    let (Ok(position), Ok(size), Ok(monitors)) = (
        window.outer_position(),
        window.outer_size(),
        window.available_monitors(),
    ) else {
        return;
    };
    let scale = window.scale_factor().unwrap_or(1.0);
    let bar = (40.0 * scale).round() as i64;
    let grip = ((160.0 * scale).round() as i64).min(i64::from(size.width));
    let (x, y, width) = (
        i64::from(position.x),
        i64::from(position.y),
        i64::from(size.width),
    );
    let reachable = monitors.iter().any(|monitor| {
        let area = monitor.work_area();
        let (left, top) = (i64::from(area.position.x), i64::from(area.position.y));
        let (right, bottom) = (
            left + i64::from(area.size.width),
            top + i64::from(area.size.height),
        );
        y >= top && y + bar <= bottom && x.max(left) + grip <= (x + width).min(right)
    });
    if reachable {
        return;
    }
    log::warn!(
        "window-state:off-screen label={} x={} y={} — recentering",
        window.label(),
        position.x,
        position.y
    );
    if let Ok(Some(primary)) = window.primary_monitor() {
        let area = primary.work_area();
        let fitted = tauri::PhysicalSize::new(
            size.width.min(area.size.width),
            size.height.min(area.size.height),
        );
        if fitted != size {
            let _ = window.set_size(fitted);
        }
        let _ = window.set_position(tauri::PhysicalPosition::new(
            area.position.x + ((area.size.width - fitted.width) / 2) as i32,
            area.position.y + ((area.size.height - fitted.height) / 2) as i32,
        ));
    } else {
        let _ = window.center();
    }
}

/// Set while a silent autostart has not restored the window state yet.
static DEFERRED_WINDOW_STATE: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Restores the window state a silent autostart deferred, once.
pub(crate) fn restore_deferred_window_state(app: &tauri::AppHandle, window: &tauri::WebviewWindow) {
    if DEFERRED_WINDOW_STATE.swap(false, std::sync::atomic::Ordering::SeqCst) {
        restore_window_state_if_enabled(app, window);
    }
}

fn save_window_state_before_lightweight_destroy(app: &tauri::AppHandle) {
    use tauri_plugin_window_state::AppHandleExt;

    if let Err(e) = app.save_window_state(window_state_flags()) {
        log::warn!("window-state:save-before-lightweight-destroy-failed error={e}");
    }
}

/// Minimizes the main window to tray, either by destroying the WebView
/// (lightweight mode — reduces memory usage) or by
/// hiding it (standard mode — instant show on tray click).
///
/// Shared by `on_window_event(CloseRequested)` and `on_menu_event("close-window")`
/// to keep the two close paths consistent.
pub(crate) fn handle_minimize_to_tray(app: &tauri::AppHandle, window: &tauri::WebviewWindow) {
    // End the cold-start phase on the first window dismissal.
    // After this point, is_autostart_launch() returns false so that
    // window recreations in lightweight mode show the window instead
    // of re-applying autostart-hide logic.  Issue #206.
    if let Some(lifecycle) = app.try_state::<AppLifecycleState>() {
        if lifecycle.is_cold_start() {
            lifecycle.end_cold_start();
            log::info!("lifecycle: cold-start phase ended");
        }
    }
    // Without a tray icon a hidden window could only come back by relaunching.
    if !read_pref_bool(app, "showTrayIcon", true) {
        log::info!("tray:hidden-minimize label={}", window.label());
        let _ = window.minimize();
        return;
    }
    let lightweight = read_pref_bool(app, "lightweightMode", false);

    if lightweight {
        log::info!("tray:lightweight-destroy label={}", window.label());
        save_window_state_before_lightweight_destroy(app);
        services::add_window::main_window_releasing(app);
        services::deep_link::mark_frontend_unready(app);
        services::external_input::mark_frontend_unready(app);
        services::frontend_action::mark_frontend_actions_unready(app);
        let _ = window.destroy();
    } else {
        log::info!("tray:hide label={}", window.label());
        let _ = window.hide();
    }

    #[cfg(target_os = "macos")]
    {
        if read_pref_bool(app, "hideDockOnMinimize", false) {
            use tauri::ActivationPolicy;
            let _ = app.set_activation_policy(ActivationPolicy::Accessory);
        }
    }
}

/// Initialises menus, tray, deep links, window state, and platform-specific
/// workarounds.  Called once by `Builder.setup()`.
fn install_panic_hook() {
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let backtrace = std::backtrace::Backtrace::force_capture();
        log::error!(
            target: "panic",
            event = "panic",
            backtrace:% = backtrace;
            "{info}"
        );
        log::logger().flush();
        default_hook(info);
    }));
}

fn setup_app(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle();
    install_panic_hook();
    log::info!(
        target: "lifecycle",
        event = "app_started",
        version:% = handle.package_info().version,
        os = std::env::consts::OS,
        arch = std::env::consts::ARCH;
        "app_started"
    );
    native_messaging::schedule_repair(app.handle());
    commands::protocol::repair_activation_protocol(app.handle());
    #[cfg(windows)]
    {
        let handle = app.handle().clone();
        tauri::async_runtime::spawn_blocking(move || {
            services::notification::register_app_identity(&handle);
        });
    }
    #[cfg(target_os = "macos")]
    {
        let m = menu::build_menu(handle)?;
        app.set_menu(m)?;
    }
    app.manage(tray::MainWindowState::default());
    let tray_state = tray::setup_tray(handle)?;
    app.manage(tray_state);

    // Aria2 JSON-RPC client — starts with default credentials, updated
    // after engine start via TaskService::update_credentials().
    let mut aria2 = services::tasks::TaskService::new(DEFAULT_RPC_PORT, String::new());
    aria2.tasks.fetch_root = services::engine_fetch::cache_root(handle);
    app.manage(services::tasks::TaskServiceState(std::sync::Arc::new(
        aria2,
    )));

    // Runtime config cache — refreshed by frontend after each config save.
    app.manage(services::config::RuntimeConfigState::new());

    // Background services — handles stored here so on_engine_ready can
    // stop old tasks before spawning new ones on restart.
    app.manage(std::sync::Arc::new(services::pump::Pump::new()));
    app.manage(services::speed::SpeedSchedulerState::new());
    app.manage(services::aria2_events::Aria2EventState::new());
    app.manage(services::bt_blocklist::BtPeerBlocklistServiceState::new());
    app.manage(commands::bt_blocklist::BtPeerBlocklistUpdateState::new());
    app.manage(services::http_api::HttpApiState::new());
    app.manage(services::downloads::Handoffs::default());
    app.manage(commands::DownloadPreviewState::default());
    #[cfg(target_os = "linux")]
    app.manage(services::notification::LinuxNotificationRegistry::new());
    app.manage(services::deep_link::PendingDeepLinkState::new());
    app.manage(services::external_input::PendingExternalInputState::new());
    app.manage(services::add_window::AddWindowState::default());
    app.manage(services::frontend_action::PendingFrontendActionState::new());

    // App lifecycle — tracks cold-start vs runtime phase for autostart
    // visibility decisions.  See AppLifecycleState doc and issue #206.
    app.manage(AppLifecycleState::new());

    // Database failures must not prevent the window from opening.
    app.manage(database::DatabaseState(std::sync::Arc::new(
        database::Database::unavailable(),
    )));
    services::clipboard_watch::spawn(app.handle().clone());
    let database_app = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        if let Err(error) = commands::database_initialize(database_app).await {
            log::error!("database: initialization failed: {error}");
        }
    });

    #[cfg(target_os = "macos")]
    app.on_menu_event(|app, event| match event.id().as_ref() {
        // ── Window menu: custom handlers for frameless window ────────
        //
        // PredefinedMenuItem variants call native macOS selectors
        // (miniaturize:, zoom:, performClose:) which are no-ops on
        // frameless (decorations: false) windows.  Custom items route
        // through Tauri's window API, which works correctly.
        "minimize-window" => {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.minimize();
            }
        }
        "zoom-window" => {
            if let Some(window) = app.get_webview_window("main") {
                let is_max = window.is_maximized().unwrap_or(false);
                if is_max {
                    let _ = window.unmaximize();
                } else {
                    let _ = window.maximize();
                }
            }
        }
        // ── Cmd+Q: the same deferred shutdown as the tray's Quit (#822) ──
        "quit-app" => {
            log::info!("menu:quit — exiting app");
            app.exit(0);
        }
        // ── Cmd+W: replicate CloseRequested hide-or-dialog logic ──
        "close-window" => {
            log::info!("menu:close-window — handling Cmd+W");

            let should_hide = read_pref_bool(app, "minimizeToTrayOnClose", false);

            if should_hide {
                if let Some(window) = app.get_webview_window("main") {
                    handle_minimize_to_tray(app, &window);
                }
            } else {
                log::info!("menu:close-window — showing exit dialog");
                let _ = app.emit("show-exit-dialog", ());
            }
        }
        id => {
            if let Some(action) = services::frontend_action::menu_action_from_id(id) {
                services::frontend_action::dispatch_frontend_action(
                    app,
                    services::frontend_action::FrontendActionChannel::MenuEvent,
                    action,
                    "native-menu-action",
                );
            }
        }
    });

    // On macOS, runtime deep links arrive via RunEvent::Opened → the
    // plugin emits "deep-link://new-url".  We listen for that event and
    // route it through the shared external-input service. If lightweight
    // mode destroyed the WebView, the service queues the URLs and schedules
    // window wake-up outside this native callback.
    //
    // On Windows/Linux this listener is compile-time excluded because
    // runtime deep links there arrive via the single-instance plugin,
    // which invokes the single-instance callback below. That callback uses
    // the same shared external-input service and emits "deep-link-open"
    // only when an existing frontend listener is already alive.
    // Registering on_open_url on those platforms would cause
    // handleDeepLinkUrls() to fire twice per URL (once from (a) hitting
    // this listener, once from (b) hitting useAppEvents).
    #[cfg(target_os = "macos")]
    {
        let app_handle = app.handle().clone();
        app.deep_link().on_open_url(move |event| {
            let urls: Vec<String> = event.urls().iter().map(ToString::to_string).collect();
            services::deep_link::route_external_inputs(&app_handle, urls, "macos-open-url");
        });
    }

    // The window-state plugin is registered with skip_initial_state("main"),
    // so initial and lightweight-recreated windows both restore through the
    // same explicit helper.
    // A silent autostart defers the restore to the first activation: on
    // Windows, restoring a maximized state shows the hidden window.
    let browser_activation =
        services::deep_link::is_browser_activation(&std::env::args().collect::<Vec<_>>());
    if browser_activation {
        log::info!("setup: started by the browser for a download; the main window stays hidden");
        services::external_input::start_silently(app.handle());
    }
    let silent_autostart = (std::env::args()
        .any(|a| a == "--autostart" || a.starts_with("--autostart="))
        && read_pref_bool(app.handle(), "autoHideWindow", false))
        || browser_activation;
    if silent_autostart {
        DEFERRED_WINDOW_STATE.store(true, std::sync::atomic::Ordering::SeqCst);
    } else if let Some(w) = app.get_webview_window("main") {
        restore_window_state_if_enabled(handle, &w);
    }

    // Window visibility follows a two-layer defense-in-depth pattern:
    //
    //   1. PRIMARY (Rust): The autostart silent-mode guard below detects
    //      --autostart + autoHideWindow and force-hides the window before
    //      the frontend mounts.  Window-state plugin is permanently
    //      configured to exclude StateFlags::VISIBLE (#109).
    //
    //   2. SECONDARY (Frontend): MainLayout.vue onMounted calls
    //      show() + setFocus() ONLY when NOT in autostart-silent mode.
    //      If the window is somehow visible despite the Rust guard, the
    //      frontend force-hides it as a safety net.
    //
    // The window starts hidden (tauri.conf.json visible: false) and
    // transitions through this pipeline before becoming visible.

    // Hide Dock icon on startup when both autoHideWindow and
    // hideDockOnMinimize are enabled, AND the app was launched by
    // the OS autostart mechanism (--autostart flag).  Manual launches
    // always keep the Dock icon visible.
    //
    // NOTE: This only takes effect in production builds (.app bundle).
    // In `cargo tauri dev` the process is a cargo child, so macOS
    // Launch Services does not honour activation policy changes.
    #[cfg(target_os = "macos")]
    {
        let is_autostart = std::env::args().any(|a| a == "--autostart");
        let hide_dock = read_pref_bool(app.handle(), "autoHideWindow", false)
            && read_pref_bool(app.handle(), "hideDockOnMinimize", false);
        if hide_dock && is_autostart {
            use tauri::ActivationPolicy;
            app.set_activation_policy(ActivationPolicy::Accessory);
        }
    }

    // Autostart silent-mode guard: detect + log + force-hide.
    //
    // When the app is launched by OS autostart (--autostart flag) AND the
    // user has opted into "minimize to tray on autostart" (autoHideWindow),
    // we force-hide the window HERE in Rust setup(), BEFORE the frontend
    // mounts.  This is the primary defense — it runs synchronously in the
    // setup() callback, guaranteeing the window never becomes visible.
    //
    // The frontend (MainLayout.vue) has its own defense-in-depth check:
    // if shouldHide is true, it calls hide() again as a safety net.
    //
    // This two-layer approach mirrors the Electron industry standard where
    // the main process checks process.argv for --hidden before calling
    // BrowserWindow.show().
    //
    // Logging at INFO level ensures user-submitted logs always contain the
    // data needed to diagnose autostart bugs (e.g. --autostart flag missing
    // from the Windows registry entry — auto-launch crate #771).
    {
        let is_autostart =
            std::env::args().any(|a| a == "--autostart" || a.starts_with("--autostart="));
        let auto_hide = read_pref_bool(app.handle(), "autoHideWindow", false);

        let should_hide = is_autostart && auto_hide;

        log::info!(
            "setup: is_autostart={} auto_hide_window={} → should_hide={} (window will {})",
            is_autostart,
            auto_hide,
            should_hide,
            if should_hide {
                "stay hidden"
            } else {
                "be shown by frontend when ready"
            }
        );

        if should_hide {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.hide();
                log::info!("setup: window force-hidden for autostart silent mode");
            }
        }
    }

    // ── GeoIP: load bundled DB-IP Country Lite for peer country flags ─
    let geoip_state = commands::geoip::init_geoip(&app.handle().clone());
    app.manage(geoip_state);

    #[cfg(any(windows, target_os = "linux"))]
    {
        let args = std::env::args().skip(1).collect::<Vec<_>>();
        let inputs = services::deep_link::filter_external_input_args(&args);
        services::deep_link::route_external_inputs(app.handle(), inputs, "startup");
    }

    Ok(())
}

/// Handles Tauri `RunEvent`s: process-exit prevention, cleanup, and
/// macOS Dock icon restore.
///
/// ## Event responsibilities
///
/// | Event | Handler |
/// |-------|--------|
/// | `CloseRequested` | `Builder::on_window_event()` (see [`run()`]) |
/// | `ExitRequested` | Here — prevents process death on Wayland force-close, and runs the shutdown off the main thread |
/// | `Exit` | Here — the shutdown, if `ExitRequested` did not run it |
/// | `Reopen` | Here — macOS Dock icon restore |
///
/// ### Wayland force-close safety net
///
/// On Linux/Wayland + `decorations: false`, the compositor can destroy the
/// window without emitting `CloseRequested`.  When the last window is
/// destroyed, Tauri fires `ExitRequested` with `code: None`.  We intercept
/// this and call `api.prevent_exit()` when minimize-to-tray is enabled,
/// keeping the process alive so the tray can recreate the window later.
///
/// ### Shutdown off the main thread
///
/// Stopping the engine waits for runtime tasks that ask the main thread for
/// window state. Waited for on the main thread, inside `Exit`, they could
/// never get it, and quitting from the tray or the Dock hung (#774). An exit
/// is held back once instead, the shutdown runs on the async runtime while
/// the main thread keeps serving, and the exit is then repeated. A restart
/// stops the engine before it asks to exit, so it goes through directly.
fn handle_run_event(app: &tauri::AppHandle, event: tauri::RunEvent) {
    match event {
        // ── Wayland safety net ────────────────────────────────────────
        //
        // `code.is_none()` = implicit exit triggered by the last window
        // closing (NOT an explicit `app.exit()` call).  When the user
        // has minimize-to-tray enabled, keep the process alive.
        tauri::RunEvent::ExitRequested { ref api, code, .. } => {
            log::info!("app:exit-requested code={:?}", code);

            if code.is_none()
                && (services::add_window::keeps_process(app)
                    || services::float_window::keeps_process(app))
            {
                api.prevent_exit();
                log::info!("app:exit-prevented reason=secondary-window-closed");
                return;
            } else if code.is_none() {
                let should_hide = read_pref_bool(app, "minimizeToTrayOnClose", false);

                log::debug!("app:exit-requested minimizeToTrayOnClose={}", should_hide);

                if should_hide {
                    api.prevent_exit();
                    log::info!("app:exit-prevented reason=minimize-to-tray");
                    return;
                }
            }
            if code != Some(tauri::RESTART_EXIT_CODE)
                && !SHUTDOWN_STARTED.swap(true, std::sync::atomic::Ordering::SeqCst)
            {
                api.prevent_exit();
                log::info!("app:exit-deferred reason=shutdown");
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    shut_down(&app).await;
                    app.exit(code.unwrap_or(0));
                });
            }
        }
        tauri::RunEvent::Exit if !SHUTDOWN_DONE.load(std::sync::atomic::Ordering::SeqCst) => {
            // Bounded: on the main thread, a task waiting for it must not hang the exit.
            // The timer is created inside the future: macOS delivers this event from
            // `applicationWillTerminate` (Dock Quit, logout), outside the runtime
            // context, where constructing it would panic and skip the shutdown (#849).
            let finished = tauri::async_runtime::block_on(async {
                tokio::time::timeout(std::time::Duration::from_secs(5), shut_down(app)).await
            });
            if finished.is_err() {
                log::warn!("app:exit — shutdown timed out");
            }
        }
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Reopen { .. } => {
            log::info!("app:reopen — restoring main window");
            tray::request_main_window(app, "macos-reopen", true);
        }
        _ => {}
    }
}

static SHUTDOWN_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static SHUTDOWN_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Stops the engine and the services that outlive it, once.
async fn shut_down(app: &tauri::AppHandle) {
    log::info!("app:exit — stopping engine and runtime services");
    if let Some(supervisor) = app.try_state::<engine::supervisor::EngineSupervisor>() {
        let clear_completed = read_pref_bool(app, "clearCompletedOnExit", false);
        let _ = supervisor.stop_for_app_exit(app, clear_completed).await;
    }
    // Stop the extension HTTP API server gracefully.
    if let Some(api_state) = app.try_state::<services::http_api::HttpApiState>() {
        let _ = tokio::time::timeout(std::time::Duration::from_millis(500), async {
            if let Some(handle) = api_state.0.lock().await.take() {
                handle.stop().await;
            }
        })
        .await;
        log::info!("http_api: stopped");
    }
    SHUTDOWN_DONE.store(true, std::sync::atomic::Ordering::SeqCst);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Environment GTK and WebKitGTK read once, before any thread starts.
    appimage::prepare();
    webkit::prepare();
    services::float_window::prepare_backend();
    // GTK names the window after the program: its Wayland app ID and X11
    // class, which shells match to `Rayburst.desktop` for the icon (#745).
    #[cfg(target_os = "linux")]
    gio::glib::set_prgname(Some("Rayburst"));

    let log_level = read_log_level();
    let log_control = log_policy::LogLevelControl::new(log_level);
    let log_filter = log_control.clone();
    let log_targets = vec![tauri_plugin_log::Target::new(
        tauri_plugin_log::TargetKind::LogDir {
            file_name: Some("rayburst".into()),
        },
    )];
    #[cfg(debug_assertions)]
    let log_targets = {
        let mut log_targets = log_targets;
        log_targets.push(
            tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stdout).format(
                |out, message, record| {
                    out.finish(format_args!(
                        "{}",
                        log_policy::format_terminal_record(message, record)
                    ))
                },
            ),
        );
        log_targets
    };

    let mut builder = tauri::Builder::default()
        .plugin(
            tauri_plugin_log::Builder::new()
                .clear_targets()
                .targets(log_targets)
                .format(|out, message, record| {
                    out.finish(format_args!(
                        "{}",
                        log_policy::format_record(message, record)
                    ))
                })
                .max_file_size(log_policy::MAX_LOG_FILE_SIZE.into())
                .rotation_strategy(tauri_plugin_log::RotationStrategy::KeepSome(
                    log_policy::MAX_LOG_FILES,
                ))
                .level(log::LevelFilter::Debug)
                .level_for("maxminddb", log::LevelFilter::Warn)
                .level_for("zbus", log::LevelFilter::Warn)
                .level_for("hyper_util", log::LevelFilter::Warn)
                .level_for("reqwest", log::LevelFilter::Warn)
                .filter(move |metadata| log_filter.enabled(metadata))
                .build(),
        )
        .manage(log_control)
        .plugin(tauri_plugin_opener::init())
        .plugin(navigation::init())
        .plugin(tauri_plugin_store::Builder::default().build())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_os::init())
        .plugin(tauri_plugin_locale::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_updater::Builder::new().build());

    #[cfg(target_os = "linux")]
    {
        builder = builder.plugin(
            tauri::plugin::Builder::<_, ()>::new("rendering")
                .on_webview_ready(|webview| webkit::configure_webview(&webview))
                .build(),
        );
    }

    #[cfg(desktop)]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            let urls = services::deep_link::filter_external_input_args(&argv);
            if !urls.is_empty() {
                services::deep_link::route_external_inputs(app, urls, "single-instance");
                return;
            }

            if services::deep_link::is_autostart_arg_launch(&argv) {
                log::info!("single-instance:autostart-skip argc={}", argv.len());
                return;
            }
            // The running app answers the browser's download itself.
            if services::deep_link::is_browser_activation(&argv) {
                log::info!("single-instance:browser-activation-skip");
                return;
            }

            tray::request_main_window(app, "single-instance-launch", true);
        }));
    }

    builder = builder.plugin(tauri_plugin_deep_link::init());
    builder = builder.plugin(
        tauri_plugin_window_state::Builder::new()
            .skip_initial_state("main")
            // Built off the main thread; restored on it instead (#725).
            .skip_initial_state(services::float_window::LABEL)
            .with_denylist(&[
                services::add_window::LABEL,
                services::float_window::PANEL_LABEL,
            ])
            .with_state_flags(window_state_flags())
            .build(),
    );

    builder
        .manage(EngineState::new())
        .manage(services::media::MediaState::new())
        .manage(engine::supervisor::EngineSupervisor::new())
        .manage(std::sync::Arc::new(UpdateCancelState::new()))
        .manage(std::sync::Arc::new(DownloadedUpdate::new()))
        .manage(std::sync::Arc::new(ShutdownCancelState::new()))
        .invoke_handler(tauri::generate_handler![
            commands::replace_system_config,
            commands::read_settings_backup_file,
            commands::write_settings_backup_file,
            commands::engine_supervisor_state,
            commands::engine_ensure_running,
            commands::engine_restart,
            commands::engine_stop,
            commands::engine_cancel,
            commands::engine_recover_runtime_state,
            commands::factory_reset,
            commands::database_initialize,
            commands::database_reset,
            commands::update_tray_title,
            commands::update_tray_menu_labels,
            commands::update_menu_labels,
            commands::update_progress_bar,
            commands::update_dock_badge,
            commands::send_app_system_notification,
            commands::notification_access_state,
            commands::open_notification_settings,
            commands::check_for_update,
            commands::download_update,
            commands::apply_update,
            commands::cancel_update,
            commands::get_ed2k_bootstrap_status,
            commands::sync_ed2k_bootstrap_files,
            commands::get_bt_peer_blocklist_status,
            commands::sync_bt_peer_blocklist,
            commands::reconcile_bt_peer_blocklist,
            commands::check_bt_peer_blocklist_rules,
            commands::set_dock_visible,
            commands::minimize_to_tray,
            commands::fetch_tracker_sources,
            commands::is_autostart_launch,
            commands::gpu_acceleration_unstable,
            commands::start_file_drag,
            commands::clear_log_file,
            commands::set_app_log_level,
            commands::export_diagnostic_logs,
            commands::check_path_exists,
            commands::check_path_is_dir,
            commands::file_checksum,
            commands::disk_free_space,
            commands::read_local_file,
            commands::list_dir_files,
            commands::show_item_in_dir,
            commands::open_path_normalized,
            commands::delete_path,
            commands::get_engine_conf_path,
            commands::get_association_status,
            commands::set_default_protocol_client,
            commands::open_default_apps_settings,
            commands::fetch_remote_bytes,
            commands::preview_download,
            commands::cancel_download_preview,
            commands::get_system_proxy,
            commands::normalize_proxy_bypass,
            commands::lookup_peer_ips,
            commands::refresh_runtime_config,
            commands::restart_http_api,
            commands::peek_pending_deep_links_silent,
            commands::peek_pending_external_inputs_silent,
            commands::take_pending_deep_links,
            commands::take_pending_external_inputs,
            commands::add_window_attach,
            commands::add_window_detach,
            commands::add_window_open,
            commands::add_window_fit,
            commands::add_window_leave,
            commands::add_window_park,
            commands::add_window_prepare,
            commands::add_window_present,
            commands::add_window_screen_height,
            commands::take_pending_frontend_actions,
            commands::history_get_record,
            commands::rename_completed_file,
            commands::history_get_page,
            commands::history_remove_births,
            commands::database_schema_version,
            commands::http_auth_save,
            commands::http_auth_find,
            commands::http_auth_mark_used,
            commands::history_add_record,
            commands::history_get_records,
            commands::history_remove_record,
            commands::history_clear_records,
            commands::history_remove_stale,
            commands::history_record_birth,
            commands::history_load_births,
            commands::history_check_integrity,
            commands::aria2_fetch_task_list,
            commands::tasks_refresh,
            commands::aria2_fetch_active_task_list,
            commands::aria2_fetch_task_item,
            commands::aria2_fetch_task_item_with_peers,
            commands::aria2_get_bt_trackers,
            commands::aria2_move_download,
            commands::aria2_force_bt_recheck,
            commands::aria2_replace_bt_trackers,
            commands::aria2_replace_bt_web_seeds,
            commands::aria2_add_bt_peers,
            commands::aria2_get_version,
            commands::aria2_finish_media,
            commands::aria2_confirm_media,
            commands::aria2_batch_finish_media,
            commands::aria2_retry_media,
            commands::aria2_get_global_stat,
            commands::aria2_change_global_option,
            commands::aria2_get_option,
            commands::aria2_change_option,
            commands::aria2_select_bt_files,
            commands::aria2_defer_bt_selection,
            commands::aria2_get_files,
            commands::aria2_get_redirect_target,
            commands::aria2_add_uri,
            commands::aria2_replace_uri,
            commands::tasks_find_duplicates,
            commands::tasks_set_detailed,
            commands::resolve_file_category,
            commands::validate_file_categories,
            commands::cancel_download_request,
            commands::download_request_states,
            commands::preview_site_rules,
            commands::aria2_add_torrent,
            commands::aria2_inspect_torrent,
            commands::aria2_ed2k_search,
            commands::aria2_get_ed2k_search_results,
            commands::aria2_cleanup_ed2k_search,
            commands::aria2_force_remove,
            commands::aria2_delete_task,
            commands::task_file_states,
            commands::aria2_batch_delete_tasks,
            commands::aria2_finish_sharing,
            commands::aria2_batch_finish_sharing,
            commands::aria2_force_pause,
            commands::aria2_pause,
            commands::aria2_unpause,
            commands::aria2_save_session,
            commands::aria2_remove_download_result,
            commands::aria2_purge_task_records,
            commands::aria2_force_pause_all,
            commands::aria2_resume_eligible,
            commands::system_shutdown,
            commands::set_autostart,
            commands::sync_autostart,
            commands::cancel_shutdown,
            commands::float_window_open_main,
            commands::float_window_ready,
            commands::float_window_fit,
            commands::float_window_set_mode,
            commands::float_panel_toggle,
            commands::float_window_needs_relaunch,
            commands::float_panel_dismiss,
            commands::float_panel_present,
            commands::float_panel_start_drag,
            commands::clipboard_baseline_wanted,
            commands::clipboard_offer,
        ])
        // ── Window event interception ─────────────────────────────────
        //
        // Registered via `on_window_event` — the FIRST hook in Tauri's
        // event lifecycle.  Handles two events:
        //
        // 1. `CloseRequested` — prevents native close, routes to
        //    minimize-to-tray or exit dialog.  Fires on macOS/Windows
        //    and Linux/X11, but may NOT fire on Linux/Wayland +
        //    `decorations: false` (tao upstream limitation).
        //
        // 2. `Destroyed` — logs window destruction for diagnostics.
        //    On Wayland force-close, this is the ONLY event that fires
        //    (CloseRequested is skipped entirely).  The process stays
        //    alive via `ExitRequested { api.prevent_exit() }` in
        //    `handle_run_event`.
        //
        // Ref: https://docs.rs/tauri/latest/tauri/struct.Builder.html#method.on_window_event
        .on_window_event(|window, event| match event {
            tauri::WindowEvent::CloseRequested { api, .. } => {
                log::info!("window:close-requested label={}", window.label());

                // Only intercept the main window; let other windows close freely.
                if window.label() != "main" {
                    return;
                }

                // ALWAYS prevent native close — the app owns the exit flow
                // (exit confirmation dialog / minimize-to-tray).
                api.prevent_close();
                log::info!("window:close-prevented label=main");

                let app = window.app_handle();

                // Read minimize-to-tray preference directly from the
                // persistent store (Rust-side, no IPC round-trip).
                let should_hide = read_pref_bool(app, "minimizeToTrayOnClose", false);

                log::debug!("window:prefs minimizeToTrayOnClose={}", should_hide);

                if should_hide {
                    // Lightweight mode destroys the WebView to reduce memory usage;
                    // standard mode hides it for instant show on tray click.
                    // Window is fully recreated on tray-click via get_or_create_main_window.
                    // Downloads, monitoring, and tray continue — they run in Rust.
                    if let Some(wv) = app.get_webview_window(window.label()) {
                        handle_minimize_to_tray(app, &wv);
                    }
                } else {
                    log::info!("window:show-exit-dialog label=main");
                    // Emit event for the frontend to show the exit dialog.
                    // More reliable than the JS onCloseRequested listener
                    // which may not fire for certain close paths on
                    // Linux/Wayland with decorations:false.
                    let _ = app.emit("show-exit-dialog", ());
                }
            }
            // The pump skips a hidden main window; a returning one reads a
            // fresh snapshot now instead of after the background interval.
            tauri::WindowEvent::Focused(true) if window.label() == "main" => {
                services::pump::wake(window.app_handle());
            }
            tauri::WindowEvent::Moved(position)
                if window.label() == services::float_window::PANEL_LABEL =>
            {
                services::float_window::panel_moved(window.app_handle(), *position);
            }
            tauri::WindowEvent::Destroyed => {
                log::info!("window:destroyed label={}", window.label());
                if window.label() == services::add_window::LABEL {
                    services::add_window::destroyed(window.app_handle());
                } else if window.label() == "main" {
                    services::add_window::main_window_destroyed(window.app_handle());
                    // The orb goes with it at once, not on the next tick.
                    services::pump::wake(window.app_handle());
                }
            }
            _ => {}
        })
        .setup(|app| setup_app(app))
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(handle_run_event);
}

#[cfg(test)]
mod tests {
    use super::{window_state_flags, AppLifecycleState};

    #[test]
    fn window_state_restores_only_geometry() {
        use tauri_plugin_window_state::StateFlags;

        let flags = window_state_flags();
        assert!(flags.contains(StateFlags::SIZE | StateFlags::POSITION | StateFlags::FULLSCREEN));
        assert!(!flags.intersects(StateFlags::DECORATIONS | StateFlags::VISIBLE));
        assert_eq!(
            flags.contains(StateFlags::MAXIMIZED),
            !cfg!(target_os = "macos")
        );
    }

    #[test]
    fn app_lifecycle_starts_cold() {
        assert!(AppLifecycleState::new().is_cold_start());
    }
}

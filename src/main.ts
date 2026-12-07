/**
 * @fileoverview Application entry point: mounts Vue, initializes i18n, aria2 engine, and IPC listeners.
 * The add-task and floating windows load the same entry and mount only their
 * own content.
 */
import { createApp, h, watch } from 'vue'
import { createPinia } from 'pinia'
import router from './router'
import { i18n, loadLocale } from '@/composables/useLocale'
import { isSupportedLocale, SUPPORTED_LOCALES, type SupportedLocale } from '@shared/localeCatalog'
import { setI18nLocale } from '@shared/utils/i18n'
import { usePreferenceStore } from './stores/preference'
import { SYSTEM_WINDOW_SCALE, systemWindowScale } from './composables/useWindowScale'
import { useTaskStore } from './stores/task'
import { useAppStore } from './stores/app'
import { useHistoryStore } from './stores/history'
import { useDatabaseStore } from './stores/database'
import { useEngineStore } from './stores/engine'
import aria2Api from './api/aria2'
import { DEFAULT_TRACKER_SOURCE, ENGINE_RPC_PORT, PROXY_SCOPES } from '@shared/constants'
import { convertTrackerDataToLine, convertTrackerDataToComma } from '@shared/utils/tracker'
import { logger } from '@shared/logger'
import { getErrorMessage } from '@shared/utils/errorMessage'
import { resolveUserVisibleDownloadDir, shouldPersistResolvedDownloadDir } from '@shared/utils/userVisibleDirectory'
import { getUpdateProxy } from '@/composables/useUpdateFlow'
import { resolveAppProxyUrl } from '@shared/utils/proxy'
import { checkSyncDue } from '@shared/utils/syncSchedule'
import { registerHistoryMaintenance, requestHistoryMaintenance } from '@/composables/useHistoryMaintenance'
import type { AppConfig, TauriUpdate } from '@shared/types'
import App from './App.vue'
import AppProviders from './AppProviders.vue'
import AddWindow from './AddWindow.vue'
import FloatWindow from './FloatWindow.vue'
import FloatPanel from './FloatPanel.vue'
import './styles/tokens.css'
import './styles/base.css'
import './styles/transitions.css'
import './styles/preferences.css'
import './styles/naive-overrides.css'
import './styles/reduced-motion.css'

import { getCurrentWindow } from '@tauri-apps/api/window'
import { getLocale } from 'tauri-plugin-locale-api'
import { resolveSystemLocale } from '@shared/utils/locale'
import { opensEditMenu } from '@shared/utils/contextMenu'

const windowLabel = getCurrentWindow().label
const isAddWindow = windowLabel === 'add'
const isFloatWindow = windowLabel === 'float' || windowLabel === 'float-panel'
const secondary = isAddWindow
  ? AddWindow
  : windowLabel === 'float'
    ? FloatWindow
    : windowLabel === 'float-panel'
      ? FloatPanel
      : null
const app = secondary ? createApp(() => h(AppProviders, null, () => h(secondary))) : createApp(App)
const pinia = createPinia()
app.use(pinia)
if (!secondary) app.use(router)
app.use(i18n)

// ── Global error boundary — catch all uncaught exceptions to log file ──
// Register before preference hydration so startup failures do not disappear
// before Vue mounts and the app-level handler becomes active.
window.addEventListener('error', (e) => {
  logger.error('GlobalError', e.error ?? e.message)
})
window.addEventListener('unhandledrejection', (e) => {
  logger.error('UnhandledRejection', e.reason)
})
app.config.errorHandler = (err) => {
  logger.error('VueError', err)
}

// ── Production guard: suppress browser default context menu ─────────
// In dev mode, keep the context menu for DevTools / Inspect Element. Text
// fields keep the native edit menu (cut, copy, paste) in every build.
if (import.meta.env.PROD) {
  document.addEventListener('contextmenu', (e) => {
    if (!opensEditMenu(e.target)) e.preventDefault()
  })
}

/** Resolves the persisted or system locale and loads its messages. */
async function applyStartupLocale(): Promise<void> {
  const preferenceStore = usePreferenceStore()
  const storedLocale = preferenceStore.locale
  let resolvedLocale: SupportedLocale

  if (!storedLocale || storedLocale === 'auto') {
    // First install (empty/auto) or explicit Follow System mode:
    // detect the OS locale and resolve to the closest available match.
    try {
      const raw = (await getLocale()) || 'en-US'
      resolvedLocale = resolveSystemLocale(raw, SUPPORTED_LOCALES)
    } catch (e) {
      logger.debug('main.locale', e)
      resolvedLocale = 'en-US'
    }

    if (!storedLocale) {
      // Legacy first-install path (locale was ''): persist 'auto' so
      // subsequent launches continue to follow the system language.
      preferenceStore.updatePreference({ locale: 'auto' })
      preferenceStore.savePreference()
    }
    // When storedLocale is already 'auto', we intentionally do NOT
    // overwrite it — the config stays 'auto' across restarts.
  } else {
    // Explicit locale chosen by the user (e.g. 'zh-CN', 'ja').
    resolvedLocale = isSupportedLocale(storedLocale) ? storedLocale : 'en-US'
  }

  // Apply resolved locale to vue-i18n and expose it on the store
  // so downstream consumers (direction, General.vue) can read it.
  // Locale messages are lazily loaded — only en-US ships in the main bundle.
  await loadLocale(resolvedLocale)
  setI18nLocale(i18n, resolvedLocale)
}

// ── Add-task and floating window initialization ─────────────────────

async function bootstrapSecondaryWindow(): Promise<void> {
  await usePreferenceStore().loadPreference()
  await applyStartupLocale()
  useTaskStore().setApi(aria2Api)
  // Taken before AppProviders zooms the page by the interface size.
  app.provide(SYSTEM_WINDOW_SCALE, await systemWindowScale())
  app.mount('#app')
}

// ── Window initialization ───────────────────────────────────────────

if (isFloatWindow) {
  void bootstrapSecondaryWindow().catch(async (e) => {
    logger.error('main.floatWindow', e)
    await getCurrentWindow().destroy()
  })
} else if (isAddWindow) {
  // The add window follows the engine's state, so a failed submission names
  // its cause instead of reading as an engine still starting.
  void useEngineStore()
    .initialize()
    .catch((e) => logger.warn('main.addWindowEngine', e))
  void bootstrapSecondaryWindow().catch(async (e) => {
    logger.error('main.addWindow', e)
    const { invoke } = await import('@tauri-apps/api/core')
    // Drop the inputs so the desktop does not reopen a window that cannot start.
    await invoke('add_window_attach').catch(() => undefined)
    await getCurrentWindow().destroy()
  })
} else {
  const preferenceStore = usePreferenceStore()
  const taskStore = useTaskStore()
  const appStore = useAppStore()
  const engineStore = useEngineStore()
  const historyStore = useHistoryStore()

  async function autoCheckForUpdate() {
    const config = preferenceStore.config
    if (config.autoCheckUpdate === false) return

    const intervalHours = Number(config.autoCheckUpdateInterval ?? 0)
    if (Number.isFinite(intervalHours) && intervalHours > 0) {
      const lastCheck = Number(config.lastCheckUpdateTime) || 0
      const intervalMs = intervalHours * 3_600_000
      if (Date.now() - lastCheck < intervalMs) return
    }

    try {
      const { invoke } = await import('@tauri-apps/api/core')
      const channel = config.updateChannel || 'stable'
      const proxyServer = getUpdateProxy(config.proxy)
      const update = await invoke<TauriUpdate | null>('check_for_update', { channel, proxy: proxyServer })
      if (update) {
        appStore.pendingUpdate = update
      }
      preferenceStore.updateAndSave({ lastCheckUpdateTime: Date.now() })
    } catch (e) {
      logger.debug('Updater', 'update_check_failed', { reason: getErrorMessage(e) })
    }
  }

  async function syncBtTrackersIfDue(startup: boolean) {
    const config = preferenceStore.config
    if (
      !checkSyncDue({
        enabled: !!config.btTrackerAutoSync,
        intervalHours: Number(config.btTrackerSyncIntervalHours),
        lastSyncTime: Number(config.lastSyncTrackerTime),
        now: Date.now(),
        startup,
      })
    ) {
      return
    }

    const sources = config.trackerSource?.length ? config.trackerSource : DEFAULT_TRACKER_SOURCE
    try {
      const result = await preferenceStore.fetchBtTracker(sources)
      const text = convertTrackerDataToLine(result.data)
      if (!text) return

      const comma = convertTrackerDataToComma(result.data)
      await preferenceStore.updateAndSave({
        btTracker: comma,
        lastSyncTrackerTime: Date.now(),
      })

      const { invoke } = await import('@tauri-apps/api/core')
      const { buildSystemConfigFromAppConfig } = await import('@shared/utils/systemConfig')
      await invoke('replace_system_config', {
        config: buildSystemConfigFromAppConfig(preferenceStore.config, preferenceStore.config.dir),
      })
      if (engineStore.isReady) {
        await aria2Api.changeGlobalOption({ 'bt-tracker': comma } as Partial<AppConfig>)
      }
      logger.info('Tracker', `Auto-synced: ${result.data.length}/${sources.length} source(s) succeeded`)
    } catch (e) {
      logger.debug('Tracker', 'auto-sync failed: ' + (e as Error).message)
    }
  }

  async function syncEd2kBootstrapIfDue(startup: boolean) {
    const config = preferenceStore.config
    try {
      const { invoke } = await import('@tauri-apps/api/core')
      const status = await invoke<{ serverMetModified: number | null; nodesDatModified: number | null }>(
        'get_ed2k_bootstrap_status',
      )
      const lastSync = Math.max(status.serverMetModified ?? 0, status.nodesDatModified ?? 0)
      if (
        !checkSyncDue({
          enabled: !!config.ed2kBootstrapAutoSync,
          intervalHours: Number(config.ed2kBootstrapSyncIntervalHours),
          lastSyncTime: lastSync,
          now: Date.now(),
          startup,
        })
      ) {
        return
      }

      await invoke('sync_ed2k_bootstrap_files', {
        serverMetUrl: config.ed2kServerMetUrl,
        nodesDatUrl: config.ed2kNodesDatUrl,
        proxy: resolveAppProxyUrl(config.proxy, PROXY_SCOPES.UPDATE_TRACKERS) ?? undefined,
      })
      logger.info('ED2K', 'Bootstrap files auto-synced')
    } catch (e) {
      logger.debug('ED2K.bootstrapAutoSync', e)
    }
  }

  function syncNetworkSourcesIfDue(startup: boolean) {
    void syncBtTrackersIfDue(startup)
    void syncEd2kBootstrapIfDue(startup)
  }

  // ---------------------------------------------------------------------------
  // Startup orchestration
  //
  // The chain is split into phases that run as parallel as possible so the
  // window appears almost instantly while the engine boots in the background.
  //
  //  Phase 1 (critical path)   – loadPreference → locale → window.show()
  //  Phase 2 (engine, async)   – rpcSecret → save config → EngineSupervisor
  //  Phase 3 (non-critical)    – autostart, protocol sync (parallel)
  //  Phase 4 (deferred)        – update check, tracker sync, FS warmup,
  //                              clipboard monitor
  // ---------------------------------------------------------------------------

  /** Persists the runtime configuration and delegates startup to EngineSupervisor. */
  async function initEngine(port: number, secret: string, config: AppConfig): Promise<boolean> {
    try {
      const { invoke } = await import('@tauri-apps/api/core')

      // Resolve a user-visible writable directory before aria2 starts.
      let defaultDir = ''
      let configuredDirIsHome = false
      if (config.dir) {
        try {
          const { homeDir } = await import('@tauri-apps/api/path')
          const home = (await homeDir()).replace(/\\/g, '/').replace(/\/+$/, '')
          const configured = config.dir.replace(/\\/g, '/').replace(/\/+$/, '')
          configuredDirIsHome = !!home && configured === home
        } catch (e) {
          logger.debug('Engine.defaultDirHomeCheck', e)
        }
      }

      if (!config.dir || configuredDirIsHome) {
        const resolvedDir = await resolveUserVisibleDownloadDir()
        defaultDir = resolvedDir.path
        if (defaultDir) {
          config.dir = defaultDir
          if (shouldPersistResolvedDownloadDir(resolvedDir)) {
            preferenceStore.updateAndSave({ dir: defaultDir })
          }
          logger.info(
            'Engine',
            `resolved default download dir source=${resolvedDir.source} fallback=${resolvedDir.usedFallback}`,
          )
        }
      }

      // Seed system.json with the FULL set of default system config values.
      // This ensures the runtime config contains every user-controlled engine option,
      // --user-agent, etc. even before the user opens the preference page.
      // On subsequent launches, saved values from Downloads/BT/Network/Advanced
      // preferences already exist in system.json and will be merged (not overwritten).
      const { buildSystemConfigFromAppConfig } = await import('@shared/utils/systemConfig')

      await invoke('replace_system_config', {
        config: {
          ...buildSystemConfigFromAppConfig(config, defaultDir),
          // Override with runtime values — secret may have been auto-generated
          'rpc-secret': secret,
          'rpc-listen-port': String(port),
        },
      })
      if (useDatabaseStore().phase === 'resetting') return false
      const snapshot = await engineStore.ensureRunning('startup')
      logger.info('Engine', `supervisor completed startup on port ${port}`)
      return snapshot.phase === 'running'
    } catch (e) {
      logger.error('Engine', getErrorMessage(e))
      return false
    }
  }

  /**
   * Brings the login registration in line with the preference: a missing or
   * outdated one (moved install, unquoted path) is rewritten, while the
   * system's own on/off switch for it is left as the user set it.
   */
  async function syncAutostart(config: typeof preferenceStore.config): Promise<void> {
    try {
      const { invoke } = await import('@tauri-apps/api/core')
      await invoke('sync_autostart', { enabled: !!config.openAtLogin })
    } catch (e) {
      logger.warn('main.autostart', e)
    }
  }

  async function bootstrapMainWindow(): Promise<void> {
    // ── Phase 1: critical path → window visible ASAP ──────────────────────
    await preferenceStore.loadPreference()

    await applyStartupLocale()

    // Mount only after preference + locale hydration so root-level theme,
    // color-scheme, locale, and layout watchers see stable persisted values
    // on their first run. The native window is still hidden until
    // MainLayout.onMounted explicitly shows it.
    app.mount('#app')
    // The add-task window saves directory history and remembered locations,
    // and the floating window's mode changes from its menu or the tray.
    void import('@tauri-apps/api/event').then(({ listen }) => {
      void listen('add-window:closed', () => preferenceStore.reloadPreferenceFromDisk())
      void listen('float-window:mode', () => preferenceStore.reloadPreferenceFromDisk())
    })
    // Every new download is confirmed in the standalone add window.
    appStore.setAddTaskForwarder((batch) => {
      void import('@tauri-apps/api/core')
        .then(({ invoke }) =>
          invoke('add_window_open', { batch: { items: batch.items ?? [], manual: batch.manual ?? false } }),
        )
        .catch((error: unknown) => logger.warn('main.addWindow', getErrorMessage(error)))
    })
    // The UI remains usable if database inspection fails.
    const database = useDatabaseStore()
    await database.init().catch(() => undefined)
    if (database.phase === 'resetting') return
    await engineStore.initialize()

    const config = preferenceStore.config

    // ── Phase 2: engine startup (non-blocking) ────────────────────────────
    const port = config.rpcListenPort || ENGINE_RPC_PORT
    const secret = config.rpcSecret

    taskStore.setApi(aria2Api)

    // Engine initialization stays asynchronous while the supervisor publishes state.
    const enginePromise = initEngine(port, secret, config)

    // ── Phase 3: non-critical IPC ────────────────────────────────────────
    //
    // External input routing is owned by Rust and consumed from
    // `take_pending_deep_links` after MainLayout registers listeners. Do not
    // call tauri-plugin-deep-link `getCurrent()` here: that value is
    // process-level plugin state, so lightweight-mode WebView recreation would
    // replay stale torrent/protocol inputs.
    Promise.allSettled([syncAutostart(config)])

    // ── Phase 2 completion: engine ready ───────────────────────────────────
    try {
      const ok = await enginePromise

      // Global option sync and speed scheduler are now handled by Rust:
      // - on_engine_ready() syncs system.json options to aria2 via changeGlobalOption
      // - spawn_speed_scheduler() runs a 60s timer in tokio (no WebView needed)
      if (ok) {
        await preferenceStore.reloadPreferenceFromDisk()
        logger.debug('Engine', 'runtime_services_ready')
      }
    } catch (e) {
      logger.error('Engine', `unexpected startup error: ${getErrorMessage(e)}`)
    }

    // Resume all paused/waiting tasks on launch if configured
    if (config.resumeAllWhenAppLaunched) {
      taskStore.resumeAllTask().catch((e) => logger.debug('main.resumeAll', e))
    }

    // ── Phase 4: deferred non-critical tasks ───────────────────────────────
    autoCheckForUpdate()
    syncNetworkSourcesIfDue(true)

    // Initialize download history database, then schedule lightweight cleanup.
    historyStore
      .init()
      .then(() => {
        const runCleanup = async () => {
          try {
            const { runHistoryMaintenance } = await import('./composables/useStaleCleanup')
            const { extractHistoryFilePaths } = await import('./composables/useTaskLifecycle')
            await runHistoryMaintenance({
              autoDeleteStaleRecords: !!preferenceStore.config?.autoDeleteStaleRecords,
              completedRecordRetentionDays: Number(preferenceStore.config?.completedRecordRetentionDays ?? 0),
              getRecords: historyStore.getRecords,
              removeStaleRecords: historyStore.removeStaleRecords,
              removeHistoryRecords: historyStore.removeStaleRecords,
              removeTaskRecord: aria2Api.removeTaskRecord,
              extractFilePaths: extractHistoryFilePaths,
            })
            await taskStore.fetchList()
          } catch (e) {
            logger.debug('HistoryMaintenance', e)
          }
        }
        registerHistoryMaintenance(runCleanup)
        // First scan 30s after startup — not urgent.
        setTimeout(() => requestHistoryMaintenance(), 30_000)
        // Re-scan every 30 minutes for long-running sessions.
        setInterval(() => requestHistoryMaintenance(), 1_800_000)
        // Turning the option on applies it at once.
        watch(
          () => !!preferenceStore.config?.autoDeleteStaleRecords,
          (enabled) => {
            if (enabled) requestHistoryMaintenance()
          },
        )
      })
      .catch((e) => logger.warn('HistoryDB', 'init failed: ' + e))

    setInterval(() => syncNetworkSourcesIfDue(false), 3_600_000)

    // Warm up Tauri FS plugin IPC channel to eliminate cold-start delay on first
    // file operation (e.g. task deletion).
    setTimeout(() => {
      import('@tauri-apps/plugin-fs').then(({ exists }) => exists('/')).catch(() => {})
    }, 3000)

    // ── Lightweight mode: destroy WebView after autostart init ─────────
    //
    // When autostart + autoHideWindow + lightweightMode are all enabled,
    // destroy the WebView to free ~300MB RAM.  This MUST run after all
    // critical invoke() calls complete (engine start, option sync,
    // resume-all, history init) because invoke() requires a live WebView.
    //
    // Delegates to handle_minimize_to_tray() in Rust which handles:
    //   - end_cold_start()  → prevents re-hide on window recreation
    //   - lightweightMode   → window.destroy() vs window.hide()
    //   - macOS Dock hiding → hideDockOnMinimize (cfg-gated in Rust)
    //
    // Cross-platform: macOS (WKWebView), Windows (WebView2), Linux (WebKitGTK)
    // all release the renderer process on destroy().  ExitRequested handler
    // in handle_run_event() calls prevent_exit() to keep the process alive.
    if (config.lightweightMode && config.autoHideWindow) {
      try {
        const { invoke } = await import('@tauri-apps/api/core')
        const isAutostart = await invoke<boolean>('is_autostart_launch')
        if (isAutostart) {
          logger.info('main', 'autostart + lightweight: destroying WebView via minimize_to_tray')
          await invoke('minimize_to_tray')
          // WebView destroyed — JS execution stops here.
          // All background services (stat, monitor, speed scheduler) continue in Rust.
          return
        }
      } catch (e) {
        // Non-fatal: WebView stays alive (standard autostart-hide behavior).
        // Graceful degradation — the user just doesn't get the RAM savings.
        logger.debug('main.lightweightAutostart', e)
      }
    }

    // Only links copied after launch count, not what the clipboard held before (#738).
    // The process remembers what was offered, so a page recreated from the tray
    // or a link already taken in the add window is not offered again (#751).
    const { invoke: invokeCommand } = await import('@tauri-apps/api/core')
    if (await invokeCommand<boolean>('clipboard_baseline_wanted').catch(() => false)) {
      if (preferenceStore.config.clipboard?.enable) {
        const { readText } = await import('@tauri-apps/plugin-clipboard-manager')
        const text = ((await readText().catch(() => '')) || '').trim()
        if (text) await invokeCommand('clipboard_offer', { text }).catch(() => {})
      }
    }
    getCurrentWindow().onFocusChanged(async ({ payload: focused }) => {
      if (!focused) return
      const clipboardConfig = preferenceStore.config.clipboard
      if (!clipboardConfig?.enable) return
      try {
        const { readText } = await import('@tauri-apps/plugin-clipboard-manager')
        const text = ((await readText()) || '').trim()
        if (!text) return
        const { detectResource, shouldIgnoreClipboardTextForAutoDetect } = await import('@shared/utils')
        if (shouldIgnoreClipboardTextForAutoDetect(text) || !detectResource(text, clipboardConfig)) return
        if (await invokeCommand<boolean>('clipboard_offer', { text })) appStore.showAddTaskDialog()
      } catch (e) {
        logger.debug('Main.clipboardMonitor', e)
      }
    })
  }

  void bootstrapMainWindow().catch(async (e) => {
    logger.error('main.bootstrap', e)
    // A failed hydration must not leave a permanently hidden desktop process.
    const { message } = await import('@tauri-apps/plugin-dialog')
    await message(getErrorMessage(e), { title: 'Rayburst', kind: 'error' })
  })
} // end: main window initialization

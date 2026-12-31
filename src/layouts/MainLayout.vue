<script setup lang="ts">
/** @fileoverview Main application layout with application shell and IPC event handling. */
import { computed, ref, nextTick, watch } from 'vue'
import { useDevicePixelRatio, useMediaQuery } from '@vueuse/core'
import { useRoute, useRouter } from 'vue-router'
import { onMounted, onUnmounted } from 'vue'
import { useI18n } from 'vue-i18n'
import { useAppStore } from '@/stores/app'
import { useEngineStore } from '@/stores/engine'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { listen } from '@tauri-apps/api/event'
import { logger } from '@shared/logger'
import { isMetadataTask } from '@/composables/useTaskLifecycle'
import { resolveTaskFilePath, requestFileRecheck } from '@/composables/useTaskPaths'
import { requestHistoryMaintenance } from '@/composables/useHistoryMaintenance'
import { handleTaskComplete, handleP2pDownloadComplete, handleTaskError } from '@/composables/useTaskNotifyHandlers'
import { shouldDeleteTorrent, trashTorrentFile } from '@/composables/useDownloadCleanup'
import { getTaskName, resolveOpenTarget, checkTaskIsSharing, getTaskSharingKind } from '@shared/utils'
import type { TaskSharingKind } from '@shared/utils/task'
import type { Aria2Task, FloatWindowMode, TaskSnapshot, TauriUpdate } from '@shared/types'
import { describeTaskError } from '@shared/aria2ErrorCodes'
import { FLOAT_WINDOW_MODE_LABELS } from '@shared/constants'
import { useHistoryStore } from '@/stores/history'
import { useDatabaseStore } from '@/stores/database'
import { useDatabaseReset } from '@/composables/useDatabaseReset'
import aria2Api from '@/api/aria2'
import { usePlatform } from '@/composables/usePlatform'
import { useEscapeKey } from '@/composables/useEscapeKey'
import { painted } from '@/composables/useWindowReveal'
import { throttledResizeHandler, cancelPendingResize } from '@/layouts/resizeThrottle'
import AppSidebar from '@/components/layout/AppSidebar.vue'
import PreferenceActionBar from '@/components/preference/PreferenceActionBar.vue'
import { providePreferenceActions } from '@/composables/usePreferenceActions'
import TaskActions from '@/components/task/TaskActions.vue'
import { useTaskDestinations } from '@/components/layout/navigation'
import Speedometer from '@/components/layout/Speedometer.vue'
import WindowControls from '@/components/layout/WindowControls.vue'
import EngineRecoveryDialog from '@/components/layout/EngineRecoveryDialog.vue'
import AboutPanel from '@/components/about/AboutPanel.vue'
import ExtensionPanel from '@/components/extension/ExtensionPanel.vue'
import TorrentDropOverlay from '@/components/task/TorrentDropOverlay.vue'
import UpdateDialog from '@/components/preference/UpdateDialog.vue'
import TaskSelectionHost from '@/components/task/TaskSelectionHost.vue'
import { useTaskStore } from '@/stores/task'
import { usePreferenceStore } from '@/stores/preference'
import { useAppMessage } from '@/composables/useAppMessage'
import { NModal, NButton, NCheckbox, NProgress, NPagination, useDialog } from 'naive-ui'

import { useAppEvents } from '@/composables/useAppEvents'
import { useFloatWindowRelaunch } from '@/composables/useFloatWindowRelaunch'
import { loadAddedAtFromRecords } from '@/composables/useTaskOrder'

const { t } = useI18n()
const route = useRoute()
const router = useRouter()
const appStore = useAppStore()
const engineStore = useEngineStore()
const taskStore = useTaskStore()
const preferenceStore = usePreferenceStore()

function showDownloadsAfterSubmit() {
  if (preferenceStore.config.newTaskShowDownloading !== false) router.push({ path: '/task/all' }).catch(() => {})
}
const navDialog = useDialog()
const message = useAppMessage()
const database = useDatabaseStore()
const { showDatabaseReset } = useDatabaseReset()
watch(
  () => database.phase,
  (phase) => {
    if (phase === 'failed' && !database.notified) {
      database.notified = true
      showDatabaseReset(true)
    }
  },
  { immediate: true, flush: 'post' },
)
const isTaskPage = computed(() => route.path.startsWith('/task'))
const preferenceActions = providePreferenceActions()
const activePreferenceActions = computed(() =>
  preferenceActions.value?.routeName === route.name ? preferenceActions.value : null,
)
const taskScope = computed(() => {
  const status = route.params.status
  return status === 'progress' || status === 'failed' || status === 'completed' ? status : 'all'
})

// Narrow windows always use the icon rail; wider ones when the user collapses it.
const narrowWindow = useMediaQuery('(max-width: 699px)')
const compactNavigation = computed(() => narrowWindow.value || preferenceStore.config.sidebarCollapsed)
function toggleSidebar() {
  preferenceStore.updateAndSave({ sidebarCollapsed: !preferenceStore.config.sidebarCollapsed })
}
const taskDestinations = useTaskDestinations()
const pageTitle = computed(() =>
  isTaskPage.value
    ? (taskDestinations.value.find((item) => item.key === (route.params.status || 'all'))?.label ?? t('task.scope-all'))
    : t('navigation.settings'),
)
const showAbout = ref(false)
const showExtensions = ref(false)
function openAbout() {
  showAbout.value = true
}
const showExitDialog = ref(false)
const isExiting = ref(false)
const rememberChoice = ref(false)
const pendingTrayHide = ref(false)
const isMaximized = ref(false)
const { platform: currentPlatform, isMac, isLinux } = usePlatform()
const { pixelRatio } = useDevicePixelRatio()
// Window managers that force server-side decorations draw their own buttons (#533).
const systemTitleBar = computed(() => isLinux.value && preferenceStore.config.systemTitleBar)
watch(
  systemTitleBar,
  (enabled, previous) => {
    if (!isLinux.value || (previous === undefined && !enabled)) return
    getCurrentWindow()
      .setDecorations(enabled)
      .catch((error: unknown) => logger.debug('MainLayout.setDecorations', error))
  },
  { immediate: true },
)

// Esc puts the window away like its close button would, without quitting (#569).
useEscapeKey(
  () => {
    const appWindow = getCurrentWindow()
    void (preferenceStore.config.minimizeToTrayOnClose ? appWindow.close() : appWindow.minimize())
  },
  { when: () => taskStore.checkedGids.length === 0 && !showExitDialog.value },
)
const taskPaginationTab = computed(() => taskStore.currentList)
const taskPaginationPage = computed(() => taskStore.taskPagination[taskPaginationTab.value].page)
const taskPaginationPageSize = computed(() => taskStore.taskPagination.pageSize)
const taskPaginationPageCount = computed(() => taskStore.currentTaskPageCount())
const taskPaginationPageSizes = [5, 20, 40, 80, 100]
// ── Auto-shutdown countdown state ──────────────────────────────────
const showShutdownCountdown = ref(false)
const shutdownCountdown = ref(60)
let shutdownTimer: ReturnType<typeof setInterval> | null = null
let unlistenPowerCountdown: (() => void) | null = null

const updateDialogRef = ref<InstanceType<typeof UpdateDialog> | null>(null)

let unlistenDragDrop: (() => void) | null = null
let unlistenMenuEvent: (() => void) | null = null
let unlistenCloseRequested: (() => void) | null = null
let unlistenDeepLink: (() => void) | null = null
let unlistenSingleInstance: (() => void) | null = null
let unlistenTrayMenu: (() => void) | null = null
let unlistenResize: (() => void) | null = null
let unlistenExitDialog: (() => void) | null = null
let unlistenAddWindowSubmit: (() => void) | null = null
let unlistenFloatMode: (() => void) | null = null
const offerFloatWindowRelaunch = useFloatWindowRelaunch()
let unlistenSnapshot: (() => void) | null = null
let unlistenTaskMonitor: Array<() => void> = []
let unlistenFocusRecheck: (() => void) | null = null

// ── Notification action helpers (reuse existing IPC commands) ────────

/**
 * Open the downloaded file with the system's default application.
 *
 * Reuses the same IPC commands as TaskItem's "Open File" context menu:
 *   - `resolveOpenTarget()` for smart path resolution (BT multi-file → subdir)
 *   - `check_path_exists` to guard against deleted files
 *   - `open_path_normalized` to invoke the system opener
 */
async function openFileFromNotification(task: Aria2Task) {
  const { invoke } = await import('@tauri-apps/api/core')
  const target = await resolveOpenTarget(task)
  if (!target) return
  try {
    const fileExists = await invoke<boolean>('check_path_exists', { path: target })
    if (!fileExists) {
      message.warning(t('task.file-not-exist'))
      requestFileRecheck()
      return
    }
    const isDir = await invoke<boolean>('check_path_is_dir', { path: target })
    await invoke('open_path_normalized', { path: target })
    message.success(t(isDir ? 'task.open-file-is-folder' : 'task.open-file-success'))
  } catch (e) {
    logger.warn('Notification.openFile', e)
    message.warning(t('task.file-not-exist'))
    requestFileRecheck()
  }
}

/**
 * Reveal the downloaded file in the system file manager.
 *
 * Reuses the same IPC commands as TaskItem's "Show in Folder" context menu:
 *   - `check_path_exists` to guard against deleted files
 *   - `show_item_in_dir` to invoke the platform-native file reveal
 */
async function showInFolderFromNotification(task: Aria2Task) {
  const { invoke } = await import('@tauri-apps/api/core')

  // Resolve correct path — archived location takes priority over aria2 original
  const filePath = resolveTaskFilePath(task)

  if (!filePath) return
  try {
    const fileExists = await invoke<boolean>('check_path_exists', { path: filePath })
    if (fileExists) {
      await invoke('show_item_in_dir', { path: filePath })
      message.success(t('task.open-folder-success'))
      return
    }
    // Fallback: file missing but BT folder or download dir may still exist
    const fallback = await resolveOpenTarget(task)
    if (fallback) {
      const fallbackExists = await invoke<boolean>('check_path_exists', { path: fallback })
      if (fallbackExists) {
        await invoke('show_item_in_dir', { path: fallback })
        message.success(t('task.open-folder-success'))
        return
      }
    }
    message.warning(t('task.file-not-exist'))
    requestFileRecheck()
  } catch (e) {
    logger.warn('Notification.showInFolder', e)
    message.warning(t('task.file-not-exist'))
    requestFileRecheck()
  }
}

const { setupListeners } = useAppEvents({
  t,
  appStore,
  taskStore,
  preferenceStore,
  message,
  navDialog,
  handleExitConfirm,
  onAbout: () => {
    showAbout.value = true
  },
})

// ── Engine snapshots ─────────────────────────────────────────────────
// The native pump is the only reader of engine state. It pushes every
// snapshot (statistics and all tasks) while this window is shown, right after
// engine notifications and task actions and otherwise every 0.5–2 s.
//
// A hidden page paints nothing, so list transitions started there never
// finish and every later update grows costlier (#799). The pump skips hidden
// and minimized windows; for states only the page sees, such as a covered
// window, the latest snapshot waits until the page shows again.

let deferredSnapshot: TaskSnapshot | null = null

function applySnapshot(snapshot: TaskSnapshot) {
  appStore.applyStat(snapshot.stat)
  taskStore.applySnapshot(snapshot.tasks)
}

function applyDeferredSnapshot() {
  if (document.hidden || !deferredSnapshot) return
  const snapshot = deferredSnapshot
  deferredSnapshot = null
  applySnapshot(snapshot)
}

async function startSnapshotListener() {
  stopSnapshotListener()
  document.addEventListener('visibilitychange', applyDeferredSnapshot)
  unlistenSnapshot = await listen<TaskSnapshot>('tasks:snapshot', ({ payload }) => {
    if (document.hidden) deferredSnapshot = payload
    else applySnapshot(payload)
  })
}

function stopSnapshotListener() {
  document.removeEventListener('visibilitychange', applyDeferredSnapshot)
  deferredSnapshot = null
  unlistenSnapshot?.()
  unlistenSnapshot = null
}

watch(
  () => engineStore.isReady,
  (ready) => {
    if (ready) void taskStore.fetchList()
  },
  { immediate: true },
)

/**
 * Handle the maximize-toggled event from WindowControls.
 * Query isMaximized() after a delay to let the native animation settle.
 * This is safe on all platforms — the bug only triggers inside onResized.
 */
async function onMaximizeToggled() {
  setTimeout(async () => {
    const appWindow = getCurrentWindow()
    isMaximized.value = await appWindow.isMaximized()
  }, 300)
}

// An update found while the add dialog is open waits for it to close: the
// prompt must not interrupt adding a download, and restarting for the update
// would drop a browser download the dialog holds (#863, #306).
const UPDATE_PROMPT_RETRY_MS = 5_000
async function addDialogOpen(): Promise<boolean> {
  try {
    const { Window } = await import('@tauri-apps/api/window')
    const addWindow = await Window.getByLabel('add')
    return !!addWindow && (await addWindow.isVisible())
  } catch (e) {
    logger.debug('MainLayout.addDialogOpen', e)
    return false
  }
}
async function presentUpdate(update: TauriUpdate) {
  if (await addDialogOpen()) {
    setTimeout(() => void presentUpdate(update), UPDATE_PROMPT_RETRY_MS)
    return
  }
  await nextTick()
  updateDialogRef.value?.present(update)
}
watch(
  () => appStore.pendingUpdate,
  (update) => {
    if (update) {
      void presentUpdate(update)
      appStore.pendingUpdate = null
    }
  },
)

watch(
  () => appStore.updateCheckRequestId,
  (requestId) => {
    if (requestId > 0) {
      nextTick(() => updateDialogRef.value?.open())
    }
  },
)

/** Saves the button the user chose as what closing does from now on. */
async function rememberCloseAction(action: 'tray' | 'quit') {
  if (!rememberChoice.value) return
  preferenceStore.config.minimizeToTrayOnClose = action === 'tray'
  preferenceStore.config.quitOnClose = action === 'quit'
  await preferenceStore.savePreference()
}

/** Closing the main window asks first, unless the user chose to quit directly. */
function requestClose() {
  if (isExiting.value) return
  if (preferenceStore.config.quitOnClose) void quitApp()
  else showExitDialog.value = true
}

async function handleExitConfirm() {
  await rememberCloseAction('quit')
  await quitApp()
}

async function quitApp() {
  isExiting.value = true
  showExitDialog.value = false
  rememberChoice.value = false

  // Hide the window and let the OS play its native close animation
  // (DWM fade on Windows, AppKit transition on macOS, compositor
  // effect on Linux).  No custom CSS or alpha animation needed.
  const appWindow = getCurrentWindow()
  await appWindow.hide()

  // exit(0) sends an IPC call to Rust — if we destroy() first,
  // the webview is gone and the IPC silently fails.
  const { exit } = await import('@tauri-apps/plugin-process')
  await exit(0)
}

async function handleMinimizeToTray() {
  await rememberCloseAction('tray')
  // Defer window hide until NModal exit animation completes.
  // If we hide immediately, the GPU compositor caches the frame with
  // the dialog still visible, causing a flash when the window re-shows.
  pendingTrayHide.value = true
  showExitDialog.value = false
  rememberChoice.value = false
}

async function onExitDialogAfterLeave() {
  if (pendingTrayHide.value) {
    pendingTrayHide.value = false
    const appWindow = getCurrentWindow()

    // Signal Rust to hide the Dock icon if the user opted in.
    // The Rust command reads the preference from the persistent store.
    const { invoke } = await import('@tauri-apps/api/core')
    await invoke('set_dock_visible', { visible: false })

    await appWindow.hide()
  }
}

function handleExitCancel() {
  showExitDialog.value = false
  rememberChoice.value = false
}

// ── Auto-shutdown countdown ─────────────────────────────────────────

function startShutdownCountdown() {
  if (showShutdownCountdown.value) return
  shutdownCountdown.value = 60
  showShutdownCountdown.value = true

  // Bring window to front so the user sees the countdown
  const countdownWindow = getCurrentWindow()
  countdownWindow.unminimize().catch(() => {})
  countdownWindow.show().catch(() => {})
  countdownWindow.setFocus().catch(() => {})

  shutdownTimer = setInterval(async () => {
    shutdownCountdown.value--
    if (shutdownCountdown.value <= 0) {
      dismissCountdown()
      // It applies to this batch only (#867); the native command saves the same.
      preferenceStore.config.shutdownWhenComplete = false
      try {
        const { invoke } = await import('@tauri-apps/api/core')
        await invoke('system_shutdown')
      } catch (e) {
        logger.error('Power.shutdown', e)
        message.error(t('app.shutdown-failed'))
      }
    }
  }, 1000)
}

/** Shared countdown teardown — stops timer and hides dialog. */
function dismissCountdown() {
  showShutdownCountdown.value = false
  if (shutdownTimer) {
    clearInterval(shutdownTimer)
    shutdownTimer = null
  }
  // Signal Rust safety-net to skip this shutdown cycle.
  import('@tauri-apps/api/core').then(({ invoke }) =>
    invoke('cancel_shutdown').catch((e: unknown) => logger.debug('Power.cancel', String(e))),
  )
}

/** "Disable Auto-Shutdown" button — turns off the preference permanently. */
function disableShutdownAndCancel() {
  dismissCountdown()
  preferenceStore.updateAndSave({ shutdownWhenComplete: false })
}

/** "Skip This Time" button — cancels only the current countdown. */
function skipShutdownOnce() {
  dismissCountdown()
}

/**
 * Event-driven shutdown condition check.
 *
 * Called from lifecycle callbacks instead
 * of a stat watcher. Queries aria2 directly for real-time task state,
 * bypassing the stale taskStore.taskList and the unreliable
 * appStore.stat.numActive (which counts seeders as active).
 */
async function checkShutdownCondition() {
  if (!preferenceStore.config.shutdownWhenComplete) return
  if (showShutdownCountdown.value) return

  try {
    const activeTasks = await aria2Api.fetchTaskList({ type: 'active' })
    const activeDownloads = activeTasks.filter((t) => !checkTaskIsSharing(t))
    if (activeDownloads.length > 0) return

    const waitingTasks = await aria2Api.fetchTaskList({ type: 'waiting' })
    if (waitingTasks.length > 0) return

    startShutdownCountdown()
  } catch (e) {
    logger.debug('Power.checkCondition', e)
  }
}

onMounted(async () => {
  // Platform is initialised by usePlatform() singleton — no per-component call needed.

  // Show the main window now that the frontend has mounted and the
  // webview has renderable content.  This prevents the transparent-frame
  // flash on Windows where DWM renders a native shadow before WebView2
  // finishes initializing.  Follows Tauri official recommendation:
  // visible:false in config → show() from frontend when content is ready.
  //
  // Skip show when the app was launched by OS autostart AND the user has
  // opted into "minimize to tray on autostart" — the window stays hidden.
  //
  // Architecture (two-layer defense-in-depth):
  //   1. PRIMARY: Rust setup_app() force-hides the window synchronously
  //      before the frontend mounts (see lib.rs autostart silent-mode guard).
  //   2. SECONDARY: This frontend check acts as a safety net.  If the
  //      --autostart flag was lost (auto-launch crate #771) or if a
  //      window-state plugin update re-introduces VISIBLE restoration,
  //      this code detects and corrects the state.
  //
  // NOTE: The Rust backend logs the same detection at INFO level in
  // setup_app().  Both logs together provide a full diagnostic trace for
  // autostart bugs (e.g. --autostart flag missing on Windows cold boot).

  {
    const { invoke } = await import('@tauri-apps/api/core')
    const isAutostart: boolean = await invoke('is_autostart_launch')
    const silentPendingDeepLinks = await invoke<boolean>('peek_pending_deep_links_silent')
    const silentPendingExternalInputs = await invoke<boolean>('peek_pending_external_inputs_silent')
    // Read autoHideWindow directly from the same Tauri persistent store
    // used by the Rust setup() guard. This keeps the frontend safety net
    // aligned with the native cold-start decision, including WebView
    // recreation in lightweight mode.
    const { load } = await import('@tauri-apps/plugin-store')
    const tauriStore = await load('config.json')
    const prefs = await tauriStore.get<Record<string, unknown>>('preferences')
    const autoHide = !!(prefs?.autoHideWindow ?? false)
    const silentExternalInput = silentPendingDeepLinks || silentPendingExternalInputs
    const shouldHide = (isAutostart && autoHide) || silentExternalInput
    logger.info(
      'MainLayout.windowVisibility',
      `autostart=${isAutostart} autoHide=${autoHide} silentDeepLinks=${silentPendingDeepLinks} silentExternalInputs=${silentPendingExternalInputs} -> shouldHide=${shouldHide}`,
    )
    if (!shouldHide) {
      const appWindow = getCurrentWindow()
      // The window is transparent: show it once the layout has painted, not before.
      await painted()
      await appWindow.show()
      await appWindow.setFocus()
    } else {
      // Defense-in-depth: if the window is somehow visible despite the
      // Rust-layer guard (e.g. --autostart flag lost, window-state race),
      // force-hide it now.  Log a warning so the root cause can be
      // investigated from user-submitted logs.
      const appWindow = getCurrentWindow()
      const visible = await appWindow.isVisible()
      if (visible) {
        logger.warn(
          'MainLayout.windowVisibility',
          'window unexpectedly visible during autostart silent mode — forcing hide',
        )
        await appWindow.hide()
      }
    }
    // Build the add window, hidden, now that this window is up, so no download waits for it.
    invoke('add_window_prepare').catch((error: unknown) => logger.debug('MainLayout.addWindowPrepare', error))
  }

  await startSnapshotListener()

  // ── Auto-shutdown event from Rust monitor (lightweight mode fallback) ──
  unlistenPowerCountdown = await listen('power:countdown', () => {
    startShutdownCountdown()
  })

  // ── Task lifecycle reactions (driven by native Aria2 Next events) ─
  // Rust persists lifecycle records before emitting these UI events. The
  // frontend owns in-app toasts, auto-archive moves, and torrent cleanup.
  const historyStore = useHistoryStore()

  // ── Pre-populate task birth timestamps from DB ──────────────────
  // Ensures position-stable ordering survives app restarts.
  try {
    const birthRecords = await historyStore.loadBirthRecords()
    loadAddedAtFromRecords(birthRecords)
    // Also load from download_history.added_at for completed tasks
    // whose task_birth entry may have been cleaned up.
    const historyRecords = await historyStore.getRecords()
    loadAddedAtFromRecords(historyRecords)
  } catch (e) {
    logger.debug('TaskOrder.loadBirthRecords', e)
  }

  async function fetchTaskForEvent(gid: string): Promise<Aria2Task | null> {
    try {
      return await aria2Api.fetchTaskItem({ gid })
    } catch (e) {
      logger.debug('Lifecycle.fetchTask', e)
      return null
    }
  }

  async function onTaskError(task: Aria2Task): Promise<void> {
    if (isMetadataTask(task)) return
    taskStore.fetchList().catch((e) => logger.debug('Lifecycle.taskCounts.error', e))
    const errorText = describeTaskError(task, t)
    handleTaskError(task, errorText, {
      messageError: message.error,
      t,
    })
  }

  async function onTaskComplete(task: Aria2Task): Promise<void> {
    if (isMetadataTask(task)) return
    taskStore.fetchList().catch((e) => logger.debug('Lifecycle.taskCounts', e))
    handleTaskComplete(task, {
      messageSuccess: message.success,
      messageError: message.error,
      t,
      onOpenFile: openFileFromNotification,
      onShowInFolder: showInFolderFromNotification,
    })

    // ── Auto-shutdown: check after task completion ──
    checkShutdownCondition()
  }

  async function onP2pDownloadComplete(task: Aria2Task, kind: TaskSharingKind): Promise<void> {
    if (!isMetadataTask(task)) {
      taskStore.fetchList().catch((e) => logger.debug('Lifecycle.p2pDownloadComplete.taskCounts', e))
    }
    handleP2pDownloadComplete(task, kind, {
      messageSuccess: message.success,
      messageError: message.error,
      t,
      onOpenFile: openFileFromNotification,
      onShowInFolder: showInFolderFromNotification,
    })

    // ── Auto-shutdown: check after P2P download completion ──
    // Must be BEFORE shouldDeleteTorrent early return to avoid being skipped.
    checkShutdownCondition()

    if (kind !== 'bt') return
    if (!shouldDeleteTorrent(preferenceStore.config)) return
    const sourcePath = taskStore.consumeTorrentSource(task.gid)
    if (sourcePath) {
      const ok = await trashTorrentFile(sourcePath)
      if (ok) {
        const taskName = getTaskName(task)
        message.success(t('task.torrent-trashed', { taskName }))
      }
    }
  }

  unlistenTaskMonitor = [
    await listen<string>('bt-selection:error', ({ payload }) => message.error(payload)),
    await listen<{ gid: string }>('task-monitor:error', async ({ payload }) => {
      const task = await fetchTaskForEvent(payload.gid)
      if (task) await onTaskError(task)
    }),
    await listen<{ gid: string }>('task-monitor:complete', async ({ payload }) => {
      const task = await fetchTaskForEvent(payload.gid)
      if (task) await onTaskComplete(task)
    }),
    await listen<{ gid: string; sharingKind?: TaskSharingKind }>(
      'task-monitor:p2p-download-complete',
      async ({ payload }) => {
        const task = await fetchTaskForEvent(payload.gid)
        if (!task) return
        const kind = payload.sharingKind ?? getTaskSharingKind(task)
        if (kind) await onP2pDownloadComplete(task, kind)
      },
    ),
  ]

  // ── Window-focus file-existence recheck ─────────────────────────────
  // When the user switches back from Finder / Explorer after deleting a
  // file, the focus event bumps recheckTrigger so visible TaskItems
  // re-run check_path_exists.  Zero polling overhead.
  unlistenFocusRecheck = await getCurrentWindow().onFocusChanged(({ payload: focused }) => {
    if (focused) {
      requestFileRecheck()
      void taskStore.fetchList()
      if (preferenceStore.config.autoDeleteStaleRecords) void requestHistoryMaintenance()
    }
  })

  // Track maximize state for WindowControls icon toggle (maximize ↔ restore).
  // macOS: skipped — native traffic lights handle this; isMaximized() inside
  // onResized triggers an infinite loop (tauri-apps/tauri#5812).
  if (!isMac.value) {
    const appWindow = getCurrentWindow()
    isMaximized.value = await appWindow.isMaximized()
    unlistenResize = await appWindow.onResized(() => {
      throttledResizeHandler(async () => {
        isMaximized.value = await appWindow.isMaximized()
      })
    })
  }

  // Engine-init feedback, navigation guards, IPC listeners, and crash recovery
  // are encapsulated in the useAppEvents composable.
  const listeners = await setupListeners()
  unlistenDragDrop = listeners.unlistenDragDrop
  unlistenMenuEvent = listeners.unlistenMenuEvent
  unlistenTrayMenu = listeners.unlistenTrayMenu
  unlistenDeepLink = listeners.unlistenDeepLink
  unlistenSingleInstance = listeners.unlistenSingleInstance

  const appWindow = getCurrentWindow()
  // Close prevention: both JS event.preventDefault() and Rust
  // api.prevent_close() are needed for reliable interception across
  // all close paths (native traffic light, Cmd+W, taskbar close).
  unlistenCloseRequested = await appWindow.onCloseRequested(async (event) => {
    // With native decorations (macOS overlay), the JS handler MUST call
    // preventDefault() to prevent the native close.  The Rust on_window_event
    // handler calls api.prevent_close() as a parallel safeguard.
    event.preventDefault()
    // Rust on_window_event handles the full close flow:
    // - minimizeToTrayOnClose=true → handle_minimize_to_tray (hide or destroy)
    // - minimizeToTrayOnClose=false → emit("show-exit-dialog")
    // This JS path is a fallback for platforms where the Rust event may
    // not reliably fire (e.g. macOS traffic-light with overlay titlebar).
    if (preferenceStore.config.minimizeToTrayOnClose) return
    requestClose()
  })

  // Rust emits "show-exit-dialog" when the native close is intercepted
  // and minimize-to-tray is NOT enabled. This is more reliable than the
  // JS onCloseRequested listener on Linux/Wayland with decorations:false,
  // where certain close paths (taskbar close, GNOME overview ×) do not
  // trigger the webview callback.
  unlistenExitDialog = await listen('show-exit-dialog', requestClose)
  unlistenAddWindowSubmit = await listen('add-window:submitted', showDownloadsAfterSubmit)
  // The floating window's mode changed from its menu or the tray.
  unlistenFloatMode = await listen<FloatWindowMode>('float-window:mode', ({ payload }) => {
    void offerFloatWindowRelaunch(payload)
  })

  // Sync native menu labels with current locale
  try {
    const { invoke } = await import('@tauri-apps/api/core')
    await invoke('update_tray_menu_labels', {
      labels: {
        show: t('app.show'),
        'tray-new-task': t('app.tray-new-task'),
        'tray-resume-all': t('app.tray-resume-all'),
        'tray-pause-all': t('app.tray-pause-all'),
        'tray-quit': t('app.quit'),
        'tray-float': t('preferences.float-window'),
        'float-always': t(FLOAT_WINDOW_MODE_LABELS.always),
        'float-downloading': t(FLOAT_WINDOW_MODE_LABELS.downloading),
        'float-off': t(FLOAT_WINDOW_MODE_LABELS.off),
      },
    })
    await invoke('update_menu_labels', {
      labels: {
        // Custom menu items (matched by ID)
        about: t('app.menu-about'),
        'new-task': t('app.menu-new-task'),
        'open-torrent': t('app.menu-open-torrent'),
        preferences: t('app.menu-preferences'),
        'release-notes': t('app.menu-release-notes'),
        'report-issue': t('app.menu-report-issue'),
        'minimize-window': t('app.menu-minimize'),
        'zoom-window': t('app.menu-zoom'),
        'close-window': t('app.menu-close-window'),
        // Submenu titles (matched by ID)
        'file-menu': t('app.menu-file'),
        'edit-menu': t('app.menu-edit'),
        'window-menu': t('app.menu-window'),
        'help-menu': t('app.menu-help'),
        // PredefinedMenuItems — keyed by English default text because
        // their IDs are auto-generated UUIDs that cannot be predicted.
        Undo: t('app.menu-undo'),
        Redo: t('app.menu-redo'),
        Cut: t('app.menu-cut'),
        Copy: t('app.menu-copy'),
        Paste: t('app.menu-paste'),
        'Select All': t('app.menu-select-all'),
        'Hide Rayburst': t('app.hide'),
        'Hide Others': t('app.hide-others'),
        'Show All': t('app.unhide'),
        'Quit Rayburst': t('app.quit'),
      },
    })
  } catch (e) {
    logger.debug('MainLayout.trayMenu', e)
  }
})

onUnmounted(() => {
  stopSnapshotListener()
  unlistenTaskMonitor.forEach((fn) => fn())
  unlistenTaskMonitor = []
  if (unlistenFocusRecheck) unlistenFocusRecheck()
  if (unlistenDragDrop) unlistenDragDrop()
  if (unlistenMenuEvent) unlistenMenuEvent()
  if (unlistenCloseRequested) unlistenCloseRequested()
  if (unlistenDeepLink) unlistenDeepLink()
  if (unlistenSingleInstance) unlistenSingleInstance()
  if (unlistenTrayMenu) unlistenTrayMenu()
  if (unlistenResize) unlistenResize()
  if (unlistenExitDialog) unlistenExitDialog()
  if (unlistenAddWindowSubmit) unlistenAddWindowSubmit()
  if (unlistenFloatMode) unlistenFloatMode()
  if (unlistenPowerCountdown) unlistenPowerCountdown()
  dismissCountdown()
  cancelPendingResize()
})
</script>

<template>
  <div
    id="container"
    :class="{ 'nav-compact': compactNavigation, 'pixel-aligned-scroll': isLinux }"
    :style="isLinux ? { '--pixel-pair': `${2 / pixelRatio}px` } : undefined"
  >
    <!-- Minimal progress bar during engine initialization / restart -->
    <Transition name="engine-slide">
      <div v-if="engineStore.isBusy" class="engine-banner">
        <div class="engine-progress" />
      </div>
    </Transition>
    <div class="window-chrome" data-tauri-drag-region />
    <div class="sidebar-heading" data-tauri-drag-region>
      <!-- The brand sits where the sidebar begins; its mark lines up with the navigation icons. -->
      <h2 class="sidebar-brand" data-tauri-drag-region>
        <img class="sidebar-brand-mark" src="/logo.svg" alt="" width="25" height="25" draggable="false" />
        <span class="sidebar-brand-name">Rayburst</span>
      </h2>
    </div>
    <AppSidebar
      :compact="compactNavigation"
      :collapsible="!narrowWindow"
      :extensions-open="showExtensions"
      class="sidebar-slot"
      @show-about="openAbout"
      @show-extensions="showExtensions = true"
      @toggle-collapsed="toggleSidebar"
    />
    <header class="page-header" data-tauri-drag-region>
      <div class="page-title-slot" data-tauri-drag-region>
        <Transition name="page-title" mode="out-in">
          <h1 :key="pageTitle" data-tauri-drag-region>{{ pageTitle }}</h1>
        </Transition>
      </div>
      <Transition name="page-accessory">
        <TaskActions
          v-if="isTaskPage"
          :scope="taskScope"
          :inert="taskStore.currentList !== (route.params.status || 'all')"
        />
      </Transition>
    </header>
    <main class="content">
      <router-view v-slot="{ Component, route: viewRoute }">
        <Transition name="fade" mode="out-in" appear>
          <component :is="Component" :key="isTaskPage ? viewRoute.path : 'preferences'" />
        </Transition>
      </router-view>
    </main>
    <WindowControls
      v-if="!systemTitleBar"
      class="window-controls"
      :is-maximized="isMaximized"
      :platform="currentPlatform"
      @close="requestClose"
      @maximize-toggled="onMaximizeToggled"
    />
    <footer class="content-footer">
      <Transition name="fade" mode="out-in" appear>
        <div v-if="!isTaskPage" id="preference-actions" key="preferences" :inert="isTaskPage">
          <PreferenceActionBar
            :is-dirty="activePreferenceActions?.isDirty ?? false"
            :is-valid="activePreferenceActions?.isValid ?? false"
            @save="activePreferenceActions?.save()"
            @discard="activePreferenceActions?.discard()"
          />
        </div>
        <div v-else key="tasks" class="task-pagination-control" :inert="!isTaskPage">
          <NPagination
            :page="taskPaginationPage"
            :page-size="taskPaginationPageSize"
            :page-count="taskPaginationPageCount"
            :page-sizes="taskPaginationPageSizes"
            size="small"
            :page-slot="compactNavigation ? 3 : 5"
            :simple="compactNavigation"
            :show-size-picker="!compactNavigation"
            @update:page="taskStore.setCurrentTaskPage"
            @update:page-size="taskStore.setTaskPageSize"
          />
        </div>
      </Transition>
      <Speedometer />
    </footer>
    <AboutPanel :show="showAbout" @close="showAbout = false" />
    <ExtensionPanel :show="showExtensions" @close="showExtensions = false" />
    <UpdateDialog ref="updateDialogRef" />
    <EngineRecoveryDialog />
    <TaskSelectionHost
      :blocked="
        taskStore.taskDetailVisible ||
        taskStore.taskDetailClosing ||
        showAbout ||
        showExtensions ||
        showExitDialog ||
        engineStore.isBusy
      "
    />

    <!-- Close action dialog: minimize-to-tray / quit / cancel -->
    <NModal
      :show="showExitDialog"
      preset="dialog"
      type="default"
      :title="t('app.close-action-title')"
      :closable="true"
      :mask-closable="true"
      style="width: 480px"
      transform-origin="center"
      @after-leave="onExitDialogAfterLeave"
      @update:show="
        (v: boolean) => {
          if (!v) handleExitCancel()
        }
      "
    >
      <span>{{ t('app.close-action-message') }}</span>
      <div class="remember-choice">
        <NCheckbox v-model:checked="rememberChoice">
          {{ t('app.remember-close-choice') }}
        </NCheckbox>
      </div>
      <template #action>
        <NButton class="exit-btn" @click="handleExitCancel">
          {{ t('app.cancel') }}
        </NButton>
        <NButton class="exit-btn" @click="handleMinimizeToTray">
          {{ t('app.minimize-to-tray') }}
        </NButton>
        <NButton class="exit-btn" type="primary" @click="handleExitConfirm">
          {{ t('app.quit-app') }}
        </NButton>
      </template>
    </NModal>

    <NModal
      :show="showShutdownCountdown"
      preset="dialog"
      type="warning"
      :title="t('app.shutdown-countdown-title')"
      :closable="false"
      :mask-closable="false"
      style="width: 480px"
      transform-origin="center"
      :positive-text="t('app.shutdown-skip-once')"
      :negative-text="t('app.shutdown-disable')"
      @positive-click="skipShutdownOnce"
      @negative-click="disableShutdownAndCancel"
    >
      <span>{{ t('app.shutdown-countdown-message', { seconds: shutdownCountdown }) }}</span>
      <NProgress
        type="line"
        :percentage="(shutdownCountdown / 60) * 100"
        :show-indicator="false"
        style="margin-top: 12px"
      />
    </NModal>
    <TorrentDropOverlay />
  </div>
</template>

<style scoped>
#container {
  display: grid;
  grid-template-columns: var(--sidebar-width) minmax(0, 1fr);
  grid-template-rows: 32px 56px minmax(0, 1fr) auto;
  transition: grid-template-columns var(--navigation-duration) var(--navigation-easing);
  height: 100vh;
  position: relative;
  overflow: hidden;
  background: var(--main-bg);
}
@supports (width: round(down, 100%, 2px)) {
  #container.pixel-aligned-scroll {
    grid-template-columns: round(nearest, var(--sidebar-width), var(--pixel-pair)) minmax(0, 1fr);
  }
}
.window-chrome {
  grid-column: 1 / -1;
  grid-row: 1;
  background: var(--main-bg);
}
.sidebar-heading {
  grid-column: 1;
  grid-row: 2;
  padding-inline: 15px;
  overflow: hidden;
  background: var(--sidebar-bg);
  /* Colours the title bar above the sidebar at the column's animated width;
     a gradient stop at --sidebar-width would jump ahead of the column. */
  box-shadow: 0 -32px 0 var(--sidebar-bg);
  transition: padding var(--navigation-duration) var(--navigation-easing);
}
.sidebar-heading,
.page-header {
  display: flex;
  align-items: center;
  gap: 12px;
  min-width: 0;
}
.sidebar-heading h2,
.page-header h1 {
  margin: 0;
  font-size: var(--font-size-lg);
  line-height: 24px;
  font-weight: 500;
}
.sidebar-brand {
  display: flex;
  align-items: center;
  gap: 10px;
  min-width: 0;
  user-select: none;
}
/* Clicks fall through to the heading, which drags the window. */
.sidebar-brand > * {
  pointer-events: none;
}
.sidebar-brand-mark {
  flex: none;
  display: block;
  width: 25px;
  height: 25px;
}
.sidebar-brand-name {
  overflow: clip visible;
  font-size: 19px;
  line-height: 25px;
  font-weight: 650;
  letter-spacing: -0.01em;
  text-overflow: ellipsis;
  white-space: nowrap;
  transition: opacity var(--navigation-duration) var(--navigation-easing);
}
.sidebar-slot {
  grid-column: 1;
  grid-row: 3 / 5;
  min-height: 0;
}
.page-header {
  grid-column: 2;
  grid-row: 2;
  margin-inline: var(--content-gutter);
  padding-bottom: 12px;
  align-items: flex-end;
  border-bottom: 2px solid var(--panel-border);
}
.page-title-slot {
  flex: 1;
  min-width: 0;
}
.page-header h1 {
  min-width: 0;
  overflow: clip visible;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.page-header :deep(.task-actions) {
  flex-shrink: 0;
}
.content {
  grid-column: 2;
  grid-row: 3;
  min-width: 0;
  min-height: 0;
  overflow: hidden;
}
.content-footer {
  container: footer / inline-size;
  min-height: 64px;
  grid-column: 2;
  grid-row: 4;
  display: grid;
  grid-template-columns: minmax(0, 1fr) auto;
  align-items: center;
  gap: 12px;
  min-width: 0;
  padding: 8px var(--content-gutter) 10px;
}
#preference-actions,
.task-pagination-control {
  grid-column: 1;
  grid-row: 1;
  min-width: 0;
}
#preference-actions {
  width: 100%;
}
.content-footer :deep(.speedometer) {
  grid-column: 2;
  grid-row: 1;
  margin-left: auto;
  flex-shrink: 0;
}
.window-controls {
  z-index: 100;
}
.task-pagination-control {
  justify-self: start;
  max-width: 100%;
  overflow-x: auto;
  min-width: 0;
  padding: 3px 6px;
  border: 1px solid var(--m3-outline-variant);
  border-radius: var(--radius-lg);
  background: var(--m3-surface-container);
}
/* The title and the task toolbar swap in place with the page's `fade`. */
.page-title-enter-active,
.page-accessory-enter-active {
  transition:
    opacity 0.2s cubic-bezier(0.2, 0, 0, 1),
    transform 0.2s cubic-bezier(0.2, 0, 0, 1);
}
.page-title-leave-active,
.page-accessory-leave-active {
  pointer-events: none;
  transition:
    opacity 0.15s cubic-bezier(0.3, 0, 0.8, 0.15),
    transform 0.15s cubic-bezier(0.3, 0, 0.8, 0.15);
}
/* The title swaps out-in, so the toolbar waits for the old title to leave. */
.page-accessory-enter-active {
  transition-delay: 0.15s;
}
.page-title-enter-from,
.page-title-leave-to,
.page-accessory-enter-from,
.page-accessory-leave-to {
  opacity: 0;
  transform: scale(0.98);
}
.page-title-enter-active,
.page-title-leave-active {
  transform-origin: left center;
}
.page-accessory-enter-active,
.page-accessory-leave-active {
  transform-origin: right center;
}

.exit-btn {
  min-width: 88px;
  padding: 0 20px;
}
.remember-choice {
  margin-top: 16px;
  margin-bottom: 8px;
  display: flex;
  justify-content: flex-start;
  font-size: var(--font-size-sm);
  opacity: 0.85;
}

/* Minimal progress bar during engine initialization / restart */
.engine-banner {
  position: fixed;
  top: 0;
  left: 0;
  right: 0;
  height: 2px;
  z-index: 200;
  overflow: hidden;
  pointer-events: none;
}
.engine-progress {
  position: absolute;
  top: 0;
  left: 0;
  height: 2px;
  width: 30%;
  background: linear-gradient(90deg, transparent, var(--m3-primary), transparent);
  animation: engine-indeterminate 1.5s cubic-bezier(0.4, 0, 0.2, 1) infinite;
  will-change: transform;
  contain: layout style paint;
}
@keyframes engine-indeterminate {
  0% {
    left: -30%;
  }
  100% {
    left: 100%;
  }
}

/* The compact rail keeps the mark, centred over its icons. */
#container.nav-compact {
  --sidebar-width: 76px;
}
.nav-compact .sidebar-heading {
  padding-inline: calc((var(--sidebar-width) - 25px) / 2);
}
.nav-compact .sidebar-brand-name {
  opacity: 0;
}
@media (max-width: 699px) {
  .page-header {
    gap: 8px;
  }
}
@media (prefers-reduced-motion: reduce) {
  .page-title-enter-active,
  .page-title-leave-active,
  .page-accessory-enter-active,
  .page-accessory-leave-active,
  #container,
  .sidebar-heading,
  .sidebar-brand-name {
    transition-duration: 1ms;
    transition-delay: 0s;
  }
}

.engine-slide-enter-active {
  transition:
    transform 0.25s cubic-bezier(0, 0, 0, 1),
    opacity 0.2s linear;
}
.engine-slide-leave-active {
  transition:
    transform 0.2s cubic-bezier(0.3, 0, 1, 1),
    opacity 0.15s linear;
}
.engine-slide-enter-from,
.engine-slide-leave-to {
  transform: translateY(-100%);
  opacity: 0;
}
</style>

/** @fileoverview Resolve the add dialog's save directory with the native download policy. */
import { computed, ref, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { logger } from '@shared/logger'
import type { AppConfig } from '@shared/types'

type SaveLocationPreferences = Pick<AppConfig, 'dir' | 'rememberSaveLocation' | 'lastSaveLocation'>

/** Resolve the dialog's default directory with the browser handoff's native policy. */
export function useSaveLocation(config: () => SaveLocationPreferences, active: () => boolean) {
  const directory = ref(config().dir)
  const resolving = ref(false)
  // A remembered choice bypasses classification even when its directory is unavailable.
  const remembering = computed(() => config().rememberSaveLocation && !!config().lastSaveLocation)

  watch(
    [active, () => config().dir, remembering, () => config().lastSaveLocation],
    async (_, __, onCleanup) => {
      let current = true
      onCleanup(() => {
        current = false
      })
      const prefs = config()
      directory.value = prefs.dir
      resolving.value = false
      if (!active() || !remembering.value) return

      resolving.value = true
      try {
        const resolved = await invoke<string>('resolve_save_location', {
          configuredDir: prefs.dir,
          rememberedDir: prefs.lastSaveLocation,
        })
        if (current) directory.value = resolved
      } catch (error) {
        logger.warn('SaveLocation.resolve', error)
      } finally {
        if (current) resolving.value = false
      }
    },
    { immediate: true },
  )

  return { directory, remembering, resolving }
}

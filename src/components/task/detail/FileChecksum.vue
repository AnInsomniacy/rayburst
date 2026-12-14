<script setup lang="ts">
/** @fileoverview Calculates the checksum of a finished file on request (#866). */
import { computed, ref, watch } from 'vue'
import { invoke } from '@tauri-apps/api/core'
import { NButton, NSelect } from 'naive-ui'
import { useI18n } from 'vue-i18n'
import type { Aria2Task } from '@shared/types'
import { resolveTaskFilePath } from '@/composables/useTaskPaths'
import { useAppMessage } from '@/composables/useAppMessage'
import { writeAppClipboardText } from '@shared/utils'
import { getErrorMessage } from '@shared/utils/errorMessage'
import { logger } from '@shared/logger'

type Algorithm = 'sha256' | 'sha512' | 'sha1' | 'md5'

const ALGORITHMS: { label: string; value: Algorithm }[] = [
  { label: 'SHA-256', value: 'sha256' },
  { label: 'SHA-512', value: 'sha512' },
  { label: 'SHA-1', value: 'sha1' },
  { label: 'MD5', value: 'md5' },
]

const props = defineProps<{ task: Aria2Task }>()
const { t } = useI18n()
const message = useAppMessage()

const algorithm = ref<Algorithm>('sha256')
const digest = ref('')
const busy = ref(false)
const error = ref('')
const path = computed(() => resolveTaskFilePath(props.task))

// A digest belongs to one file and algorithm.
watch([path, algorithm], () => {
  digest.value = ''
  error.value = ''
})

async function calculate() {
  if (!path.value || busy.value) return
  const file = path.value
  const chosen = algorithm.value
  busy.value = true
  error.value = ''
  try {
    const value = await invoke<string>('file_checksum', { path: file, algorithm: chosen })
    if (path.value === file && algorithm.value === chosen) digest.value = value
  } catch (cause) {
    logger.debug('FileChecksum', getErrorMessage(cause))
    error.value = t('task.checksum-failed')
  } finally {
    busy.value = false
  }
}

async function copy() {
  if (!digest.value) return
  try {
    await writeAppClipboardText(digest.value)
    message.success(t('preferences.copied-to-clipboard', { label: t('task.checksum') }))
  } catch (cause) {
    logger.debug('FileChecksum.copy', getErrorMessage(cause))
  }
}
</script>

<template>
  <div class="file-checksum">
    <div class="file-checksum-controls">
      <NSelect v-model:value="algorithm" :options="ALGORITHMS" size="small" class="file-checksum-algorithm" />
      <NButton size="small" :loading="busy" :disabled="!path" @click="calculate">{{
        t('task.checksum-calculate')
      }}</NButton>
    </div>
    <button v-if="digest" type="button" class="file-checksum-value" :title="t('about.click-to-copy')" @click="copy">
      {{ digest }}
    </button>
    <span v-if="error" role="alert" class="file-checksum-error">{{ error }}</span>
  </div>
</template>

<style scoped>
.file-checksum {
  display: grid;
  gap: 6px;
}
.file-checksum-controls {
  display: flex;
  gap: 8px;
  align-items: center;
}
.file-checksum-algorithm {
  width: 112px;
}
.file-checksum-value {
  padding: 0;
  border: 0;
  background: none;
  color: inherit;
  font-family: var(--font-family-mono, ui-monospace, monospace);
  font-size: 12px;
  text-align: left;
  overflow-wrap: anywhere;
  cursor: copy;
}
.file-checksum-error {
  color: var(--color-error);
}
</style>

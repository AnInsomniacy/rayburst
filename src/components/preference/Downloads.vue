<script setup lang="ts">
import { invoke } from '@tauri-apps/api/core'
/** @fileoverview Downloads preference tab: paths, speed and concurrency, retries, media, task actions, sharing, automation, cleanup. */
import { ref, computed, onMounted, watch } from 'vue'
import { speedUnitOptions as speedUnits } from '@shared/utils/format'
import { useI18n } from 'vue-i18n'
import { usePreferenceStore } from '@/stores/preference'
import { usePreferenceForm } from '@/composables/usePreferenceForm'
import { usePreferenceNumericValidation } from '@/composables/usePreferenceNumericValidation'
import { open as openDialog } from '@tauri-apps/plugin-dialog'
import { logger } from '@shared/logger'
import { getErrorMessage } from '@shared/utils/errorMessage'
import { resolveUserVisibleDownloadDir } from '@shared/utils/userVisibleDirectory'
import { buildSpeedLimitString, parseSpeedLimitValue, toggleSpeedLimit } from '@/composables/useSpeedLimiter'
import { changeGlobalOption, isEngineReady } from '@/api/aria2'
import { FILE_ALLOCATION_OPTIONS, INCOMPLETE_SUFFIX, SCHEDULE_DAY } from '@shared/constants'
import { useAppMessage } from '@/composables/useAppMessage'
import { usePlatform } from '@/composables/usePlatform'
import {
  buildDownloadsForm,
  buildDownloadsSystemConfig,
  getCompletedRecordRetentionSelectValue,
  recordDownloadsDirectory,
  resolveCompletedRecordRetentionDays,
  transformDownloadsForStore,
} from '@/composables/useDownloadsPreference'
import {
  NForm,
  NFormItem,
  NInput,
  NInputNumber,
  NSelect,
  NSwitch,
  NCheckbox,
  NButton,
  NDivider,
  NInputGroup,
  NText,
  NCollapseTransition,
  NIcon,
  NRadioButton,
  NRadioGroup,
} from 'naive-ui'
import PreferenceActionRegistration from './PreferenceActionRegistration.vue'
import PreferenceHintLabel from './PreferenceHintLabel.vue'
import DirectoryPopover from '@/components/common/DirectoryPopover.vue'
import FileCategoryManager from './FileCategoryManager.vue'
import { FolderOpenOutline } from '@vicons/ionicons5'

const { t } = useI18n()
const preferenceStore = usePreferenceStore()
const message = useAppMessage()
const { constraint, configFieldProps, fieldProps, areConfigFieldsValid } = usePreferenceNumericValidation()
const defaultDownloadDir = ref('')

// ── File timestamp strategy ─────────────────────────────────────────
const FILE_TS_DOWNLOAD = 'download'
const FILE_TS_SERVER = 'server'
const fileTimestampOptions = computed(() => [
  { label: t('preferences.file-timestamp-download'), value: FILE_TS_DOWNLOAD },
  { label: t('preferences.file-timestamp-server'), value: FILE_TS_SERVER },
])
const fileTimestampValue = computed(() => (form.value.remoteTime ? FILE_TS_SERVER : FILE_TS_DOWNLOAD))
function handleFileTimestampChange(val: string) {
  form.value.remoteTime = val === FILE_TS_SERVER
}

const fileDeletionModeOptions = computed(() => [
  { label: t('preferences.file-deletion-mode-trash'), value: 'trash' },
  { label: t('preferences.file-deletion-mode-permanent'), value: 'permanent' },
])

const skipConfirmationFileLabel = computed(() =>
  t(
    form.value.fileDeletionMode === 'permanent'
      ? 'preferences.delete-files-when-skip-confirm-permanent'
      : 'preferences.delete-files-when-skip-confirm-trash',
  ),
)

function buildForm() {
  return buildDownloadsForm(preferenceStore.config, defaultDownloadDir.value)
}

const { form, isDirty, handleSave, handleReset, resetSnapshot, patchSnapshot, commitInstant } = usePreferenceForm({
  buildForm,
  buildSystemConfig: buildDownloadsSystemConfig,
  transformForStore: (f) => transformDownloadsForStore(f, preferenceStore.config),
  beforeSave: async (f) => {
    try {
      await invoke('validate_file_categories', { categories: f.fileCategories, baseDir: f.dir })
      return true
    } catch (error) {
      message.error(getErrorMessage(error))
      return false
    }
  },
  afterSave: (f) => {
    recordDownloadsDirectory(f, preferenceStore.recordHistoryDirectory)
  },
})

// ── Speed limit ─────────────────────────────────────────────────────
const uploadSpeedValue = ref(0)
const uploadUnit = ref('K')
const downloadSpeedValue = ref(0)
const downloadUnit = ref('K')
const speedUnitOptions = computed(speedUnits)

const timeOptions = (() => {
  const opts: Array<{ label: string; value: string }> = []
  for (let h = 0; h < 24; h++) {
    for (const m of [0, 30]) {
      const hh = String(h).padStart(2, '0')
      const mm = String(m).padStart(2, '0')
      opts.push({ label: `${hh}:${mm}`, value: `${hh}:${mm}` })
    }
  }
  return opts
})()

const scheduleDayOptions = computed(() => [
  { label: t('preferences.schedule-days-everyday'), value: SCHEDULE_DAY.EVERY_DAY },
  { label: t('preferences.schedule-days-weekdays'), value: SCHEDULE_DAY.WEEKDAYS },
  { label: t('preferences.schedule-days-weekends'), value: SCHEDULE_DAY.WEEKENDS },
])

const { isWindows } = usePlatform()
const fileAllocationOptions = computed(() =>
  FILE_ALLOCATION_OPTIONS.filter((value) => !(isWindows.value && value === 'falloc')).map((value) => ({
    label: value,
    value,
  })),
)
// Not an age: finished downloads leave the list at once (#722).
const REMOVE_ON_COMPLETION = -2
const completedRecordRetentionOptions = computed(() => [
  { label: t('preferences.completed-record-retention-none'), value: REMOVE_ON_COMPLETION },
  { label: t('preferences.completed-record-retention-forever'), value: 0 },
  { label: t('preferences.completed-record-retention-1-day'), value: 1 },
  { label: t('preferences.completed-record-retention-1-week'), value: 7 },
  { label: t('preferences.completed-record-retention-6-months'), value: 180 },
  { label: t('preferences.completed-record-retention-1-year'), value: 365 },
  { label: t('preferences.completed-record-retention-custom'), value: -1 },
])
const completedRecordRetentionMode = ref(0)
const completedRecordRetentionSelectValue = computed<number>({
  get: () => (form.value.removeCompletedRecords ? REMOVE_ON_COMPLETION : completedRecordRetentionMode.value),
  set: (value) => {
    form.value.removeCompletedRecords = value === REMOVE_ON_COMPLETION
    if (value === REMOVE_ON_COMPLETION) return
    completedRecordRetentionMode.value = value
    form.value.completedRecordRetentionDays = resolveCompletedRecordRetentionDays(
      value,
      Number(form.value.completedRecordRetentionDays),
    )
  },
})
const numericFieldsValid = computed(
  () =>
    areConfigFieldsValid({
      maxConcurrentDownloads: form.value.maxConcurrentDownloads,
      streamMaxConnections: form.value.streamMaxConnections,
      maxTries: form.value.maxTries,
      retryWait: form.value.retryWait,
      shareRatio: form.value.shareRatio,
      shareTime: form.value.shareTime,
      completedRecordRetentionDays: form.value.completedRecordRetentionDays,
    }) &&
    (completedRecordRetentionSelectValue.value !== -1 ||
      !fieldProps(form.value.completedRecordRetentionDays, { min: 1, max: 3650, integer: true }).validationStatus),
)

function syncSpeedInputs() {
  const ul = parseSpeedLimitValue(form.value.maxOverallUploadLimit)
  if (ul.num !== uploadSpeedValue.value || (ul.num > 0 && ul.unit !== uploadUnit.value)) {
    uploadSpeedValue.value = ul.num
    uploadUnit.value = ul.unit
  }
  const dl = parseSpeedLimitValue(form.value.maxOverallDownloadLimit)
  if (dl.num !== downloadSpeedValue.value || (dl.num > 0 && dl.unit !== downloadUnit.value)) {
    downloadSpeedValue.value = dl.num
    downloadUnit.value = dl.unit
  }
}

function handleUploadUnitChange(val: string) {
  uploadUnit.value = val
  form.value.maxOverallUploadLimit = buildSpeedLimitString(uploadSpeedValue.value, val)
}
function handleDownloadUnitChange(val: string) {
  downloadUnit.value = val
  form.value.maxOverallDownloadLimit = buildSpeedLimitString(downloadSpeedValue.value, val)
}
function handleUploadValueChange(val: number | null) {
  const v = val || 0
  uploadSpeedValue.value = v
  form.value.maxOverallUploadLimit = buildSpeedLimitString(v, uploadUnit.value)
}
function handleDownloadValueChange(val: number | null) {
  const v = val || 0
  downloadSpeedValue.value = v
  form.value.maxOverallDownloadLimit = buildSpeedLimitString(v, downloadUnit.value)
}

// ── File categories ─────────────────────────────────────────────────
const showCategoryManager = ref(false)
const categorySummary = computed(() => {
  const categories = form.value.fileCategories
  const urlRuleCount = categories.reduce((total, category) => total + (category.urlPatterns?.length ?? 0), 0)
  return t('preferences.file-category-summary', { count: categories.length, url: urlRuleCount })
})
const categoryBaseDir = computed(() => form.value.dir || defaultDownloadDir.value)
async function handleCategoryManagerSave(categories: typeof form.value.fileCategories) {
  const saved = await commitInstant({ fileCategories: categories }, () =>
    preferenceStore.updateAndSave({ fileCategories: categories }),
  )
  if (!saved) message.error(t('preferences.save-fail-message'))
}
/** Argument placeholders, passed so translations show them verbatim. */
const POST_DOWNLOAD_PLACEHOLDERS = { file: '{file}', dir: '{dir}', name: '{name}' }
async function handleSelectPostDownloadProgram() {
  const selected = await openDialog({ directory: false, multiple: false })
  if (typeof selected === 'string') form.value.postDownloadProgram = selected
}
async function handleSelectDir() {
  const selected = await openDialog({ directory: true, multiple: false })
  if (typeof selected === 'string') form.value.dir = selected
}
function handleRecentDirSelect(dir: string) {
  form.value.dir = dir
}
// ── Speed limit toggle ──────────────────────────────────────────────
async function handleSpeedLimitToggle() {
  if (!isEngineReady()) return
  try {
    const result = await toggleSpeedLimit(preferenceStore.config, {
      changeGlobalOption,
      updateAndSave: (partial) => preferenceStore.updateAndSave(partial),
    })
    if (result === 'enabled') message.success(t('app.speedometer-limit-applied'))
    else if (result === 'disabled') message.success(t('app.speedometer-limit-removed'))
    else message.info(t('app.speedometer-needs-config-settings'))
  } catch (e) {
    logger.error('Downloads.speedLimitToggle', e)
  }
}

async function handleScheduleToggle(enabled: boolean) {
  try {
    const saved = await commitInstant({ speedScheduleEnabled: enabled }, () =>
      preferenceStore.updateAndSave({ speedScheduleEnabled: enabled }),
    )
    if (saved) message.success(t(enabled ? 'app.schedule-enabled' : 'app.schedule-disabled'))
    else message.error(t('preferences.save-fail-message'))
  } catch (e) {
    logger.error('Downloads.scheduleToggle', e)
  }
}

function loadForm() {
  Object.assign(form.value, buildForm())
  completedRecordRetentionMode.value = getCompletedRecordRetentionSelectValue(
    Number(form.value.completedRecordRetentionDays),
  )
  syncSpeedInputs()
}

// Keep numeric/unit inputs aligned with form resets and external updates (e.g. Speedometer popover).
watch(() => [form.value.maxOverallDownloadLimit, form.value.maxOverallUploadLimit], syncSpeedInputs)
watch(
  () => [preferenceStore.config.maxOverallDownloadLimit, preferenceStore.config.maxOverallUploadLimit],
  ([dl, ul]) => {
    if (isDirty.value) return
    const nextDl = String(dl ?? '0')
    const nextUl = String(ul ?? '0')
    if (form.value.maxOverallDownloadLimit === nextDl && form.value.maxOverallUploadLimit === nextUl) return
    form.value.maxOverallDownloadLimit = nextDl
    form.value.maxOverallUploadLimit = nextUl
    patchSnapshot({ maxOverallDownloadLimit: nextDl, maxOverallUploadLimit: nextUl })
  },
)

onMounted(async () => {
  try {
    const resolvedDir = await resolveUserVisibleDownloadDir({ configuredDir: preferenceStore.config.dir })
    defaultDownloadDir.value = resolvedDir.path
    logger.info('Downloads.downloadDir', `resolved source=${resolvedDir.source} fallback=${resolvedDir.usedFallback}`)
  } catch (e) {
    logger.debug('Downloads.downloadDir', e)
  }
  loadForm()
  resetSnapshot()
})
</script>

<template>
  <div class="preference-form-wrapper">
    <div class="preference-form-scroll">
      <NForm label-placement="left" label-align="left" label-width="260px" size="small" class="form-preference">
        <!-- Save location -->
        <NDivider title-placement="left">{{ t('preferences.download-path') }}</NDivider>
        <NFormItem :label="t('preferences.default-path')">
          <NInputGroup>
            <NInput v-model:value="form.dir" class="pref-control-full" />
            <NButton :title="t('app.choose-folder')" class="pref-icon-button" @click="handleSelectDir">
              <template #icon>
                <NIcon :size="16"><FolderOpenOutline /></NIcon>
              </template>
            </NButton>
            <DirectoryPopover @select="handleRecentDirSelect" />
          </NInputGroup>
        </NFormItem>
        <NFormItem :label="t('preferences.remember-save-location')">
          <NSwitch v-model:value="form.rememberSaveLocation" />
        </NFormItem>
        <NFormItem :label="t('preferences.file-timestamp')">
          <NSelect
            :value="fileTimestampValue"
            :options="fileTimestampOptions"
            class="pref-control-auto pref-control-file-timestamp"
            @update:value="handleFileTimestampChange"
          />
        </NFormItem>
        <NFormItem :label="t('preferences.file-allocation')">
          <NSelect v-model:value="form.fileAllocation" :options="fileAllocationOptions" class="pref-control-auto" />
        </NFormItem>
        <NFormItem>
          <template #label>
            <PreferenceHintLabel
              :label="t('preferences.incomplete-suffix')"
              :hint="t('preferences.incomplete-suffix-hint', { suffix: INCOMPLETE_SUFFIX })"
            />
          </template>
          <NSwitch
            :value="form.incompleteSuffix === INCOMPLETE_SUFFIX"
            @update:value="(on: boolean) => (form.incompleteSuffix = on ? INCOMPLETE_SUFFIX : '')"
          />
        </NFormItem>
        <NFormItem>
          <template #label>
            <PreferenceHintLabel
              :label="t('preferences.file-category-save')"
              :hint="t('preferences.file-category-auto-archive-hint')"
            />
          </template>
          <NSwitch v-model:value="form.fileCategoryEnabled" />
        </NFormItem>
        <NFormItem :show-label="false">
          <div class="file-category-summary-row">
            <div class="file-category-summary-text">
              <span>{{ categorySummary }}</span>
              <NText depth="3">{{ t('preferences.file-category-manager-hint') }}</NText>
            </div>
            <NButton size="small" @click="showCategoryManager = true">
              {{ t('preferences.file-category-manage') }}
            </NButton>
          </div>
        </NFormItem>

        <!-- Speed & concurrency -->
        <NDivider title-placement="left">{{ t('preferences.speed-and-concurrency') }}</NDivider>
        <NFormItem
          :label="t('preferences.max-concurrent-downloads')"
          v-bind="configFieldProps('maxConcurrentDownloads', form.maxConcurrentDownloads)"
        >
          <NInputNumber
            v-model:value="form.maxConcurrentDownloads"
            :min="constraint('maxConcurrentDownloads').min"
            :max="constraint('maxConcurrentDownloads').max"
            class="pref-number"
          />
        </NFormItem>
        <NFormItem
          :label="t('preferences.stream-max-connections')"
          v-bind="configFieldProps('streamMaxConnections', form.streamMaxConnections)"
        >
          <NInputNumber
            v-model:value="form.streamMaxConnections"
            :min="constraint('streamMaxConnections').min"
            :max="constraint('streamMaxConnections').max"
            class="pref-number"
          />
        </NFormItem>
        <NFormItem :label="t('app.speedometer-enable-limit')">
          <NSwitch :value="preferenceStore.config.speedLimitEnabled" @update:value="handleSpeedLimitToggle" />
        </NFormItem>
        <NFormItem>
          <template #label>
            <PreferenceHintLabel
              :label="t('preferences.speed-schedule-enabled')"
              :hint="t('preferences.schedule-hint')"
            />
          </template>
          <NSwitch :value="preferenceStore.config.speedScheduleEnabled" @update:value="handleScheduleToggle" />
        </NFormItem>
        <NCollapseTransition :show="preferenceStore.config.speedScheduleEnabled" class="collapse-indent">
          <Transition name="schedule-warn">
            <NFormItem v-if="!preferenceStore.config.speedLimitEnabled" :show-label="false">
              <NText depth="3" type="warning" class="pref-inline-note pref-inline-note--warning">
                {{ t('preferences.schedule-needs-limit') }}
              </NText>
            </NFormItem>
          </Transition>
          <NFormItem :label="t('preferences.schedule-from')">
            <NSelect v-model:value="form.speedScheduleFrom" :options="timeOptions" class="pref-control-auto" />
          </NFormItem>
          <NFormItem :label="t('preferences.schedule-to')">
            <NSelect v-model:value="form.speedScheduleTo" :options="timeOptions" class="pref-control-auto" />
          </NFormItem>
          <NFormItem :label="t('preferences.schedule-days')">
            <NSelect v-model:value="form.speedScheduleDays" :options="scheduleDayOptions" class="pref-control-auto" />
          </NFormItem>
        </NCollapseTransition>
        <div>
          <NFormItem :label="t('preferences.transfer-speed-upload')">
            <NInputGroup>
              <NInputNumber
                :value="uploadSpeedValue"
                :min="0"
                :max="65535"
                :step="1"
                class="pref-port"
                @update:value="handleUploadValueChange"
              />
              <NSelect
                :value="uploadUnit"
                :options="speedUnitOptions"
                class="pref-control-auto pref-control-compact"
                @update:value="handleUploadUnitChange"
              />
            </NInputGroup>
          </NFormItem>
          <NFormItem :label="t('preferences.transfer-speed-download')">
            <NInputGroup>
              <NInputNumber
                :value="downloadSpeedValue"
                :min="0"
                :max="65535"
                :step="1"
                class="pref-port"
                @update:value="handleDownloadValueChange"
              />
              <NSelect
                :value="downloadUnit"
                :options="speedUnitOptions"
                class="pref-control-auto pref-control-compact"
                @update:value="handleDownloadUnitChange"
              />
            </NInputGroup>
          </NFormItem>
        </div>

        <!-- Retry & File Options -->
        <NDivider title-placement="left">{{ t('preferences.retry-and-file-behavior') }}</NDivider>
        <NFormItem :label="t('preferences.max-tries')" v-bind="configFieldProps('maxTries', form.maxTries)">
          <NInputNumber
            v-model:value="form.maxTries"
            :min="constraint('maxTries').min"
            :max="constraint('maxTries').max"
            class="pref-number"
          />
          <NText depth="3" class="pref-inline-note">
            {{ t('preferences.max-tries-hint') }}
          </NText>
        </NFormItem>
        <NFormItem :label="t('preferences.retry-wait')" v-bind="configFieldProps('retryWait', form.retryWait)">
          <NInputNumber
            v-model:value="form.retryWait"
            :min="constraint('retryWait').min"
            :max="constraint('retryWait').max"
            class="pref-number"
          />
          <NText depth="3" class="pref-inline-note">{{ t('preferences.unit-seconds') }}</NText>
        </NFormItem>

        <!-- Media -->
        <NDivider title-placement="left">{{ t('preferences.media-downloads') }}</NDivider>
        <NFormItem :label="t('preferences.media-select-before-download')">
          <NSwitch v-model:value="form.mediaSelectBeforeDownload" />
        </NFormItem>
        <NFormItem :label="t('preferences.media-default-format')">
          <NSelect
            v-model:value="form.mediaDefaultFormat"
            :options="[
              { label: 'MP4', value: 'mp4' },
              { label: 'MKV', value: 'mkv' },
            ]"
            class="pref-control-auto"
          />
        </NFormItem>
        <!-- Task actions -->
        <NDivider title-placement="left">{{ t('preferences.task-actions-section') }}</NDivider>
        <NFormItem :label="t('preferences.new-task-show-downloading')">
          <NSwitch v-model:value="form.newTaskShowDownloading" />
        </NFormItem>
        <NFormItem :label="t('preferences.file-deletion-mode')">
          <NSelect v-model:value="form.fileDeletionMode" :options="fileDeletionModeOptions" class="pref-control-auto" />
        </NFormItem>
        <NFormItem :label="t('preferences.no-confirm-before-delete-task')">
          <NSwitch v-model:value="form.noConfirmBeforeDeleteTask" />
        </NFormItem>
        <NCollapseTransition :show="form.noConfirmBeforeDeleteTask">
          <NFormItem label=" ">
            <NCheckbox v-model:checked="form.deleteFilesWhenSkipConfirm">
              {{ skipConfirmationFileLabel }}
            </NCheckbox>
          </NFormItem>
        </NCollapseTransition>

        <!-- P2P sharing -->
        <NDivider title-placement="left">{{ t('preferences.p2p-sharing-section') }}</NDivider>
        <NFormItem :label="t('preferences.sharing-mode')">
          <NRadioGroup v-model:value="form.sharingMode" size="small">
            <NRadioButton value="stop-by-condition">
              {{ t('preferences.sharing-mode-stop-by-condition') }}
            </NRadioButton>
            <NRadioButton value="stop-when-done">{{ t('preferences.sharing-mode-stop-when-done') }}</NRadioButton>
            <NRadioButton value="manual-stop">{{ t('preferences.sharing-mode-manual-stop') }}</NRadioButton>
          </NRadioGroup>
        </NFormItem>
        <NCollapseTransition :show="form.sharingMode === 'stop-by-condition'" class="collapse-indent">
          <NFormItem :label="t('preferences.share-ratio')" v-bind="configFieldProps('shareRatio', form.shareRatio)">
            <NInputNumber
              v-model:value="form.shareRatio"
              :min="constraint('shareRatio').min"
              :max="constraint('shareRatio').max"
              :step="0.1"
              class="pref-number"
            />
          </NFormItem>
          <NFormItem
            :label="t('preferences.share-time') + ' (' + t('preferences.share-time-unit') + ')'"
            v-bind="configFieldProps('shareTime', form.shareTime)"
          >
            <NInputNumber
              v-model:value="form.shareTime"
              :min="constraint('shareTime').min"
              :max="constraint('shareTime').max"
              class="pref-number"
            />
          </NFormItem>
        </NCollapseTransition>
        <NCollapseTransition :show="form.sharingMode === 'stop-when-done'" class="collapse-indent">
          <NFormItem label=" ">
            <NText depth="3">{{ t('preferences.sharing-mode-stop-when-done-tips') }}</NText>
          </NFormItem>
        </NCollapseTransition>
        <NCollapseTransition :show="form.sharingMode === 'manual-stop'" class="collapse-indent">
          <NFormItem label=" ">
            <NText depth="3">{{ t('preferences.sharing-mode-manual-stop-tips') }}</NText>
          </NFormItem>
        </NCollapseTransition>
        <!-- Automation -->
        <NDivider title-placement="left">{{ t('preferences.automation-section') }}</NDivider>
        <NFormItem>
          <template #label>
            <PreferenceHintLabel
              :label="t('preferences.shutdown-when-complete')"
              :hint="t('preferences.shutdown-when-complete-tips')"
            />
          </template>
          <NSwitch v-model:value="form.shutdownWhenComplete" />
        </NFormItem>
        <NFormItem :label="t('preferences.keep-awake')">
          <NSwitch v-model:value="form.keepAwake" />
        </NFormItem>
        <NFormItem>
          <template #label>
            <PreferenceHintLabel
              :label="t('preferences.post-download-program')"
              :hint="t('preferences.post-download-program-hint', POST_DOWNLOAD_PLACEHOLDERS)"
            />
          </template>
          <NInputGroup>
            <NInput
              v-model:value="form.postDownloadProgram"
              clearable
              :placeholder="t('preferences.post-download-program-placeholder')"
            />
            <NButton :title="t('app.choose-file')" @click="handleSelectPostDownloadProgram">
              <template #icon>
                <NIcon><FolderOpenOutline /></NIcon>
              </template>
            </NButton>
          </NInputGroup>
        </NFormItem>
        <NCollapseTransition :show="!!form.postDownloadProgram.trim()">
          <NFormItem :label="t('preferences.post-download-arguments')">
            <NInput v-model:value="form.postDownloadArguments" placeholder='"{file}"' />
          </NFormItem>
        </NCollapseTransition>

        <!-- Auto Cleanup -->
        <NDivider title-placement="left">{{ t('preferences.auto-cleanup') }}</NDivider>
        <NFormItem :label="t('preferences.delete-torrent-after-complete')">
          <NSwitch v-model:value="form.deleteTorrentAfterComplete" />
        </NFormItem>
        <NFormItem :label="t('preferences.auto-delete-stale-records')">
          <NSwitch v-model:value="form.autoDeleteStaleRecords" />
        </NFormItem>
        <NFormItem :label="t('preferences.clear-completed-on-exit')">
          <NSwitch v-model:value="form.clearCompletedOnExit" />
        </NFormItem>
        <NFormItem :label="t('preferences.completed-record-retention')">
          <NSelect
            v-model:value="completedRecordRetentionSelectValue"
            :options="completedRecordRetentionOptions"
            class="pref-control-auto"
          />
        </NFormItem>
        <NCollapseTransition :show="completedRecordRetentionSelectValue === -1">
          <NFormItem
            :label="t('preferences.completed-record-retention-custom-days')"
            v-bind="fieldProps(form.completedRecordRetentionDays, { min: 1, max: 3650, integer: true })"
          >
            <NInputNumber v-model:value="form.completedRecordRetentionDays" :min="1" :max="3650" class="pref-number" />
            <NText depth="3" class="pref-inline-note">
              {{ t('preferences.completed-record-retention-days-unit') }}
            </NText>
          </NFormItem>
        </NCollapseTransition>
      </NForm>
    </div>
    <PreferenceActionRegistration
      :is-dirty="isDirty"
      :is-valid="numericFieldsValid"
      @save="handleSave"
      @discard="handleReset"
    />
    <FileCategoryManager
      v-model:show="showCategoryManager"
      :categories="form.fileCategories"
      :base-dir="categoryBaseDir"
      @save="handleCategoryManagerSave"
    />
  </div>
</template>

<style scoped>
.pref-control-compact {
  min-width: 80px;
}

.pref-control-file-timestamp {
  min-width: 200px;
}

.schedule-warn-enter-active,
.schedule-warn-leave-active {
  transition:
    opacity 0.25s cubic-bezier(0.2, 0, 0, 1),
    transform 0.25s cubic-bezier(0.2, 0, 0, 1),
    max-height 0.25s cubic-bezier(0.2, 0, 0, 1);
  overflow: hidden;
}
.schedule-warn-enter-from,
.schedule-warn-leave-to {
  opacity: 0;
  transform: translateY(-8px);
  max-height: 0;
}
.schedule-warn-enter-to,
.schedule-warn-leave-from {
  max-height: 60px;
}

.file-category-summary-row {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 8px;
  width: 100%;
  padding: 10px 12px;
  border: 1px solid var(--m3-outline-variant);
  border-radius: var(--radius-md);
  background: var(--m3-surface-container-low);
}

.file-category-summary-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
  font-size: var(--font-size-sm);
}
</style>

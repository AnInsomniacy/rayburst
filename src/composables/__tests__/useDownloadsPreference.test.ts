import { describe, expect, it } from 'vitest'
import { createDefaultAppConfig } from '@shared/utils/configHydration'
import { buildDownloadsForm, buildDownloadsSystemConfig, transformDownloadsForStore } from '../useDownloadsPreference'

describe('downloads preference contract', () => {
  it('owns the shared P2P lifecycle policy', () => {
    const form = {
      ...buildDownloadsForm(createDefaultAppConfig()),
      sharingMode: 'manual-stop' as const,
    }

    expect(buildDownloadsSystemConfig(form)).toMatchObject({
      'keep-sharing': 'true',
      'seed-ratio': '0',
      'seed-time': '',
    })
    const stored = transformDownloadsForStore(form)
    expect(stored.keepSharing).toBe(true)
    expect(stored).not.toHaveProperty('sharingMode')
  })

  // #606: a metered connection stops sharing as soon as the download is done.
  it('stops sharing a finished download at once when asked', () => {
    const form = {
      ...buildDownloadsForm(createDefaultAppConfig()),
      sharingMode: 'stop-when-done' as const,
    }

    expect(buildDownloadsSystemConfig(form)).toMatchObject({
      'keep-sharing': 'false',
      'seed-ratio': '0',
      'seed-time': '0',
    })
    const stored = transformDownloadsForStore(form)
    expect(stored.stopSharingWhenDone).toBe(true)
    expect(buildDownloadsForm({ ...createDefaultAppConfig(), ...stored }).sharingMode).toBe('stop-when-done')
  })

  it('owns disk allocation next to the save location', () => {
    const form = buildDownloadsForm({ ...createDefaultAppConfig(), fileAllocation: 'prealloc' })

    expect(form.fileAllocation).toBe('prealloc')
    expect(buildDownloadsSystemConfig(form)).toMatchObject({ 'file-allocation': 'prealloc' })
  })
})

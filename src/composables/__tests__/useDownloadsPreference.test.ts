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

  // #889: saving a new speed limit in Downloads must keep speedLimitEnabled
  // consistent with the engine so the limit survives restarts.
  it('enables speedLimitEnabled when saving a non-zero limit from disabled state', () => {
    const previous = {
      ...createDefaultAppConfig(),
      speedLimitEnabled: false,
      maxOverallDownloadLimit: '0',
      maxOverallUploadLimit: '0',
    }
    const form = {
      ...buildDownloadsForm(previous),
      maxOverallDownloadLimit: '500K',
    }

    const stored = transformDownloadsForStore(form, previous)
    expect(stored.maxOverallDownloadLimit).toBe('500K')
    expect(stored.speedLimitEnabled).toBe(true)
  })

  it('enables speedLimitEnabled when updating a stored limit while disabled', () => {
    const previous = {
      ...createDefaultAppConfig(),
      speedLimitEnabled: false,
      maxOverallDownloadLimit: '10M',
      maxOverallUploadLimit: '0',
    }
    const form = {
      ...buildDownloadsForm(previous),
      maxOverallDownloadLimit: '5M',
    }

    const stored = transformDownloadsForStore(form, previous)
    expect(stored.speedLimitEnabled).toBe(true)
  })

  it('enables speedLimitEnabled for fractional limits such as 1.5M', () => {
    const previous = {
      ...createDefaultAppConfig(),
      speedLimitEnabled: false,
      maxOverallDownloadLimit: '0',
      maxOverallUploadLimit: '0',
    }
    const form = {
      ...buildDownloadsForm(previous),
      maxOverallDownloadLimit: '1.5M',
    }

    const stored = transformDownloadsForStore(form, previous)
    expect(stored.speedLimitEnabled).toBe(true)
  })

  it('disables speedLimitEnabled when clearing both limits to zero', () => {
    const previous = {
      ...createDefaultAppConfig(),
      speedLimitEnabled: true,
      maxOverallDownloadLimit: '10M',
      maxOverallUploadLimit: '512K',
    }
    const form = {
      ...buildDownloadsForm(previous),
      maxOverallDownloadLimit: '0',
      maxOverallUploadLimit: '0',
    }

    const stored = transformDownloadsForStore(form, previous)
    expect(stored.speedLimitEnabled).toBe(false)
  })

  it('enables speedLimitEnabled when only the upload limit is set', () => {
    const previous = {
      ...createDefaultAppConfig(),
      speedLimitEnabled: false,
      maxOverallDownloadLimit: '0',
      maxOverallUploadLimit: '0',
    }
    const form = {
      ...buildDownloadsForm(previous),
      maxOverallUploadLimit: '512K',
    }

    const stored = transformDownloadsForStore(form, previous)
    expect(stored.speedLimitEnabled).toBe(true)
  })

  it('keeps speedLimitEnabled on when clearing download while upload stays limited', () => {
    const previous = {
      ...createDefaultAppConfig(),
      speedLimitEnabled: true,
      maxOverallDownloadLimit: '10M',
      maxOverallUploadLimit: '512K',
    }
    const form = {
      ...buildDownloadsForm(previous),
      maxOverallDownloadLimit: '0',
    }

    const stored = transformDownloadsForStore(form, previous)
    expect(stored.speedLimitEnabled).toBe(true)
  })

  it('preserves speedLimitEnabled when unrelated download settings are saved', () => {
    const previous = {
      ...createDefaultAppConfig(),
      speedLimitEnabled: false,
      maxOverallDownloadLimit: '10M',
      maxOverallUploadLimit: '0',
    }
    const form = {
      ...buildDownloadsForm(previous),
      dir: '/other-downloads',
    }

    const stored = transformDownloadsForStore(form, previous)
    expect(stored.speedLimitEnabled).toBe(false)
  })
})

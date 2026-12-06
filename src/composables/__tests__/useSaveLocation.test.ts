/** @fileoverview Regression tests for save-directory resolution across dialog and preference changes. */
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { effectScope, nextTick, ref } from 'vue'
import { flushPromises } from '@vue/test-utils'
import { invoke } from '@tauri-apps/api/core'
import { useSaveLocation } from '../useSaveLocation'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('@shared/logger', () => ({ logger: { warn: vi.fn() } }))

const scopes: ReturnType<typeof effectScope>[] = []
beforeEach(() => vi.mocked(invoke).mockReset())
afterEach(() => {
  for (const scope of scopes.splice(0)) scope.stop()
})

function setup() {
  const config = ref({ dir: '/downloads', rememberSaveLocation: true, lastSaveLocation: '/chosen' })
  const active = ref(true)
  const scope = effectScope()
  scopes.push(scope)
  const location = scope.run(() =>
    useSaveLocation(
      () => config.value,
      () => active.value,
    ),
  )!
  return { config, active, location }
}

function pendingDirectory() {
  let resolve!: (directory: string) => void
  const promise = new Promise<string>((settle) => {
    resolve = settle
  })
  return { promise, resolve }
}

describe('save location', () => {
  it('checks the remembered directory again on each opening and exposes its fallback', async () => {
    vi.mocked(invoke).mockResolvedValueOnce('/chosen').mockResolvedValueOnce('/downloads')
    const { active, location } = setup()
    expect(location.resolving.value).toBe(true)
    await flushPromises()
    expect(location.directory.value).toBe('/chosen')

    active.value = false
    await nextTick()
    active.value = true
    await flushPromises()
    expect(location.directory.value).toBe('/downloads')
    expect(location.remembering.value).toBe(true)
    expect(location.resolving.value).toBe(false)
  })

  it('ignores a directory check from an older preference or a closed dialog', async () => {
    const first = pendingDirectory()
    const second = pendingDirectory()
    vi.mocked(invoke).mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise)
    const { config, active, location } = setup()
    config.value.lastSaveLocation = '/new-choice'
    await nextTick()
    first.resolve('/chosen')
    await flushPromises()
    expect(location.directory.value).toBe('/downloads')
    expect(location.resolving.value).toBe(true)

    active.value = false
    await nextTick()
    second.resolve('/new-choice')
    await flushPromises()
    expect(location.directory.value).toBe('/downloads')
    expect(location.resolving.value).toBe(false)
  })

  it('uses the configured directory if resolving fails and releases submission', async () => {
    vi.mocked(invoke).mockRejectedValueOnce(new Error('IPC unavailable'))
    const { location } = setup()
    await flushPromises()
    expect(location.directory.value).toBe('/downloads')
    expect(location.resolving.value).toBe(false)
  })

  it('drops a pending remembered directory when remembering is disabled', async () => {
    const pending = pendingDirectory()
    vi.mocked(invoke).mockReturnValueOnce(pending.promise)
    const { config, location } = setup()
    config.value.rememberSaveLocation = false
    await nextTick()
    pending.resolve('/chosen')
    await flushPromises()
    expect(location.directory.value).toBe('/downloads')
    expect(location.remembering.value).toBe(false)
    expect(location.resolving.value).toBe(false)
  })
})

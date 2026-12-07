/** @fileoverview Single entry point for history maintenance runs.
 *
 * Startup registers the run; the main window asks for one when it regains
 * focus, which is when a user returns after deleting files (#860). Requests
 * while a run is in progress, or shortly after one, are ignored.
 */
const MIN_INTERVAL_MS = 5_000

let runner: (() => Promise<void>) | null = null
let running: Promise<void> | null = null
let lastStarted = 0

export function registerHistoryMaintenance(run: () => Promise<void>): void {
  runner = run
}

export function requestHistoryMaintenance(now = Date.now()): Promise<void> | null {
  if (!runner || running || now - lastStarted < MIN_INTERVAL_MS) return null
  lastStarted = now
  running = runner().finally(() => {
    running = null
  })
  return running
}

/** Test helper: forgets the registered run and its timing. */
export function resetHistoryMaintenance(): void {
  runner = null
  running = null
  lastStarted = 0
}

/**
 * @fileoverview Mapping of aria2 error codes to i18n keys for user-facing notifications.
 *
 * Source of truth: aria2 C++ enum `error_code::Value`
 * https://github.com/aria2/aria2/blob/master/src/error_code.h
 *
 * Codes 0 (FINISHED) and 31 (REMOVED/reserved) are intentionally excluded.
 * Unknown codes fall back to displaying the raw errorMessage (see describeTaskError).
 */
import type { I18nKey } from '@shared/i18nTypes'

export const ARIA2_ERROR_CODES: Record<string, I18nKey> = {
  '1': 'task.error-unknown',
  '2': 'task.error-timeout',
  '3': 'task.error-not-found',
  '4': 'task.error-max-file-not-found',
  '5': 'task.error-too-slow',
  '6': 'task.error-network',
  '7': 'task.error-unfinished',
  '8': 'task.error-resume-failed',
  '9': 'task.error-disk-full',
  '10': 'task.error-piece-length',
  '11': 'task.error-duplicate-file',
  '12': 'task.error-duplicate-torrent',
  '13': 'task.error-file-exists',
  '14': 'task.error-rename-failed',
  '15': 'task.error-file-open',
  '16': 'task.error-file-create',
  '17': 'task.error-io',
  '18': 'task.error-dir-create',
  '19': 'task.error-dns',
  '22': 'task.error-http-response',
  '23': 'task.error-too-many-redirects',
  '24': 'task.error-http-auth',
  '25': 'task.error-bencode-parse',
  '26': 'task.error-torrent-corrupt',
  '27': 'task.error-magnet-bad',
  '28': 'task.error-bad-option',
  '29': 'task.error-server-unavailable',
  '30': 'task.error-json-rpc-parse',
  '32': 'task.error-checksum',
}

/**
 * How Aria2 Next words an expired pre-signed link (rayburst#850). It has no
 * error code of its own, so the message is recognized by this prefix.
 */
const LINK_EXPIRED_PREFIX = 'The download link expired'

/** The user-facing text for a failed task. */
export function describeTaskError(
  task: { errorCode?: string; errorMessage?: string },
  t: (key: I18nKey) => string,
): string {
  const { errorCode: code, errorMessage: message } = task
  if (message?.startsWith(LINK_EXPIRED_PREFIX)) return t('task.error-link-expired')
  // "Unknown error" says less than the engine's own explanation, such as a
  // media stream that cannot be joined without re-encoding (#851).
  if (code === '1' && message) return message
  const key = code ? ARIA2_ERROR_CODES[code] : undefined
  return key ? t(key) : message || t('task.error-unknown')
}

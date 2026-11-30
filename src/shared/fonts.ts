/**
 * @fileoverview Interface font stacks by locale.
 *
 * Han characters have different standard glyphs in Japanese, Korean and
 * Traditional and Simplified Chinese, so the CJK fonts follow the interface
 * language (#857). Latin fonts lead so that Latin text and numbers look the
 * same in every language. Only macOS and Windows font names are listed:
 * Linux reaches the desktop font through `system-ui`, and fontconfig picks
 * the CJK fallback from the document language. `tokens.css` holds the
 * Simplified Chinese stack for the first paint.
 */

const LATIN = "'Monospaced Number', 'Chinese Quote', -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto"

const CJK: Readonly<Record<string, string>> = {
  ja: "'Hiragino Sans', 'Hiragino Kaku Gothic ProN', 'Yu Gothic UI', 'Meiryo UI'",
  ko: "'Apple SD Gothic Neo', 'Malgun Gothic'",
  'zh-TW': "'PingFang TC', 'Microsoft JhengHei UI', 'Microsoft JhengHei'",
}

/** Other locales show Han characters (file names, for example) in Simplified Chinese. */
const SIMPLIFIED_CHINESE = "'PingFang SC', 'Hiragino Sans GB', 'Microsoft YaHei'"

export function uiFontFamily(locale: string): string {
  return `${LATIN}, ${CJK[locale] ?? SIMPLIFIED_CHINESE}, system-ui, sans-serif`
}

/** Sets the document language and its font stack, for CSS and Naive UI alike. */
export function applyDocumentLocale(locale: string): void {
  if (typeof document === 'undefined') return
  const root = document.documentElement
  root.lang = locale
  root.style.setProperty('--font-family', uiFontFamily(locale))
}

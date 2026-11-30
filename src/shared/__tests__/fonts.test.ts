import { describe, expect, it } from 'vitest'
import { applyDocumentLocale, uiFontFamily } from '../fonts'

describe('uiFontFamily', () => {
  it('uses Japanese fonts for Japanese, not Simplified Chinese ones (#857)', () => {
    const stack = uiFontFamily('ja')
    expect(stack).toContain("'Hiragino Sans'")
    expect(stack).toContain("'Yu Gothic UI'")
    expect(stack).not.toContain('YaHei')
    expect(stack).not.toContain('PingFang SC')
  })

  it('keeps Latin fonts first and the system font last', () => {
    for (const locale of ['ja', 'ko', 'zh-TW', 'zh-CN', 'en-US']) {
      const stack = uiFontFamily(locale)
      expect(stack.startsWith("'Monospaced Number'")).toBe(true)
      expect(stack.endsWith('system-ui, sans-serif')).toBe(true)
    }
    expect(uiFontFamily('zh-TW')).toContain("'Microsoft JhengHei UI'")
    expect(uiFontFamily('en-US')).toContain("'Microsoft YaHei'")
  })
})

describe('applyDocumentLocale', () => {
  it('sets the document language and its font stack', () => {
    applyDocumentLocale('ja')
    expect(document.documentElement.lang).toBe('ja')
    expect(document.documentElement.style.getPropertyValue('--font-family')).toBe(uiFontFamily('ja'))
  })
})

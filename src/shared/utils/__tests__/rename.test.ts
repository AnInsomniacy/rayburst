/** @fileoverview Tests for file rename pattern utilities. */
import { describe, it, expect } from 'vitest'
import { getRuleString, buildRule, buildOuts, fillPlaceholders, hasNamePlaceholders } from '../rename'

describe('getRuleString', () => {
  it('extracts rule from parentheses', () => {
    expect(getRuleString('file_(01+1).txt')).toBe('01+1')
  })

  it('returns null for no parentheses', () => {
    expect(getRuleString('file.txt')).toBeNull()
  })

  it('handles empty parentheses', () => {
    expect(getRuleString('file_().txt')).toBe('')
  })
})

describe('buildRule', () => {
  it('builds rule with plus operator', () => {
    const rule = buildRule('01+1')
    expect(rule.init).toBe(1)
    expect(rule.step).toBe(1)
    expect(rule.len).toBe(2)
  })

  it('builds rule with minus operator', () => {
    const rule = buildRule('10-2')
    expect(rule.init).toBe(10)
    expect(rule.step).toBe(-2)
  })

  it('defaults to step 1 when no operator', () => {
    const rule = buildRule('5')
    expect(rule.init).toBe(1)
    expect(rule.step).toBe(1)
  })
})

describe('buildOuts', () => {
  it('returns empty array for empty uris', () => {
    expect(buildOuts([], 'file.txt')).toEqual([])
  })

  it('returns the out string for single URI', () => {
    expect(buildOuts(['http://a.com/f'], 'file.txt')).toEqual(['file.txt'])
  })

  it('builds numbered output filenames', () => {
    const uris = ['http://a.com/1', 'http://a.com/2', 'http://a.com/3']
    const result = buildOuts(uris, 'file_(01+1).txt')
    expect(result).toEqual(['file_01.txt', 'file_02.txt', 'file_03.txt'])
  })

  it('returns empty for multiple URIs without rule', () => {
    const uris = ['http://a.com/1', 'http://a.com/2']
    expect(buildOuts(uris, 'file.txt')).toEqual([])
  })

  it('handles decrement rule', () => {
    const uris = ['http://a.com/1', 'http://a.com/2']
    const result = buildOuts(uris, 'file_(10-1).txt')
    expect(result).toEqual(['file_10.txt', 'file_09.txt'])
  })

  it('names each file after its own link', () => {
    const uris = ['http://a.com/x/photo%20one.jpg', 'http://a.com/x/two.png?w=1']
    expect(buildOuts(uris, 'Tes-{name}.{ext}')).toEqual(['Tes-photo one.jpg', 'Tes-two.png'])
  })

  it('combines placeholders with a counter', () => {
    const uris = ['http://a.com/a.txt', 'http://a.com/b.txt']
    expect(buildOuts(uris, '{name}_(01+1).{ext}')).toEqual(['a_01.txt', 'b_02.txt'])
  })

  it('prefers the announced name', () => {
    const uris = ['http://a.com/get?id=1', 'http://a.com/get?id=2']
    const names: Record<string, string> = { [uris[0]]: 'report.pdf' }
    expect(buildOuts(uris, 'x-{name}.{ext}', (uri) => names[uri])).toEqual(['x-report.pdf', 'x-get'])
  })

  it('keeps an announced name to one file name', () => {
    expect(buildOuts(['http://a.com/get'], '{name}.{ext}', () => '../dir/a:b.txt')).toEqual(['a_b.txt'])
  })

  it('fills placeholders for a single link', () => {
    expect(buildOuts(['http://a.com/a.zip'], 'new-{name}.{ext}')).toEqual(['new-a.zip'])
  })
})

describe('fillPlaceholders', () => {
  it('fills the date and drops a dangling dot', () => {
    expect(fillPlaceholders('{DATE}_{name}.{ext}', 'readme', new Date(2026, 0, 5))).toBe('2026-01-05_readme')
  })

  it('detects placeholders', () => {
    expect(hasNamePlaceholders('{Name}.bin')).toBe(true)
    expect(hasNamePlaceholders('file_(01+1).txt')).toBe(false)
  })
})

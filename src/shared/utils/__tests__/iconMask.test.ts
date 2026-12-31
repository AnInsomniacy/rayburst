/** @fileoverview Verify independent pixel coverage and reuse of supersampled icon masks. */
import { expect, it, vi } from 'vitest'
import { averageAlpha, compensateStrokes, createIconMaskCache, hintStrokes } from '../iconMask'

it.each([
  [16, 1.16],
  [20, 1.45],
  [22.5, 1.55],
  [32, 2],
])('limits thin stroke compensation at %d device pixels', (pixels, expected) => {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  svg.innerHTML =
    '<path stroke="currentColor" stroke-width="32"/><path fill="currentColor"/><path stroke="currentColor" stroke-width="0"/>'
  compensateStrokes(svg, pixels)
  const [line, fill, hidden] = svg.children
  expect((Number(line.getAttribute('stroke-width')) * pixels) / 512).toBeCloseTo(expected)
  expect(fill.hasAttribute('stroke-width')).toBe(false)
  expect(hidden.getAttribute('stroke-width')).toBe('0')
})

it.each([
  [14, 1.015],
  [17.5, 1.125],
  [20, 1.25],
])('preserves small icon gaps at %d device pixels', (pixels, expected) => {
  const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  svg.innerHTML = '<path stroke="currentColor" stroke-width="32"/>'
  compensateStrokes(svg, pixels, 'compact')
  expect((Number(svg.firstElementChild?.getAttribute('stroke-width')) * pixels) / 512).toBeCloseTo(expected)
})

it.each(['horizontal', 'vertical'])(
  'concentrates a split %s stroke without losing coverage or closing gaps',
  (axis) => {
    const mask = new Uint8ClampedArray(8 * 8 * 4)
    const at = (x: number, y: number) => (axis === 'vertical' ? y * 8 + x : x * 8 + y) * 4 + 3
    for (let y = 1; y < 7; y++) {
      mask[at(2, y)] = 160
      mask[at(3, y)] = 160
      mask[at(5, y)] = 255
    }
    hintStrokes(mask, 8)
    for (let y = 1; y < 7; y++) {
      expect(mask[at(2, y)]).toBeGreaterThan(160)
      expect(mask[at(2, y)] + mask[at(3, y)]).toBe(320)
      expect(mask[at(4, y)]).toBe(0)
      expect(mask[at(5, y)]).toBe(255)
    }
  },
)

it('preserves diagonal strokes and filled areas', () => {
  const mask = new Uint8ClampedArray(12 * 12 * 4)
  for (let y = 0; y < 7; y++) {
    for (const x of [y, y + 1, 8, 9, 10]) mask[(y * 12 + x) * 4 + 3] = 160
  }
  const original = mask.slice()
  hintStrokes(mask, 12)
  expect(mask).toEqual(original)
})

it('averages each 4×4 alpha block without leaking adjacent samples or RGB', () => {
  const source = new Uint8ClampedArray(8 * 8 * 4)
  for (let y = 0; y < 8; y++) {
    for (let x = 0; x < 8; x++) {
      const offset = (y * 8 + x) * 4
      source[offset] = 255
      if ((y < 4 && x < 4) || y === 4 || (x >= 4 && y < 2)) source[offset + 3] = 255
    }
  }
  const output = new Uint8ClampedArray(16)
  averageAlpha(source, output, 2)
  expect([...output]).toEqual([0, 0, 0, 255, 0, 0, 0, 128, 0, 0, 0, 64, 0, 0, 0, 64])
})

it.each([0, 1, 2, 3])('aligns split strokes at subpixel phase %i while preserving their gaps', (phase) => {
  const source = new Uint8ClampedArray(24 * 24 * 4)
  for (let y = 4 + phase; y < 16 + phase; y++) {
    for (let x = 4 + phase; x < 16 + phase; x++) {
      if (x < 8 + phase || x >= 12 + phase || y < 8 + phase) source[(y * 24 + x) * 4 + 3] = 255
    }
  }
  const output = new Uint8ClampedArray(6 * 6 * 4)
  averageAlpha(source, output, 6)
  const offset = phase < 2 ? 1 : 2
  const coverage = (x: number, y: number) => output[((offset + y) * 6 + offset + x) * 4 + 3]
  expect([coverage(0, 1), coverage(1, 1), coverage(2, 1)]).toEqual([255, 0, 255])
  expect([coverage(1, -1), coverage(1, 0), coverage(1, 1)]).toEqual([0, 255, 0])
  expect(output.reduce((sum, value) => sum + value, 0)).toBe(7 * 255)
})

it('centers a 22.5px toolbar glyph on a pixel boundary without clipping edge strokes', () => {
  const source = new Uint8ClampedArray(92 * 92 * 4)
  const output = new Uint8ClampedArray(23 * 23 * 4)
  const row = (y: number) => output[(y * 23 + 10) * 4 + 3]
  for (let y = 43; y < 47; y++) {
    for (let x = 40; x < 44; x++) source[(y * 92 + x) * 4 + 3] = 255
  }
  averageAlpha(source, output, 22.5, 'toolbar')
  expect([row(10), row(11), row(12)]).toEqual([0, 128, 128])

  source[(89 * 92 + 40) * 4 + 3] = 255
  averageAlpha(source, output, 22.5, 'toolbar')
  expect(row(22)).toBe(16)
})

it('separates toolbar masks, shares identical requests and retries after decode failure', async () => {
  const mask = createIconMaskCache()
  const icon = () => document.createElementNS('http://www.w3.org/2000/svg', 'svg')
  const decode = vi.spyOn(HTMLImageElement.prototype, 'decode').mockRejectedValue(new Error('decode failed'))
  try {
    const first = mask(icon(), 22.5)
    expect(mask(icon(), 22.5)).toBe(first)
    const compact = mask(icon(), 22.5, 'compact')
    expect(compact).not.toBe(first)
    const toolbar = mask(icon(), 22.5, 'toolbar')
    expect(toolbar).not.toBe(first)
    expect(mask(icon(), 22.5, 'toolbar')).toBe(toolbar)
    await Promise.all([
      expect(first).rejects.toThrow('decode failed'),
      expect(toolbar).rejects.toThrow('decode failed'),
      expect(compact).rejects.toThrow('decode failed'),
      expect(mask(icon(), 18)).rejects.toThrow('decode failed'),
    ])
    await expect(mask(icon(), 22.5)).rejects.toThrow('decode failed')
    expect(decode).toHaveBeenCalledTimes(5)
  } finally {
    decode.mockRestore()
  }
})

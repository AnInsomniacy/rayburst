/** @fileoverview Rasterize monochrome icons at four samples per axis, caching alpha independently of color. */
const SCALE = 4
const CACHE_LIMIT = 256
type MaskMode = 'default' | 'toolbar' | 'compact'

// Score all four subpixel origins per axis in one pass. A stroke split across
// neighboring pixels has more partially covered pixels than an aligned stroke.
function bestOrigin(source: Uint8ClampedArray, size: number, vertical: boolean) {
  const width = size * SCALE
  const step = vertical ? width * 4 : 4
  const line = vertical ? 4 : width * 4
  const scores = new Float64Array(SCALE)
  const full = SCALE * 255
  for (let i = 0; i < width; i++) {
    const start = i * line + 3
    let sum = 0
    for (let j = 0; j < width + SCALE - 1; j++) {
      const alpha = j < width ? source[start + j * step] : 0
      // Preserve all ink when the artwork touches either edge.
      if (alpha && (j < SCALE / 2 || j >= width - SCALE / 2)) return 0
      sum += alpha
      if (j >= SCALE) sum -= source[start + (j - SCALE) * step]
      scores[(j + 1) % SCALE] += sum * (full - sum)
    }
  }
  let best = 0
  for (let i = 1; i < SCALE; i++) {
    if (scores[i] < scores[best] && scores[i] < scores[0] * 0.97) best = i
  }
  return best >= SCALE / 2 ? best - SCALE : best
}

// Snap the slot center consistently across glyphs, unless that would clip the bottom edge.
function toolbarOriginY(source: Uint8ClampedArray, pixels: number) {
  const center = pixels / 2
  const shift = Math.round((Math.ceil(center) - center) * SCALE)
  const stride = Math.ceil(pixels) * SCALE * 4
  for (let i = source.length - shift * stride + 3; i < source.length; i += 4) {
    if (source[i]) return 0
  }
  return -shift
}

export function averageAlpha(
  source: Uint8ClampedArray,
  output: Uint8ClampedArray,
  pixels: number,
  mode: MaskMode = 'default',
) {
  const size = Math.ceil(pixels)
  const dx = mode === 'toolbar' ? 0 : bestOrigin(source, size, false)
  const dy = mode === 'toolbar' ? toolbarOriginY(source, pixels) : bestOrigin(source, size, true)
  const width = size * SCALE
  for (let y = 0; y < size; y++) {
    for (let x = 0; x < size; x++) {
      let sum = 0
      for (let row = 0; row < SCALE; row++) {
        const sy = y * SCALE + row + dy
        if (sy < 0 || sy >= width) continue
        const start = x * SCALE + dx
        for (let sx = Math.max(0, start); sx < Math.min(width, start + SCALE); sx++) {
          sum += source[(sy * width + sx) * 4 + 3]
        }
      }
      output[(y * size + x) * 4 + 3] = sum / (SCALE * SCALE)
    }
  }
}

// A thin straight stroke can straddle two pixels even at the best whole-icon origin.
// Move coverage within that pair only, leaving gaps, junctions and curved edges alone.
export function hintStrokes(mask: Uint8ClampedArray, size: number) {
  const original = mask.slice()
  for (const vertical of [true, false]) {
    const across = vertical ? 4 : size * 4
    const along = vertical ? size * 4 : 4
    for (let line = 1; line < size - 2; line++) {
      const start = 3 + line * across
      let first = 0
      while (first < size) {
        const i = start + first * along
        const a = original[i]
        const b = original[i + across]
        if (Math.min(a, b) < 48 || Math.max(a, b) > 235 || a + b < 190 || a + b > 430) {
          first++
          continue
        }
        let end = first
        let balance = 0
        while (end < size) {
          const j = start + end * along
          if (original[j - across] > 12 || original[j + 2 * across] > 12) break
          if (Math.abs(original[j] - a) > 12 || Math.abs(original[j + across] - b) > 12) break
          balance += original[j] - original[j + across]
          end++
        }
        if (end - first >= 4) {
          const target = balance >= 0 ? 0 : across
          for (let k = first; k < end; k++) {
            const j = start + k * along
            const to = j + target
            const from = j + across - target
            const amount = Math.min(64, 255 - mask[to], mask[from])
            mask[to] += amount
            mask[from] -= amount
          }
        }
        first = Math.max(first + 1, end)
      }
    }
  }
}

export function compensateStrokes(vector: SVGSVGElement, pixels: number, mode: 'default' | 'compact' = 'default') {
  const unitsPerPixel = 512 / pixels
  // Dense glyphs need a clear gap between adjacent strokes even at fractional zoom.
  const limit = mode === 'compact' ? 1.125 : 1.55
  for (const path of vector.querySelectorAll('[stroke="currentColor"][stroke-width]')) {
    const width = Number(path.getAttribute('stroke-width')) / unitsPerPixel
    const extra = Math.min(0.2, width * 0.16, limit - width)
    if (extra > 0) path.setAttribute('stroke-width', String((width + extra) * unitsPerPixel))
  }
}

async function rasterize(svg: SVGSVGElement, pixels: number, mode: MaskMode): Promise<string> {
  const size = Math.ceil(pixels)
  const image = new Image()
  const vector = svg.cloneNode(true)
  if (!(vector instanceof SVGSVGElement)) throw new Error('Expected an SVG icon')
  const hint = mode !== 'toolbar' && svg.querySelector('[stroke]:not([stroke="none"])') !== null
  if (hint) compensateStrokes(vector, pixels, mode)
  vector.setAttribute('width', String(pixels * SCALE))
  vector.setAttribute('height', String(pixels * SCALE))
  const xml = new XMLSerializer().serializeToString(vector)
  image.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(xml)}`
  await image.decode()

  const canvas = document.createElement('canvas')
  canvas.width = canvas.height = size * SCALE
  const context = canvas.getContext('2d', { willReadFrequently: true })
  if (!context) throw new Error('Canvas 2D unavailable')
  context.drawImage(image, 0, 0, pixels * SCALE, pixels * SCALE)
  const source = context.getImageData(0, 0, canvas.width, canvas.height)
  canvas.width = canvas.height = size
  const mask = context.createImageData(size, size)
  averageAlpha(source.data, mask.data, pixels, mode)
  if (hint) hintStrokes(mask.data, size)
  context.putImageData(mask, 0, 0)
  return canvas.toDataURL()
}

export function createIconMaskCache() {
  const cache = new Map<string, Promise<string>>()
  return (svg: SVGSVGElement, pixels: number, mode: MaskMode = 'default') => {
    const key = `${mode}:${pixels}:${svg.outerHTML}`
    let result = cache.get(key)
    if (result) cache.delete(key)
    else {
      result = rasterize(svg, pixels, mode).catch((error: unknown) => {
        if (cache.get(key) === result) cache.delete(key)
        throw error
      })
    }
    cache.set(key, result)
    if (cache.size > CACHE_LIMIT) {
      const oldest = cache.keys().next()
      if (!oldest.done) cache.delete(oldest.value)
    }
    return result
  }
}

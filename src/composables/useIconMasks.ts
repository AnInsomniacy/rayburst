/** @fileoverview Linux WebKitGTK small-icon antialiasing for static monochrome Ionicons. */
import { onMounted, onScopeDispose, watch } from 'vue'
import { useDevicePixelRatio } from '@vueuse/core'
import { logger } from '@shared/logger'
import { createIconMaskCache } from '@shared/utils/iconMask'
import { usePlatform } from './usePlatform'

const selector = 'i.n-icon:not([data-native-icon])'

export function useIconMasks() {
  if (!usePlatform().isLinux.value) return
  const { pixelRatio } = useDevicePixelRatio()
  const getMask = createIconMaskCache()
  const pending = new WeakMap<HTMLElement, symbol>()

  function clear(icon: HTMLElement) {
    pending.delete(icon)
    icon.removeAttribute('data-sampled')
    icon.style.removeProperty('--icon-mask')
    icon.style.removeProperty('--icon-mask-size')
  }

  function render(icon: HTMLElement, width: number) {
    const svg = icon.firstElementChild
    const ratio = pixelRatio.value
    const pixels = width * ratio
    if (!(svg instanceof SVGSVGElement) || svg.getAttribute('viewBox') !== '0 0 512 512' || pixels < 1 || pixels > 96) {
      clear(icon)
      return
    }
    const request = Symbol()
    pending.set(icon, request)
    getMask(svg, pixels)
      .then((mask) => {
        if (pending.get(icon) !== request || icon.firstElementChild !== svg || !icon.isConnected) return
        icon.style.setProperty('--icon-mask', `url(${mask})`)
        icon.style.setProperty('--icon-mask-size', `${Math.ceil(pixels) / ratio}px`)
        icon.setAttribute('data-sampled', '')
      })
      .catch((error: unknown) => {
        if (pending.get(icon) !== request) return
        clear(icon)
        logger.debug('IconMask.render', error)
      })
  }

  const sizes = new ResizeObserver((entries) => {
    for (const { target, contentRect } of entries) {
      if (target instanceof HTMLElement) render(target, contentRect.width)
    }
  })
  function track(icon: Element) {
    if (!(icon instanceof HTMLElement)) return
    sizes.unobserve(icon)
    clear(icon)
    if (icon.isConnected) sizes.observe(icon)
  }
  function scan(node: Node) {
    if (!(node instanceof Element)) return
    if (node.matches(selector)) track(node)
    else node.querySelectorAll(selector).forEach(track)
  }
  const changes = new MutationObserver((records) => {
    for (const { target, addedNodes, removedNodes } of records) {
      if (target instanceof Element && target.matches(selector)) track(target)
      else {
        addedNodes.forEach(scan)
        removedNodes.forEach(scan)
      }
    }
  })
  onMounted(() => {
    scan(document.body)
    changes.observe(document.body, { childList: true, subtree: true })
  })
  watch(pixelRatio, () => scan(document.body))
  onScopeDispose(() => {
    changes.disconnect()
    sizes.disconnect()
    document.querySelectorAll<HTMLElement>(selector).forEach(clear)
  })
}

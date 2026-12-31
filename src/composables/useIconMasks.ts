/** @fileoverview Linux WebKitGTK antialiasing for monochrome Ionicons and Naive UI status icons. */
import { onMounted, onScopeDispose, watch } from 'vue'
import { useDevicePixelRatio, useEventListener } from '@vueuse/core'
import { logger } from '@shared/logger'
import { createIconMaskCache } from '@shared/utils/iconMask'
import { usePlatform } from './usePlatform'

const selector = [
  'i.n-icon:not([data-native-icon])',
  '.n-message__icon:not(.n-message__icon--loading-type) > i.n-base-icon',
  '.n-alert__icon > i.n-base-icon',
  'i.n-base-icon.n-dialog__icon',
].join(', ')
const statusViewBoxes = new Set(['0 0 48 48', '0 0 28 28', '0 0 24 24'])

function iconMaskMode(icon: HTMLElement, pixels: number) {
  if (icon.closest('.task-actions')) return 'toolbar'
  if (icon.closest('.sidebar-item, .task-item-actions')) return pixels < 18 ? 'compact' : 'toolbar'
  if (icon.closest('.compact-status, .status-tag, .pref-icon-button, .pref-action-button')) return 'compact'
  if (icon.closest('.n-button')?.closest('.preference-view, #preference-actions')) return 'compact'
  return 'default'
}

export function useIconMasks() {
  if (!usePlatform().isLinux.value) return
  const { pixelRatio } = useDevicePixelRatio()
  let currentRatio = window.devicePixelRatio || 1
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
    const ratio = currentRatio
    const pixels = width * ratio
    const viewBox = svg?.getAttribute('viewBox') ?? ''
    const supported = icon.classList.contains('n-base-icon') ? statusViewBoxes.has(viewBox) : viewBox === '0 0 512 512'
    if (!(svg instanceof SVGSVGElement) || !supported || pixels < 1 || pixels > 96) {
      clear(icon)
      return
    }
    const request = Symbol()
    pending.set(icon, request)
    const mode = iconMaskMode(icon, pixels)
    getMask(svg, pixels, mode)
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
  // WebKitGTK can resize the viewport on zoom without firing a resolution media query.
  function syncScale() {
    const ratio = window.devicePixelRatio || 1
    if (ratio === currentRatio) return
    currentRatio = ratio
    scan(document.body)
  }
  watch(pixelRatio, syncScale)
  useEventListener(window, 'resize', syncScale)
  onScopeDispose(() => {
    changes.disconnect()
    sizes.disconnect()
    document.querySelectorAll<HTMLElement>(selector).forEach(clear)
  })
}

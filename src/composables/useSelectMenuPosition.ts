/** @fileoverview Position Linux select popups and tooltips without resampling text on a translated layer. */
import { onScopeDispose } from 'vue'
import { usePlatform } from './usePlatform'

function supportsAlignment(follower: HTMLElement) {
  return follower.firstElementChild?.matches('.n-select-menu, .n-tooltip')
}

function alignPopup(follower: HTMLElement) {
  if (!follower.style.transform || !follower.isConnected || !supportsAlignment(follower)) return

  // Resolve vueuc's percentage translations (including upward flips) before replacing them.
  const transform = getComputedStyle(follower).transform
  if (!transform.startsWith('matrix(')) return
  const { a, b, c, d, e, f } = new DOMMatrixReadOnly(transform)
  if (a !== 1 || b !== 0 || c !== 0 || d !== 1) return

  const scale = window.devicePixelRatio || 1
  follower.style.left = `${Math.round(e * scale) / scale}px`
  follower.style.top = `${Math.round(f * scale) / scale}px`
  follower.style.transform = ''
}

export function useSelectMenuPosition() {
  if (!usePlatform().isLinux.value) return

  // Observe only new body-level teleports and their positioning styles, not the task list subtree.
  const observer = new MutationObserver((records) => {
    const popups = new Set<HTMLElement>()
    for (const record of records) {
      if (record.type === 'attributes' && record.target instanceof HTMLElement) popups.add(record.target)
      for (const node of record.addedNodes) {
        if (!(node instanceof HTMLElement) || !node.classList.contains('v-binder-follower-container')) continue
        const follower = node.firstElementChild
        if (!(follower instanceof HTMLElement) || !follower.classList.contains('v-binder-follower-content')) continue
        if (!supportsAlignment(follower)) continue
        observer.observe(follower, { attributes: true, attributeFilter: ['style'] })
        popups.add(follower)
      }
    }
    popups.forEach(alignPopup)
  })
  observer.observe(document.body, { childList: true })
  onScopeDispose(() => observer.disconnect())
}

/** @fileoverview Position Linux select menus without resampling text on a translated layer. */
import { onScopeDispose } from 'vue'
import { usePlatform } from './usePlatform'

function alignMenu(follower: HTMLElement) {
  if (
    !follower.style.transform ||
    !follower.isConnected ||
    !follower.firstElementChild?.classList.contains('n-select-menu')
  )
    return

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
    const menus = new Set<HTMLElement>()
    for (const record of records) {
      if (record.type === 'attributes' && record.target instanceof HTMLElement) menus.add(record.target)
      for (const node of record.addedNodes) {
        if (!(node instanceof HTMLElement) || !node.classList.contains('v-binder-follower-container')) continue
        const follower = node.firstElementChild
        if (!(follower instanceof HTMLElement) || !follower.classList.contains('v-binder-follower-content')) continue
        if (!follower.firstElementChild?.classList.contains('n-select-menu')) continue
        observer.observe(follower, { attributes: true, attributeFilter: ['style'] })
        menus.add(follower)
      }
    }
    menus.forEach(alignMenu)
  })
  observer.observe(document.body, { childList: true })
  onScopeDispose(() => observer.disconnect())
}

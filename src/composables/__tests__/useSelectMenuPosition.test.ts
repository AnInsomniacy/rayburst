/** @fileoverview Linux select menu and tooltip positioning after vueuc resolves popup placement. */
import { effectScope } from 'vue'
import { expect, it, vi } from 'vitest'
import { useSelectMenuPosition } from '../useSelectMenuPosition'

vi.mock('../usePlatform', () => ({ usePlatform: () => ({ isLinux: { value: true } }) }))

it.each(['n-base-select-menu n-select-menu', 'n-popover n-popover-shared n-tooltip'])(
  'snaps %s on open and reposition without affecting other popups',
  async (className) => {
    vi.stubGlobal('devicePixelRatio', 1.25)
    const scope = effectScope()
    scope.run(useSelectMenuPosition)
    const container = document.createElement('div')
    container.className = 'v-binder-follower-container'
    const follower = container.appendChild(document.createElement('div'))
    follower.className = 'v-binder-follower-content'
    const menu = follower.appendChild(document.createElement('div'))
    menu.className = className
    follower.style.transform = 'matrix(1, 0, 0, 1, 30, 16.2)'
    document.body.append(container)
    try {
      await vi.waitFor(() => expect(follower.style.transform).toBe(''))
      expect(follower.style.left).toBe('30.4px')
      expect(follower.style.top).toBe('16px')

      follower.style.transform = 'matrix(1, 0, 0, 1, 30, 340.6)'
      await vi.waitFor(() => expect(follower.style.top).toBe('340.8px'))
      menu.className = 'n-popover'
      follower.style.transform = 'matrix(1, 0, 0, 1, 5, 10)'
      await new Promise((resolve) => setTimeout(resolve, 0))
      expect(follower.style.transform).toBe('matrix(1, 0, 0, 1, 5, 10)')
    } finally {
      scope.stop()
      container.remove()
      vi.unstubAllGlobals()
    }
  },
)

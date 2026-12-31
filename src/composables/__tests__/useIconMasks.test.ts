import { mount } from '@vue/test-utils'
import { NAlert, NDialog, NMessageProvider, useMessage } from 'naive-ui'
import { defineComponent, h, onMounted } from 'vue'
import { expect, it, vi } from 'vitest'
import { useIconMasks } from '../useIconMasks'

vi.mock('../usePlatform', () => ({ usePlatform: () => ({ isLinux: { value: true } }) }))
vi.mock('@shared/utils/iconMask', () => ({ createIconMaskCache: () => async () => 'data:image/png;base64,AA==' }))

it('samples Naive UI status icons while leaving the loading animation live', async () => {
  class IconResizeObserver extends ResizeObserver {
    constructor(private readonly notify: ResizeObserverCallback) {
      super(notify)
    }
    override observe(target: Element) {
      const contentRect = new DOMRect(0, 0, 20, 20)
      this.notify([{ target, contentRect, borderBoxSize: [], contentBoxSize: [], devicePixelContentBoxSize: [] }], this)
    }
  }
  vi.stubGlobal('ResizeObserver', IconResizeObserver)
  const messages = defineComponent({
    setup() {
      useIconMasks()
      const message = useMessage()
      onMounted(() => {
        message.success('Saved', { duration: 0 })
        message.loading('Loading', { duration: 0 })
      })
      return () => [h(NAlert, { type: 'info' }), h(NDialog, { type: 'error' })]
    },
  })
  const wrapper = mount(NMessageProvider, {
    attachTo: document.body,
    slots: { default: () => h(messages) },
    global: { stubs: { transition: false } },
  })
  try {
    await vi.waitFor(() => {
      for (const selector of ['.n-message__icon--success-type', '.n-alert__icon', '.n-dialog']) {
        expect(document.querySelector(`${selector} .n-base-icon[data-sampled] > svg`)).toBeTruthy()
      }
    })
    const loading = document.querySelector('.n-message__icon--loading-type .n-base-icon')
    expect(loading).toBeTruthy()
    expect(loading?.hasAttribute('data-sampled')).toBe(false)

    const icon = document.querySelector<HTMLElement>('.n-message__icon--success-type .n-base-icon')
    vi.stubGlobal('devicePixelRatio', 1.125)
    window.dispatchEvent(new Event('resize'))
    await vi.waitFor(() => expect(icon?.style.getPropertyValue('--icon-mask-size')).toBe(`${23 / 1.125}px`))
  } finally {
    wrapper.unmount()
    vi.unstubAllGlobals()
  }
})

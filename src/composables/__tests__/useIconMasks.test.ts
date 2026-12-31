import { mount } from '@vue/test-utils'
import { NAlert, NDialog, NMessageProvider, useMessage } from 'naive-ui'
import { defineComponent, h, onMounted } from 'vue'
import { expect, it, vi } from 'vitest'
import { useIconMasks } from '../useIconMasks'

vi.mock('../usePlatform', () => ({ usePlatform: () => ({ isLinux: { value: true } }) }))
const getMask = vi.hoisted(() => vi.fn(async () => 'data:image/png;base64,AA=='))
vi.mock('@shared/utils/iconMask', () => ({ createIconMaskCache: () => getMask }))

function mockIconSizes() {
  class IconResizeObserver extends ResizeObserver {
    constructor(private readonly notify: ResizeObserverCallback) {
      super(notify)
    }
    override observe(target: Element) {
      const size = Number(target.getAttribute('data-size') ?? 20)
      const contentRect = new DOMRect(0, 0, size, size)
      this.notify([{ target, contentRect, borderBoxSize: [], contentBoxSize: [], devicePixelContentBoxSize: [] }], this)
    }
  }
  vi.stubGlobal('ResizeObserver', IconResizeObserver)
}

it('selects sampling by icon context and rechecks small strokes when zoom changes', async () => {
  mockIconSizes()
  getMask.mockClear()
  vi.stubGlobal('devicePixelRatio', 1.25)
  const fixture = defineComponent({
    setup() {
      useIconMasks()
      const icon = (size: number) =>
        h('i', { class: 'n-icon', 'data-size': size }, h('svg', { viewBox: '0 0 512 512' }))
      return () =>
        h('div', [
          h('div', { class: 'sidebar-item' }, icon(18)),
          h('div', { class: 'task-item-actions' }, icon(16)),
          h('div', { class: 'preference-view' }, [h('button', { class: 'n-button' }, icon(14)), icon(14)]),
          h('span', { class: 'compact-status' }, icon(12)),
        ])
    },
  })
  const wrapper = mount(fixture, { attachTo: document.body })
  try {
    const [sidebar, action, setting, standalone, status] = wrapper.findAll('svg').map((node) => node.element)
    expect(getMask).toHaveBeenCalledWith(sidebar, 22.5, 'toolbar')
    expect(getMask).toHaveBeenCalledWith(action, 20, 'toolbar')
    expect(getMask).toHaveBeenCalledWith(setting, 17.5, 'compact')
    expect(getMask).toHaveBeenCalledWith(standalone, 17.5, 'default')
    expect(getMask).toHaveBeenCalledWith(status, 15, 'compact')
    vi.stubGlobal('devicePixelRatio', 1)
    window.dispatchEvent(new Event('resize'))
    await vi.waitFor(() => expect(getMask).toHaveBeenCalledWith(action, 16, 'compact'))
  } finally {
    wrapper.unmount()
    vi.unstubAllGlobals()
  }
})

it('samples Naive UI status icons while leaving the loading animation live', async () => {
  mockIconSizes()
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

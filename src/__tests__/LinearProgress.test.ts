/** @fileoverview Regression coverage for progress rendering at fractional display scales. */
import { expect, it, vi } from 'vitest'
import { mount } from '@vue/test-utils'
import LinearProgress from '@/components/common/LinearProgress.vue'

it('keeps the fill and track on one surface through updates, completion and reset', async () => {
  const wrapper = mount(LinearProgress, { props: { percentage: 0 } })
  try {
    const bar = wrapper.get<HTMLElement>('[role="progressbar"]').element
    expect(bar.style.backgroundPosition).toBe('100% 0px')

    await wrapper.setProps({ percentage: 25 })
    expect(bar.childElementCount).toBe(0)
    expect(bar.style.backgroundPosition).toBe('75% 0px')

    await wrapper.setProps({ percentage: 100, color: 'green' })
    expect(bar.childElementCount).toBe(0)
    expect(bar.style.backgroundPosition).toBe('0% 0px')
    expect(bar.style.color).toBe('green')
    expect(bar.getAttribute('aria-valuenow')).toBe('100')

    await wrapper.setProps({ percentage: 0 })
    expect(bar.style.backgroundPosition).toBe('100% 0px')
  } finally {
    wrapper.unmount()
  }
})

it.each([
  [1.1, 6, 7],
  [1.25, 5, 6],
  [1.25, 6, 8],
  [2, 10, 20],
])('snaps a %dx scaled bar of height %d to %d device pixels', (ratio, height, pixels) => {
  vi.stubGlobal('devicePixelRatio', ratio)
  const wrapper = mount(LinearProgress, { props: { height, percentage: 50 } })
  try {
    const bar = wrapper.get<HTMLElement>('[role="progressbar"]').element
    expect(parseFloat(bar.style.height) * ratio).toBeCloseTo(pixels)
  } finally {
    wrapper.unmount()
    vi.unstubAllGlobals()
  }
})

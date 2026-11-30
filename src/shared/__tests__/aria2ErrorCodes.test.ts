import { describe, expect, it } from 'vitest'
import { describeTaskError } from '../aria2ErrorCodes'

const t = (key: string) => `t:${key}`

describe('describeTaskError', () => {
  it('names an expired signed link, whatever its code (#850)', () => {
    const task = {
      errorCode: '22',
      errorMessage: 'The download link expired at 2026-11-25 12:30:48 UTC; add a new link',
    }
    expect(describeTaskError(task, t)).toBe('t:task.error-link-expired')
  })

  it("shows the engine's explanation instead of an unknown error (#851)", () => {
    const task = { errorCode: '1', errorMessage: 'The stream switches to another codec' }
    expect(describeTaskError(task, t)).toBe('The stream switches to another codec')
    expect(describeTaskError({ errorCode: '1' }, t)).toBe('t:task.error-unknown')
  })

  it('maps known codes and falls back to the message', () => {
    expect(describeTaskError({ errorCode: '6', errorMessage: 'Timeout' }, t)).toBe('t:task.error-network')
    expect(describeTaskError({ errorCode: '99', errorMessage: 'Odd' }, t)).toBe('Odd')
    expect(describeTaskError({}, t)).toBe('t:task.error-unknown')
  })
})

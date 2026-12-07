/** @fileoverview File rename pattern utilities. */
import { extractDecodedFilename, safeFilename } from './batchHelpers'

const RULE_REGEX = /\(([^)]*)\)/
const PLUS = '+'
const MINUS = '-'
const OPERATORS = [PLUS, MINUS]

export const getRuleString = (out: string): string | null => {
  const rule = out.match(RULE_REGEX)
  return rule && rule[1]
}

export const buildRule = (rule: string) => {
  let ruleArr: string[] | undefined
  let operator = PLUS
  let init = 1
  let step: number = 1
  let len = 1

  OPERATORS.some((OPT) => {
    if (rule.includes(OPT)) {
      ruleArr = rule.split(OPT)
      operator = OPT
      return true
    }
    return false
  })

  if (ruleArr) {
    len = ruleArr[0].length
    init = parseInt(ruleArr[0], 10)
    step = parseInt(ruleArr[1], 10) || 1
    if (operator === MINUS) {
      step = -step
    }
  }

  return { init, step, len }
}

const PLACEHOLDER_REGEX = /\{(name|ext|date)\}/gi

/** Whether a rename pattern names each file after its own link or the date (#770). */
export const hasNamePlaceholders = (out: string): boolean => new RegExp(PLACEHOLDER_REGEX.source, 'i').test(out)

function localDate(now: Date): string {
  const pad = (value: number) => `${value}`.padStart(2, '0')
  return `${now.getFullYear()}-${pad(now.getMonth() + 1)}-${pad(now.getDate())}`
}

/** Fills `{name}`, `{ext}` and `{date}` in with the file's own name, extension and today's date. */
export const fillPlaceholders = (out: string, filename: string, now = new Date()): string => {
  const dot = filename.lastIndexOf('.')
  const name = dot > 0 ? filename.slice(0, dot) : filename
  const ext = dot > 0 ? filename.slice(dot + 1) : ''
  const date = localDate(now)
  const filled = out.replace(PLACEHOLDER_REGEX, (_, key: string) => {
    const lower = key.toLowerCase()
    return lower === 'name' ? name : lower === 'ext' ? ext : date
  })
  // A missing extension must not leave a trailing dot, which Windows drops.
  return filled.replace(/\.+$/, '')
}

/**
 * Names for a list of downloads from one pattern. `(01+1)` counts up and
 * `{name}`, `{ext}` and `{date}` take each file's own name, extension and
 * today's date. `nameOf` gives a file's name when the browser or the server
 * announced one; the link's last segment is used otherwise. A list gets no
 * names when the pattern would give every file the same one.
 */
export const buildOuts = (
  uris: string[] = [],
  out = '',
  nameOf: (uri: string) => string | undefined = () => undefined,
): string[] => {
  const count = uris.length
  if (count === 0 || !out) {
    return []
  }
  const named = hasNamePlaceholders(out)
  const ruleStr = count > 1 ? getRuleString(out) : null
  if (count > 1 && !ruleStr && !named) {
    return []
  }
  const rule = ruleStr ? buildRule(ruleStr) : null
  const now = new Date()
  return uris.map((uri, i) => {
    const counted = rule ? out.replace(RULE_REGEX, `${rule.init + rule.step * i}`.padStart(rule.len, '0')) : out
    // An announced name is the server's text; it must not carry a path.
    const own = safeFilename((nameOf(uri) ?? '').replace(/^.*[/\\]/, '')) || extractDecodedFilename(uri) || `${i + 1}`
    return named ? fillPlaceholders(counted, own, now) : counted
  })
}

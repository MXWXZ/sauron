/** Signed 32-bit bounds of a priority field. */
export const MIN_PRIORITY = -2147483648
export const MAX_PRIORITY = 2147483647

const PRIORITY_RE = /^-?\d+$/

/**
 * Parse the priority draft; `null` when it is empty or not a signed 32-bit
 * integer.
 */
export function parsePriority(value: string): number | null {
  const text = value.trim()
  if (!PRIORITY_RE.test(text)) {
    return null
  }
  const parsed = Number(text)
  return parsed >= MIN_PRIORITY && parsed <= MAX_PRIORITY ? parsed : null
}

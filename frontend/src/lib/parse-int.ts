/** Parse a positive integer string within `[1, max]`; `null` otherwise. */
export function parsePositiveInt(value: string, max: number): number | null {
  if (!/^\d+$/.test(value)) {
    return null
  }
  const parsed = Number(value)
  return parsed >= 1 && parsed <= max ? parsed : null
}

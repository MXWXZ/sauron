/** Largest signed 32-bit integer accepted by integer API fields. */
export const MAX_INT32 = 2_147_483_647

/** Parse an integer string within `[min, max]`; `null` otherwise. */
function parseIntInRange(
  value: string,
  min: number,
  max: number
): number | null {
  if (!/^\d+$/.test(value)) {
    return null
  }
  const parsed = Number(value)
  return parsed >= min && parsed <= max ? parsed : null
}

/** Parse a positive integer string within `[1, max]`; `null` otherwise. */
export function parsePositiveInt(value: string, max: number): number | null {
  return parseIntInRange(value, 1, max)
}

/** Parse a non-negative integer string within `[0, max]`; `null` otherwise. */
export function parseNonNegativeInt(value: string, max: number): number | null {
  return parseIntInRange(value, 0, max)
}

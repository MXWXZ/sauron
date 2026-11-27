import { parsePositiveInt } from "@/lib/parse-int.ts"

/** Decimal money string: non-negative with at most 9 fractional digits. */
const MONEY_PATTERN = /^\d+(\.\d{1,9})?$/

/** Start/reset time: `00:00`–`23:59`, UTC. */
const START_TIME_PATTERN = /^(?:[01]\d|2[0-3]):[0-5]\d$/

/** Price end time: `00:00`–`24:00`, UTC. */
const END_TIME_PATTERN = /^(?:(?:[01]\d|2[0-3]):[0-5]\d|24:00)$/

const MONEY_SCALE = 1_000_000_000n

export function isValidMoney(value: string) {
  return MONEY_PATTERN.test(value)
}

/** Whether `value` is a valid `HH:MM` time from 00:00 to 23:59. */
export function isValidTime(value: string) {
  return START_TIME_PATTERN.test(value)
}

/** Whether `value` is a valid price end time; `24:00` is allowed. */
export function isValidEndTime(value: string) {
  return END_TIME_PATTERN.test(value)
}

/** Whether `value` is a valid monthly quota reset day (1-31). */
export function isValidResetDay(value: string) {
  return parsePositiveInt(value, 31) !== null
}

/** Exact scaled value of a valid money string (9 fractional digits). */
function moneyToScaled(value: string) {
  const [whole, fraction = ""] = value.split(".")
  return BigInt(whole) * MONEY_SCALE + BigInt(fraction.padEnd(9, "0"))
}

/** Round a valid money string half-up to `digits` fraction digits. */
export function roundMoney(value: string, digits = 2) {
  const unit = 10n ** BigInt(digits)
  const factor = 10n ** BigInt(9 - digits)
  const scaled = (moneyToScaled(value) + factor / 2n) / factor
  const whole = scaled / unit
  const fraction = String(scaled % unit).padStart(digits, "0")
  return digits === 0 ? `${whole}` : `${whole}.${fraction}`
}

/** Exact sum of valid money strings, trailing zeros trimmed. */
export function sumMoney(values: Iterable<string>) {
  let total = 0n
  for (const value of values) {
    total += moneyToScaled(value)
  }
  const whole = total / MONEY_SCALE
  const fraction = String(total % MONEY_SCALE)
    .padStart(9, "0")
    .replace(/0+$/, "")
  return fraction ? `${whole}.${fraction}` : `${whole}`
}

/**
 * Bar percentage (clamped to `[0, 100]`) and whether `used` reached `limit`.
 * Uses exact scaled integers, never floating-point money.
 */
export function moneyProgress(used: string, limit: string | null) {
  const usedValue = moneyToScaled(used)
  if (limit === null) {
    return { percent: usedValue > 0n ? 100 : 0, over: false }
  }
  const limitValue = moneyToScaled(limit)
  if (limitValue <= 0n) {
    return { percent: 100, over: true }
  }
  return {
    percent: Math.min(100, Number((usedValue * 10_000n) / limitValue) / 100),
    over: usedValue >= limitValue,
  }
}

/** Render an amount with its currency code, keeping the exact decimal string. */
export function formatMoney(amount: string, currency: string) {
  return `${amount} ${currency}`
}

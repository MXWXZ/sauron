import { getUserUtcOffsetMinutes } from "@/lib/format.ts"
import { isValidEndTime, isValidMoney, isValidTime } from "@/lib/money.ts"
import {
  MINUTES_PER_DAY,
  localTimeToUtc,
  minutesToTime,
  timeToMinutes,
  utcTimeToLocal,
} from "@/lib/schedule.ts"
import {
  DAYS,
  type DayId,
  type ModelPricing,
  type PricingPeriod,
  type UpstreamPricing,
} from "./api.ts"

/** One editable peak/off-peak period. */
export type PeriodDraft = {
  days: DayId[]
  start: string
  end: string
  input: string
  output: string
  cachedInput: string
}

/** Editable price of one upstream model. */
export type ModelPricingDraft = {
  input: string
  output: string
  cachedInput: string
  periods: PeriodDraft[]
}

/** Editable per-model pricing, keyed by upstream model id. */
export type PricingDraft = Record<string, ModelPricingDraft>

/** Whether a period's day list means every day: empty or all seven days. */
export function isEveryDay(days: DayId[]) {
  return days.length === 0 || new Set(days).size === DAYS.length
}

/** Shift weekday ids by `shift` days (e.g. a timezone day offset). */
function shiftDays(days: DayId[], shift: number) {
  if (days.length === 0 || shift === 0) {
    return [...days]
  }
  const shifted = new Set(
    days.map((day) => (DAYS.indexOf(day) + shift + 7) % 7)
  )
  return DAYS.filter((_, index) => shifted.has(index))
}

/** Draft price overrides, omitting empty ones. */
function periodExtras(period: PeriodDraft) {
  return {
    ...(period.input !== "" ? { input: period.input } : {}),
    ...(period.output !== "" ? { output: period.output } : {}),
    ...(period.cachedInput !== "" ? { cached_input: period.cachedInput } : {}),
  }
}

/**
 * Convert a period entered in the user's timezone to the UTC API shape. The
 * weekday list follows the start day, so it shifts with the start time.
 */
function periodToUtc(period: PeriodDraft, offset: number): PricingPeriod {
  const extras = periodExtras(period)
  const days = period.days.length > 0 ? { days: [...period.days] } : {}
  if (!isValidTime(period.start) || !isValidEndTime(period.end)) {
    return { ...days, start: period.start, end: period.end, ...extras }
  }
  const startMinutes = timeToMinutes(period.start)
  const endMinutes = timeToMinutes(period.end)
  if (startMinutes === endMinutes) {
    return { ...days, start: period.start, end: period.end, ...extras }
  }
  const duration =
    endMinutes > startMinutes
      ? endMinutes - startMinutes
      : endMinutes - startMinutes + MINUTES_PER_DAY
  if (duration >= MINUTES_PER_DAY) {
    return { ...days, start: "00:00", end: "24:00", ...extras }
  }
  const { time: start, dayShift } = localTimeToUtc(period.start, offset)
  const exactEnd = timeToMinutes(start) + duration
  const shiftedDays = shiftDays(period.days, dayShift)
  return {
    ...(shiftedDays.length > 0 ? { days: shiftedDays } : {}),
    start,
    end: exactEnd % MINUTES_PER_DAY === 0 ? "24:00" : minutesToTime(exactEnd),
    ...extras,
  }
}

/** Convert a stored UTC period to the user's timezone for editing. */
function periodFromUtc(period: PricingPeriod, offset: number): PeriodDraft {
  const draft: PeriodDraft = {
    days: [...(period.days ?? [])],
    start: period.start,
    end: period.end,
    input: period.input ?? "",
    output: period.output ?? "",
    cachedInput: period.cached_input ?? "",
  }
  if (!isValidTime(period.start) || !isValidEndTime(period.end)) {
    return draft
  }
  const startMinutes = timeToMinutes(period.start)
  const endMinutes = timeToMinutes(period.end)
  if (startMinutes === endMinutes) {
    return draft
  }
  const duration =
    endMinutes > startMinutes
      ? endMinutes - startMinutes
      : endMinutes - startMinutes + MINUTES_PER_DAY
  if (duration >= MINUTES_PER_DAY) {
    return { ...draft, start: "00:00", end: "24:00" }
  }
  const { time: start, dayShift } = utcTimeToLocal(period.start, offset)
  const exactEnd = timeToMinutes(start) + duration
  return {
    ...draft,
    days: shiftDays(draft.days, dayShift),
    start,
    end: minutesToTime(exactEnd),
  }
}

/** Seed the draft from a pricing response, tolerating null/missing models. */
export function pricingDraftFromApi(
  pricing: UpstreamPricing | null | undefined
): PricingDraft {
  const draft: PricingDraft = {}
  const offset = getUserUtcOffsetMinutes()
  for (const [model, entry] of Object.entries(pricing?.models ?? {})) {
    draft[model] = {
      input: entry.input,
      output: entry.output,
      cachedInput: entry.cached_input ?? "",
      periods: (entry.periods ?? []).map((period) =>
        periodFromUtc(period, offset)
      ),
    }
  }
  return draft
}

/** Build the UTC API pricing from the draft; an empty map clears it. */
export function pricingFromDraft(draft: PricingDraft): UpstreamPricing {
  const models: Record<string, ModelPricing> = {}
  const offset = getUserUtcOffsetMinutes()
  for (const [model, entry] of Object.entries(draft)) {
    models[model] = {
      input: entry.input,
      output: entry.output,
      ...(entry.cachedInput !== "" ? { cached_input: entry.cachedInput } : {}),
      ...(entry.periods.length > 0
        ? {
            periods: entry.periods.map((period) => periodToUtc(period, offset)),
          }
        : {}),
    }
  }
  return Object.keys(models).length > 0 ? { models } : {}
}

/**
 * Effective prices of a period, mirroring the backend's inheritance: an empty
 * override uses the model's base price, and cached input falls back to the
 * base cached price and then to the effective input price.
 */
export function effectivePeriodPrices(
  entry: ModelPricingDraft,
  period: PeriodDraft
) {
  const input = period.input || entry.input
  return {
    input,
    output: period.output || entry.output,
    cachedInput: period.cachedInput || entry.cachedInput || input,
  }
}

/** Whether every priced model and period has valid amounts and times. */
export function pricingDraftValid(draft: PricingDraft) {
  for (const [model, entry] of Object.entries(draft)) {
    if (
      model === "" ||
      !isValidMoney(entry.input) ||
      !isValidMoney(entry.output)
    ) {
      return false
    }
    if (entry.cachedInput !== "" && !isValidMoney(entry.cachedInput)) {
      return false
    }
    for (const period of entry.periods) {
      if (
        !isValidTime(period.start) ||
        !isValidEndTime(period.end) ||
        period.start === period.end ||
        new Set(period.days).size !== period.days.length
      ) {
        return false
      }
      for (const value of [period.input, period.output, period.cachedInput]) {
        if (value !== "" && !isValidMoney(value)) {
          return false
        }
      }
    }
  }
  return true
}

function canonicalPricing(pricing: UpstreamPricing | null | undefined) {
  const models = pricing?.models ?? {}
  return JSON.stringify(
    Object.keys(models)
      .sort()
      .map((model) => {
        const entry = models[model]
        return [
          model,
          {
            input: entry.input,
            output: entry.output,
            cached_input: entry.cached_input ?? null,
            periods: (entry.periods ?? []).map((period) => ({
              days:
                period.days && period.days.length > 0
                  ? [...period.days].sort()
                  : null,
              start: period.start,
              end: period.end,
              input: period.input ?? null,
              output: period.output ?? null,
              cached_input: period.cached_input ?? null,
            })),
          },
        ]
      })
  )
}

/** Whether the draft still describes the saved pricing. */
export function samePricing(
  draft: PricingDraft,
  pricing: UpstreamPricing | null | undefined
) {
  return canonicalPricing(pricingFromDraft(draft)) === canonicalPricing(pricing)
}

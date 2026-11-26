import { getUserUtcOffsetMinutes } from "@/lib/format.ts"
import { isValidEndTime, isValidMoney, isValidResetDay } from "@/lib/money.ts"
import { localTimeToUtc, utcTimeToLocal } from "@/lib/schedule.ts"

/** Daily quota configuration; `reset` is a UTC `HH:MM` time. */
export type DailyQuota = {
  limit: string
  reset: string
}

/** Monthly quota configuration; `reset_day` is 1-31 and `reset` UTC `HH:MM`. */
export type MonthlyQuota = {
  limit: string
  reset_day: number
  reset: string
}

/** Quota configuration shared by upstream LLMs and virtual keys. */
export type BaseQuota = {
  daily?: DailyQuota | null
  monthly?: MonthlyQuota | null
}

/** Shape shared by a stored quota configuration and the merged API quota. */
export type QuotaLike = {
  daily?: {
    limit: string | null
    reset: string | null
  } | null
  monthly?: {
    limit: string | null
    reset_day: number | null
    reset: string | null
  } | null
}

/** Merged quota period returned by the API (configuration + usage). */
export type QuotaPeriod = {
  /** Configured limit; `null` when the period is not configured. */
  limit: string | null
  /** Configured UTC `HH:MM` reset time; `null` when not configured. */
  reset: string | null
  /** Amount used in the current period, always present. */
  used: string
  /** When the current period resets; `null` when not configured. */
  reset_at: string | null
}

/** Merged monthly quota period. */
export type MonthlyQuotaPeriod = QuotaPeriod & {
  /** Configured reset day; `null` when the period is not configured. */
  reset_day: number | null
}

/** Merged daily/monthly quota returned by the API. */
export type QuotaData = {
  daily: QuotaPeriod
  monthly: MonthlyQuotaPeriod
}

export const DEFAULT_QUOTA_RESET = "00:00"

/** Editable quota draft; an empty limit disables that period. */
export type QuotaDraft = {
  dailyLimit: string
  dailyReset: string
  monthlyLimit: string
  monthlyResetDay: string
  monthlyReset: string
}

/**
 * Shift a monthly reset day by a timezone day shift. A day before the 1st
 * becomes 31 (the backend clamps it to month end); a day past the 31st
 * becomes 1 (the next month's first day).
 */
function shiftResetDay(day: number, shift: number) {
  const shifted = day + shift
  if (shifted < 1) {
    return 31
  }
  if (shifted > 31) {
    return 1
  }
  return shifted
}

/** Seed the draft in the user's timezone, tolerating null/missing groups. */
export function quotaDraftFromApi(
  quota: QuotaLike | null | undefined
): QuotaDraft {
  const offset = getUserUtcOffsetMinutes()
  const dailyLimit = quota?.daily?.limit ?? null
  const dailyResetTime = quota?.daily?.reset ?? null
  const monthlyLimit = quota?.monthly?.limit ?? null
  const monthlyResetDay = quota?.monthly?.reset_day ?? null
  const monthlyResetTime = quota?.monthly?.reset ?? null
  const dailyReset =
    dailyLimit !== null && dailyResetTime !== null
      ? utcTimeToLocal(dailyResetTime, offset)
      : null
  const monthlyReset =
    monthlyLimit !== null && monthlyResetTime !== null
      ? utcTimeToLocal(monthlyResetTime, offset)
      : null
  return {
    dailyLimit:
      dailyLimit !== null && dailyResetTime !== null ? dailyLimit : "",
    dailyReset: dailyReset?.time ?? DEFAULT_QUOTA_RESET,
    monthlyLimit:
      monthlyLimit !== null &&
      monthlyResetDay !== null &&
      monthlyResetTime !== null
        ? monthlyLimit
        : "",
    monthlyResetDay:
      monthlyLimit !== null &&
      monthlyResetDay !== null &&
      monthlyResetTime !== null
        ? String(shiftResetDay(monthlyResetDay, monthlyReset?.dayShift ?? 0))
        : "1",
    monthlyReset: monthlyReset?.time ?? DEFAULT_QUOTA_RESET,
  }
}

/** Whether both periods are disabled (the quota is not configured). */
export function isQuotaDraftEmpty(draft: QuotaDraft) {
  return draft.dailyLimit === "" && draft.monthlyLimit === ""
}

/** Build the UTC API quota from the local draft; empty limits are omitted. */
export function quotaDraftToApi(draft: QuotaDraft): BaseQuota {
  const offset = getUserUtcOffsetMinutes()
  const quota: BaseQuota = {}
  if (draft.dailyLimit !== "") {
    quota.daily = {
      limit: draft.dailyLimit,
      reset: localTimeToUtc(draft.dailyReset, offset).time,
    }
  }
  if (draft.monthlyLimit !== "") {
    const reset = localTimeToUtc(draft.monthlyReset, offset)
    const day = Number(draft.monthlyResetDay)
    quota.monthly = {
      limit: draft.monthlyLimit,
      reset_day: Number.isInteger(day)
        ? shiftResetDay(day, reset.dayShift)
        : day,
      reset: reset.time,
    }
  }
  return quota
}

/** Whether every enabled period has valid amounts and times. */
export function quotaDraftValid(draft: QuotaDraft) {
  if (
    draft.dailyLimit !== "" &&
    (!isValidMoney(draft.dailyLimit) || !isValidEndTime(draft.dailyReset))
  ) {
    return false
  }
  if (
    draft.monthlyLimit !== "" &&
    (!isValidMoney(draft.monthlyLimit) ||
      !isValidResetDay(draft.monthlyResetDay) ||
      !isValidEndTime(draft.monthlyReset))
  ) {
    return false
  }
  return true
}

/** Normalized daily/monthly quota; absent/unconfigured groups become `null`. */
export function normalizeQuota(quota: QuotaLike | null | undefined) {
  const dailyLimit = quota?.daily?.limit ?? null
  const dailyReset = quota?.daily?.reset ?? null
  const monthlyLimit = quota?.monthly?.limit ?? null
  const monthlyResetDay = quota?.monthly?.reset_day ?? null
  const monthlyReset = quota?.monthly?.reset ?? null
  return {
    daily:
      dailyLimit !== null && dailyReset !== null
        ? { limit: dailyLimit, reset: dailyReset }
        : null,
    monthly:
      monthlyLimit !== null && monthlyResetDay !== null && monthlyReset !== null
        ? {
            limit: monthlyLimit,
            reset_day: monthlyResetDay,
            reset: monthlyReset,
          }
        : null,
  }
}

/** Whether the draft still describes the saved quota. */
export function sameQuota(
  draft: QuotaDraft,
  quota: QuotaLike | null | undefined
) {
  return (
    JSON.stringify(normalizeQuota(quotaDraftToApi(draft))) ===
    JSON.stringify(normalizeQuota(quota))
  )
}

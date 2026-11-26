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

/** One quota period's usage as returned by the backend. */
export type QuotaUsageBucket = {
  /** Amount used in the current default period, always present. */
  used: string
  /** Configured limit, `null` when this period is unlimited. */
  limit: string | null
  /** Left amount, `null` when this period is unlimited. */
  remaining: string | null
  /** When the current period resets, RFC3339 UTC. */
  reset_at: string
}

/** Always-present daily and monthly usage. */
export type QuotaUsage = {
  daily: QuotaUsageBucket
  monthly: QuotaUsageBucket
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
  quota: BaseQuota | null | undefined
): QuotaDraft {
  const offset = getUserUtcOffsetMinutes()
  const dailyReset = quota?.daily
    ? utcTimeToLocal(quota.daily.reset, offset)
    : null
  const monthlyReset = quota?.monthly
    ? utcTimeToLocal(quota.monthly.reset, offset)
    : null
  return {
    dailyLimit: quota?.daily?.limit ?? "",
    dailyReset: dailyReset?.time ?? DEFAULT_QUOTA_RESET,
    monthlyLimit: quota?.monthly?.limit ?? "",
    monthlyResetDay: quota?.monthly
      ? String(
          shiftResetDay(quota.monthly.reset_day, monthlyReset?.dayShift ?? 0)
        )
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

/** Normalized daily/monthly quota; absent groups become `null`. */
export function normalizeQuota(quota: BaseQuota | null | undefined) {
  return {
    daily: quota?.daily
      ? { limit: quota.daily.limit, reset: quota.daily.reset }
      : null,
    monthly: quota?.monthly
      ? {
          limit: quota.monthly.limit,
          reset_day: quota.monthly.reset_day,
          reset: quota.monthly.reset,
        }
      : null,
  }
}

/** Whether the draft still describes the saved quota. */
export function sameQuota(
  draft: QuotaDraft,
  quota: BaseQuota | null | undefined
) {
  return (
    JSON.stringify(normalizeQuota(quotaDraftToApi(draft))) ===
    JSON.stringify(normalizeQuota(quota))
  )
}

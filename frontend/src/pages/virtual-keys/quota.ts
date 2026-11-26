import { parsePriority } from "@/lib/priority.ts"
import {
  isQuotaDraftEmpty,
  normalizeQuota,
  quotaDraftFromApi,
  quotaDraftToApi,
  quotaDraftValid,
  type QuotaDraft,
  type QuotaLike,
} from "@/lib/quota.ts"
import type { QuotaOverLimit, VirtualKeyQuota } from "./api.ts"

/** Quota shape shared by the request configuration and the merged response. */
type VirtualKeyQuotaLike = QuotaLike & {
  over_limit?: QuotaOverLimit | null
  degraded_priority?: number | null
}

/** Editable virtual-key quota: shared limits plus the over-limit behavior. */
export type VirtualKeyQuotaDraft = QuotaDraft & {
  overLimit: QuotaOverLimit
  /** Priority applied when `overLimit` is "degrade", as entered. */
  degradedPriority: string
}

/** Seed the draft from a quota response, tolerating null/missing values. */
export function quotaDraftFromVk(
  quota: VirtualKeyQuotaLike | null | undefined
): VirtualKeyQuotaDraft {
  return {
    ...quotaDraftFromApi(quota),
    overLimit: quota?.over_limit ?? "reject",
    degradedPriority:
      quota?.degraded_priority === null ||
      quota?.degraded_priority === undefined
        ? ""
        : String(quota.degraded_priority),
  }
}

/** Build the API quota; `{}` when both limits are empty (clears the quota). */
export function vkQuotaFromDraft(draft: VirtualKeyQuotaDraft): VirtualKeyQuota {
  if (isQuotaDraftEmpty(draft)) {
    return {}
  }
  const quota: VirtualKeyQuota = {
    ...quotaDraftToApi(draft),
    over_limit: draft.overLimit,
  }
  if (draft.overLimit === "degrade") {
    const priority = parsePriority(draft.degradedPriority)
    if (priority !== null) {
      quota.degraded_priority = priority
    }
  }
  return quota
}

/** Whether the enabled limits are valid and degrade has a priority. */
export function vkQuotaDraftValid(draft: VirtualKeyQuotaDraft) {
  if (!quotaDraftValid(draft)) {
    return false
  }
  if (isQuotaDraftEmpty(draft)) {
    return true
  }
  return (
    draft.overLimit !== "degrade" ||
    parsePriority(draft.degradedPriority) !== null
  )
}

function normalizedVkQuota(quota: VirtualKeyQuotaLike | null | undefined) {
  const base = normalizeQuota(quota)
  const configured = base.daily !== null || base.monthly !== null
  const overLimit = configured ? (quota?.over_limit ?? "reject") : "reject"
  return {
    ...base,
    over_limit: overLimit,
    degraded_priority:
      configured && overLimit === "degrade"
        ? (quota?.degraded_priority ?? null)
        : null,
  }
}

/** Whether the draft still describes the saved quota. */
export function sameVkQuota(
  draft: VirtualKeyQuotaDraft,
  quota: VirtualKeyQuotaLike | null | undefined
) {
  return (
    JSON.stringify(normalizedVkQuota(vkQuotaFromDraft(draft))) ===
    JSON.stringify(normalizedVkQuota(quota))
  )
}

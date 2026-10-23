import { apiRequest } from "@/lib/api"

export type SettingsData = {
  token_ttl: number
}

/** Minimum `token_ttl` accepted by the backend, in seconds. */
export const MIN_TOKEN_TTL = 60

/** Whether `value` is a valid `token_ttl`, in seconds. */
export function isValidTokenTtl(value: number) {
  return Number.isInteger(value) && value >= MIN_TOKEN_TTL
}

export const settingsQueryKey = ["settings"]

export function getSettings() {
  return apiRequest<SettingsData>("/settings")
}

/** Update the given settings; omitted fields keep their current value. */
export function updateSettings(values: Partial<SettingsData>) {
  return apiRequest<SettingsData>("/settings", {
    method: "PUT",
    json: values,
  })
}

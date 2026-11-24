import { apiRequest } from "@/lib/api"

export type SettingsData = {
  auth: {
    token_ttl: number
  }
  cache: {
    max_cel_items: number
    max_request_body_buffer: number
  }
  request: {
    log_data: boolean
    session_ttl: number
  }
}

/** Minimum `token_ttl` accepted by the backend, in seconds. */
export const MIN_TOKEN_TTL = 60

/** Minimum `max_cel_items` accepted by the backend. */
export const MIN_MAX_CEL_ITEMS = 1

/** Minimum `max_request_body_buffer` accepted by the backend, in bytes. */
export const MIN_MAX_REQUEST_BODY_BUFFER = 1

/** Minimum `session_ttl` accepted by the backend, in seconds. */
export const MIN_SESSION_TTL = 60

/** Whether `value` is a valid `token_ttl`, in seconds. */
export function isValidTokenTtl(value: number) {
  return Number.isInteger(value) && value >= MIN_TOKEN_TTL
}

/** Whether `value` is a valid `max_cel_items`. */
export function isValidMaxCelItems(value: number) {
  return Number.isInteger(value) && value >= MIN_MAX_CEL_ITEMS
}

/** Whether `value` is a valid `max_request_body_buffer`, in bytes. */
export function isValidMaxRequestBodyBuffer(value: number) {
  return Number.isInteger(value) && value >= MIN_MAX_REQUEST_BODY_BUFFER
}

/** Whether `value` is a valid `session_ttl`, in seconds. */
export function isValidSessionTtl(value: number) {
  return Number.isInteger(value) && value >= MIN_SESSION_TTL
}

export const settingsQueryKey = ["settings"]

/**
 * Update payload; each group and field is optional, and omitted fields keep
 * their current value. `flush_cache` is a one-shot flag rather than a stored
 * setting and is not returned by the API.
 */
export type SettingsUpdateInput = {
  auth?: Partial<SettingsData["auth"]>
  cache?: Partial<SettingsData["cache"]>
  request?: Partial<SettingsData["request"]>
  flush_cache?: boolean
}

export function getSettings() {
  return apiRequest<SettingsData>("/settings")
}

/** Update the given settings; omitted fields keep their current value. */
export function updateSettings(values: SettingsUpdateInput) {
  return apiRequest<SettingsData>("/settings", {
    method: "PUT",
    json: values,
  })
}

/** Invalidate every backend cache; this also signs out all users. */
export function flushCache() {
  return updateSettings({ flush_cache: true })
}

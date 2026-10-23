import { ApiError, apiRequest } from "@/lib/api"

/** Provider flavors accepted by the backend. */
export const PROVIDERS = ["openai", "anthropic"] as const

export type UpstreamLlmProvider = (typeof PROVIDERS)[number]

/** Brand labels; not localized. */
export const PROVIDER_LABELS: Record<UpstreamLlmProvider, string> = {
  openai: "OpenAI",
  anthropic: "Anthropic",
}

/** `last_error` of an upstream that has never been tested. */
export const UNKNOWN_LAST_ERROR = "Unknown"

/** One upstream LLM as returned by the backend (snake_case, no renames). */
export type UpstreamLlmData = {
  id: string
  name: string
  provider: UpstreamLlmProvider
  model: string
  base_url: string
  api_key: string
  enable: boolean
  /** Error of the most recent upstream test; `null` when it succeeded. */
  last_error: string | null
  created_at: string
  updated_at: string
}

/** One page of the upstream LLM list. */
export type UpstreamLlmPageData = {
  total: number
  data: UpstreamLlmData[]
}

/** Create payload; the server enables the upstream and generates the id. */
export type UpstreamLlmCreateInput = {
  name: string
  provider: UpstreamLlmProvider
  model: string
  base_url: string
  api_key: string
}

/** Update payload; omitted fields keep their current value. */
export type UpstreamLlmUpdateInput = {
  name?: string
  provider?: UpstreamLlmProvider
  model?: string
  base_url?: string
  api_key?: string
  enable?: boolean
}

/** Backend bounds: name/model length, base URL length, and page size. */
export const MAX_NAME_LENGTH = 256
export const MAX_MODEL_LENGTH = 256
export const MAX_BASE_URL_LENGTH = 2048
export const MAX_PAGE_SIZE = 100

/** Query-key root; invalidating this prefix refreshes every cached page. */
export const upstreamLlmsQueryRoot = ["upstream-llms"] as const

/** Sort expressions accepted by `GET /upstream-llms`. */
export type UpstreamLlmSort = "created_at" | "-created_at"

/** Query key for one page of the list; every list filter is part of the key. */
export function upstreamLlmsQueryKey(
  page: number,
  size: number,
  q: string,
  sort: UpstreamLlmSort | null,
  provider: UpstreamLlmProvider[],
  enable: boolean[]
) {
  return [...upstreamLlmsQueryRoot, page, size, q, sort, provider, enable]
}

/** Query key for one upstream LLM's detail (view dialog). */
export function upstreamLlmQueryKey(id: string) {
  return [...upstreamLlmsQueryRoot, "detail", id]
}

/**
 * List upstream LLMs; `q` filters by name, `provider` keeps only the given
 * providers (empty = all), `enable` keeps only the given enable states
 * (empty = both), and no `sort` means newest first.
 */
export function getUpstreamLlms(
  page: number,
  size: number,
  q = "",
  sort: UpstreamLlmSort | null = null,
  provider: UpstreamLlmProvider[] = [],
  enable: boolean[] = []
) {
  return apiRequest<UpstreamLlmPageData>("/upstream-llms", {
    params: {
      page,
      size,
      q: q || undefined,
      sort: sort ?? undefined,
      // The backend expects repeated `provider[]` / `enable[]` parameters; an
      // empty array simply adds none.
      "provider[]": provider,
      "enable[]": enable,
    },
  })
}

/** Fetch one upstream LLM by id. */
export function getUpstreamLlm(id: string) {
  return apiRequest<UpstreamLlmData>(`/upstream-llms/${id}`)
}

/** Create an upstream LLM; returns HTTP 201 + the created item. */
export function createUpstreamLlm(values: UpstreamLlmCreateInput) {
  return apiRequest<UpstreamLlmData>("/upstream-llms", {
    method: "POST",
    json: values,
  })
}

/** Update an upstream LLM; returns the updated item. */
export function updateUpstreamLlm(id: string, values: UpstreamLlmUpdateInput) {
  return apiRequest<UpstreamLlmData>(`/upstream-llms/${id}`, {
    method: "PATCH",
    json: values,
  })
}

/** Failure reason carried by a failed test, when the backend attached one. */
export function testFailureReason(error: unknown) {
  return error instanceof ApiError && typeof error.data === "string"
    ? error.data
    : undefined
}

/**
 * Test an upstream LLM with the backend's probe prompt; the outcome is stored
 * in `last_error`. Success returns no data; a failed test is a business error
 * whose `data` is the failure reason (`testFailureReason`). `silent` leaves
 * the toast to the caller.
 */
export function testUpstreamLlm(id: string) {
  return apiRequest<void>(`/upstream-llms/${id}/test`, {
    method: "POST",
    silent: true,
  })
}

/** Delete an upstream LLM; returns HTTP 204 (no body). */
export function deleteUpstreamLlm(id: string) {
  return apiRequest<void>(`/upstream-llms/${id}`, { method: "DELETE" })
}

/** Batch-delete upstream LLMs; returns HTTP 204 (no body). */
export function deleteUpstreamLlms(ids: string[]) {
  return apiRequest<void>("/upstream-llms/batch-delete", {
    method: "POST",
    json: { ids },
  })
}

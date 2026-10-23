import { apiRequest } from "@/lib/api"

/** Provider flavors accepted by the backend. */
export const PROVIDERS = ["openai", "anthropic"] as const

export type UpstreamLlmProvider = (typeof PROVIDERS)[number]

/** Brand labels; not localized. */
export const PROVIDER_LABELS: Record<UpstreamLlmProvider, string> = {
  openai: "OpenAI",
  anthropic: "Anthropic",
}

/** One upstream LLM as returned by the backend (snake_case, no renames). */
export type UpstreamLlmData = {
  id: string
  name: string
  provider: UpstreamLlmProvider
  model: string
  base_url: string
  api_key: string
  enable: boolean
  max_concurrent: number | null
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
  /** Omitted when the form leaves the field empty. */
  max_concurrent?: number
}

/** Update payload; omitted fields keep their current value, while `null`
 *  clears an optional limit. */
export type UpstreamLlmUpdateInput = {
  name?: string
  provider?: UpstreamLlmProvider
  model?: string
  base_url?: string
  api_key?: string
  enable?: boolean
  max_concurrent?: number | null
}

/** Backend bounds: name/model length, base URL length, and page size. */
export const MAX_NAME_LENGTH = 256
export const MAX_MODEL_LENGTH = 256
export const MAX_BASE_URL_LENGTH = 2048
export const MAX_PAGE_SIZE = 100

/** Largest value accepted by the backend's `u32` limit fields. */
export const MAX_U32 = 4_294_967_295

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
 * Parse an optional limit input: empty → null (no limit), a valid u32 →
 * the number, anything else → undefined (invalid).
 */
export function parseOptionalCount(value: string): number | null | undefined {
  const raw = value.trim()
  if (raw === "") {
    return null
  }
  const parsed = Number(raw)
  return Number.isInteger(parsed) && parsed >= 0 && parsed <= MAX_U32
    ? parsed
    : undefined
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

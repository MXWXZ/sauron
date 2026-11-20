import { queryOptions } from "@tanstack/react-query"

import type { ModelSchemas } from "@/components/model-schema/types.ts"
import { apiRequest } from "@/lib/api"

/** Provider flavors accepted by the backend. */
export const PROVIDERS = ["openai", "anthropic"] as const

export type UpstreamLlmProvider = (typeof PROVIDERS)[number]

/** Brand labels; not localized. */
export const PROVIDER_LABELS: Record<UpstreamLlmProvider, string> = {
  openai: "OpenAI",
  anthropic: "Anthropic",
}

/** One upstream LLM list row; detail-only fields are fetched by id. */
export type UpstreamLlmListItem = {
  id: string
  name: string
  provider: UpstreamLlmProvider
  /** Model ids supported by the upstream. */
  models: string[]
  enable: boolean
  /** Error of the most recent upstream test; `null` when it succeeded. */
  last_error: string | null
  created_at: string
  updated_at: string
}

/** One upstream LLM as returned by the detail endpoint (snake_case, no renames). */
export type UpstreamLlmData = {
  id: string
  name: string
  provider: UpstreamLlmProvider
  base_url: string
  /** API key; may be empty for providers that need no credentials. */
  api_key: string
  /** Maximum idle time between two response chunks, in seconds. */
  idle_timeout: number
  /** Total timeout of a request to the upstream, in seconds. */
  timeout: number
  enable: boolean
  /** Error of the most recent upstream test; `null` when it succeeded. */
  last_error: string | null
  /** Model schemas supported by the upstream, keyed by model id. */
  model_schema: ModelSchemas
  created_at: string
  updated_at: string
}

/** One page of the upstream LLM list. */
export type UpstreamLlmPageData = {
  total: number
  data: UpstreamLlmListItem[]
}

/** Create payload; the server enables the upstream and generates the id. */
export type UpstreamLlmCreateInput = {
  name: string
  provider: UpstreamLlmProvider
  model_schema: ModelSchemas
  base_url: string
  /** API key; may be empty for providers that need no credentials. */
  api_key: string
  /** Maximum idle time between two response chunks, in seconds. */
  idle_timeout: number
  /** Total timeout of a request to the upstream, in seconds. */
  timeout: number
}

/** Update payload; omitted fields keep their current value. */
export type UpstreamLlmUpdateInput = {
  name?: string
  provider?: UpstreamLlmProvider
  model_schema?: ModelSchemas
  base_url?: string
  api_key?: string
  idle_timeout?: number
  timeout?: number
  enable?: boolean
}

/** Backend bounds: name length, base URL length, and page size. */
export const MAX_NAME_LENGTH = 256
export const MAX_BASE_URL_LENGTH = 2048
export const MAX_PAGE_SIZE = 100

/** Project a detail response onto the list-row shape. */
export function toUpstreamLlmListItem(
  llm: UpstreamLlmData
): UpstreamLlmListItem {
  return {
    id: llm.id,
    name: llm.name,
    provider: llm.provider,
    models: Object.keys(llm.model_schema),
    enable: llm.enable,
    last_error: llm.last_error,
    created_at: llm.created_at,
    updated_at: llm.updated_at,
  }
}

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

/** Fetch one upstream LLM by id, including its model schemas. */
export function getUpstreamLlm(id: string) {
  return apiRequest<UpstreamLlmData>(`/upstream-llms/${id}`)
}

/**
 * Detail is refreshed by the PATCH responses written into the cache, so a
 * short stale window avoids refetching it when view/edit/clone open in a row.
 */
const UPSTREAM_LLM_DETAIL_STALE_TIME = 60_000

/**
 * Shared detail query options: the view/edit dialogs use it with `useQuery`,
 * and Clone uses it with `queryClient.fetchQuery` (which also fills the cache
 * and shares in-flight requests).
 */
export function upstreamLlmDetailQuery(id: string) {
  return queryOptions({
    queryKey: upstreamLlmQueryKey(id),
    queryFn: async () => (await getUpstreamLlm(id)).data,
    staleTime: UPSTREAM_LLM_DETAIL_STALE_TIME,
  })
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
export { apiErrorDetail as testFailureReason } from "@/lib/api"

/**
 * Test an upstream LLM using `model`; the outcome is stored in `last_error`.
 * Success returns no data; a failed test is a business error whose `data` is
 * the failure reason (`testFailureReason`). `silent` leaves the toast to the
 * caller.
 */
export function testUpstreamLlm(id: string, model: string) {
  return apiRequest<void>(`/upstream-llms/${id}/test`, {
    method: "POST",
    json: { model },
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

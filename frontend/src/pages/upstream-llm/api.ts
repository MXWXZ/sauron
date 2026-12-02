import { queryOptions } from "@tanstack/react-query"

import type { ModelSchemas } from "@/components/model-schema/types.ts"
import { ApiError, apiRequest } from "@/lib/api"
import type { BaseQuota, QuotaData } from "@/lib/quota.ts"

/** Gateway endpoints accepted by the backend, as stable wire ids. */
export const ENDPOINTS = [
  "openai.chat_completions",
  "openai.responses",
  "anthropic.messages",
  "anthropic.count_tokens",
] as const

export type UpstreamLlmEndpoint = (typeof ENDPOINTS)[number]

/** Protocol families serving the endpoints, in display order. */
export const PROVIDERS = ["openai", "anthropic"] as const

/** Protocol family of a gateway endpoint; display-only, not a payload field. */
export type EndpointProvider = (typeof PROVIDERS)[number]

/** Brand labels; not localized. */
export const PROVIDER_LABELS: Record<EndpointProvider, string> = {
  openai: "OpenAI",
  anthropic: "Anthropic",
}

/** Protocol family that serves `endpoint`. */
export function endpointProvider(
  endpoint: UpstreamLlmEndpoint
): EndpointProvider {
  return endpoint.startsWith("openai.") ? "openai" : "anthropic"
}

/** Whether `endpoints` declares an endpoint of `provider`. */
export function hasEndpointProvider(
  endpoints: readonly UpstreamLlmEndpoint[],
  provider: EndpointProvider
) {
  return endpoints.some((endpoint) => endpointProvider(endpoint) === provider)
}

/** `endpoints` in the canonical wire order declared by `ENDPOINTS`. */
export function canonicalEndpoints(
  endpoints: readonly UpstreamLlmEndpoint[]
): UpstreamLlmEndpoint[] {
  return ENDPOINTS.filter((endpoint) => endpoints.includes(endpoint))
}

/** Compact endpoint labels shown by endpoint badges. */
export const ENDPOINT_LABELS: Record<UpstreamLlmEndpoint, string> = {
  "openai.chat_completions": "chat",
  "openai.responses": "responses",
  "anthropic.messages": "messages",
  "anthropic.count_tokens": "count_tokens",
}

/** Per-model endpoint overrides keyed by model id; a missing model uses the
 *  upstream's default `endpoints`. */
export type UpstreamLlmModelEndpoints = Record<string, UpstreamLlmEndpoint[]>

/** Weekday ids accepted by pricing periods, in week order. */
export const DAYS = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"] as const

export type DayId = (typeof DAYS)[number]

/**
 * One peak/off-peak price period. Periods are matched in array order and the
 * first hit wins; an empty/absent `days` means every day. `start > end` spans
 * midnight (days refer to the start day); `end` may be `24:00`.
 */
export type PricingPeriod = {
  days?: DayId[] | null
  start: string
  end: string
  input?: string | null
  output?: string | null
  cached_input?: string | null
}

/** Price of one upstream model, per 1M tokens. */
export type ModelPricing = {
  input: string
  output: string
  cached_input?: string | null
  periods?: PricingPeriod[] | null
}

/** Per-model pricing configuration; an absent/empty map means no pricing. */
export type UpstreamPricing = {
  models?: Record<string, ModelPricing> | null
}

/** Upstream quota configuration (daily/monthly limits, amounts in currency). */
export type UpstreamQuota = BaseQuota

/** One upstream LLM list row; detail-only fields are fetched by id. */
export type UpstreamLlmListItem = {
  id: string
  name: string
  endpoints: UpstreamLlmEndpoint[]
  /** Model ids only; list rows omit the full schema. */
  models: string[]
  quota: QuotaData
  /** Quota cooldown deadline, RFC3339 UTC; separate from `cooldown_until`. */
  limit_cooldown_until: string | null
  /** Reason of the quota cooldown; currently "quota". */
  limit_reason: string | null
  enable: boolean
  /** Current in-flight gateway attempts. */
  in_flight: number
  /** Scheduler concurrency limit; 0 means unlimited. */
  max_concurrency: number
  /** Current load, `in_flight / max_concurrency`; 0 when unlimited. */
  load: number
  /** Error of the most recent upstream test; `null` when it succeeded. */
  last_error: string | null
  /** Consecutive failed upstream requests since the last success. */
  failure_count: number
  /** End of the current cooldown; `null` when the upstream is selectable. */
  cooldown_until: string | null
  created_at: string
}

/** One upstream LLM as returned by the detail endpoint (snake_case, no renames). */
export type UpstreamLlmData = {
  id: string
  name: string
  /** Gateway endpoints supported by the upstream by default. */
  endpoints: UpstreamLlmEndpoint[]
  /** Per-model endpoint overrides; models absent here use `endpoints`. */
  model_endpoints: UpstreamLlmModelEndpoints
  /** Base URL of the OpenAI-compatible endpoints (`chat/completions` and
   *  `responses`); empty when no OpenAI endpoint is declared. */
  openai_base: string
  /** Base URL of the Anthropic-compatible endpoints (`messages` and
   *  `count_tokens`); empty when no Anthropic endpoint is declared. */
  anthropic_base: string
  /** API key; may be empty for providers that need no credentials. */
  api_key: string
  /** Maximum idle time between two response chunks, in seconds. */
  idle_timeout: number
  /** Total timeout of a request to the upstream, in seconds. */
  timeout: number
  /** Consecutive failed upstream requests allowed before cooldown. */
  max_retry: number
  /** Maximum exponential cooldown, in seconds. */
  max_cooldown: number
  /** Maximum concurrent requests; 0 means unlimited. */
  max_concurrency: number
  /** Per-model pricing configuration. */
  pricing: UpstreamPricing | null
  /** Quota configuration merged with the current usage. */
  quota: QuotaData
  /** Quota cooldown deadline, RFC3339 UTC; separate from `cooldown_until`. */
  limit_cooldown_until: string | null
  /** Reason of the quota cooldown; currently "quota". */
  limit_reason: string | null
  enable: boolean
  /** Error of the most recent upstream test; `null` when it succeeded. */
  last_error: string | null
  /** Consecutive failed upstream requests since the last success. */
  failure_count: number
  /** End of the current cooldown; `null` when the upstream is selectable. */
  cooldown_until: string | null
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
  endpoints: UpstreamLlmEndpoint[]
  /** Per-model endpoint overrides; omitted or `{}` uses `endpoints` for all
   *  models. */
  model_endpoints?: UpstreamLlmModelEndpoints
  model_schema: ModelSchemas
  /** Base URL for the OpenAI endpoints; required when any is declared. */
  openai_base?: string
  /** Base URL for the Anthropic `messages` endpoint; required when declared. */
  anthropic_base?: string
  /** API key; may be empty for providers that need no credentials. */
  api_key: string
  idle_timeout: number
  timeout: number
  max_retry: number
  max_cooldown: number
  max_concurrency?: number
  /** Per-model pricing; omitted or `{}` means no pricing. */
  pricing?: UpstreamPricing
  /** Daily/monthly quota; omitted or `{}` means no quota. */
  quota?: UpstreamQuota
}

/** Shared configuration of a batch create; name and API key are per item. */
export type UpstreamLlmBatchTemplate = Omit<
  UpstreamLlmCreateInput,
  "name" | "api_key"
>

/** One upstream of a batch create. */
export type UpstreamLlmBatchItem = {
  name: string
  /** API key; may be empty for providers that need no credentials. */
  api_key?: string
}

/** Payload of `POST /upstream-llms/batch-create`. */
export type UpstreamLlmBatchCreateInput = {
  template: UpstreamLlmBatchTemplate
  items: UpstreamLlmBatchItem[]
}

/** One upstream created by a batch operation. */
export type UpstreamLlmBatchCreateResult = {
  id: string
  name: string
}

/** Response data of `POST /upstream-llms/batch-create`. */
export type UpstreamLlmBatchCreateOutput = {
  created: UpstreamLlmBatchCreateResult[]
}

/** Update payload; omitted fields keep their current value. */
export type UpstreamLlmUpdateInput = {
  name?: string
  endpoints?: UpstreamLlmEndpoint[]
  /** Omitted keeps the current overrides; `{}` clears them all. */
  model_endpoints?: UpstreamLlmModelEndpoints
  model_schema?: ModelSchemas
  /** Base URL for the OpenAI endpoints; omitted keeps the current value. */
  openai_base?: string
  /** Base URL for the Anthropic `messages` endpoint; omitted keeps the
   *  current value. */
  anthropic_base?: string
  api_key?: string
  idle_timeout?: number
  timeout?: number
  max_retry?: number
  max_cooldown?: number
  max_concurrency?: number
  /** `{}` clears the pricing. */
  pricing?: UpstreamPricing
  /** `{}` clears the quota. */
  quota?: UpstreamQuota
  enable?: boolean
}

/** Payload of `PATCH /upstream-llms/batch-update`. */
export type UpstreamLlmBatchUpdateInput = {
  ids: string[]
  /** Shared patch; batch update cannot change name or API key. */
  patch: Omit<UpstreamLlmUpdateInput, "name" | "api_key">
}

/** Response data of `PATCH /upstream-llms/batch-update`. */
export type UpstreamLlmBatchUpdateOutput = {
  updated: number
}

/** Backend bounds: name length, base URL length, and page size. */
export const MAX_NAME_LENGTH = 256
export const MAX_BASE_URL_LENGTH = 2048
export const MAX_PAGE_SIZE = 100
/** Backend bound on one batch create. */
export const MAX_BATCH_SIZE = 100

/** Project a detail response onto the list-row shape. */
export function toUpstreamLlmListItem(
  llm: UpstreamLlmData
): UpstreamLlmListItem {
  return {
    id: llm.id,
    name: llm.name,
    endpoints: llm.endpoints,
    models: Object.keys(llm.model_schema),
    enable: llm.enable,
    // The detail endpoint has no live counters; the list keeps its snapshot
    // when a row is patched from a PATCH response (see `updateRow`).
    in_flight: 0,
    max_concurrency: llm.max_concurrency,
    load: 0,
    last_error: llm.last_error,
    quota: llm.quota,
    limit_cooldown_until: llm.limit_cooldown_until,
    limit_reason: llm.limit_reason,
    failure_count: llm.failure_count,
    cooldown_until: llm.cooldown_until,
    created_at: llm.created_at,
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
  endpoint: UpstreamLlmEndpoint[],
  enable: boolean[]
) {
  return [...upstreamLlmsQueryRoot, page, size, q, sort, endpoint, enable]
}

/** Query key for one upstream LLM's detail (view dialog). */
export function upstreamLlmQueryKey(id: string) {
  return [...upstreamLlmsQueryRoot, "detail", id]
}

/**
 * List upstream LLMs; `q` filters by name or model id, `endpoint` keeps only
 * upstreams declaring one of the given endpoints (empty = all), `enable` keeps
 * only the given enable states (empty = both), and no `sort` means newest
 * first.
 */
export function getUpstreamLlms(
  page: number,
  size: number,
  q = "",
  sort: UpstreamLlmSort | null = null,
  endpoint: UpstreamLlmEndpoint[] = [],
  enable: boolean[] = []
) {
  return apiRequest<UpstreamLlmPageData>("/upstream-llms", {
    params: {
      page,
      size,
      q: q || undefined,
      sort: sort ?? undefined,
      // The backend expects repeated `endpoint[]` / `enable[]` parameters; an
      // empty array simply adds none.
      "endpoint[]": endpoint,
      "enable[]": enable,
    },
  })
}

/** Fetch one upstream LLM by id, including its model schemas. */
export function getUpstreamLlm(id: string) {
  return apiRequest<UpstreamLlmData>(`/upstream-llms/${id}`)
}

/** Short stale window: PATCH responses keep the cache fresh. */
const UPSTREAM_LLM_DETAIL_STALE_TIME = 60_000

/** Shared detail query, reused by view/edit/clone. */
export function upstreamLlmDetailQuery(id: string) {
  return queryOptions({
    queryKey: upstreamLlmQueryKey(id),
    queryFn: async () => (await getUpstreamLlm(id)).data,
    staleTime: UPSTREAM_LLM_DETAIL_STALE_TIME,
  })
}

/** Schema-fetch payload accepted by `POST /upstream-llms/schema`. */
export type UpstreamLlmSchemaInput = {
  /** Full URL of the upstream model-list endpoint. */
  url: string
  api_key: string
}

/**
 * Discover every model exposed by the upstream's model-list URL. Failures are
 * not toasted here; the caller shows the backend detail reason.
 */
export function fetchUpstreamLlmModels(
  values: UpstreamLlmSchemaInput,
  signal?: AbortSignal
) {
  return apiRequest<{ model_schema: ModelSchemas }>("/upstream-llms/schema", {
    method: "POST",
    json: values,
    signal,
    silent: true,
  })
}

/** Create an upstream LLM; returns HTTP 201 + the created item. */
export function createUpstreamLlm(values: UpstreamLlmCreateInput) {
  return apiRequest<UpstreamLlmData>("/upstream-llms", {
    method: "POST",
    json: values,
  })
}

/** Create one upstream per item from a shared template, atomically. */
export function createUpstreamLlmsBatch(values: UpstreamLlmBatchCreateInput) {
  return apiRequest<UpstreamLlmBatchCreateOutput>(
    "/upstream-llms/batch-create",
    {
      method: "POST",
      json: values,
    }
  )
}

/** Update an upstream LLM; returns the updated item. */
export function updateUpstreamLlm(id: string, values: UpstreamLlmUpdateInput) {
  return apiRequest<UpstreamLlmData>(`/upstream-llms/${id}`, {
    method: "PATCH",
    json: values,
  })
}

/** Apply one shared patch to every id, atomically. */
export function updateUpstreamLlmsBatch(values: UpstreamLlmBatchUpdateInput) {
  return apiRequest<UpstreamLlmBatchUpdateOutput>(
    "/upstream-llms/batch-update",
    {
      method: "PATCH",
      json: values,
    }
  )
}

/** Reset the current daily/monthly usage to zero; returns the updated item. */
export function resetUpstreamLlmUsage(id: string) {
  return apiRequest<UpstreamLlmData>(`/upstream-llms/${id}/reset-usage`, {
    method: "POST",
  })
}

/** Outcome of testing one declared endpoint. */
export type UpstreamLlmTestResult = {
  endpoint: UpstreamLlmEndpoint
  /** Failure reason; `null` when the endpoint answered as expected. */
  error: string | null
}

/**
 * Test every declared endpoint with `model`. Both success and the 3002
 * failure carry one result per endpoint; failures arrive as an `ApiError`.
 */
export function testUpstreamLlm(id: string, model: string) {
  return apiRequest<UpstreamLlmTestResult[]>(`/upstream-llms/${id}/test`, {
    method: "POST",
    json: { model },
    silent: true,
  })
}

/** Per-endpoint results carried by a failed test, when the backend sent them. */
export function testFailureResults(error: unknown): UpstreamLlmTestResult[] {
  return error instanceof ApiError && Array.isArray(error.data)
    ? (error.data as UpstreamLlmTestResult[])
    : []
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

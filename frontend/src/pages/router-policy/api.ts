import { queryOptions } from "@tanstack/react-query"

import type { ModelSchemas } from "@/components/model-schema/types.ts"
import { apiRequest } from "@/lib/api"
import { getUpstreamLlms, upstreamLlmsQueryRoot } from "../upstream-llm/api.ts"

/** One router policy list row; detail-only fields are fetched by id. */
export type RouterPolicyListItem = {
  id: string
  name: string
  /** Evaluation priority; unique across policies. */
  priority: number
  /** Model ids supported by the policy. */
  models: string[]
  /** How upstream endpoints are selected and converted. */
  conversion: RouterPolicyConversion
  enable: boolean
  /** Error of the most recent evaluation; `null` when it succeeded. */
  last_error: string | null
  created_at: string
  updated_at: string
}

/** Protocol conversion behavior when routing through a policy. */
export type RouterPolicyConversion = "never" | "native_first" | "always"

/** Conversion modes in display order. */
export const CONVERSION_MODES = ["never", "native_first", "always"] as const

/** Create-form default: native endpoints first, then converted ones. */
export const DEFAULT_CONVERSION: RouterPolicyConversion = "native_first"

/** One router policy as returned by the detail endpoint (snake_case). */
export type RouterPolicyData = Omit<RouterPolicyListItem, "models"> & {
  /** CEL expression deciding whether the policy applies. */
  condition: string
  /** CEL expression producing the routing decision. */
  policy: string
  /** Model schemas supported by the policy, keyed by model id. */
  model_schema: ModelSchemas
}

/** Project a detail response onto the list-row shape. */
export function toRouterPolicyListItem(
  policy: RouterPolicyData
): RouterPolicyListItem {
  return {
    id: policy.id,
    name: policy.name,
    priority: policy.priority,
    models: Object.keys(policy.model_schema),
    conversion: policy.conversion,
    enable: policy.enable,
    last_error: policy.last_error,
    created_at: policy.created_at,
    updated_at: policy.updated_at,
  }
}

/** One page of the router policy list. */
export type RouterPolicyPageData = {
  total: number
  data: RouterPolicyListItem[]
}

/** Create payload; the server enables the policy and generates the id. */
export type RouterPolicyCreateInput = {
  name: string
  priority: number
  model_schema: ModelSchemas
  condition: string
  policy: string
  conversion: RouterPolicyConversion
}

/** Update payload; omitted fields keep their current value. */
export type RouterPolicyUpdateInput = {
  name?: string
  priority?: number
  model_schema?: ModelSchemas
  condition?: string
  policy?: string
  conversion?: RouterPolicyConversion
  enable?: boolean
}

/** Backend bounds: name length and page size. */
export const MAX_NAME_LENGTH = 256
export const MAX_PAGE_SIZE = 100

/** Query-key root; invalidating this prefix refreshes every cached page. */
export const routerPoliciesQueryRoot = ["router-policies"] as const

/** Sort expressions accepted by `GET /router-policies`. */
export type RouterPolicySort =
  "priority" | "-priority" | "created_at" | "-created_at"

/** Query key for one page of the list; every list filter is part of the key. */
export function routerPoliciesQueryKey(
  page: number,
  size: number,
  q: string,
  sort: RouterPolicySort | null,
  enable: boolean[]
) {
  return [...routerPoliciesQueryRoot, page, size, q, sort, enable]
}

/** Query key for one router policy's detail (view dialog). */
export function routerPolicyQueryKey(id: string) {
  return [...routerPoliciesQueryRoot, "detail", id]
}

/**
 * List router policies; `q` filters by name, `enable` keeps only the given
 * enable states (empty = both), and no `sort` means lowest priority first.
 */
export function getRouterPolicies(
  page: number,
  size: number,
  q = "",
  sort: RouterPolicySort | null = null,
  enable: boolean[] = []
) {
  return apiRequest<RouterPolicyPageData>("/router-policies", {
    params: {
      page,
      size,
      q: q || undefined,
      sort: sort ?? undefined,
      // The backend expects repeated `enable[]` parameters; an empty array
      // simply adds none.
      "enable[]": enable,
    },
  })
}

/** Fetch one router policy by id, including its model schemas. */
export function getRouterPolicy(id: string) {
  return apiRequest<RouterPolicyData>(`/router-policies/${id}`)
}

/**
 * Detail is refreshed by the PATCH responses written into the cache, so a
 * short stale window avoids refetching it when view/edit/clone open in a row.
 */
const ROUTER_POLICY_DETAIL_STALE_TIME = 60_000

/**
 * Shared detail query options: the view/edit dialogs use it with `useQuery`,
 * and Clone uses it with `queryClient.fetchQuery` (which also fills the cache
 * and shares in-flight requests).
 */
export function routerPolicyDetailQuery(id: string) {
  return queryOptions({
    queryKey: routerPolicyQueryKey(id),
    queryFn: async () => (await getRouterPolicy(id)).data,
    staleTime: ROUTER_POLICY_DETAIL_STALE_TIME,
  })
}

/** Create a router policy; returns HTTP 201 + the created item. */
export function createRouterPolicy(values: RouterPolicyCreateInput) {
  return apiRequest<RouterPolicyData>("/router-policies", {
    method: "POST",
    json: values,
  })
}

/** Update a router policy; returns the updated item. */
export function updateRouterPolicy(
  id: string,
  values: RouterPolicyUpdateInput
) {
  return apiRequest<RouterPolicyData>(`/router-policies/${id}`, {
    method: "PATCH",
    json: values,
  })
}

/** Delete a router policy; returns HTTP 204 (no body). */
export function deleteRouterPolicy(id: string) {
  return apiRequest<void>(`/router-policies/${id}`, { method: "DELETE" })
}

/** Batch-delete router policies; returns HTTP 204 (no body). */
export function deleteRouterPolicies(ids: string[]) {
  return apiRequest<void>("/router-policies/batch-delete", {
    method: "POST",
    json: { ids },
  })
}

/**
 * Check that `expr` is a syntactically valid CEL expression. Success returns
 * no data; an invalid expression is a business error whose `data` is the parse
 * error (`apiErrorDetail`). `silent` leaves the toast to the caller.
 */
export function checkRouterPolicyCel(expr: string) {
  return apiRequest<void>("/router-policies/check-cel", {
    method: "POST",
    json: { expr },
    silent: true,
  })
}

/** Number of upstreams fetched per quick-add lookup page. */
const OPTION_LOOKUP_PAGE_SIZE = 10

/** Narrowed lookup result kept in the query cache (no full upstream rows). */
export type UpstreamLlmOptions = {
  /** Distinct model ids across the matched upstreams, sorted. */
  models: string[]
  /** Routing targets across the matched upstreams, sorted: the bare
   *  `<upstream name>` (the requested model is passed through unchanged) and
   *  `<upstream name>.<model id>` for every supported model. */
  targets: string[]
  /** Whether more upstreams match beyond the returned page. */
  hasMore: boolean
}

/**
 * Query key for one quick-add lookup page. Sharing the upstream list's root
 * prefix lets its invalidations refresh suggestions.
 */
export function upstreamLlmOptionsQueryKey(q: string, target: boolean) {
  return [
    ...upstreamLlmsQueryRoot,
    "options",
    target ? "target" : "model",
    q,
  ] as const
}

/**
 * Model ids and routing targets offered by the quick-add controls: searches
 * enabled upstreams server-side (matching the upstream name or a model id,
 * like the list search) and flattens one page of results. A target lookup
 * turns the `<name>.<model>` dot into `+`, which the backend reads as an AND
 * between the upstream name and a model id. `hasMore` tells whether more
 * upstreams match beyond that page.
 */
export async function getUpstreamLlmOptions(
  q = "",
  target = false
): Promise<UpstreamLlmOptions> {
  const term = target ? q.replace(/\./g, "+") : q
  const { data } = await getUpstreamLlms(
    1,
    OPTION_LOOKUP_PAGE_SIZE,
    term,
    null,
    [],
    [true]
  )
  const models = new Set<string>()
  const targets = new Set<string>()
  for (const item of data.data) {
    // Target without a model: the backend keeps the client-requested model
    // as-is when routing to the upstream.
    targets.add(item.name)
    for (const model of item.models) {
      models.add(model)
      targets.add(`${item.name}.${model}`)
    }
  }
  return {
    models: [...models].sort(),
    targets: [...targets].sort(),
    hasMore: data.total > data.data.length,
  }
}

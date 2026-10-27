import { apiRequest } from "@/lib/api"
import { getUpstreamLlms, upstreamLlmsQueryRoot } from "../upstream-llm/api.ts"

/** One router policy as returned by the backend (snake_case, no renames). */
export type RouterPolicyData = {
  id: string
  name: string
  /** Evaluation priority; unique across policies. */
  priority: number
  /** CEL expression deciding whether the policy applies. */
  condition: string
  /** CEL expression producing the routing decision. */
  policy: string
  enable: boolean
  /** Error of the most recent evaluation; `null` when it succeeded. */
  last_error: string | null
  /** Whether to continue evaluating subsequent policies. */
  continue: boolean
  created_at: string
  updated_at: string
}

/** One page of the router policy list. */
export type RouterPolicyPageData = {
  total: number
  data: RouterPolicyData[]
}

/** Create payload; the server enables the policy and generates the id. */
export type RouterPolicyCreateInput = {
  name: string
  priority: number
  condition: string
  policy: string
  continue: boolean
}

/** Update payload; omitted fields keep their current value. */
export type RouterPolicyUpdateInput = {
  name?: string
  priority?: number
  condition?: string
  policy?: string
  enable?: boolean
  continue?: boolean
}

/** Backend bounds: name length and page size. */
export const MAX_NAME_LENGTH = 256
export const MAX_PAGE_SIZE = 100

/** Signed 32-bit bounds of `priority`. */
export const MIN_PRIORITY = -2147483648
export const MAX_PRIORITY = 2147483647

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

/** Fetch one router policy by id. */
export function getRouterPolicy(id: string) {
  return apiRequest<RouterPolicyData>(`/router-policies/${id}`)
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
 * Parse the priority draft; `null` when it is empty or not a signed 32-bit
 * integer.
 */
export function parsePriority(value: string): number | null {
  const text = value.trim()
  if (!/^-?\d+$/.test(text)) {
    return null
  }
  const parsed = Number(text)
  return parsed >= MIN_PRIORITY && parsed <= MAX_PRIORITY ? parsed : null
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

/** Maximum number of upstream LLM names offered by the quick-add lookup. */
export const UPSTREAM_LLM_OPTION_LIMIT = 10

/** Narrowed lookup result kept in the query cache (no full upstream rows). */
export type UpstreamLlmOptions = {
  total: number
  names: string[]
}

/**
 * Query key for the quick-add name lookup, keyed by the search term. Sharing
 * the upstream list's root prefix lets its invalidations refresh suggestions.
 */
export function upstreamLlmOptionsQueryKey(q: string) {
  return [...upstreamLlmsQueryRoot, "options", q] as const
}

/**
 * Search enabled upstream LLM names for the quick-add control: default server
 * order (newest first), at most `UPSTREAM_LLM_OPTION_LIMIT` rows. Only the
 * names and total are retained; `total` tells whether more matches exist.
 */
export async function getUpstreamLlmOptions(
  q = ""
): Promise<UpstreamLlmOptions> {
  const { data } = await getUpstreamLlms(
    1,
    UPSTREAM_LLM_OPTION_LIMIT,
    q,
    null,
    [],
    [true]
  )
  return { total: data.total, names: data.data.map((item) => item.name) }
}

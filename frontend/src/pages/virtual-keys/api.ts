import { apiRequest } from "@/lib/api"
import type { BaseQuota, QuotaData } from "@/lib/quota.ts"
import type {
  RouterPolicyListItem,
  RouterPolicyPageData,
} from "../router-policy/api.ts"

/** What happens to requests over the configured quota. */
export type QuotaOverLimit = "reject" | "degrade"

/** Virtual-key quota configuration accepted by create/update. */
export type VirtualKeyQuota = BaseQuota & {
  over_limit?: QuotaOverLimit | null
  /** Priority applied when `over_limit` is "degrade". */
  degraded_priority?: number | null
}

/** Virtual-key quota returned by the API: configuration merged with usage. */
export type VirtualKeyQuotaData = QuotaData & {
  /** Always present in responses. */
  over_limit: QuotaOverLimit
  /** Priority used when `over_limit` is "degrade". */
  degraded_priority: number | null
}

/** One virtual key as returned by the list/detail/create/update endpoints. */
export type VirtualKeyData = {
  id: string
  name: string
  key: string
  priority: number
  enable: boolean
  /** Quota configuration merged with the current usage. */
  quota: VirtualKeyQuotaData
  created_at: string
  updated_at: string
}

/** One page of the virtual-key list. */
export type VirtualKeyPageData = {
  total: number
  data: VirtualKeyData[]
}

/** Create payload; `key` omitted → the server generates "sk-dl-<uuid>". */
export type VirtualKeyCreateInput = {
  name: string
  priority: number
  key?: string
  /** `{}` or omitted means no quota. */
  quota?: VirtualKeyQuota
}

/** Update payload; omitted fields keep their current value. */
export type VirtualKeyUpdateInput = {
  name?: string
  priority?: number
  enable?: boolean
  /** `{}` clears the quota. */
  quota?: VirtualKeyQuota
}

/** Backend bound: maximum length of a name or key, in characters. */
export const MAX_LENGTH = 256

/** Backend bound: `1 <= size <= 100`. */
export const MAX_PAGE_SIZE = 100

/** Query-key root; invalidating this prefix refreshes every cached page. */
export const virtualKeysQueryRoot = ["virtual-keys"] as const

/** Sort expressions accepted by `GET /virtual-keys`. */
export type VirtualKeySort =
  "priority" | "-priority" | "created_at" | "-created_at"

/** Query key for one page of the list; every list filter is part of the key. */
export function virtualKeysQueryKey(
  page: number,
  size: number,
  q: string,
  sort: VirtualKeySort | null,
  enable: boolean[]
) {
  return [...virtualKeysQueryRoot, page, size, q, sort, enable]
}

/** Query key for one virtual key's detail (view dialog). */
export function virtualKeyQueryKey(id: string) {
  return [...virtualKeysQueryRoot, "detail", id]
}

/**
 * List virtual keys; `q` filters by name, `enable` keeps only the given enable
 * states (empty = both), and no `sort` means newest first.
 */
export function getVirtualKeys(
  page: number,
  size: number,
  q = "",
  sort: VirtualKeySort | null = null,
  enable: boolean[] = []
) {
  return apiRequest<VirtualKeyPageData>("/virtual-keys", {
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

/** Fetch one virtual key by id, including its merged quota. */
export function getVirtualKey(id: string) {
  return apiRequest<VirtualKeyData>(`/virtual-keys/${id}`)
}

/** Create a virtual key; returns HTTP 201 + the created item. */
export function createVirtualKey(values: VirtualKeyCreateInput) {
  return apiRequest<VirtualKeyData>("/virtual-keys", {
    method: "POST",
    json: values,
  })
}

/** Update a virtual key; returns the updated item. */
export function updateVirtualKey(id: string, values: VirtualKeyUpdateInput) {
  return apiRequest<VirtualKeyData>(`/virtual-keys/${id}`, {
    method: "PATCH",
    json: values,
  })
}

/** Reset the current daily/monthly usage to zero; returns the updated item. */
export function resetVirtualKeyUsage(id: string) {
  return apiRequest<VirtualKeyData>(`/virtual-keys/${id}/reset-usage`, {
    method: "POST",
  })
}

/** Delete a virtual key; returns HTTP 204 (no body). */
export function deleteVirtualKey(id: string) {
  return apiRequest<void>(`/virtual-keys/${id}`, { method: "DELETE" })
}

/** Batch-delete virtual keys; returns HTTP 204 (no body). */
export function deleteVirtualKeys(ids: string[]) {
  return apiRequest<void>("/virtual-keys/batch-delete", {
    method: "POST",
    json: { ids },
  })
}

/** Query-key root for a virtual key's authorized router policies. */
export const virtualKeyRouterPoliciesQueryRoot = [
  "virtual-key-router-policies",
] as const

/** Query-key scope shared by every cached policy list/id set of `vkId`. */
export function virtualKeyRouterPoliciesQueryScope(vkId: string) {
  return [...virtualKeyRouterPoliciesQueryRoot, vkId]
}

/** Query key for one page of a virtual key's authorized policies. */
export function virtualKeyRouterPoliciesQueryKey(
  vkId: string,
  page: number,
  size: number,
  q: string
) {
  return [...virtualKeyRouterPoliciesQueryScope(vkId), page, size, q]
}

/** Query key for every authorized policy id of a virtual key. */
export function virtualKeyRouterPolicyIdsQueryKey(vkId: string) {
  return [...virtualKeyRouterPoliciesQueryScope(vkId), "ids"]
}

/**
 * List the router policies authorized to virtual key `vkId`; `q` filters by
 * name and no sort means priority ascending.
 */
export function getVirtualKeyRouterPolicies(
  vkId: string,
  page: number,
  size: number,
  q = ""
) {
  return apiRequest<RouterPolicyPageData>(
    `/virtual-keys/${vkId}/router-policies`,
    { params: { page, size, q: q || undefined } }
  )
}

/** All authorized policy ids: first page, then the rest in parallel. */
export async function getVirtualKeyRouterPolicyIds(vkId: string) {
  const first = (await getVirtualKeyRouterPolicies(vkId, 1, MAX_PAGE_SIZE)).data
  const pageCount = Math.ceil(first.total / MAX_PAGE_SIZE)
  const rest = await Promise.all(
    Array.from({ length: Math.max(0, pageCount - 1) }, (_, index) =>
      getVirtualKeyRouterPolicies(vkId, index + 2, MAX_PAGE_SIZE)
    )
  )
  return [
    ...first.data.map((policy) => policy.id),
    ...rest.flatMap(({ data }) => data.data.map((policy) => policy.id)),
  ]
}

/**
 * Authorize router policies to virtual key `vkId`; the backend ignores ids
 * that are already authorized. Returns HTTP 201 + the requested policies.
 */
export function addVirtualKeyRouterPolicies(vkId: string, ids: string[]) {
  return apiRequest<RouterPolicyListItem[]>(
    `/virtual-keys/${vkId}/router-policies`,
    { method: "POST", json: { ids } }
  )
}

/** Remove one policy authorization; returns HTTP 204 (no body). */
export function deleteVirtualKeyRouterPolicy(vkId: string, policyId: string) {
  return apiRequest<void>(`/virtual-keys/${vkId}/router-policies/${policyId}`, {
    method: "DELETE",
  })
}

/** Batch-remove policy authorizations; returns HTTP 204 (no body). */
export function deleteVirtualKeyRouterPolicies(vkId: string, ids: string[]) {
  return apiRequest<void>(
    `/virtual-keys/${vkId}/router-policies/batch-delete`,
    { method: "POST", json: { ids } }
  )
}

/** One upstream MCP with the tools authorized to a virtual key. */
export type VirtualKeyMcpToolGroup = {
  upstream_mcp_id: string
  upstream_mcp_name: string
  tools: string[]
}

/** Authorized MCP tools grouped by upstream MCP. */
export type VirtualKeyMcpToolList = {
  items: VirtualKeyMcpToolGroup[]
}

/** Tools requested for one upstream MCP. */
export type VirtualKeyMcpToolGrant = {
  upstream_mcp_id: string
  tools: string[]
}

/** Query-key root for a virtual key's authorized MCP tools. */
export const virtualKeyMcpToolsQueryRoot = ["virtual-key-mcp-tools"] as const

export function virtualKeyMcpToolsQueryKey(vkId: string) {
  return [...virtualKeyMcpToolsQueryRoot, vkId] as const
}

/** List the MCP tools authorized to virtual key `vkId`. */
export function getVirtualKeyMcpTools(vkId: string) {
  return apiRequest<VirtualKeyMcpToolList>(`/virtual-keys/${vkId}/mcp-tools`)
}

/** Authorize tools; returns the full updated group list. */
export function addVirtualKeyMcpTools(
  vkId: string,
  items: VirtualKeyMcpToolGrant[]
) {
  return apiRequest<VirtualKeyMcpToolList>(`/virtual-keys/${vkId}/mcp-tools`, {
    method: "POST",
    json: { items },
  })
}

/** Revoke tools; returns HTTP 204 (no body). */
export function deleteVirtualKeyMcpTools(
  vkId: string,
  items: VirtualKeyMcpToolGrant[]
) {
  return apiRequest<void>(`/virtual-keys/${vkId}/mcp-tools/batch-delete`, {
    method: "POST",
    json: { items },
  })
}

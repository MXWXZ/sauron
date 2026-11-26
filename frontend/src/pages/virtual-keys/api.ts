import { queryOptions } from "@tanstack/react-query"

import { apiRequest } from "@/lib/api"
import type { BaseQuota, QuotaUsage } from "@/lib/quota.ts"
import type {
  RouterPolicyListItem,
  RouterPolicyPageData,
} from "../router-policy/api.ts"

/** What happens to requests over the configured quota. */
export type QuotaOverLimit = "reject" | "degrade"

/** Virtual-key quota: shared limits plus the over-limit behavior. */
export type VirtualKeyQuota = BaseQuota & {
  over_limit?: QuotaOverLimit | null
  /** Priority applied when `over_limit` is "degrade". */
  degraded_priority?: number | null
}

/** One virtual-key list row; the quota configuration is detail-only. */
export type VirtualKeyListItem = {
  id: string
  name: string
  key: string
  priority: number
  enable: boolean
  quota_usage: QuotaUsage
  created_at: string
  updated_at: string
}

/** One virtual key as returned by the detail/create/update endpoints. */
export type VirtualKeyData = VirtualKeyListItem & {
  quota: VirtualKeyQuota | null
}

/** Project a detail response onto the list-row shape. */
export function toVirtualKeyListItem(vk: VirtualKeyData): VirtualKeyListItem {
  return {
    id: vk.id,
    name: vk.name,
    key: vk.key,
    priority: vk.priority,
    enable: vk.enable,
    quota_usage: vk.quota_usage,
    created_at: vk.created_at,
    updated_at: vk.updated_at,
  }
}

/** One page of the virtual-key list. */
export type VirtualKeyPageData = {
  total: number
  data: VirtualKeyListItem[]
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

/** Fetch one virtual key by id, including its quota configuration. */
export function getVirtualKey(id: string) {
  return apiRequest<VirtualKeyData>(`/virtual-keys/${id}`)
}

/**
 * Shared detail query for the view and edit dialogs; a short stale window
 * avoids duplicate detail GETs when both open in a row.
 */
export function virtualKeyDetailQuery(id: string) {
  return queryOptions({
    queryKey: virtualKeyQueryKey(id),
    queryFn: async () => (await getVirtualKey(id)).data,
    staleTime: 60_000,
  })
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

/**
 * Every router policy id authorized to virtual key `vkId`; the add dialog uses
 * them to disable already-authorized rows. Fetches the first page for its
 * `total`, then requests the remaining pages in parallel.
 */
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

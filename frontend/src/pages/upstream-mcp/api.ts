import { queryOptions } from "@tanstack/react-query"

import { ApiError, apiRequest } from "@/lib/api"

/** One discovered MCP tool as stored by the backend. */
export type McpTool = {
  description?: string | null
  /** JSON schema of the tool input, supplied by the MCP server. */
  input_schema?: unknown
  /** Remaining `tools/list` fields are preserved as-is. */
  [key: string]: unknown
}

/** Discovered tools keyed by tool name. */
export type McpTools = Record<string, McpTool>

/** One upstream MCP list row; detail-only fields are fetched by id. */
export type UpstreamMcpListItem = {
  id: string
  name: string
  url: string
  /** Tool names discovered from the server. */
  tools: string[]
  enable: boolean
  /** Error of the most recent upstream request or tool discovery. */
  last_error: string | null
  created_at: string
  updated_at: string
}

/** One upstream MCP as returned by the detail endpoint. */
export type UpstreamMcpData = {
  id: string
  name: string
  url: string
  /** Headers sent with every request, e.g. `Authorization`. */
  headers: Record<string, string>
  /** Full tool definitions keyed by tool name. */
  tools: McpTools
  /** Maximum idle time between two response chunks, in seconds. */
  idle_timeout: number
  /** Total timeout of a request to the upstream, in seconds. */
  timeout: number
  enable: boolean
  /** Error of the most recent upstream request or tool discovery. */
  last_error: string | null
  created_at: string
  updated_at: string
}

/** One page of the upstream MCP list. */
export type UpstreamMcpPageData = {
  total: number
  data: UpstreamMcpListItem[]
}

/** Create payload; the server enables the upstream and generates the id. */
export type UpstreamMcpCreateInput = {
  name: string
  url: string
  headers: Record<string, string>
  tools: McpTools
  idle_timeout: number
  timeout: number
}

/** Update payload; omitted fields keep their current value. `tools` replaces
 *  the whole tool map. */
export type UpstreamMcpUpdateInput = Partial<UpstreamMcpCreateInput> & {
  enable?: boolean
}

/** Backend bounds: name/URL lengths and page size. */
export const MAX_NAME_LENGTH = 256
export const MAX_URL_LENGTH = 2048
export const MAX_PAGE_SIZE = 100

/** Project a detail response onto the list-row shape. */
export function toUpstreamMcpListItem(
  mcp: UpstreamMcpData
): UpstreamMcpListItem {
  return {
    id: mcp.id,
    name: mcp.name,
    url: mcp.url,
    tools: Object.keys(mcp.tools),
    enable: mcp.enable,
    last_error: mcp.last_error,
    created_at: mcp.created_at,
    updated_at: mcp.updated_at,
  }
}

/** Query-key root; invalidating this prefix refreshes every cached page. */
export const upstreamMcpsQueryRoot = ["upstream-mcps"] as const

/** Sort expressions accepted by `GET /upstream-mcps`. */
export type UpstreamMcpSort = "created_at" | "-created_at"

/** Query key for one page of the list; every list filter is part of the key. */
export function upstreamMcpsQueryKey(
  page: number,
  size: number,
  q: string,
  sort: UpstreamMcpSort | null,
  enable: boolean[]
) {
  return [...upstreamMcpsQueryRoot, page, size, q, sort, enable]
}

/** Query key for one upstream MCP's detail (view/edit/clone). */
export function upstreamMcpQueryKey(id: string) {
  return [...upstreamMcpsQueryRoot, "detail", id]
}

/**
 * List upstream MCPs; `q` matches names, ids and tool names, `enable` keeps
 * only the given enable states (empty = both), and no `sort` means newest
 * first.
 */
export function getUpstreamMcps(
  page: number,
  size: number,
  q = "",
  sort: UpstreamMcpSort | null = null,
  enable: boolean[] = []
) {
  return apiRequest<UpstreamMcpPageData>("/upstream-mcps", {
    params: {
      page,
      size,
      q: q || undefined,
      sort: sort ?? undefined,
      // The backend expects a repeated `enable[]` parameter; an empty array
      // simply adds none.
      "enable[]": enable,
    },
  })
}

/** Fetch one upstream MCP by id, including the full tool schemas. */
export function getUpstreamMcp(id: string) {
  return apiRequest<UpstreamMcpData>(`/upstream-mcps/${id}`)
}

/** Short stale window: PATCH responses keep the cache fresh. */
const UPSTREAM_MCP_DETAIL_STALE_TIME = 60_000

/** Shared detail query, reused by view/edit/clone. */
export function upstreamMcpDetailQuery(id: string) {
  return queryOptions({
    queryKey: upstreamMcpQueryKey(id),
    queryFn: async () => (await getUpstreamMcp(id)).data,
    staleTime: UPSTREAM_MCP_DETAIL_STALE_TIME,
  })
}

/** Create an upstream MCP; returns HTTP 201 + the created item. */
export function createUpstreamMcp(values: UpstreamMcpCreateInput) {
  return apiRequest<UpstreamMcpData>("/upstream-mcps", {
    method: "POST",
    json: values,
  })
}

/** Update an upstream MCP; returns the updated item. */
export function updateUpstreamMcp(id: string, values: UpstreamMcpUpdateInput) {
  return apiRequest<UpstreamMcpData>(`/upstream-mcps/${id}`, {
    method: "PATCH",
    json: values,
  })
}

/** Delete an upstream MCP; returns HTTP 204 (no body). */
export function deleteUpstreamMcp(id: string) {
  return apiRequest<void>(`/upstream-mcps/${id}`, { method: "DELETE" })
}

/** Batch-delete upstream MCPs; returns HTTP 204 (no body). */
export function deleteUpstreamMcps(ids: string[]) {
  return apiRequest<void>("/upstream-mcps/batch-delete", {
    method: "POST",
    json: { ids },
  })
}

/** Outcome of testing an upstream MCP against its stored tool schema. */
export type UpstreamMcpTestResult = {
  /** Failure reason; `null` when the fetched schema matches the stored one. */
  error: string | null
}

/**
 * Test an upstream MCP against its stored tool schema; the outcome is stored
 * in `last_error`. Success returns `{ error: null }`; a failed test is a
 * business error whose `data` carries the failure reason
 * (`testFailureReason`). `silent` leaves the toast to the caller.
 */
export function testUpstreamMcp(id: string) {
  return apiRequest<UpstreamMcpTestResult>(`/upstream-mcps/${id}/test`, {
    method: "POST",
    silent: true,
  })
}

/** Failure reason carried by a failed test, when the backend attached one. */
export function testFailureReason(error: unknown) {
  if (!(error instanceof ApiError)) {
    return undefined
  }
  const data = error.data
  if (typeof data !== "object" || data === null) {
    return undefined
  }
  const reason = (data as { error?: unknown }).error
  return typeof reason === "string" ? reason : undefined
}

/** URL and headers needed to discover a server's tools. */
export type UpstreamMcpToolsFetchInput = {
  url: string
  headers: Record<string, string>
}

/**
 * Discover every tool exposed by the MCP server at `url`. Failures are not
 * toasted here; the caller shows the backend detail reason.
 */
export function fetchUpstreamMcpTools(
  values: UpstreamMcpToolsFetchInput,
  signal?: AbortSignal
) {
  return apiRequest<{ tools: McpTools }>("/upstream-mcps/schema", {
    method: "POST",
    json: values,
    signal,
    silent: true,
  })
}

/** Query key for the complete upstream MCP list (pickers and status joins). */
export const allUpstreamMcpsQueryKey = [
  ...upstreamMcpsQueryRoot,
  "all",
] as const

/** Every upstream MCP across all pages. */
export async function getAllUpstreamMcps() {
  const first = (await getUpstreamMcps(1, MAX_PAGE_SIZE)).data
  const pages = Math.ceil(first.total / MAX_PAGE_SIZE)
  const rest = await Promise.all(
    Array.from({ length: Math.max(0, pages - 1) }, (_, index) =>
      getUpstreamMcps(index + 2, MAX_PAGE_SIZE)
    )
  )
  return [...first.data, ...rest.flatMap((page) => page.data.data)]
}

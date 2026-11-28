import { apiRequest } from "@/lib/api"
import { lastHourRange } from "@/lib/time-range.ts"
import { getUpstreamMcps, upstreamMcpsQueryRoot } from "../upstream-mcp/api.ts"

/** One MCP log list row. */
export type McpLogData = {
  id: string
  upstream_mcp_id: string
  upstream_mcp_name: string
  virtual_key_id: string
  virtual_key_name: string
  tool_name: string
  /** Upstream HTTP status code; null when no HTTP response was received. */
  http_code: number | null
  /** JSON-RPC error code; null when the call did not fail at that layer. */
  jsonrpc_code: number | null
  /** Value of `isError` in the tool result; null when there was no result. */
  tool_is_error: boolean | null
  /** Error text of the failing layer. */
  error: string | null
  duration_ms: number | null
  created_at: string
  updated_at: string
}

/** Full MCP log, including the detail-only fields. */
export type McpLogDetail = McpLogData & {
  session_id: string | null
  client_ip: string | null
  user_agent: string | null
}

export type McpLogPageData = {
  total: number
  data: McpLogData[]
}

/** Selected entity filter: its id plus the name shown in the trigger. */
export type McpLogEntity = { id: string; name: string }

/** Filter-bar state; the exact-match text terms are committed separately. */
export type McpLogFilters = {
  /** Empty = both; a single value sends `error=true|false`. */
  error: boolean[]
  /** Tool names; empty = all. */
  tool: string[]
  upstream: McpLogEntity | null
  virtualKey: McpLogEntity | null
  /** RFC3339 bounds on `created_at`; null means unbounded. */
  from: string | null
  to: string | null
}

/** Full query filter, including the debounced exact-match text terms. */
export type McpLogQuery = McpLogFilters & {
  sessionId: string
  clientIp: string
}

/** Default filter state: every category, restricted to the last hour. */
export function defaultMcpLogFilters(): McpLogFilters {
  return {
    error: [],
    tool: [],
    upstream: null,
    virtualKey: null,
    ...lastHourRange(),
  }
}

/** Backend bound for the page size. */
export const MAX_PAGE_SIZE = 100

/** Query-key root; invalidating this prefix refreshes every cached page. */
export const mcpLogsQueryRoot = ["mcp-logs"] as const

/** Sort expressions accepted by `GET /mcp-logs` (default: newest first). */
export type McpLogSort =
  "created_at" | "-created_at" | "duration_ms" | "-duration_ms"

export function mcpLogsQueryKey(
  page: number,
  size: number,
  filters: McpLogQuery,
  sort: McpLogSort | null
) {
  return [...mcpLogsQueryRoot, page, size, filters, sort] as const
}

/** Query key for one MCP log's detail. */
export function mcpLogDetailQueryKey(id: string) {
  return [...mcpLogsQueryRoot, "detail", id] as const
}

export function getMcpLogs(
  page: number,
  size: number,
  filters: McpLogQuery,
  sort: McpLogSort | null
) {
  return apiRequest<McpLogPageData>("/mcp-logs", {
    params: {
      page,
      size,
      sort: sort ?? undefined,
      from: filters.from ?? undefined,
      to: filters.to ?? undefined,
      // Both (or neither) selected means no restriction.
      error: filters.error.length === 1 ? filters.error[0] : undefined,
      upstream_mcp_id: filters.upstream?.id,
      virtual_key_id: filters.virtualKey?.id,
      session_id: filters.sessionId || undefined,
      client_ip: filters.clientIp || undefined,
      // The backend expects repeated `tool_name[]` parameters; an empty array
      // simply adds none.
      "tool_name[]": filters.tool,
    },
  })
}

/** Fetch one MCP log, including session, client IP and user agent. */
export function getMcpLog(id: string) {
  return apiRequest<McpLogDetail>(`/mcp-logs/${id}`)
}

/** Upstream MCPs scanned per tool-filter lookup page. */
const TOOL_OPTION_PAGE_SIZE = 10

export type ToolOptionPage = {
  /** Distinct tool names of the matched enabled upstream MCPs. */
  options: string[]
  /** Whether more upstream MCPs match beyond the scanned page. */
  hasMore: boolean
}

/** Distinct tool names of enabled upstream MCPs matching `q`. */
export async function getToolFilterOptions(q: string): Promise<ToolOptionPage> {
  const { data } = await getUpstreamMcps(1, TOOL_OPTION_PAGE_SIZE, q, null, [
    true,
  ])
  const tools = new Set(data.data.flatMap((mcp) => mcp.tools))
  return {
    options: [...tools].sort(),
    hasMore: data.total > data.data.length,
  }
}

/** Query key for one debounced tool-filter lookup. */
export function toolFilterOptionsQueryKey(q: string) {
  return [...upstreamMcpsQueryRoot, "tool-options", q] as const
}

import { keepPreviousData, queryOptions } from "@tanstack/react-query"

import { apiRequest } from "@/lib/api"

/** Time presets accepted by the statistics endpoints. */
export const STATISTICS_RANGES = [
  "1h",
  "12h",
  "today",
  "week",
  "month",
] as const

export type StatisticsRange = (typeof STATISTICS_RANGES)[number]

export type StatisticsGroupSort =
  "requests" | "cost" | "total_tokens" | "output_tps"

export type StatisticsGroupOrder = "asc" | "desc"

/** Page size of the dashboard ranked lists. */
export const STATISTICS_GROUP_PAGE_SIZE = 5

/** Latency statistics of one duration, in milliseconds. */
export type StatisticsLatencyStats = {
  avg_ms: number | null
  p50_ms: number | null
  p95_ms: number | null
  p99_ms: number | null
}

/** Queue, TTFT and total latency statistics. */
export type StatisticsLatency = {
  queue: StatisticsLatencyStats
  ttft: StatisticsLatencyStats
  total: StatisticsLatencyStats
}

/** Metrics shared by every statistics response. */
export type StatisticsMetrics = {
  requests: number
  /** Successful requests divided by `requests`; null when there were none. */
  success_rate: number | null
  input_tokens: number
  cached_tokens: number
  output_tokens: number
  total_tokens: number
  /** Output tokens per second over completed requests; null when none. */
  output_tps: number | null
  /** Decimal string in the billing currency. */
  cost: string
  latency: StatisticsLatency
}

/** Response of `GET /statistics/requests/summary`. */
export type StatisticsSummary = StatisticsMetrics & {
  from: string
  to: string
  currency: string
}

/** One group of the upstreams / virtual-keys endpoints. */
export type StatisticsGroup = StatisticsMetrics & {
  /** Null for requests that failed before an upstream was chosen. */
  id: string | null
  name: string | null
}

/** Response of `GET /statistics/requests/upstreams` and
 * `/statistics/requests/virtual-keys`. */
export type StatisticsGroupList = {
  from: string
  to: string
  currency: string
  /** Groups matching the filter, before pagination. */
  total: number
  items: StatisticsGroup[]
}

/** Aggregation unit of the series endpoint. */
export type StatisticsGrain = "m" | "h" | "d"

/** Time window: a relative preset or an explicit custom range. */
export type StatisticsTimeRange =
  | { kind: "preset"; range: StatisticsRange }
  | { kind: "custom"; from: string; to: string }

/** One zero-filled point of a series. */
export type StatisticsSeriesPoint = StatisticsMetrics & { time: string }

/** One line of the series response. */
export type StatisticsSeriesItem = {
  id: string | null
  name: string | null
  points: StatisticsSeriesPoint[]
}

/** Response of `GET /statistics/requests/series`. */
export type StatisticsSeriesData = {
  from: string
  to: string
  /** Effective aggregation window, such as `1m`, `2h` or `3d`. */
  grain: string
  currency: string
  series: StatisticsSeriesItem[]
}

/** Browser-local window of a preset; `to` is the current time. */
function rangeWindow(range: StatisticsRange, now = new Date()) {
  const to = now
  switch (range) {
    case "1h":
      return { from: new Date(now.getTime() - 3_600_000), to }
    case "12h":
      return { from: new Date(now.getTime() - 12 * 3_600_000), to }
    case "today": {
      const from = new Date(now)
      from.setHours(0, 0, 0, 0)
      return { from, to }
    }
    case "week": {
      const from = new Date(now)
      from.setDate(now.getDate() - ((now.getDay() + 6) % 7))
      from.setHours(0, 0, 0, 0)
      return { from, to }
    }
    case "month":
      return { from: new Date(now.getFullYear(), now.getMonth(), 1), to }
  }
}

/** Grain requested for each preset; the backend enlarges it if needed. */
const PRESET_GRAINS: Record<StatisticsRange, StatisticsGrain> = {
  "1h": "m",
  "12h": "h",
  today: "h",
  week: "d",
  month: "d",
}

/** Grain matching a custom window's span. */
function grainForWindow(from: string, to: string): StatisticsGrain {
  const span = new Date(to).getTime() - new Date(from).getTime()
  if (span <= 3_600_000) {
    return "m"
  }
  if (span <= 86_400_000) {
    return "h"
  }
  return "d"
}

/** Grain requested for a range selection. */
function grainFor(timeRange: StatisticsTimeRange): StatisticsGrain {
  return timeRange.kind === "preset"
    ? PRESET_GRAINS[timeRange.range]
    : grainForWindow(timeRange.from, timeRange.to)
}

/** Stable query-key fragment of a range selection. */
function timeRangeKey(timeRange: StatisticsTimeRange) {
  return timeRange.kind === "preset"
    ? (["preset", timeRange.range] as const)
    : (["custom", timeRange.from, timeRange.to] as const)
}

/** `from`/`to` request parameters; presets are resolved per request. */
function windowParams(timeRange: StatisticsTimeRange) {
  if (timeRange.kind === "custom") {
    return { from: timeRange.from, to: timeRange.to }
  }
  const { from, to } = rangeWindow(timeRange.range)
  return { from: from.toISOString(), to: to.toISOString() }
}

/** Invalidate this root to refresh every statistics query. */
export const statisticsQueryRoot = ["statistics"] as const

/** Keep recently visited ranges cached; polling is configured separately. */
const STATISTICS_STALE_TIME = 15_000

/** Shared query options for every statistics endpoint. */
function statisticsQueryOptions<T>(
  queryKey: readonly unknown[],
  path: string,
  params: Record<string, string | number | boolean | undefined>
) {
  return queryOptions({
    queryKey,
    queryFn: async () => (await apiRequest<T>(path, { params })).data,
    staleTime: STATISTICS_STALE_TIME,
    placeholderData: keepPreviousData,
  })
}

/** Shared parameters of a ranked list; live lists omit `timeRange`. */
function rankedListQueryOptions<T>(
  queryKey: readonly unknown[],
  path: string,
  timeRange: StatisticsTimeRange | null,
  q: string,
  sort: string,
  order: StatisticsGroupOrder,
  page: number
) {
  return statisticsQueryOptions<T>(queryKey, path, {
    ...(timeRange ? windowParams(timeRange) : {}),
    page,
    size: STATISTICS_GROUP_PAGE_SIZE,
    q: q || undefined,
    sort: `${order === "asc" ? "+" : "-"}${sort}`,
  })
}

/** Shared parameters of a series endpoint. */
function seriesQueryOptions<T>(
  queryKey: readonly unknown[],
  path: string,
  timeRange: StatisticsTimeRange,
  groupBy: string,
  filters: Record<string, string | undefined> = {}
) {
  return statisticsQueryOptions<T>(queryKey, path, {
    ...windowParams(timeRange),
    grain: grainFor(timeRange),
    group_by: groupBy,
    ...filters,
  })
}

export function statisticsSummaryQuery(timeRange: StatisticsTimeRange) {
  return statisticsQueryOptions<StatisticsSummary>(
    [...statisticsQueryRoot, "summary", ...timeRangeKey(timeRange)],
    "/statistics/requests/summary",
    windowParams(timeRange)
  )
}

/** Grouping dimension of the series endpoint. */
export type StatisticsSeriesGroupBy = "none" | "upstream" | "virtual_key"

/** Overall series (`group_by=none`) or one line for the given group id. */
export function statisticsSeriesQuery(
  timeRange: StatisticsTimeRange,
  groupBy: StatisticsSeriesGroupBy = "none",
  id?: string
) {
  return seriesQueryOptions<StatisticsSeriesData>(
    [
      ...statisticsQueryRoot,
      "series",
      groupBy,
      id ?? "",
      ...timeRangeKey(timeRange),
    ],
    "/statistics/requests/series",
    timeRange,
    groupBy,
    { id: id || undefined }
  )
}

/** Grouped rankings; `q` and `sort` are applied by the backend. */
export function statisticsGroupsQuery(
  timeRange: StatisticsTimeRange,
  endpoint: "upstreams" | "virtual-keys",
  q: string,
  sort: StatisticsGroupSort,
  order: StatisticsGroupOrder,
  page: number
) {
  return rankedListQueryOptions<StatisticsGroupList>(
    [
      ...statisticsQueryRoot,
      endpoint,
      ...timeRangeKey(timeRange),
      q,
      sort,
      order,
      page,
    ],
    `/statistics/requests/${endpoint}`,
    timeRange,
    q,
    sort,
    order,
    page
  )
}

/** Metrics shared by every MCP statistics response. */
export type McpStatisticsMetrics = {
  requests: number
  /** Successful tool calls divided by `requests`; null when there were none. */
  success_rate: number | null
  latency: StatisticsLatencyStats
}

/** Response of `GET /statistics/mcps/summary`. */
export type McpStatisticsSummary = McpStatisticsMetrics & {
  from: string
  to: string
}

/** One group of the MCP upstreams / virtual-keys / tools endpoints. */
export type McpStatisticsGroup = McpStatisticsMetrics & {
  id: string | null
  name: string | null
  /** Tool name for tool groups; null for upstream and virtual-key groups. */
  tool: string | null
}

/** Response of `GET /statistics/mcps/upstreams|virtual-keys|tools`. */
export type McpStatisticsGroupList = {
  from: string
  to: string
  /** Groups matching the filter, before pagination. */
  total: number
  items: McpStatisticsGroup[]
}

export type McpStatisticsGroupSort = "requests" | "success_rate" | "latency"

/** One zero-filled point of an MCP series. */
export type McpStatisticsSeriesPoint = McpStatisticsMetrics & { time: string }

/** One line of the MCP series response. */
export type McpStatisticsSeriesItem = {
  id: string | null
  name: string | null
  points: McpStatisticsSeriesPoint[]
}

/** Response of `GET /statistics/mcps/series`. */
export type McpStatisticsSeriesData = {
  from: string
  to: string
  /** Effective aggregation window, such as `1m`, `2h` or `3d`. */
  grain: string
  series: McpStatisticsSeriesItem[]
}

export function mcpStatisticsSummaryQuery(timeRange: StatisticsTimeRange) {
  return statisticsQueryOptions<McpStatisticsSummary>(
    [...statisticsQueryRoot, "mcps", "summary", ...timeRangeKey(timeRange)],
    "/statistics/mcps/summary",
    windowParams(timeRange)
  )
}

/** Grouping dimension of the MCP series endpoint. */
export type McpStatisticsSeriesGroupBy =
  "none" | "upstream" | "virtual_key" | "tool"

/** Overall MCP series or one line for the given group. */
export function mcpStatisticsSeriesQuery(
  timeRange: StatisticsTimeRange,
  groupBy: McpStatisticsSeriesGroupBy = "none",
  id?: string,
  tool?: string
) {
  return seriesQueryOptions<McpStatisticsSeriesData>(
    [
      ...statisticsQueryRoot,
      "mcps",
      "series",
      groupBy,
      id ?? "",
      tool ?? "",
      ...timeRangeKey(timeRange),
    ],
    "/statistics/mcps/series",
    timeRange,
    groupBy,
    { id: id || undefined, tool: tool || undefined }
  )
}

/** Grouped MCP rankings; `q` and `sort` are applied by the backend. */
export function mcpStatisticsGroupsQuery(
  timeRange: StatisticsTimeRange,
  endpoint: "upstreams" | "virtual-keys" | "tools",
  q: string,
  sort: McpStatisticsGroupSort,
  order: StatisticsGroupOrder,
  page: number
) {
  return rankedListQueryOptions<McpStatisticsGroupList>(
    [
      ...statisticsQueryRoot,
      "mcps",
      endpoint,
      ...timeRangeKey(timeRange),
      q,
      sort,
      order,
      page,
    ],
    `/statistics/mcps/${endpoint}`,
    timeRange,
    q,
    sort,
    order,
    page
  )
}

/** Response of `GET /statistics/scheduler/summary`; a live snapshot. */
export type SchedulerSummary = {
  /** In-flight requests across all upstreams, including unlimited ones. */
  total_in_flight: number
  /** In-flight requests on upstreams with a concurrency limit. */
  limited_in_flight: number
  /** Attempts waiting for a scheduler slot. */
  queued: number
  /** Sum of `max_concurrency` over all upstream LLMs. */
  total_concurrency: number
  /** `limited_in_flight / total_concurrency`; null when no upstream is limited. */
  load: number | null
  /** Number of configured upstream LLMs. */
  upstreams: number
  /** Number of upstreams with unlimited concurrency. */
  unlimited_upstreams: number
}

/** One upstream row of the live scheduler view. */
export type SchedulerUpstream = {
  id: string
  name: string
  enable: boolean
  /** `0` means unlimited. */
  max_concurrency: number
  in_flight: number
  queued: number
  /** `in_flight / max_concurrency`; null when the upstream is unlimited. */
  load: number | null
}

/** Response of `GET /statistics/scheduler/upstreams`. */
export type SchedulerUpstreamList = {
  total: number
  items: SchedulerUpstream[]
}

/** One bucket of a scheduler series. */
export type SchedulerSeriesPoint = {
  time: string
  in_flight_avg: number
  in_flight_max: number
  queued_avg: number
  queued_max: number
  /** Average of `in_flight / concurrency`; 0 when no slot limit. */
  load_avg: number
  /** Peak of `in_flight / concurrency`; 0 when no slot limit. */
  load_max: number
}

/** One line of the scheduler series response. */
export type SchedulerSeriesItem = {
  id: string | null
  name: string | null
  points: SchedulerSeriesPoint[]
}

/** Response of `GET /statistics/scheduler/series`. */
export type SchedulerSeriesData = {
  from: string
  to: string
  /** Effective aggregation window, such as `1m`, `2h` or `3d`. */
  grain: string
  series: SchedulerSeriesItem[]
}

export type SchedulerUpstreamSort = "name" | "load" | "in_flight" | "queued"

/** Grouping dimension of the scheduler series endpoint. */
export type SchedulerSeriesGroupBy = "none" | "upstream"

export function schedulerSummaryQuery() {
  return statisticsQueryOptions<SchedulerSummary>(
    [...statisticsQueryRoot, "scheduler", "summary"],
    "/statistics/scheduler/summary",
    {}
  )
}

/** Live upstream load; `q` and `sort` are applied by the backend. */
export function schedulerUpstreamsQuery(
  q: string,
  sort: SchedulerUpstreamSort,
  order: StatisticsGroupOrder,
  page: number
) {
  return rankedListQueryOptions<SchedulerUpstreamList>(
    [...statisticsQueryRoot, "scheduler", "upstreams", q, sort, order, page],
    "/statistics/scheduler/upstreams",
    null,
    q,
    sort,
    order,
    page
  )
}

/** Overall scheduler series or one line for the given upstream id. */
export function schedulerSeriesQuery(
  timeRange: StatisticsTimeRange,
  groupBy: SchedulerSeriesGroupBy = "none",
  id?: string
) {
  return seriesQueryOptions<SchedulerSeriesData>(
    [
      ...statisticsQueryRoot,
      "scheduler",
      "series",
      groupBy,
      id ?? "",
      ...timeRangeKey(timeRange),
    ],
    "/statistics/scheduler/series",
    timeRange,
    groupBy,
    { id: id || undefined }
  )
}

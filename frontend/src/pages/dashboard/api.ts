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

export type StatisticsGroupSort = "cost" | "total_tokens"

export type StatisticsGroupOrder = "asc" | "desc"

/** Rows requested from the grouped endpoints (the top group list card). */
const GROUP_PAGE_SIZE = 5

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
  /** Decimal string in the billing currency. */
  cost: string
  latency: StatisticsLatency
}

/** Response of `GET /statistics/summary`. */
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

/** Response of `GET /statistics/upstreams` and `/statistics/virtual-keys`. */
export type StatisticsGroupList = {
  from: string
  to: string
  currency: string
  /** Groups matching the filter, before pagination. */
  total: number
  items: StatisticsGroup[]
}

/** Bucket size of the series endpoint. */
export type StatisticsBucket = "1m" | "30m" | "1h" | "12h" | "1d"

/** One zero-filled point of a series. */
export type StatisticsSeriesPoint = StatisticsMetrics & { time: string }

/** One line of the series response. */
export type StatisticsSeriesItem = {
  id: string | null
  name: string | null
  points: StatisticsSeriesPoint[]
}

/** Response of `GET /statistics/series`. */
export type StatisticsSeriesData = {
  from: string
  to: string
  range: StatisticsRange
  bucket: StatisticsBucket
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

function windowParams(range: StatisticsRange) {
  const { from, to } = rangeWindow(range)
  return { range, from: from.toISOString(), to: to.toISOString() }
}

/** Invalidate this root to refresh every statistics query. */
export const statisticsQueryRoot = ["statistics"] as const

/** Keep recently visited ranges cached; polling is configured separately. */
const STATISTICS_STALE_TIME = 15_000

export function statisticsSummaryQuery(range: StatisticsRange) {
  return queryOptions({
    queryKey: [...statisticsQueryRoot, "summary", range] as const,
    queryFn: async () =>
      (
        await apiRequest<StatisticsSummary>("/statistics/summary", {
          params: windowParams(range),
        })
      ).data,
    staleTime: STATISTICS_STALE_TIME,
    placeholderData: keepPreviousData,
  })
}

/** Overall series (`group_by=none`) shown by the dashboard area chart. */
export function statisticsSeriesQuery(range: StatisticsRange) {
  return queryOptions({
    queryKey: [...statisticsQueryRoot, "series", range] as const,
    queryFn: async () =>
      (
        await apiRequest<StatisticsSeriesData>("/statistics/series", {
          params: { ...windowParams(range), group_by: "none" },
        })
      ).data,
    staleTime: STATISTICS_STALE_TIME,
    placeholderData: keepPreviousData,
  })
}

/** Grouped rankings; `q` and `sort` are applied by the backend. */
export function statisticsGroupsQuery(
  range: StatisticsRange,
  endpoint: "upstreams" | "virtual-keys",
  q: string,
  sort: StatisticsGroupSort,
  order: StatisticsGroupOrder
) {
  return queryOptions({
    queryKey: [
      ...statisticsQueryRoot,
      endpoint,
      range,
      q,
      sort,
      order,
    ] as const,
    queryFn: async () =>
      (
        await apiRequest<StatisticsGroupList>(`/statistics/${endpoint}`, {
          params: {
            ...windowParams(range),
            page: 1,
            size: GROUP_PAGE_SIZE,
            q: q || undefined,
            sort: `${order === "asc" ? "+" : "-"}${sort}`,
          },
        })
      ).data,
    staleTime: STATISTICS_STALE_TIME,
    placeholderData: keepPreviousData,
  })
}

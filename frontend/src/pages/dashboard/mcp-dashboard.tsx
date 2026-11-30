import { Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import { memo, useMemo, useState } from "react"

import { TruncatedTooltip } from "@/components/truncated-tooltip.tsx"
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  formatInteger,
  formatLatency,
  formatLatencyOrDash,
  formatLatencyPercentiles,
  formatPercent,
  formatTokenCount,
} from "@/lib/format.ts"
import { useDebouncedValue } from "@/lib/use-debounced-value.ts"
import { ToolSchemaDialog } from "../upstream-mcp/tool-schema-dialog.tsx"
import { upstreamMcpDetailQuery } from "../upstream-mcp/api.ts"
import { ViewUpstreamMcpDialog } from "../upstream-mcp/view-dialog.tsx"
import { ViewVirtualKeyDialog } from "../virtual-keys/view-dialog.tsx"
import {
  mcpStatisticsGroupsQuery,
  mcpStatisticsSeriesQuery,
  mcpStatisticsSummaryQuery,
  type McpStatisticsGroup,
  type McpStatisticsGroupSort,
  type McpStatisticsSeriesGroupBy,
  type McpStatisticsSeriesItem,
  type McpStatisticsSeriesPoint,
  type StatisticsLatencyStats,
  type StatisticsTimeRange,
} from "./api.ts"
import { MetricTrendPanel, type MetricConfig } from "./metric-chart.tsx"
import {
  DialogStat,
  MetricCard,
  RankedTableCard,
  SortHeader,
  StatisticsRangeControls,
  useRankedPage,
  useStatisticsTimeRange,
  type RankedColumn,
} from "./shared.tsx"

const MCP_TREND_METRICS = ["requests", "success", "latency"] as const

type McpChartMetric = (typeof MCP_TREND_METRICS)[number]

const MCP_GROUP_BY: Record<
  "upstreams" | "virtual-keys" | "tools",
  McpStatisticsSeriesGroupBy
> = {
  upstreams: "upstream",
  "virtual-keys": "virtual_key",
  tools: "tool",
}

/** Localized metric labels and value formatters for the MCP trend chart. */
function useMcpTrendMetrics() {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const metrics = useMemo<
    Record<McpChartMetric, MetricConfig<McpStatisticsSeriesPoint>>
  >(
    () => ({
      requests: {
        label: t`Requests`,
        value: (point) => point.requests,
        format: (value) => (value == null ? "—" : formatInteger(locale, value)),
        axis: (value) => formatTokenCount(locale, value),
      },
      success: {
        label: t`Success rate`,
        value: (point) => point.success_rate,
        format: (value) => (value == null ? "—" : formatPercent(locale, value)),
        axis: (value) => formatPercent(locale, value),
      },
      latency: {
        label: t`Latency`,
        value: (point) => point.latency.avg_ms,
        format: (value) => formatLatencyOrDash(locale, value),
        axis: (value) => formatLatency(locale, value),
      },
    }),
    [locale, t]
  )
  const items = useMemo(
    () =>
      MCP_TREND_METRICS.map((value) => ({
        value,
        label: metrics[value].label,
      })),
    [metrics]
  )
  return { metrics, items }
}

/** Average latency card with the percentile breakdown below it. */
function McpLatencyCard({ stats }: { stats?: StatisticsLatencyStats }) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  return (
    <MetricCard
      title={t`Latency`}
      value={formatLatencyOrDash(locale, stats?.avg_ms)}
      detail={formatLatencyPercentiles(
        locale,
        stats?.p50_ms,
        stats?.p95_ms,
        stats?.p99_ms
      )}
    />
  )
}

/** Full-width MCP trend chart of one metric over the dashboard range. */
const McpTrendChart = memo(function McpTrendChart({
  timeRange,
  refetchInterval,
}: {
  timeRange: StatisticsTimeRange
  refetchInterval: number | false
}) {
  const { t } = useLingui()
  const [metric, setMetric] = useState<McpChartMetric>("requests")
  const query = useQuery({
    ...mcpStatisticsSeriesQuery(timeRange),
    refetchInterval,
  })
  const points = query.data?.series[0]?.points
  const { metrics, items } = useMcpTrendMetrics()
  const metricConfig = metrics[metric]
  const data = useMemo(
    () =>
      (points ?? []).map((point) => ({
        time: point.time,
        value: metricConfig.value(point),
      })),
    [points, metricConfig]
  )

  return (
    <MetricTrendPanel
      variant="card"
      title={t`Trend`}
      items={items}
      metric={metric}
      onMetricChange={setMetric}
      data={data}
      label={metricConfig.label}
      format={metricConfig.format}
      axis={metricConfig.axis}
      grain={query.data?.grain}
    />
  )
})

/** Aggregate one MCP series' buckets into the dialog summary. */
function summarizeMcpSeries(item: McpStatisticsSeriesItem | undefined) {
  const points = item?.points ?? []
  let requests = 0
  let successWeighted = 0
  const latency = { sum: 0, weight: 0 }
  for (const point of points) {
    requests += point.requests
    if (point.success_rate != null) {
      successWeighted += point.success_rate * point.requests
    }
    const avg = point.latency.avg_ms
    if (avg != null && point.requests > 0) {
      latency.sum += avg * point.requests
      latency.weight += point.requests
    }
  }
  return {
    requests,
    successRate: requests > 0 ? successWeighted / requests : null,
    latency: latency.weight > 0 ? latency.sum / latency.weight : null,
  }
}

/** Summary and trend dialog for one ranked MCP upstream or virtual key. */
function McpTrendDialogBody({
  target,
  groupBy,
  initialTimeRange,
  refetchInterval,
}: {
  target: McpStatisticsGroup
  groupBy: McpStatisticsSeriesGroupBy
  initialTimeRange: StatisticsTimeRange
  refetchInterval: number | false
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const [metric, setMetric] = useState<McpChartMetric>("requests")
  const { timeRange, ...rangeControls } =
    useStatisticsTimeRange(initialTimeRange)
  const query = useQuery({
    ...mcpStatisticsSeriesQuery(
      timeRange,
      groupBy,
      target.id ?? undefined,
      target.tool ?? undefined
    ),
    enabled: target.id !== null && (groupBy !== "tool" || target.tool !== null),
    refetchInterval,
  })
  const item = query.data?.series[0]
  const summary = useMemo(() => summarizeMcpSeries(item), [item])
  const ready = query.data !== undefined
  const hasData = (item?.points.length ?? 0) > 0
  const { metrics, items } = useMcpTrendMetrics()
  const metricConfig = metrics[metric]
  const chartData = useMemo(
    () =>
      (item?.points ?? []).map((point) => ({
        time: point.time,
        value: metricConfig.value(point),
      })),
    [item, metricConfig]
  )

  return (
    <>
      <DialogHeader className="min-w-0">
        <DialogTitle className="min-w-0 pr-8">
          <TruncatedTooltip text={target.name ?? "—"} />
        </DialogTitle>
        <DialogDescription>
          {groupBy === "upstream"
            ? t`Upstream MCP`
            : groupBy === "virtual_key"
              ? t`Virtual Key`
              : t`Tool`}
        </DialogDescription>
      </DialogHeader>

      <StatisticsRangeControls {...rangeControls} />

      <div className="grid grid-cols-2 gap-3 rounded-lg border p-3 sm:grid-cols-3">
        <DialogStat
          label={t`Requests`}
          value={ready ? formatInteger(locale, summary.requests) : "—"}
        />
        <DialogStat
          label={t`Success rate`}
          value={
            ready && summary.successRate != null
              ? formatPercent(locale, summary.successRate)
              : "—"
          }
        />
        <DialogStat
          label={t`Latency`}
          value={ready ? formatLatencyOrDash(locale, summary.latency) : "—"}
        />
      </div>

      <MetricTrendPanel
        title={t`Trend`}
        items={items}
        metric={metric}
        onMetricChange={setMetric}
        data={chartData}
        label={metricConfig.label}
        format={metricConfig.format}
        axis={metricConfig.axis}
        grain={query.data?.grain}
        showEmpty={ready && !hasData}
        chartClassName="h-64"
      />
    </>
  )
}

/** Loads one tool's schema for its dashboard detail dialog. */
function ToolDetailDialog({
  mcpId,
  toolName,
  onClose,
}: {
  mcpId: string
  toolName: string
  onClose: () => void
}) {
  const { data, isError, isPending } = useQuery({
    ...upstreamMcpDetailQuery(mcpId),
    // Tool schemas only change when the upstream MCP is edited.
    staleTime: 5 * 60_000,
  })
  const tool = data?.tools[toolName]
  const handleOpenChange = (open: boolean) => {
    if (!open) {
      onClose()
    }
  }
  if (tool) {
    return (
      <ToolSchemaDialog
        open
        onOpenChange={handleOpenChange}
        name={toolName}
        tool={tool}
      />
    )
  }
  return (
    <Dialog open onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle className="font-mono text-sm break-all">
            {toolName}
          </DialogTitle>
        </DialogHeader>
        <p className="py-8 text-center text-sm text-muted-foreground">
          {isPending ? (
            <Trans>Loading...</Trans>
          ) : isError ? (
            <Trans>Failed to load tool details.</Trans>
          ) : (
            <Trans>Tool not found.</Trans>
          )}
        </p>
      </DialogContent>
    </Dialog>
  )
}

/** Ranked MCP upstream, virtual-key or tool usage with a name filter. */
const McpRankedListCard = memo(function McpRankedListCard({
  title,
  endpoint,
  timeRange,
  refetchInterval,
}: {
  title: string
  endpoint: "upstreams" | "virtual-keys" | "tools"
  timeRange: StatisticsTimeRange
  refetchInterval: number | false
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const [filter, setFilter] = useState("")
  const [sortKey, setSortKey] = useState<McpStatisticsGroupSort>("success_rate")
  const [ascending, setAscending] = useState(false)
  const [trendTarget, setTrendTarget] = useState<McpStatisticsGroup | null>(
    null
  )
  const [trendOpen, setTrendOpen] = useState(false)
  const [detailTarget, setDetailTarget] = useState<McpStatisticsGroup | null>(
    null
  )
  const groupBy = MCP_GROUP_BY[endpoint]
  const q = useDebouncedValue(filter.trim())
  const { page, setPage } = useRankedPage(
    JSON.stringify([timeRange, q, sortKey, ascending])
  )
  const query = useQuery({
    ...mcpStatisticsGroupsQuery(
      timeRange,
      endpoint,
      q,
      sortKey,
      ascending ? "asc" : "desc",
      page
    ),
    refetchInterval,
  })
  const items = query.data?.items
  const total = query.data?.total
  const rows = items ?? []

  function toggleSort(key: McpStatisticsGroupSort) {
    if (key === sortKey) {
      setAscending((value) => !value)
    } else {
      setSortKey(key)
      setAscending(false)
    }
  }

  function drillable(item: McpStatisticsGroup) {
    return item.id !== null && (endpoint !== "tools" || item.tool !== null)
  }

  function openTrend(item: McpStatisticsGroup) {
    if (!drillable(item)) {
      return
    }
    setTrendTarget(item)
    setTrendOpen(true)
  }

  const columns: RankedColumn<McpStatisticsGroup>[] = [
    {
      key: "name",
      header: t`Name`,
      headerClassName: "pr-2 text-left",
      cellClassName: "pr-2",
      // The button hugs the name text so clicks on the rest of the cell fall
      // through to the row's trend dialog.
      render: (item) =>
        drillable(item) ? (
          <button
            type="button"
            className="block w-fit max-w-full text-left underline-offset-4 hover:underline focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none"
            onClick={() => setDetailTarget(item)}
          >
            <TruncatedTooltip text={item.name ?? "—"} />
          </button>
        ) : (
          <TruncatedTooltip text={item.name ?? "—"} />
        ),
    },
    {
      key: "requests",
      header: (
        <SortHeader
          active={sortKey === "requests"}
          ascending={ascending}
          onClick={() => toggleSort("requests")}
        >
          {t`Requests`}
        </SortHeader>
      ),
      headerClassName: "w-16 pl-2 text-right",
      cellClassName: "pl-2 text-right tabular-nums",
      render: (item) => formatInteger(locale, item.requests),
    },
    {
      key: "success_rate",
      header: (
        <SortHeader
          active={sortKey === "success_rate"}
          ascending={ascending}
          onClick={() => toggleSort("success_rate")}
        >
          {t`Success rate`}
        </SortHeader>
      ),
      headerClassName: "w-20 pl-2 text-right",
      cellClassName: "pl-2 text-right tabular-nums",
      render: (item) =>
        item.success_rate == null
          ? "—"
          : formatPercent(locale, item.success_rate),
    },
    {
      key: "latency",
      header: (
        <SortHeader
          active={sortKey === "latency"}
          ascending={ascending}
          onClick={() => toggleSort("latency")}
        >
          {t`Latency`}
        </SortHeader>
      ),
      headerClassName: "w-20 pl-2 text-right",
      cellClassName: "pl-2 text-right tabular-nums",
      render: (item) => formatLatencyOrDash(locale, item.latency.avg_ms),
    },
  ]

  const detailId = detailTarget?.id ?? null
  const detailTool = detailTarget?.tool ?? null

  return (
    <RankedTableCard
      title={title}
      filter={filter}
      onFilterChange={setFilter}
      searchClassName="w-36"
      columns={columns}
      rows={rows}
      loading={items === undefined}
      rowKey={(item, index) =>
        `${item.id ?? ""}-${item.tool ?? ""}-${item.name ?? index}`
      }
      onRowClick={openTrend}
      rowClickable={drillable}
      pagination={{ page, total, onPageChange: setPage }}
      dialog={
        <>
          <Dialog
            open={trendOpen}
            onOpenChange={setTrendOpen}
            onOpenChangeComplete={(open) => {
              if (!open) {
                setTrendTarget(null)
              }
            }}
          >
            <DialogContent className="sm:max-w-3xl">
              {trendTarget && (
                <McpTrendDialogBody
                  key={`${trendTarget.id ?? ""}-${trendTarget.tool ?? ""}`}
                  target={trendTarget}
                  groupBy={groupBy}
                  initialTimeRange={timeRange}
                  refetchInterval={refetchInterval}
                />
              )}
            </DialogContent>
          </Dialog>
          {detailId !== null && endpoint === "upstreams" && (
            <ViewUpstreamMcpDialog
              open
              onOpenChange={(open) => {
                if (!open) {
                  setDetailTarget(null)
                }
              }}
              mcpId={detailId}
            />
          )}
          {detailId !== null && endpoint === "virtual-keys" && (
            <ViewVirtualKeyDialog
              open
              onOpenChange={(open) => {
                if (!open) {
                  setDetailTarget(null)
                }
              }}
              vkId={detailId}
            />
          )}
          {detailId !== null && detailTool !== null && endpoint === "tools" && (
            <ToolDetailDialog
              mcpId={detailId}
              toolName={detailTool}
              onClose={() => setDetailTarget(null)}
            />
          )}
        </>
      }
    />
  )
})

/** MCP dashboard: summary cards, trend and ranked upstream/VK/tool lists. */
export function McpDashboard({
  timeRange,
  refetchInterval,
}: {
  timeRange: StatisticsTimeRange
  refetchInterval: number | false
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const summaryQuery = useQuery({
    ...mcpStatisticsSummaryQuery(timeRange),
    refetchInterval,
  })
  const data = summaryQuery.data

  return (
    <>
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-3">
        <MetricCard
          title={t`Requests`}
          value={data ? formatInteger(locale, data.requests) : "—"}
        />
        <MetricCard
          title={t`Success rate`}
          value={
            data?.success_rate == null
              ? "—"
              : formatPercent(locale, data.success_rate)
          }
        />
        <McpLatencyCard stats={data?.latency} />
      </div>

      <McpTrendChart timeRange={timeRange} refetchInterval={refetchInterval} />

      <div className="grid gap-3 lg:grid-cols-2 xl:grid-cols-3">
        <McpRankedListCard
          title={t`Upstream MCP`}
          endpoint="upstreams"
          timeRange={timeRange}
          refetchInterval={refetchInterval}
        />
        <McpRankedListCard
          title={t`Virtual Keys`}
          endpoint="virtual-keys"
          timeRange={timeRange}
          refetchInterval={refetchInterval}
        />
        <McpRankedListCard
          title={t`Tools`}
          endpoint="tools"
          timeRange={timeRange}
          refetchInterval={refetchInterval}
        />
      </div>
    </>
  )
}

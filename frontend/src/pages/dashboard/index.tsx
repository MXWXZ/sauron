import { useLingui } from "@lingui/react/macro"
import { useIsFetching, useQuery, useQueryClient } from "@tanstack/react-query"
import {
  memo,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ComponentType,
  type ReactNode,
} from "react"

import {
  AUTO_REFRESH_MS,
  AutoRefreshControls,
} from "@/components/auto-refresh.tsx"
import { TruncatedTooltip } from "@/components/truncated-tooltip.tsx"
import { Card, CardContent } from "@/components/ui/card"
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import {
  formatAmount,
  formatDecimal,
  formatInteger,
  formatLatency,
  formatLatencyOrDash,
  formatLatencyPercentiles,
  formatPercent,
  formatTokenCount,
  formatTpsOrDash,
} from "@/lib/format.ts"
import { sumMoney } from "@/lib/money.ts"
import { cn } from "@/lib/utils"
import { useDebouncedValue } from "@/lib/use-debounced-value.ts"
import {
  statisticsGroupsQuery,
  statisticsQueryRoot,
  statisticsSeriesQuery,
  statisticsSummaryQuery,
  type StatisticsGroup,
  type StatisticsGroupSort,
  type StatisticsLatency,
  type StatisticsLatencyStats,
  type StatisticsMetrics,
  type StatisticsSeriesGroupBy,
  type StatisticsSeriesItem,
  type StatisticsSeriesPoint,
  type StatisticsTimeRange,
} from "./api.ts"
import { IntegrationGuideButton } from "./integration-guide.tsx"
import { McpDashboard } from "./mcp-dashboard.tsx"
import { MetricTrendPanel, type MetricConfig } from "./metric-chart.tsx"
import { SchedulerDashboard } from "./scheduler-dashboard.tsx"
import {
  DialogMeta,
  DialogStat,
  MetricCard,
  RankedTableCard,
  SortHeader,
  StatisticsRangeControls,
  useRankedPage,
  useStatisticsTimeRange,
  type RankedColumn,
} from "./shared.tsx"
import {
  DEFAULT_DASHBOARD_VIEW,
  ViewSwitch,
  type DashboardView,
} from "./view-switch.tsx"
import { ViewUpstreamLlmDialog } from "../upstream-llm/view-dialog.tsx"
import { ViewVirtualKeyDialog } from "../virtual-keys/view-dialog.tsx"

/** Metric order shown by the trend chart tabs. */
const TREND_METRICS = [
  "requests",
  "success",
  "tokens",
  "tps",
  "queue",
  "ttft",
  "total",
  "cost",
] as const

type ChartMetric = (typeof TREND_METRICS)[number]

/** Localized metric labels and value formatters for the trend chart. */
function useTrendMetrics(currency: string | undefined) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const metrics = useMemo<
    Record<ChartMetric, MetricConfig<StatisticsSeriesPoint>>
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
      tokens: {
        label: t`Tokens`,
        value: (point) => point.total_tokens,
        format: (value) => (value == null ? "—" : formatInteger(locale, value)),
        axis: (value) => formatTokenCount(locale, value),
      },
      tps: {
        label: t`TPS`,
        value: (point) => point.output_tps,
        format: (value) => formatTpsOrDash(locale, value),
        axis: (value) => formatDecimal(locale, value),
      },
      queue: {
        label: t`Queue time`,
        value: (point) => point.latency.queue.avg_ms,
        format: (value) => formatLatencyOrDash(locale, value),
        axis: (value) => formatLatency(locale, value),
      },
      ttft: {
        label: t`TTFT`,
        value: (point) => point.latency.ttft.avg_ms,
        format: (value) => formatLatencyOrDash(locale, value),
        axis: (value) => formatLatency(locale, value),
      },
      total: {
        label: t`Total duration`,
        value: (point) => point.latency.total.avg_ms,
        format: (value) => formatLatencyOrDash(locale, value),
        axis: (value) => formatLatency(locale, value),
      },
      cost: {
        label: t`Cost`,
        value: (point) => Number(point.cost),
        format: (value) =>
          value == null
            ? "—"
            : `${formatAmount(locale, String(value))}${currency ? ` ${currency}` : ""}`,
        axis: (value) => formatAmount(locale, String(value)),
      },
    }),
    [currency, locale, t]
  )
  const items = useMemo(
    () =>
      TREND_METRICS.map((value) => ({
        value,
        label: metrics[value].label,
      })),
    [metrics]
  )
  return { metrics, items }
}

/** Card shell for a vertical stack of summary rows. */
function SummaryCard({ children }: { children: ReactNode }) {
  return (
    <Card>
      <CardContent className="flex flex-col gap-1">{children}</CardContent>
    </Card>
  )
}

/** One label/value summary row, optionally with hover details. */
function StatRow({
  label,
  value,
  detail,
  className,
}: {
  label: ReactNode
  value: ReactNode
  detail?: ReactNode
  className?: string
}) {
  const content = (
    <>
      <span className="text-xs text-muted-foreground">{label}</span>
      <span className="font-mono text-lg font-semibold tabular-nums">
        {value}
      </span>
    </>
  )
  const rowClass = cn(
    "flex w-full items-baseline justify-between gap-2",
    detail && "cursor-help",
    className
  )
  if (!detail) {
    return <div className={rowClass}>{content}</div>
  }
  return (
    <Tooltip>
      <TooltipTrigger render={<div className={rowClass} />}>
        {content}
      </TooltipTrigger>
      <TooltipContent>{detail}</TooltipContent>
    </Tooltip>
  )
}

/** One timing line: average, with percentiles on hover. */
function TimingRow({
  label,
  stats,
}: {
  label: string
  stats?: StatisticsLatencyStats
}) {
  const { i18n } = useLingui()
  const locale = i18n.locale
  return (
    <StatRow
      label={label}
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

/** Queue, TTFT and total request duration in one card. */
function TimingCard({ stats }: { stats?: StatisticsLatency }) {
  const { t } = useLingui()
  return (
    <SummaryCard>
      <TimingRow label={t`Queue time`} stats={stats?.queue} />
      <TimingRow label={t`TTFT`} stats={stats?.ttft} />
      <TimingRow label={t`Total duration`} stats={stats?.total} />
    </SummaryCard>
  )
}

/** Compact token count; hovering reveals the exact value. */
function TokenValue({ locale, value }: { locale: string; value: number }) {
  const compact = formatTokenCount(locale, value)
  const exact = formatInteger(locale, value)
  if (compact === exact) {
    return <>{compact}</>
  }
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="cursor-help" />}>
        {compact}
      </TooltipTrigger>
      <TooltipContent>{exact}</TooltipContent>
    </Tooltip>
  )
}

/** Total tokens, their split, and throughput in one card. */
function TokenCard({ item }: { item?: StatisticsMetrics }) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  return (
    <SummaryCard>
      <StatRow
        label={t`TPS`}
        value={formatTpsOrDash(locale, item?.output_tps)}
      />
      <StatRow
        className="mt-1"
        label={t`Tokens`}
        value={
          item ? <TokenValue locale={locale} value={item.total_tokens} /> : "—"
        }
      />
      <div className="text-xs text-muted-foreground">
        {item ? (
          <>
            {t`Input`} <TokenValue locale={locale} value={item.input_tokens} />{" "}
            · {t`Cached`}{" "}
            <TokenValue locale={locale} value={item.cached_tokens} /> ·{" "}
            {t`Output`}{" "}
            <TokenValue locale={locale} value={item.output_tokens} />
          </>
        ) : (
          "—"
        )}
      </div>
    </SummaryCard>
  )
}

/** Compact token count; the tooltip shows the exact total and split. */
function TokenBreakdown({
  locale,
  item,
}: {
  locale: string
  item: StatisticsMetrics
}) {
  const { t } = useLingui()
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="cursor-help" />}>
        {formatTokenCount(locale, item.total_tokens)}
      </TooltipTrigger>
      <TooltipContent>
        <span className="flex flex-col gap-0.5 tabular-nums">
          <span>
            {t`Total`}: {formatInteger(locale, item.total_tokens)}
          </span>
          <span>
            {t`Input`}: {formatInteger(locale, item.input_tokens)}
          </span>
          <span>
            {t`Cached`}: {formatInteger(locale, item.cached_tokens)}
          </span>
          <span>
            {t`Output`}: {formatInteger(locale, item.output_tokens)}
          </span>
        </span>
      </TooltipContent>
    </Tooltip>
  )
}

/** Ranked upstream or virtual-key usage with a name filter. */
const RankedListCard = memo(function RankedListCard({
  title,
  endpoint,
  timeRange,
  refetchInterval,
  fallbackName,
}: {
  title: string
  endpoint: "upstreams" | "virtual-keys"
  timeRange: StatisticsTimeRange
  refetchInterval: number | false
  /** Name shown for the group without an id (unrouted requests). */
  fallbackName?: string
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const [filter, setFilter] = useState("")
  const [sortKey, setSortKey] = useState<StatisticsGroupSort>("cost")
  const [ascending, setAscending] = useState(false)
  const [trendTarget, setTrendTarget] = useState<StatisticsGroup | null>(null)
  const [trendOpen, setTrendOpen] = useState(false)
  const [detailId, setDetailId] = useState<string | null>(null)
  const groupBy: StatisticsSeriesGroupBy =
    endpoint === "upstreams" ? "upstream" : "virtual_key"
  const q = useDebouncedValue(filter.trim())
  const { page, setPage } = useRankedPage(
    JSON.stringify([timeRange, q, sortKey, ascending])
  )
  const query = useQuery({
    ...statisticsGroupsQuery(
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
  const currency = query.data?.currency
  const rows = items ?? []

  function toggleSort(key: StatisticsGroupSort) {
    if (key === sortKey) {
      setAscending((value) => !value)
    } else {
      setSortKey(key)
      setAscending(false)
    }
  }

  function openTrend(item: StatisticsGroup) {
    setTrendTarget(item)
    setTrendOpen(true)
  }

  function openDetail(item: StatisticsGroup) {
    if (item.id !== null) {
      setDetailId(item.id)
    }
  }

  const columns: RankedColumn<StatisticsGroup>[] = [
    {
      key: "name",
      header: t`Name`,
      headerClassName: "pr-2 text-left",
      cellClassName: "pr-2",
      // The button hugs the name text so clicks on the rest of the cell fall
      // through to the row's trend dialog.
      render: (item) =>
        item.id !== null ? (
          <button
            type="button"
            className="block w-fit max-w-full text-left underline-offset-4 hover:underline focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none"
            onClick={() => openDetail(item)}
          >
            <TruncatedTooltip text={item.name ?? fallbackName ?? "—"} />
          </button>
        ) : (
          <TruncatedTooltip text={item.name ?? fallbackName ?? "—"} />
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
      headerClassName: "w-20 pl-2 text-right",
      cellClassName: "pl-2 text-right tabular-nums",
      render: (item) => formatInteger(locale, item.requests),
    },
    {
      key: "tokens",
      header: (
        <SortHeader
          active={sortKey === "total_tokens"}
          ascending={ascending}
          onClick={() => toggleSort("total_tokens")}
        >
          {t`Tokens`}
        </SortHeader>
      ),
      headerClassName: "w-20 pl-2 text-right",
      cellClassName: "pl-2 text-right tabular-nums",
      render: (item) => <TokenBreakdown locale={locale} item={item} />,
    },
    {
      key: "tps",
      header: (
        <SortHeader
          active={sortKey === "output_tps"}
          ascending={ascending}
          onClick={() => toggleSort("output_tps")}
        >
          {t`TPS`}
        </SortHeader>
      ),
      headerClassName: "w-24 pl-2 text-right",
      cellClassName: "pl-2 text-right tabular-nums",
      render: (item) => formatTpsOrDash(locale, item.output_tps),
    },
    {
      key: "cost",
      header: (
        <SortHeader
          active={sortKey === "cost"}
          ascending={ascending}
          onClick={() => toggleSort("cost")}
        >
          {t`Cost`}
          {currency ? ` (${currency})` : ""}
        </SortHeader>
      ),
      headerClassName: "w-24 pl-2 text-right",
      cellClassName: "pl-2 text-right tabular-nums",
      render: (item) => formatAmount(locale, item.cost),
    },
  ]

  return (
    <RankedTableCard
      title={title}
      filter={filter}
      onFilterChange={setFilter}
      columns={columns}
      rows={rows}
      loading={items === undefined}
      rowKey={(item) => item.id ?? "unrouted"}
      onRowClick={openTrend}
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
                <TrendDialogBody
                  key={trendTarget.id ?? "unrouted"}
                  target={trendTarget}
                  groupBy={groupBy}
                  initialTimeRange={timeRange}
                  refetchInterval={refetchInterval}
                  fallbackName={fallbackName}
                />
              )}
            </DialogContent>
          </Dialog>
          {detailId !== null && endpoint === "upstreams" && (
            <ViewUpstreamLlmDialog
              open
              onOpenChange={(open) => {
                if (!open) {
                  setDetailId(null)
                }
              }}
              llmId={detailId}
            />
          )}
          {detailId !== null && endpoint === "virtual-keys" && (
            <ViewVirtualKeyDialog
              open
              onOpenChange={(open) => {
                if (!open) {
                  setDetailId(null)
                }
              }}
              vkId={detailId}
            />
          )}
        </>
      }
    />
  )
})

/** Full-width interactive area chart of one metric over the selected range. */
const TrendChart = memo(function TrendChart({
  timeRange,
  refetchInterval,
}: {
  timeRange: StatisticsTimeRange
  refetchInterval: number | false
}) {
  const { t } = useLingui()
  const [metric, setMetric] = useState<ChartMetric>("requests")
  const query = useQuery({
    ...statisticsSeriesQuery(timeRange),
    refetchInterval,
  })
  const points = query.data?.series[0]?.points
  const grain = query.data?.grain
  const currency = query.data?.currency
  const { metrics, items } = useTrendMetrics(currency)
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
      grain={grain}
    />
  )
})

/** Aggregate one series' zero-filled buckets into the dialog summary. */
function summarizeSeries(item: StatisticsSeriesItem | undefined) {
  const points = item?.points ?? []
  let requests = 0
  let successWeighted = 0
  let inputTokens = 0
  let cachedTokens = 0
  let outputTokens = 0
  let totalTokens = 0
  const queue = { sum: 0, weight: 0 }
  const ttft = { sum: 0, weight: 0 }
  const total = { sum: 0, weight: 0 }
  const tps = { sum: 0, weight: 0 }
  const accumulate = (
    acc: { sum: number; weight: number },
    avg: number | null,
    weight: number
  ) => {
    if (avg != null && weight > 0) {
      acc.sum += avg * weight
      acc.weight += weight
    }
  }
  for (const point of points) {
    requests += point.requests
    if (point.success_rate != null) {
      successWeighted += point.success_rate * point.requests
    }
    inputTokens += point.input_tokens
    cachedTokens += point.cached_tokens
    outputTokens += point.output_tokens
    totalTokens += point.total_tokens
    accumulate(queue, point.latency.queue.avg_ms, point.requests)
    accumulate(ttft, point.latency.ttft.avg_ms, point.requests)
    accumulate(total, point.latency.total.avg_ms, point.requests)
    accumulate(tps, point.output_tps, point.output_tokens)
  }
  const average = (acc: { sum: number; weight: number }) =>
    acc.weight > 0 ? acc.sum / acc.weight : null
  return {
    requests,
    successRate: requests > 0 ? successWeighted / requests : null,
    inputTokens,
    cachedTokens,
    outputTokens,
    totalTokens,
    tps: average(tps),
    cost: sumMoney(points.map((point) => point.cost)),
    latency: {
      queue: average(queue),
      ttft: average(ttft),
      total: average(total),
    },
  }
}

/** Summary strip and requests trend for one ranked upstream or virtual key. */
function TrendDialogBody({
  target,
  groupBy,
  initialTimeRange,
  refetchInterval,
  fallbackName,
}: {
  target: StatisticsGroup
  groupBy: StatisticsSeriesGroupBy
  initialTimeRange: StatisticsTimeRange
  refetchInterval: number | false
  fallbackName?: string
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const [metric, setMetric] = useState<ChartMetric>("requests")
  const { timeRange, ...rangeControls } =
    useStatisticsTimeRange(initialTimeRange)
  const query = useQuery({
    ...statisticsSeriesQuery(timeRange, groupBy, target.id ?? undefined),
    enabled: target.id !== null,
    refetchInterval,
  })
  const item = query.data?.series[0]
  const summary = useMemo(() => summarizeSeries(item), [item])
  const currency = query.data?.currency
  const ready = query.data !== undefined
  const hasData = (item?.points.length ?? 0) > 0
  const { metrics, items } = useTrendMetrics(currency)
  const metricConfig = metrics[metric]
  const chartData = useMemo(
    () =>
      (item?.points ?? []).map((point) => ({
        time: point.time,
        value: metricConfig.value(point),
      })),
    [item, metricConfig]
  )
  const latency = (value: number | null) =>
    ready ? formatLatencyOrDash(locale, value) : "—"

  return (
    <>
      <DialogHeader className="min-w-0">
        <DialogTitle className="min-w-0 pr-8">
          <TruncatedTooltip text={target.name ?? fallbackName ?? "—"} />
        </DialogTitle>
        <DialogDescription>
          {groupBy === "upstream" ? t`Upstream LLM` : t`Virtual Key`}
        </DialogDescription>
      </DialogHeader>

      <StatisticsRangeControls {...rangeControls} />

      <div className="flex flex-col gap-3 rounded-lg border p-3">
        <div className="grid grid-cols-2 gap-3 sm:grid-cols-5">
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
            label={t`Tokens`}
            value={
              ready ? (
                <TokenValue locale={locale} value={summary.totalTokens} />
              ) : (
                "—"
              )
            }
          />
          <DialogStat
            label={t`TPS`}
            value={ready ? formatTpsOrDash(locale, summary.tps) : "—"}
          />
          <DialogStat
            label={t`Cost`}
            value={
              ready
                ? `${formatAmount(locale, summary.cost)}${currency ? ` ${currency}` : ""}`
                : "—"
            }
          />
        </div>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 border-t pt-2 text-xs text-muted-foreground">
          <DialogMeta
            label={t`Input`}
            value={
              ready ? (
                <TokenValue locale={locale} value={summary.inputTokens} />
              ) : (
                "—"
              )
            }
          />
          <DialogMeta
            label={t`Cached`}
            value={
              ready ? (
                <TokenValue locale={locale} value={summary.cachedTokens} />
              ) : (
                "—"
              )
            }
          />
          <DialogMeta
            label={t`Output`}
            value={
              ready ? (
                <TokenValue locale={locale} value={summary.outputTokens} />
              ) : (
                "—"
              )
            }
          />
        </div>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 border-t pt-2 text-xs text-muted-foreground">
          <DialogMeta
            label={t`Queue time`}
            value={latency(summary.latency.queue)}
          />
          <DialogMeta label={t`TTFT`} value={latency(summary.latency.ttft)} />
          <DialogMeta
            label={t`Total duration`}
            value={latency(summary.latency.total)}
          />
        </div>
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

/** LLM dashboard: summary cards, trend and ranked lists for one range. */
const LlmDashboard = memo(function LlmDashboard({
  timeRange,
  refetchInterval,
}: {
  timeRange: StatisticsTimeRange
  refetchInterval: number | false
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const query = useQuery({
    ...statisticsSummaryQuery(timeRange),
    refetchInterval,
  })
  const data = query.data

  return (
    <>
      <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-5">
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
        <TokenCard item={data} />
        <TimingCard stats={data?.latency} />
        <MetricCard
          title={t`Cost`}
          value={
            data ? `${formatAmount(locale, data.cost)} ${data.currency}` : "—"
          }
        />
      </div>

      <TrendChart timeRange={timeRange} refetchInterval={refetchInterval} />

      <div className="grid gap-3 lg:grid-cols-2">
        <RankedListCard
          title={t`Upstreams`}
          endpoint="upstreams"
          timeRange={timeRange}
          refetchInterval={refetchInterval}
          fallbackName={t`Unrouted`}
        />
        <RankedListCard
          title={t`Virtual Keys`}
          endpoint="virtual-keys"
          timeRange={timeRange}
          refetchInterval={refetchInterval}
        />
      </div>
    </>
  )
})

/** Auto-refresh controls subscribed to the statistics query root. */
function StatisticsAutoRefresh({
  autoRefresh,
  onAutoRefreshChange,
}: {
  autoRefresh: boolean
  onAutoRefreshChange: (checked: boolean) => void
}) {
  const queryClient = useQueryClient()
  const fetching = useIsFetching({ queryKey: statisticsQueryRoot }) > 0
  return (
    <AutoRefreshControls
      autoRefresh={autoRefresh}
      onAutoRefreshChange={onAutoRefreshChange}
      onRefresh={() =>
        queryClient.invalidateQueries({ queryKey: statisticsQueryRoot })
      }
      loading={fetching}
    />
  )
}

/** Props shared by the dashboard views. */
type DashboardViewProps = {
  timeRange: StatisticsTimeRange
  refetchInterval: number | false
}

/** One component per view; the record makes the mapping exhaustive. */
const VIEW_CONTENT: Record<DashboardView, ComponentType<DashboardViewProps>> = {
  scheduler: SchedulerDashboard,
  llm: LlmDashboard,
  mcp: McpDashboard,
}

export function DashboardPage() {
  const [view, setView] = useState<DashboardView>(DEFAULT_DASHBOARD_VIEW)
  const [contentLeaving, setContentLeaving] = useState(false)
  const swapTimer = useRef<number | undefined>(undefined)
  const [autoRefresh, setAutoRefresh] = useState(false)
  const refetchInterval = autoRefresh ? AUTO_REFRESH_MS : false
  const { timeRange, ...rangeControls } = useStatisticsTimeRange({
    kind: "preset",
    range: "1h",
  })

  useEffect(
    () => () => {
      window.clearTimeout(swapTimer.current)
    },
    []
  )

  /** Fade the current content out, then swap in the selected view. */
  function changeView(next: DashboardView) {
    window.clearTimeout(swapTimer.current)
    swapTimer.current = undefined
    if (next === view) {
      // Cancel a pending swap when the user returns to the current view.
      setContentLeaving(false)
      return
    }
    if (window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
      setView(next)
      return
    }
    setContentLeaving(true)
    swapTimer.current = window.setTimeout(() => {
      swapTimer.current = undefined
      setView(next)
      setContentLeaving(false)
    }, 90)
  }

  const ViewContent = VIEW_CONTENT[view]

  return (
    <div className="flex flex-1 flex-col gap-4 p-4">
      <div className="flex flex-wrap items-center gap-2">
        <ViewSwitch view={view} onChange={changeView} />
        <StatisticsRangeControls {...rangeControls} />
        <div className="ml-auto flex items-center gap-2">
          <IntegrationGuideButton />
          <StatisticsAutoRefresh
            autoRefresh={autoRefresh}
            onAutoRefreshChange={setAutoRefresh}
          />
        </div>
      </div>

      <div
        className={cn(
          "flex flex-1 flex-col",
          contentLeaving &&
            "translate-y-1 opacity-0 transition-[opacity,transform] duration-[90ms] ease-out motion-reduce:transition-none"
        )}
      >
        <div
          key={view}
          className="flex flex-1 animate-in flex-col gap-4 duration-[240ms] ease-out fade-in-0 slide-in-from-bottom-2 motion-reduce:animate-none"
        >
          <ViewContent
            timeRange={timeRange}
            refetchInterval={refetchInterval}
          />
        </div>
      </div>
    </div>
  )
}

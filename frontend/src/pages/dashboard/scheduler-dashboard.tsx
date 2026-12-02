import { Plural, Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import { memo, useMemo, useState, type ReactNode } from "react"

import { TruncatedTooltip } from "@/components/truncated-tooltip.tsx"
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
import { formatDecimal, formatInteger, formatPercent } from "@/lib/format.ts"
import { cn } from "@/lib/utils"
import { useDebouncedValue } from "@/lib/use-debounced-value.ts"
import {
  schedulerSeriesQuery,
  schedulerSummaryQuery,
  schedulerUpstreamsQuery,
  type SchedulerSeriesItem,
  type SchedulerSeriesPoint,
  type SchedulerUpstream,
  type SchedulerUpstreamSort,
  type StatisticsTimeRange,
} from "./api.ts"
import {
  AveragePeakTrendPanel,
  type AveragePeakMetric,
} from "./metric-chart.tsx"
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
  type StatisticsRangeState,
} from "./shared.tsx"
import { ViewUpstreamLlmDialog } from "../upstream-llm/view-dialog.tsx"

const NUMERIC_CELL = "pl-2 text-right tabular-nums"

type SchedulerTrendCategory = "in_flight" | "queued" | "load"

/** Tabbed average/peak trend: in flight, queued and load. */
function SchedulerTrendPanel({
  points,
  grain,
  variant = "card",
  showEmpty = false,
  chartClassName,
}: {
  points: SchedulerSeriesPoint[] | undefined
  grain: string | undefined
  variant?: "card" | "panel"
  showEmpty?: boolean
  chartClassName?: string
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const [metric, setMetric] = useState<SchedulerTrendCategory>("in_flight")
  const items = useMemo<AveragePeakMetric<SchedulerTrendCategory>[]>(() => {
    const rows = points ?? []
    return [
      {
        value: "in_flight",
        label: t`In flight`,
        data: rows.map((point) => ({
          time: point.time,
          average: point.in_flight_avg,
          peak: point.in_flight_max,
        })),
        formatAverage: (value: number) => formatDecimal(locale, value),
        formatPeak: (value: number) => formatInteger(locale, value),
        formatAxis: (value: number) => formatDecimal(locale, value),
      },
      {
        value: "queued",
        label: t`Queued`,
        data: rows.map((point) => ({
          time: point.time,
          average: point.queued_avg,
          peak: point.queued_max,
        })),
        formatAverage: (value: number) => formatDecimal(locale, value),
        formatPeak: (value: number) => formatInteger(locale, value),
        formatAxis: (value: number) => formatDecimal(locale, value),
      },
      {
        value: "load",
        label: t`Load`,
        data: rows.map((point) => ({
          time: point.time,
          average: point.load_avg,
          peak: point.load_max,
        })),
        formatAverage: (value: number) => formatPercent(locale, value),
        formatPeak: (value: number) => formatPercent(locale, value),
        formatAxis: (value: number) => formatPercent(locale, value),
      },
    ]
  }, [locale, points, t])

  return (
    <AveragePeakTrendPanel
      title={t`Trend`}
      items={items}
      metric={metric}
      onMetricChange={setMetric}
      grain={grain}
      variant={variant}
      showEmpty={showEmpty}
      chartClassName={chartClassName}
    />
  )
}

/** Live scheduler state: one row of headline metrics. */
const SchedulerSummaryCards = memo(function SchedulerSummaryCards({
  refetchInterval,
}: {
  refetchInterval: number | false
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const query = useQuery({
    ...schedulerSummaryQuery(),
    refetchInterval,
  })
  const data = query.data

  return (
    <div className="grid gap-3 sm:grid-cols-2 lg:grid-cols-4">
      <MetricCard
        title={t`In flight`}
        value={
          data ? (
            <Tooltip>
              <TooltipTrigger render={<span className="cursor-help" />}>
                {formatInteger(locale, data.total_in_flight)} /{" "}
                {formatInteger(locale, data.limited_in_flight)}
              </TooltipTrigger>
              <TooltipContent>
                <Trans>
                  Total in flight across all upstreams / in flight on
                  slot-limited upstreams.
                </Trans>
              </TooltipContent>
            </Tooltip>
          ) : (
            "—"
          )
        }
        detail={
          data &&
          (data.total_concurrency > 0 ? (
            <Plural
              value={data.total_concurrency}
              one="of # slot"
              other="of # slots"
            />
          ) : (
            <Trans>No concurrency limit</Trans>
          ))
        }
      />
      <MetricCard
        title={t`Queued`}
        value={data ? formatInteger(locale, data.queued) : "—"}
      />
      <MetricCard
        title={t`Load`}
        value={data?.load == null ? "—" : formatPercent(locale, data.load)}
      />
      <MetricCard
        title={t`Upstreams`}
        value={data ? formatInteger(locale, data.upstreams) : "—"}
        detail={
          data &&
          data.unlimited_upstreams > 0 && (
            <Plural
              value={data.unlimited_upstreams}
              one="# unlimited upstream"
              other="# unlimited upstreams"
            />
          )
        }
      />
    </div>
  )
})

/** Full-width scheduler trend over the selected range. */
const SchedulerTrendChart = memo(function SchedulerTrendChart({
  timeRange,
  refetchInterval,
}: {
  timeRange: StatisticsTimeRange
  refetchInterval: number | false
}) {
  const query = useQuery({
    ...schedulerSeriesQuery(timeRange),
    refetchInterval,
  })
  return (
    <SchedulerTrendPanel
      points={query.data?.series[0]?.points}
      grain={query.data?.grain}
    />
  )
})

/** Aggregate one scheduler series' buckets into the dialog summary. */
function summarizeSchedulerSeries(item: SchedulerSeriesItem | undefined) {
  const points = item?.points ?? []
  let inFlightSum = 0
  let inFlightMax = 0
  let queuedSum = 0
  let queuedMax = 0
  let loadSum = 0
  let loadMax = 0
  for (const point of points) {
    inFlightSum += point.in_flight_avg
    inFlightMax = Math.max(inFlightMax, point.in_flight_max)
    queuedSum += point.queued_avg
    queuedMax = Math.max(queuedMax, point.queued_max)
    loadSum += point.load_avg
    loadMax = Math.max(loadMax, point.load_max)
  }
  const count = points.length
  return {
    inFlightAvg: count > 0 ? inFlightSum / count : 0,
    inFlightMax,
    queuedAvg: count > 0 ? queuedSum / count : 0,
    queuedMax,
    loadAvg: count > 0 ? loadSum / count : 0,
    loadMax,
  }
}

/** Fields the scheduler trend dialog needs from an upstream row. */
export type SchedulerTrendTarget = Pick<
  SchedulerUpstream,
  "id" | "name" | "enable" | "max_concurrency"
>

/** Window summary and trend for one upstream's scheduler load. */
export function SchedulerTrendDialogBody({
  target,
  initialTimeRange,
  refetchInterval,
  range: controlledRange,
  leading,
}: {
  target: SchedulerTrendTarget
  initialTimeRange: StatisticsTimeRange
  refetchInterval: number | false
  /** Controlled range shared with another trend view; internal otherwise. */
  range?: StatisticsRangeState
  /** Rendered before the range tabs. */
  leading?: ReactNode
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const internalRange = useStatisticsTimeRange(initialTimeRange)
  const { timeRange, ...rangeControls } = controlledRange ?? internalRange
  const query = useQuery({
    ...schedulerSeriesQuery(timeRange, "upstream", target.id),
    refetchInterval,
  })
  const item = query.data?.series[0]
  const summary = useMemo(() => summarizeSchedulerSeries(item), [item])
  const ready = query.data !== undefined
  const hasData = (item?.points.length ?? 0) > 0

  return (
    <>
      <DialogHeader className="min-w-0">
        <DialogTitle className="min-w-0 pr-8">
          <TruncatedTooltip text={target.name} />
        </DialogTitle>
        <DialogDescription>
          <Trans>Upstream LLM</Trans>
        </DialogDescription>
      </DialogHeader>

      <StatisticsRangeControls {...rangeControls} leading={leading} />

      <div className="flex flex-col gap-3 rounded-lg border p-3">
        <div className="grid grid-cols-1 gap-3 sm:grid-cols-3">
          <DialogStat
            label={t`In flight (avg/peak)`}
            value={
              ready
                ? `${formatDecimal(locale, summary.inFlightAvg)} / ${formatInteger(locale, summary.inFlightMax)}`
                : "—"
            }
          />
          <DialogStat
            label={t`Queued (avg/peak)`}
            value={
              ready
                ? `${formatDecimal(locale, summary.queuedAvg)} / ${formatInteger(locale, summary.queuedMax)}`
                : "—"
            }
          />
          <DialogStat
            label={t`Load (avg/peak)`}
            value={
              ready
                ? `${formatPercent(locale, summary.loadAvg)} / ${formatPercent(locale, summary.loadMax)}`
                : "—"
            }
          />
        </div>
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 border-t pt-2 text-xs text-muted-foreground">
          <DialogMeta
            label={t`Max concurrency`}
            value={
              target.max_concurrency === 0
                ? t`Unlimited`
                : formatInteger(locale, target.max_concurrency)
            }
          />
          <DialogMeta
            label={t`Status`}
            value={target.enable ? t`Enabled` : t`Disabled`}
          />
        </div>
      </div>

      <SchedulerTrendPanel
        points={item?.points}
        grain={query.data?.grain}
        variant="panel"
        showEmpty={ready && !hasData}
        chartClassName="h-64"
      />
    </>
  )
}

/**
 * Live upstream load with a name filter, sortable columns and per-upstream
 * scheduler trends.
 */
const SchedulerUpstreamCard = memo(function SchedulerUpstreamCard({
  initialTrendRange,
  refetchInterval,
}: {
  initialTrendRange: StatisticsTimeRange
  refetchInterval: number | false
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const [filter, setFilter] = useState("")
  const [sortKey, setSortKey] = useState<SchedulerUpstreamSort>("load")
  const [ascending, setAscending] = useState(false)
  const [trendTarget, setTrendTarget] = useState<SchedulerUpstream | null>(null)
  const [trendOpen, setTrendOpen] = useState(false)
  const [detailId, setDetailId] = useState<string | null>(null)
  const q = useDebouncedValue(filter.trim())
  const { page, setPage } = useRankedPage(
    JSON.stringify([q, sortKey, ascending])
  )
  const query = useQuery({
    ...schedulerUpstreamsQuery(q, sortKey, ascending ? "asc" : "desc", page),
    refetchInterval,
  })
  const items = query.data?.items
  const total = query.data?.total
  const rows = items ?? []

  function toggleSort(key: SchedulerUpstreamSort) {
    if (key === sortKey) {
      setAscending((value) => !value)
    } else {
      setSortKey(key)
      // Names read best ascending; load metrics default to the busiest first.
      setAscending(key === "name")
    }
  }

  function openTrend(item: SchedulerUpstream) {
    setTrendTarget(item)
    setTrendOpen(true)
  }

  function sortHeader(key: SchedulerUpstreamSort, label: string) {
    return (
      <SortHeader
        active={sortKey === key}
        ascending={ascending}
        onClick={() => toggleSort(key)}
      >
        {label}
      </SortHeader>
    )
  }

  const columns: RankedColumn<SchedulerUpstream>[] = [
    {
      key: "name",
      header: sortHeader("name", t`Name`),
      headerClassName: "pr-2 text-left",
      cellClassName: "pr-2",
      // The button hugs the name text so clicks on the rest of the cell fall
      // through to the row's trend dialog.
      render: (item) => (
        <span className="flex min-w-0 items-center gap-2">
          <button
            type="button"
            className={cn(
              "max-w-full min-w-0 text-left underline-offset-4 hover:underline focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none",
              !item.enable && "text-muted-foreground"
            )}
            onClick={() => setDetailId(item.id)}
          >
            <TruncatedTooltip text={item.name} />
          </button>
          {!item.enable && (
            <span className="ml-auto shrink-0 text-xs text-muted-foreground">
              <Trans>Disabled</Trans>
            </span>
          )}
        </span>
      ),
    },
    {
      key: "in_flight",
      header: sortHeader("in_flight", t`In flight`),
      headerClassName: "w-24 pl-2 text-right",
      cellClassName: NUMERIC_CELL,
      render: (item) => formatInteger(locale, item.in_flight),
    },
    {
      key: "queued",
      header: sortHeader("queued", t`Queued`),
      headerClassName: "w-20 pl-2 text-right",
      cellClassName: NUMERIC_CELL,
      render: (item) => formatInteger(locale, item.queued),
    },
    {
      key: "load",
      header: sortHeader("load", t`Load`),
      headerClassName: "w-20 pl-2 text-right",
      cellClassName: NUMERIC_CELL,
      render: (item) =>
        item.max_concurrency === 0
          ? "∞"
          : item.load == null
            ? "—"
            : formatPercent(locale, item.load),
    },
    {
      key: "max_concurrency",
      header: t`Max concurrency`,
      headerClassName: "w-28 pl-2 text-right",
      cellClassName: NUMERIC_CELL,
      render: (item) =>
        item.max_concurrency === 0
          ? t`Unlimited`
          : formatInteger(locale, item.max_concurrency),
    },
  ]

  return (
    <RankedTableCard
      title={t`Upstreams`}
      filter={filter}
      onFilterChange={setFilter}
      columns={columns}
      rows={rows}
      loading={items === undefined}
      rowKey={(item) => item.id}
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
                <SchedulerTrendDialogBody
                  key={trendTarget.id}
                  target={trendTarget}
                  initialTimeRange={initialTrendRange}
                  refetchInterval={refetchInterval}
                />
              )}
            </DialogContent>
          </Dialog>
          {detailId !== null && (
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
        </>
      }
    />
  )
})

/** Scheduler dashboard: live state, trend and live upstream groups. */
export function SchedulerDashboard({
  timeRange,
  refetchInterval,
}: {
  timeRange: StatisticsTimeRange
  refetchInterval: number | false
}) {
  return (
    <>
      <SchedulerSummaryCards refetchInterval={refetchInterval} />
      <SchedulerTrendChart
        timeRange={timeRange}
        refetchInterval={refetchInterval}
      />
      <SchedulerUpstreamCard
        initialTrendRange={timeRange}
        refetchInterval={refetchInterval}
      />
    </>
  )
}

import { useLingui } from "@lingui/react/macro"
import { useIsFetching, useQuery, useQueryClient } from "@tanstack/react-query"
import { ArrowDown, ArrowUp } from "lucide-react"
import { memo, useMemo, useState, type ReactNode } from "react"
import { Area, AreaChart, CartesianGrid, XAxis, YAxis } from "recharts"

import {
  AUTO_REFRESH_MS,
  AutoRefreshControls,
} from "@/components/auto-refresh.tsx"
import { TruncatedTooltip } from "@/components/truncated-tooltip.tsx"
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card"
import {
  ChartContainer,
  ChartTooltip,
  ChartTooltipContent,
  type ChartConfig,
} from "@/components/ui/chart"
import { Input } from "@/components/ui/input"
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs"
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import {
  formatAmount,
  formatDateTimeSeconds,
  formatInteger,
  formatLatency,
  formatPercent,
  formatTokenCount,
} from "@/lib/format.ts"
import { cn } from "@/lib/utils"
import { useDebouncedValue } from "@/lib/use-debounced-value.ts"
import {
  STATISTICS_RANGES,
  statisticsGroupsQuery,
  statisticsQueryRoot,
  statisticsSeriesQuery,
  statisticsSummaryQuery,
  type StatisticsGroupSort,
  type StatisticsLatency,
  type StatisticsLatencyStats,
  type StatisticsMetrics,
  type StatisticsRange,
  type StatisticsSeriesPoint,
} from "./api.ts"
import { IntegrationGuideButton } from "./integration-guide.tsx"

type ChartMetric =
  "requests" | "success" | "tokens" | "queue" | "ttft" | "total" | "cost"

/** One headline metric. */
function MetricCard({
  title,
  value,
  detail,
}: {
  title: string
  value: ReactNode
  detail?: ReactNode
}) {
  return (
    <Card>
      <CardHeader>
        <CardDescription>{title}</CardDescription>
        <CardTitle className="text-3xl font-semibold tabular-nums">
          {value}
        </CardTitle>
      </CardHeader>
      {detail && (
        <CardContent className="text-xs text-muted-foreground">
          {detail}
        </CardContent>
      )}
    </Card>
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
  const latency = (ms: number | null | undefined) =>
    ms == null ? "—" : formatLatency(locale, ms)
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <div className="flex w-full cursor-help items-baseline justify-between gap-2" />
        }
      >
        <span className="text-xs text-muted-foreground">{label}</span>
        <span className="font-mono text-lg font-semibold tabular-nums">
          {latency(stats?.avg_ms)}
        </span>
      </TooltipTrigger>
      <TooltipContent>
        P50 {latency(stats?.p50_ms)} · P95 {latency(stats?.p95_ms)} · P99{" "}
        {latency(stats?.p99_ms)}
      </TooltipContent>
    </Tooltip>
  )
}

/** Queue, TTFT and total request duration in one card. */
function TimingCard({ stats }: { stats?: StatisticsLatency }) {
  const { t } = useLingui()
  return (
    <Card>
      <CardContent className="flex flex-col gap-1">
        <TimingRow label={t`Queue time`} stats={stats?.queue} />
        <TimingRow label={t`TTFT`} stats={stats?.ttft} />
        <TimingRow label={t`Total duration`} stats={stats?.total} />
      </CardContent>
    </Card>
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

/** Clickable column header that switches or reverses the list sort. */
function SortHeader({
  active,
  ascending,
  onClick,
  children,
}: {
  active: boolean
  ascending: boolean
  onClick: () => void
  children: ReactNode
}) {
  return (
    <button
      type="button"
      className={cn(
        "inline-flex items-center justify-end gap-0.5",
        active ? "text-foreground" : "hover:text-foreground"
      )}
      aria-pressed={active}
      onClick={onClick}
    >
      {children}
      {active &&
        (ascending ? (
          <ArrowUp className="size-3" aria-hidden />
        ) : (
          <ArrowDown className="size-3" aria-hidden />
        ))}
    </button>
  )
}

/** Ranked upstream or virtual-key usage with a name filter. */
const RankedListCard = memo(function RankedListCard({
  title,
  endpoint,
  range,
  refetchInterval,
  fallbackName,
}: {
  title: string
  endpoint: "upstreams" | "virtual-keys"
  range: StatisticsRange
  refetchInterval: number | false
  /** Name shown for the group without an id (unrouted requests). */
  fallbackName?: string
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const [filter, setFilter] = useState("")
  const [sortKey, setSortKey] = useState<StatisticsGroupSort>("cost")
  const [ascending, setAscending] = useState(false)
  const q = useDebouncedValue(filter.trim())
  const query = useQuery({
    ...statisticsGroupsQuery(
      range,
      endpoint,
      q,
      sortKey,
      ascending ? "asc" : "desc"
    ),
    refetchInterval,
  })
  const items = query.data?.items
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

  return (
    <Card>
      <CardHeader className="flex flex-row items-center justify-between gap-2">
        <CardTitle>{title}</CardTitle>
        <Input
          className="h-8 w-40"
          placeholder={t`Search`}
          aria-label={t`Search`}
          value={filter}
          onChange={(event) => setFilter(event.target.value)}
        />
      </CardHeader>
      <CardContent>
        <table className="w-full table-fixed text-sm">
          <thead>
            <tr className="border-b text-xs text-muted-foreground">
              <th className="pr-2 pb-1.5 text-left font-normal">{t`Name`}</th>
              <th className="w-20 pb-1.5 pl-2 text-right font-normal">
                {t`Requests`}
              </th>
              <th className="w-16 pb-1.5 pl-2 text-right font-normal">
                <SortHeader
                  active={sortKey === "total_tokens"}
                  ascending={ascending}
                  onClick={() => toggleSort("total_tokens")}
                >
                  {t`Tokens`}
                </SortHeader>
              </th>
              <th className="w-24 pb-1.5 pl-2 text-right font-normal">
                <SortHeader
                  active={sortKey === "cost"}
                  ascending={ascending}
                  onClick={() => toggleSort("cost")}
                >
                  {t`Cost`}
                  {currency ? ` (${currency})` : ""}
                </SortHeader>
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.map((item) => (
              <tr
                key={item.id ?? "unrouted"}
                className="border-b last:border-0"
              >
                <td className="py-1.5 pr-2">
                  <TruncatedTooltip text={item.name ?? fallbackName ?? "—"} />
                </td>
                <td className="py-1.5 pl-2 text-right tabular-nums">
                  {formatInteger(locale, item.requests)}
                </td>
                <td className="py-1.5 pl-2 text-right tabular-nums">
                  <TokenBreakdown locale={locale} item={item} />
                </td>
                <td className="py-1.5 pl-2 text-right tabular-nums">
                  {formatAmount(locale, item.cost)}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
        {rows.length === 0 && (
          <p className="py-4 text-center text-sm text-muted-foreground">
            {items === undefined ? "—" : t`No data`}
          </p>
        )}
      </CardContent>
    </Card>
  )
})

/** Full-width interactive area chart of one metric over the selected range. */
const TrendChart = memo(function TrendChart({
  range,
  refetchInterval,
}: {
  range: StatisticsRange
  refetchInterval: number | false
}) {
  const { i18n, t } = useLingui()
  const locale = i18n.locale
  const [metric, setMetric] = useState<ChartMetric>("requests")
  const query = useQuery({
    ...statisticsSeriesQuery(range),
    refetchInterval,
  })
  const points = query.data?.series[0]?.points
  const bucket = query.data?.bucket
  const currency = query.data?.currency

  const metrics: Record<
    ChartMetric,
    {
      label: string
      value: (point: StatisticsSeriesPoint) => number | null
      format: (value: number | null) => string
      axis: (value: number) => string
    }
  > = {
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
    queue: {
      label: t`Queue time`,
      value: (point) => point.latency.queue.avg_ms,
      format: (value) => (value == null ? "—" : formatLatency(locale, value)),
      axis: (value) => formatLatency(locale, value),
    },
    ttft: {
      label: t`TTFT`,
      value: (point) => point.latency.ttft.avg_ms,
      format: (value) => (value == null ? "—" : formatLatency(locale, value)),
      axis: (value) => formatLatency(locale, value),
    },
    total: {
      label: t`Total duration`,
      value: (point) => point.latency.total.avg_ms,
      format: (value) => (value == null ? "—" : formatLatency(locale, value)),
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
  }
  const metricConfig = metrics[metric]
  const metricItems = (
    ["requests", "success", "tokens", "queue", "ttft", "total", "cost"] as const
  ).map((value) => ({ value, label: metrics[value].label }))

  const data = (points ?? []).map((point) => ({
    time: point.time,
    value: metricConfig.value(point),
  }))

  const formatTime = useMemo(() => {
    const options: Intl.DateTimeFormatOptions =
      bucket === "1d"
        ? { month: "short", day: "numeric" }
        : bucket === "12h"
          ? { month: "numeric", day: "numeric", hour: "2-digit" }
          : { hour: "2-digit", minute: "2-digit" }
    const format = new Intl.DateTimeFormat(locale, options)
    return (value: string) => format.format(new Date(value))
  }, [bucket, locale])

  return (
    <Card>
      <CardHeader className="flex flex-row items-center justify-between gap-2">
        <CardTitle>{t`Trend`}</CardTitle>
        <Tabs
          className="min-w-0 overflow-x-auto"
          value={metric}
          onValueChange={(value) => setMetric(value as ChartMetric)}
        >
          <TabsList aria-label={t`Metric`}>
            {metricItems.map((item) => (
              <TabsTrigger key={item.value} value={item.value}>
                {item.label}
              </TabsTrigger>
            ))}
          </TabsList>
        </Tabs>
      </CardHeader>
      <CardContent>
        <ChartContainer
          config={
            {
              value: {
                label: metricConfig.label,
                color: "var(--color-blue-500)",
              },
            } satisfies ChartConfig
          }
          className="h-72 w-full"
        >
          <AreaChart
            accessibilityLayer
            data={data}
            margin={{ top: 8, right: 8, bottom: 0, left: 0 }}
          >
            <defs>
              <linearGradient id="fillValue" x1="0" y1="0" x2="0" y2="1">
                <stop
                  offset="5%"
                  stopColor="var(--color-value)"
                  stopOpacity={0.7}
                />
                <stop
                  offset="95%"
                  stopColor="var(--color-value)"
                  stopOpacity={0.05}
                />
              </linearGradient>
            </defs>
            <CartesianGrid vertical={false} />
            <XAxis
              dataKey="time"
              tickLine={false}
              axisLine={false}
              tickMargin={8}
              minTickGap={32}
              tickFormatter={formatTime}
            />
            <YAxis
              tickLine={false}
              axisLine={false}
              tickMargin={4}
              width={56}
              tickFormatter={metricConfig.axis}
            />
            <ChartTooltip
              cursor={false}
              content={
                <ChartTooltipContent
                  labelFormatter={(value) =>
                    formatDateTimeSeconds(locale, String(value))
                  }
                  formatter={(value) => (
                    <span className="flex w-full items-center justify-between gap-4">
                      <span className="text-muted-foreground">
                        {metricConfig.label}
                      </span>
                      <span className="font-mono font-medium text-foreground tabular-nums">
                        {metricConfig.format(
                          typeof value === "number" ? value : null
                        )}
                      </span>
                    </span>
                  )}
                />
              }
            />
            <Area
              dataKey="value"
              name={metricConfig.label}
              type="monotone"
              fill="url(#fillValue)"
              stroke="var(--color-value)"
              strokeWidth={2}
            />
          </AreaChart>
        </ChartContainer>
      </CardContent>
    </Card>
  )
})

export function DashboardPage() {
  const { i18n, t } = useLingui()
  const queryClient = useQueryClient()
  const [range, setRange] = useState<StatisticsRange>("1h")
  const [autoRefresh, setAutoRefresh] = useState(false)
  const refetchInterval = autoRefresh ? AUTO_REFRESH_MS : false
  const summaryQuery = useQuery({
    ...statisticsSummaryQuery(range),
    refetchInterval,
  })
  const data = summaryQuery.data
  const fetching = useIsFetching({ queryKey: statisticsQueryRoot }) > 0
  const locale = i18n.locale

  const rangeLabels: Record<StatisticsRange, string> = {
    "1h": t`Last 1 hour`,
    "12h": t`Last 12 hours`,
    today: t`Today`,
    week: t`This week`,
    month: t`This month`,
  }

  return (
    <div className="flex flex-1 flex-col gap-4 p-4">
      <div className="flex flex-wrap items-center gap-2">
        <Tabs
          value={range}
          onValueChange={(value) => setRange(value as StatisticsRange)}
        >
          <TabsList>
            {STATISTICS_RANGES.map((value) => (
              <TabsTrigger key={value} value={value}>
                {rangeLabels[value]}
              </TabsTrigger>
            ))}
          </TabsList>
        </Tabs>
        <div className="ml-auto flex items-center gap-2">
          <IntegrationGuideButton />
          <AutoRefreshControls
            autoRefresh={autoRefresh}
            onAutoRefreshChange={setAutoRefresh}
            onRefresh={() =>
              queryClient.invalidateQueries({ queryKey: statisticsQueryRoot })
            }
            loading={fetching}
          />
        </div>
      </div>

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
        <MetricCard
          title={t`Tokens`}
          value={
            data ? (
              <TokenValue locale={locale} value={data.total_tokens} />
            ) : (
              "—"
            )
          }
          detail={
            data && (
              <>
                {t`Input`}{" "}
                <TokenValue locale={locale} value={data.input_tokens} /> ·{" "}
                {t`Cached`}{" "}
                <TokenValue locale={locale} value={data.cached_tokens} /> ·{" "}
                {t`Output`}{" "}
                <TokenValue locale={locale} value={data.output_tokens} />
              </>
            )
          }
        />
        <TimingCard stats={data?.latency} />
        <MetricCard
          title={t`Cost`}
          value={
            data ? `${formatAmount(locale, data.cost)} ${data.currency}` : "—"
          }
        />
      </div>

      <TrendChart range={range} refetchInterval={refetchInterval} />

      <div className="grid gap-3 lg:grid-cols-2">
        <RankedListCard
          title={t`Upstreams`}
          endpoint="upstreams"
          range={range}
          refetchInterval={refetchInterval}
          fallbackName={t`Unrouted`}
        />
        <RankedListCard
          title={t`Virtual Keys`}
          endpoint="virtual-keys"
          range={range}
          refetchInterval={refetchInterval}
        />
      </div>
    </div>
  )
}

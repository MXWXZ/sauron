import { useLingui } from "@lingui/react/macro"
import { useId, useMemo } from "react"
import { Area, AreaChart, CartesianGrid, XAxis, YAxis } from "recharts"

import {
  ChartContainer,
  ChartTooltip,
  ChartTooltipContent,
  type ChartConfig,
} from "@/components/ui/chart"
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card"
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { formatDateTimeSeconds } from "@/lib/format.ts"
import { cn } from "@/lib/utils"

/** One point of a trend metric. */
export type MetricPoint = { time: string; value: number | null }

/** One selectable trend metric. */
export type MetricTab<T extends string> = { value: T; label: string }

/** One trend metric: label plus point accessor and display formatters. */
export type MetricConfig<P> = {
  label: string
  value: (point: P) => number | null
  format: (value: number | null) => string
  axis: (value: number) => string
}

/** Metric switch shared by the LLM and MCP trend charts. */
function MetricTabs<T extends string>({
  items,
  value,
  onChange,
  className,
}: {
  items: readonly MetricTab<T>[]
  value: T
  onChange: (value: T) => void
  className?: string
}) {
  const { t } = useLingui()
  return (
    <Tabs
      className={cn("min-w-0 overflow-x-auto", className)}
      value={value}
      onValueChange={(next) => onChange(next as T)}
    >
      <TabsList aria-label={t`Metric`}>
        {items.map((item) => (
          <TabsTrigger key={item.value} value={item.value}>
            {item.label}
          </TabsTrigger>
        ))}
      </TabsList>
    </Tabs>
  )
}

/** Area chart of one metric over a series; the time axis follows `grain`. */
function MetricAreaChart({
  data,
  label,
  format,
  axis,
  grain,
  className = "h-72",
}: {
  data: MetricPoint[]
  label: string
  format: (value: number | null) => string
  axis: (value: number) => string
  grain?: string
  className?: string
}) {
  const { i18n } = useLingui()
  const locale = i18n.locale
  const gradientId = `fill-${useId().replace(/[^a-zA-Z0-9_-]/g, "")}`

  const formatTime = useMemo(() => {
    const unit = grain?.slice(-1)
    const options: Intl.DateTimeFormatOptions =
      unit === "d"
        ? { month: "short", day: "numeric" }
        : unit === "h"
          ? { month: "numeric", day: "numeric", hour: "2-digit" }
          : { hour: "2-digit", minute: "2-digit" }
    const format = new Intl.DateTimeFormat(locale, options)
    return (value: string) => format.format(new Date(value))
  }, [grain, locale])

  return (
    <ChartContainer
      config={
        {
          value: {
            label,
            color: "var(--color-blue-500)",
          },
        } satisfies ChartConfig
      }
      className={cn("w-full", className)}
    >
      <AreaChart
        accessibilityLayer
        data={data}
        margin={{ top: 8, right: 8, bottom: 0, left: 0 }}
      >
        <defs>
          <linearGradient id={gradientId} x1="0" y1="0" x2="0" y2="1">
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
          tickFormatter={axis}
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
                  <span className="text-muted-foreground">{label}</span>
                  <span className="font-mono font-medium text-foreground tabular-nums">
                    {format(typeof value === "number" ? value : null)}
                  </span>
                </span>
              )}
            />
          }
        />
        <Area
          dataKey="value"
          name={label}
          type="monotone"
          fill={`url(#${gradientId})`}
          stroke="var(--color-value)"
          strokeWidth={2}
        />
      </AreaChart>
    </ChartContainer>
  )
}

/**
 * Metric switch and chart shared by the dashboard trend cards and the row
 * dialogs; `card` adds the Card frame, `panel` is the dialog variant.
 */
export function MetricTrendPanel<T extends string>({
  title,
  variant = "panel",
  items,
  metric,
  onMetricChange,
  data,
  label,
  format,
  axis,
  grain,
  showEmpty = false,
  chartClassName,
}: {
  title: string
  variant?: "card" | "panel"
  items: readonly MetricTab<T>[]
  metric: T
  onMetricChange: (value: T) => void
  data: MetricPoint[]
  label: string
  format: (value: number | null) => string
  axis: (value: number) => string
  grain?: string
  /** Show the "No data" overlay over the chart. */
  showEmpty?: boolean
  chartClassName?: string
}) {
  const { t } = useLingui()
  const tabs = (
    <MetricTabs items={items} value={metric} onChange={onMetricChange} />
  )
  const chart = (
    <div className="relative">
      <MetricAreaChart
        data={data}
        label={label}
        format={format}
        axis={axis}
        grain={grain}
        className={chartClassName}
      />
      {showEmpty && (
        <div className="pointer-events-none absolute inset-0 flex items-center justify-center text-sm text-muted-foreground">
          {t`No data`}
        </div>
      )}
    </div>
  )

  if (variant === "card") {
    return (
      <Card>
        <CardHeader className="flex flex-row items-center justify-between gap-2">
          <CardTitle>{title}</CardTitle>
          {tabs}
        </CardHeader>
        <CardContent>{chart}</CardContent>
      </Card>
    )
  }
  return (
    <div className="flex flex-col gap-2 rounded-lg border p-3">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span className="text-sm font-medium">{title}</span>
        {tabs}
      </div>
      {chart}
    </div>
  )
}

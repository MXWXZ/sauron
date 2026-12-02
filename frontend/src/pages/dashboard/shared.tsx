import { useLingui } from "@lingui/react/macro"
import { ArrowDown, ArrowUp } from "lucide-react"
import { useMemo, useState, type ReactNode } from "react"

import { PaginationControl } from "@/components/pagination-control.tsx"
import { TimeRangeFilter } from "@/components/time-range-picker.tsx"
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card"
import { Input } from "@/components/ui/input"
import { Tabs, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { isInteractiveTarget } from "@/lib/dom.ts"
import { cn } from "@/lib/utils"
import {
  STATISTICS_GROUP_PAGE_SIZE,
  STATISTICS_RANGES,
  type StatisticsRange,
  type StatisticsTimeRange,
} from "./api.ts"

/** One column of a ranked statistics table. */
export type RankedColumn<T> = {
  key: string
  header: ReactNode
  headerClassName?: string
  cellClassName?: string
  render: (row: T) => ReactNode
}

/**
 * Page state for a ranked list; changing any query input (range, search,
 * sort) restarts from page 1 without an effect.
 */
export function useRankedPage(resetKey: string) {
  const [state, setState] = useState({ key: resetKey, page: 1 })
  const page = state.key === resetKey ? state.page : 1
  const setPage = (next: number) => setState({ key: resetKey, page: next })
  return { page, setPage }
}

/** Search header, table shell and drill-down dialog shared by ranked cards. */
export function RankedTableCard<T>({
  title,
  filter,
  onFilterChange,
  searchClassName = "w-40",
  columns,
  rows,
  loading,
  rowKey,
  onRowClick,
  rowClickable,
  pagination,
  dialog,
}: {
  title: string
  filter: string
  onFilterChange: (value: string) => void
  searchClassName?: string
  columns: readonly RankedColumn<T>[]
  rows: readonly T[]
  /** Whether the rows are still loading (no response yet). */
  loading: boolean
  rowKey: (row: T, index: number) => string
  onRowClick?: (row: T) => void
  /** Rows without a drill-down keep the default cursor and no click handler. */
  rowClickable?: (row: T) => boolean
  pagination?: {
    page: number
    /** Omitted until the first response supplies the filtered total. */
    total?: number
    onPageChange: (page: number) => void
  }
  dialog?: ReactNode
}) {
  const { t } = useLingui()
  return (
    <>
      <Card>
        <CardHeader className="flex flex-row items-center justify-between gap-2">
          <CardTitle>{title}</CardTitle>
          <Input
            className={cn("h-8", searchClassName)}
            placeholder={t`Search`}
            aria-label={t`Search`}
            value={filter}
            onChange={(event) => onFilterChange(event.target.value)}
          />
        </CardHeader>
        <CardContent>
          <table className="w-full table-fixed text-sm">
            <thead>
              <tr className="border-b text-xs text-muted-foreground">
                {columns.map((column) => (
                  <th
                    key={column.key}
                    className={cn("pb-1.5 font-normal", column.headerClassName)}
                  >
                    {column.header}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {rows.map((row, index) => {
                const clickable =
                  onRowClick !== undefined && (rowClickable?.(row) ?? true)
                return (
                  <tr
                    key={rowKey(row, index)}
                    className={cn(
                      "border-b last:border-0",
                      clickable &&
                        "cursor-pointer transition-colors hover:bg-muted/50 focus-visible:bg-muted/50 focus-visible:outline-none"
                    )}
                    tabIndex={clickable ? 0 : undefined}
                    onClick={
                      clickable
                        ? (event) => {
                            if (!isInteractiveTarget(event.target)) {
                              onRowClick?.(row)
                            }
                          }
                        : undefined
                    }
                    onKeyDown={
                      clickable
                        ? (event) => {
                            if (
                              (event.key === "Enter" || event.key === " ") &&
                              !isInteractiveTarget(event.target)
                            ) {
                              event.preventDefault()
                              onRowClick?.(row)
                            }
                          }
                        : undefined
                    }
                  >
                    {columns.map((column) => (
                      <td
                        key={column.key}
                        className={cn("py-1.5", column.cellClassName)}
                      >
                        {column.render(row)}
                      </td>
                    ))}
                  </tr>
                )
              })}
            </tbody>
          </table>
          {rows.length === 0 && (
            <p className="py-4 text-center text-sm text-muted-foreground">
              {loading ? "—" : t`No data`}
            </p>
          )}
          {pagination && pagination.total !== undefined && (
            <div className="border-t pt-2">
              <PaginationControl
                page={pagination.page}
                size={STATISTICS_GROUP_PAGE_SIZE}
                total={pagination.total}
                onPageChange={pagination.onPageChange}
                compact
              />
            </div>
          )}
        </CardContent>
      </Card>
      {dialog}
    </>
  )
}

/** One headline metric card. */
export function MetricCard({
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

/** Clickable column header that switches or reverses the list sort. */
export function SortHeader({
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

/** One labeled value in a trend dialog summary strip. */
export function DialogStat({
  label,
  value,
}: {
  label: string
  value: ReactNode
}) {
  return (
    <div className="flex flex-col gap-0.5">
      <span className="text-xs text-muted-foreground">{label}</span>
      <span className="text-base font-semibold tabular-nums">{value}</span>
    </div>
  )
}

/** One inline label/value pair in a trend dialog summary. */
export function DialogMeta({
  label,
  value,
}: {
  label: string
  value: ReactNode
}) {
  return (
    <span className="inline-flex items-baseline gap-1">
      <span>{label}</span>
      <span className="font-medium text-foreground tabular-nums">{value}</span>
    </span>
  )
}

/** Localized labels for the shared time-range presets. */
function useRangeLabels() {
  const { t } = useLingui()
  return {
    "1h": t`Past 1h`,
    "12h": t`Past 12h`,
    "24h": t`Past 24h`,
    "7d": t`Past 7d`,
    "30d": t`Past 30d`,
  } satisfies Record<StatisticsRange, string>
}

/**
 * Preset/custom range state shared by the dashboard toolbar and trend dialogs.
 * `initial` is read once; `timeRange` is memoized so memoized children can
 * skip unchanged renders.
 */
export function useStatisticsTimeRange(initial: StatisticsTimeRange) {
  const [preset, setPreset] = useState<StatisticsRange>(
    initial.kind === "preset" ? initial.range : "1h"
  )
  const [custom, setCustom] = useState<{ from: string; to: string } | null>(
    initial.kind === "custom" ? { from: initial.from, to: initial.to } : null
  )
  const timeRange = useMemo<StatisticsTimeRange>(
    () =>
      custom
        ? { kind: "custom", ...custom }
        : { kind: "preset", range: preset },
    [custom, preset]
  )
  return {
    timeRange,
    preset,
    custom,
    onPresetChange: (range: StatisticsRange) => {
      setPreset(range)
      setCustom(null)
    },
    onCustomChange: setCustom,
  }
}

/** State returned by `useStatisticsTimeRange`; share it across views. */
export type StatisticsRangeState = ReturnType<typeof useStatisticsTimeRange>

/**
 * Time-range preset tabs plus a custom-range picker, shared by the dashboard
 * toolbars and the trend dialogs.
 */
export function StatisticsRangeControls({
  preset,
  custom,
  onPresetChange,
  onCustomChange,
  leading,
}: {
  preset: StatisticsRange
  custom: { from: string; to: string } | null
  onPresetChange: (range: StatisticsRange) => void
  onCustomChange: (range: { from: string; to: string } | null) => void
  /** Rendered before the range tabs, e.g. a view switch. */
  leading?: ReactNode
}) {
  const { t } = useLingui()
  const labels = useRangeLabels()
  return (
    <div className="flex flex-wrap items-center gap-2">
      {leading}
      <Tabs
        className="min-w-0 overflow-x-auto overflow-y-hidden"
        value={custom ? "" : preset}
        onValueChange={(value) => onPresetChange(value as StatisticsRange)}
      >
        <TabsList aria-label={t`Time range`}>
          {STATISTICS_RANGES.map((value) => (
            <TabsTrigger key={value} value={value}>
              {labels[value]}
            </TabsTrigger>
          ))}
        </TabsList>
      </Tabs>
      <TimeRangeFilter
        showPresets={false}
        from={custom?.from ?? null}
        to={custom?.to ?? null}
        onChange={(from, to) =>
          onCustomChange(from && to ? { from, to } : null)
        }
      />
    </div>
  )
}

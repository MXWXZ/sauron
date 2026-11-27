import { useLingui } from "@lingui/react/macro"
import {
  endOfDay,
  endOfMonth,
  endOfWeek,
  startOfDay,
  startOfMonth,
  startOfWeek,
} from "date-fns"
import { enUS, zhCN, type Locale as DateFnsLocale } from "date-fns/locale"
import { CalendarDays, X } from "lucide-react"
import { lazy, Suspense, useState } from "react"
import type { DateRange } from "react-day-picker"

import { filterTriggerClass } from "@/components/multi-select-filter.tsx"
import { TimePickerInput } from "@/components/time-picker-input.tsx"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover"
import { formatDateTime } from "@/lib/format.ts"
import type { Locale } from "@/lib/i18n.ts"

const TimeRangeCalendar = lazy(() => import("./time-range-calendar.tsx"))

/** date-fns locale per app locale; a missing entry is a type error. */
const CALENDAR_LOCALES: Record<Locale, DateFnsLocale> = {
  "en-US": enUS,
  "zh-CN": zhCN,
}

/** Local `HH:mm:ss` of `date`. */
function timeOf(date: Date) {
  return [date.getHours(), date.getMinutes(), date.getSeconds()]
    .map((value) => String(value).padStart(2, "0"))
    .join(":")
}

/** Local date from `date` combined with an `HH:mm:ss` string. */
function withTime(date: Date, time: string) {
  const [hours = 0, minutes = 0, seconds = 0] = time.split(":").map(Number)
  return new Date(
    date.getFullYear(),
    date.getMonth(),
    date.getDate(),
    hours,
    minutes,
    seconds
  )
}

/** Time range picker; stored bounds are RFC3339 UTC strings. */
export function TimeRangeFilter({
  from,
  to,
  onChange,
  showPresets = true,
}: {
  from: string | null
  to: string | null
  onChange: (from: string | null, to: string | null) => void
  /** Show the preset shortcuts inside the popover. */
  showPresets?: boolean
}) {
  const { i18n, t } = useLingui()
  const [open, setOpen] = useState(false)
  const [range, setRange] = useState<DateRange | undefined>()
  const [startTime, setStartTime] = useState("00:00:00")
  const [endTime, setEndTime] = useState("23:59:59")
  const active = from !== null && to !== null
  const calendarLocale = CALENDAR_LOCALES[i18n.locale as Locale]

  function handleOpenChange(next: boolean) {
    if (next) {
      if (from && to) {
        const start = new Date(from)
        const end = new Date(to)
        setRange({ from: start, to: end })
        setStartTime(timeOf(start))
        setEndTime(timeOf(end))
      } else {
        setRange(undefined)
        setStartTime("00:00:00")
        setEndTime("23:59:59")
      }
    }
    setOpen(next)
  }

  function apply() {
    if (!range?.from || !range.to) {
      return
    }
    onChange(
      withTime(range.from, startTime).toISOString(),
      withTime(range.to, endTime).toISOString()
    )
    setOpen(false)
  }

  function clear() {
    onChange(null, null)
    setOpen(false)
  }

  /** Apply a preset range and close the popover. */
  function applyRange(start: Date, end: Date) {
    onChange(start.toISOString(), end.toISOString())
    setOpen(false)
  }

  function selectToday() {
    const now = new Date()
    applyRange(startOfDay(now), endOfDay(now))
  }

  function selectThisWeek() {
    const now = new Date()
    applyRange(
      startOfWeek(now, { locale: calendarLocale }),
      endOfWeek(now, { locale: calendarLocale })
    )
  }

  function selectThisMonth() {
    const now = new Date()
    applyRange(startOfMonth(now), endOfMonth(now))
  }

  function selectLastHours(hours: number) {
    const end = new Date()
    applyRange(new Date(end.getTime() - hours * 3_600_000), end)
  }

  return (
    <Popover open={open} onOpenChange={handleOpenChange}>
      <PopoverTrigger
        nativeButton={false}
        render={<div />}
        className={filterTriggerClass}
        aria-label={t`Time range`}
      >
        <CalendarDays data-icon="inline-start" />
        {active ? (
          <Badge variant="secondary" className="gap-1 pr-1">
            {formatDateTime(i18n.locale, from)} –{" "}
            {formatDateTime(i18n.locale, to)}
            <button
              type="button"
              className="rounded-full p-0.5 hover:bg-foreground/10"
              aria-label={t`Clear filters`}
              onMouseDown={(event) => event.stopPropagation()}
              onClick={(event) => {
                event.stopPropagation()
                clear()
              }}
            >
              <X className="size-3" />
            </button>
          </Badge>
        ) : (
          t`Time range`
        )}
      </PopoverTrigger>
      <PopoverContent align="start" className="w-auto gap-3 p-3">
        {showPresets && (
          <div className="flex flex-wrap items-center gap-2">
            {[
              { label: t`Last 1 hour`, apply: () => selectLastHours(1) },
              { label: t`Last 12 hours`, apply: () => selectLastHours(12) },
              { label: t`Today`, apply: selectToday },
              { label: t`This week`, apply: selectThisWeek },
              { label: t`This month`, apply: selectThisMonth },
            ].map((preset) => (
              <Button
                key={preset.label}
                type="button"
                variant="outline"
                size="sm"
                onClick={preset.apply}
              >
                {preset.label}
              </Button>
            ))}
          </div>
        )}
        <Suspense fallback={<div className="h-72 w-full" />}>
          <TimeRangeCalendar
            selected={range}
            onSelect={setRange}
            locale={calendarLocale}
          />
        </Suspense>
        <div className="flex flex-wrap items-center gap-3">
          <label className="flex items-center gap-1.5 text-xs text-muted-foreground">
            {t`Start`}
            <TimePickerInput
              step={1}
              value={startTime}
              onChange={setStartTime}
            />
          </label>
          <label className="flex items-center gap-1.5 text-xs text-muted-foreground">
            {t`End`}
            <TimePickerInput step={1} value={endTime} onChange={setEndTime} />
          </label>
        </div>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="outline" size="sm" onClick={clear}>
            {t`Clear`}
          </Button>
          <Button
            type="button"
            size="sm"
            onClick={apply}
            disabled={!range?.from || !range.to}
          >
            {t`Apply`}
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  )
}

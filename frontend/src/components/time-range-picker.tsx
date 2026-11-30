import { useLingui } from "@lingui/react/macro"
import { enUS, zhCN, type Locale as DateFnsLocale } from "date-fns/locale"
import { CalendarDays, X } from "lucide-react"
import { lazy, Suspense, useState } from "react"
import type { DateRange } from "react-day-picker"

import { filterTriggerClass } from "@/components/multi-select-filter.tsx"
import { TimePicker } from "@/components/time-picker.tsx"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover"
import { formatDateTime } from "@/lib/format.ts"
import type { Locale } from "@/lib/i18n.ts"
import { isValidEndTime, isValidTime } from "@/lib/money.ts"

const TimeRangeCalendar = lazy(() => import("./time-range-calendar.tsx"))

/** date-fns locale per app locale; a missing entry is a type error. */
const CALENDAR_LOCALES: Record<Locale, DateFnsLocale> = {
  "en-US": enUS,
  "zh-CN": zhCN,
}

/** Local `HH:mm` of `date`. */
function timeOf(date: Date) {
  return [date.getHours(), date.getMinutes()]
    .map((value) => String(value).padStart(2, "0"))
    .join(":")
}

/**
 * Local instant from `date` combined with an `HH:mm` string; `24:00` rolls
 * over to the next midnight, the right-open end of the selected day.
 */
function withTime(date: Date, time: string) {
  const [hours = 0, minutes = 0] = time.split(":").map(Number)
  return new Date(
    date.getFullYear(),
    date.getMonth(),
    date.getDate(),
    hours,
    minutes
  )
}

/**
 * Day and time to display for the exclusive `to` bound: a local midnight is
 * shown as `24:00` of the previous day, so reopening the picker shows the
 * day the range was selected through.
 */
function endBound(end: Date) {
  if (
    end.getHours() === 0 &&
    end.getMinutes() === 0 &&
    end.getSeconds() === 0 &&
    end.getMilliseconds() === 0
  ) {
    const previous = new Date(end)
    previous.setDate(previous.getDate() - 1)
    return { date: previous, time: "24:00" }
  }
  return { date: end, time: timeOf(end) }
}

/**
 * Time range picker; stored bounds are RFC3339 UTC strings at minute
 * precision, left-closed and right-open.
 */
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
  const [startTime, setStartTime] = useState("00:00")
  const [endTime, setEndTime] = useState("24:00")
  const active = from !== null && to !== null
  const calendarLocale = CALENDAR_LOCALES[i18n.locale as Locale]
  const timesValid = isValidTime(startTime) && isValidEndTime(endTime)

  function handleOpenChange(next: boolean) {
    if (next) {
      if (from && to) {
        const start = new Date(from)
        const end = endBound(new Date(to))
        setRange({ from: start, to: end.date })
        setStartTime(timeOf(start))
        setEndTime(end.time)
      } else {
        setRange(undefined)
        setStartTime("00:00")
        setEndTime("24:00")
      }
    }
    setOpen(next)
  }

  function apply() {
    if (!range?.from || !range.to || !timesValid) {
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
              { label: t`Past 1h`, apply: () => selectLastHours(1) },
              { label: t`Past 12h`, apply: () => selectLastHours(12) },
              { label: t`Past 24h`, apply: () => selectLastHours(24) },
              { label: t`Past 7d`, apply: () => selectLastHours(7 * 24) },
              { label: t`Past 30d`, apply: () => selectLastHours(30 * 24) },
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
            <TimePicker
              className="w-28"
              value={startTime}
              invalid={!isValidTime(startTime)}
              onChange={setStartTime}
            />
          </label>
          <label className="flex items-center gap-1.5 text-xs text-muted-foreground">
            {t`End`}
            <TimePicker
              className="w-28"
              value={endTime}
              endOfDay
              invalid={!isValidEndTime(endTime)}
              onChange={setEndTime}
            />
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
            disabled={!range?.from || !range.to || !timesValid}
          >
            {t`Apply`}
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  )
}

import type { DateRange, Locale } from "react-day-picker"

import { Calendar } from "@/components/ui/calendar"

/** Lazily loaded range calendar of the time-range picker. */
export default function TimeRangeCalendar({
  selected,
  onSelect,
  locale,
}: {
  selected: DateRange | undefined
  onSelect: (range: DateRange | undefined) => void
  locale?: Locale
}) {
  return (
    <Calendar
      mode="range"
      selected={selected}
      onSelect={onSelect}
      numberOfMonths={2}
      locale={locale}
    />
  )
}

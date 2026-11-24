import { useLingui } from "@lingui/react/macro"
import { keepPreviousData, useQuery } from "@tanstack/react-query"
import {
  endOfDay,
  endOfMonth,
  endOfWeek,
  startOfDay,
  startOfMonth,
  startOfWeek,
} from "date-fns"
import { enUS, zhCN, type Locale as DateFnsLocale } from "date-fns/locale"
import { CalendarDays, Check, ListFilter, Plus, Search, X } from "lucide-react"
import { lazy, Suspense, useState, type ReactNode } from "react"
import type { DateRange } from "react-day-picker"

import { CheckRow } from "@/components/check-row.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import {
  FilterChips,
  filterTriggerClass,
} from "@/components/multi-select-filter.tsx"
import {
  DIALOG_PAGE_SIZE,
  PaginationControl,
} from "@/components/pagination-control.tsx"
import { Badge, type BadgeVariant } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
} from "@/components/ui/input-group"
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover"
import { formatDateTime } from "@/lib/format.ts"
import type { Locale } from "@/lib/i18n.ts"
import { useDebouncedValue } from "@/lib/use-debounced-value.ts"
import { cn } from "@/lib/utils"
import type { ModelOptionPage, RequestLogEntity } from "./api.ts"

const TimeRangeCalendar = lazy(() => import("./time-range-calendar.tsx"))

/** date-fns locale per app locale; a missing entry is a type error. */
const CALENDAR_LOCALES: Record<Locale, DateFnsLocale> = {
  "en-US": enUS,
  "zh-CN": zhCN,
}

/**
 * Outlined trigger shared by the multi-select filters: the label, replaced by
 * removable chips for every selected value, with a clear-all control.
 */
function MultiSelectTrigger({
  label,
  selected,
  onChange,
  badgeVariant,
}: {
  label: string
  selected: readonly string[]
  onChange: (values: string[]) => void
  badgeVariant?: (value: string) => BadgeVariant
}) {
  return (
    <PopoverTrigger
      nativeButton={false}
      render={<div />}
      className={filterTriggerClass}
      aria-label={label}
    >
      <FilterChips
        label={label}
        items={selected.map((value) => ({
          value,
          label: value,
          badgeVariant: badgeVariant?.(value),
        }))}
        onRemove={(value) =>
          onChange(selected.filter((item) => item !== value))
        }
        onClear={() => onChange([])}
      />
    </PopoverTrigger>
  )
}

/**
 * Popover body shared by the static and server-searched multi-selects: search
 * box, checkbox options, an optional "more not shown" hint and an "add" row
 * for values typed by hand.
 */
function MultiSelectBody({
  label,
  placeholder,
  input,
  onInputChange,
  options,
  selected,
  onToggle,
  onAdd,
  allowValue = () => true,
  loading = false,
  hasMore = false,
}: {
  label: string
  placeholder: string
  input: string
  onInputChange: (value: string) => void
  options: readonly string[]
  selected: readonly string[]
  onToggle: (value: string, checked: boolean) => void
  onAdd: (value: string) => void
  /** Whether a typed value may be added. */
  allowValue?: (value: string) => boolean
  loading?: boolean
  hasMore?: boolean
}) {
  const { t } = useLingui()
  const term = input.trim()
  const canAdd =
    term !== "" &&
    !selected.includes(term) &&
    !options.includes(term) &&
    allowValue(term)

  return (
    <>
      <Input
        autoFocus
        value={input}
        onChange={(event) => onInputChange(event.target.value)}
        placeholder={placeholder}
        aria-label={label}
        className="h-8"
      />
      <div className="flex max-h-64 flex-col overflow-y-auto">
        {loading ? (
          <span className="px-2 py-3 text-center text-xs text-muted-foreground">
            {t`Loading...`}
          </span>
        ) : (
          <>
            {options.length > 0 && (
              <ul className="flex flex-col">
                {options.map((value) => (
                  <CheckRow
                    key={value}
                    ariaLabel={value}
                    checked={selected.includes(value)}
                    onToggle={(checked) => onToggle(value, checked)}
                  >
                    <span className="min-w-0 flex-1 truncate">{value}</span>
                  </CheckRow>
                ))}
              </ul>
            )}
            {hasMore && (
              <span className="px-2 py-1.5 text-xs text-muted-foreground">
                {t`More not shown`}
              </span>
            )}
            {canAdd && (
              <button
                type="button"
                className="flex items-center gap-2 rounded-md px-3 py-2 text-left hover:bg-muted"
                onClick={() => onAdd(term)}
              >
                <Plus className="size-3.5 shrink-0 text-muted-foreground" />
                <span className="min-w-0 flex-1 truncate">
                  {t`Add "${term}"`}
                </span>
              </button>
            )}
            {options.length === 0 && !canAdd && (
              <span className="px-2 py-3 text-center text-xs text-muted-foreground">
                {t`No matches`}
              </span>
            )}
          </>
        )}
      </div>
    </>
  )
}

/** Shared `toggle` behavior of the two multi-selects. */
function selectionActions(
  selected: readonly string[],
  onChange: (values: string[]) => void
) {
  return {
    toggle(value: string, checked: boolean) {
      if (checked) {
        if (!selected.includes(value)) {
          onChange([...selected, value])
        }
      } else {
        onChange(selected.filter((item) => item !== value))
      }
    },
  }
}

/**
 * Multi-select filter over a static option list: an outlined trigger with
 * chips, and a popover whose search box filters the options locally.
 */
export function CreatableMultiSelect({
  label,
  options,
  selected,
  onChange,
  allowValue,
  badgeVariant,
}: {
  label: string
  /** Values offered in the popover; manual entries are appended on top. */
  options: readonly string[]
  selected: readonly string[]
  onChange: (values: string[]) => void
  /** Whether a typed value may be added. */
  allowValue?: (value: string) => boolean
  badgeVariant?: (value: string) => BadgeVariant
}) {
  const { t } = useLingui()
  const [input, setInput] = useState("")
  const { toggle } = selectionActions(selected, onChange)
  const query = input.trim()
  const visible = options.filter((value) =>
    value.toLowerCase().includes(query.toLowerCase())
  )

  return (
    <Popover>
      <MultiSelectTrigger
        label={label}
        selected={selected}
        onChange={onChange}
        badgeVariant={badgeVariant}
      />
      <PopoverContent align="start" className="w-64 gap-2 p-2">
        <MultiSelectBody
          label={label}
          placeholder={t`Filter or add`}
          input={input}
          onInputChange={setInput}
          options={visible}
          selected={selected}
          onToggle={toggle}
          onAdd={(value) => {
            onChange([...selected, value])
            setInput("")
          }}
          allowValue={allowValue}
        />
      </PopoverContent>
    </Popover>
  )
}

/**
 * Multi-select whose options come from a debounced server-side search, used
 * for the model filter: the router-policy `q` search matches policy model ids.
 * Manual entries stay supported, and `hasMore` notes a truncated lookup.
 */
export function SearchableMultiSelect({
  label,
  selected,
  onChange,
  queryKey,
  search,
}: {
  label: string
  selected: readonly string[]
  onChange: (values: string[]) => void
  /** Query key for the debounced lookup term. */
  queryKey: (q: string) => readonly unknown[]
  search: (q: string) => Promise<ModelOptionPage>
}) {
  const { t } = useLingui()
  const [open, setOpen] = useState(false)
  const [input, setInput] = useState("")
  const q = useDebouncedValue(input.trim())
  const { toggle } = selectionActions(selected, onChange)

  const query = useQuery({
    queryKey: queryKey(q),
    queryFn: () => search(q),
    // Only search while the popover is open.
    enabled: open,
    placeholderData: keepPreviousData,
    staleTime: 60_000,
  })

  return (
    <Popover open={open} onOpenChange={setOpen}>
      <MultiSelectTrigger
        label={label}
        selected={selected}
        onChange={onChange}
      />
      <PopoverContent align="start" className="w-64 gap-2 p-2">
        <MultiSelectBody
          label={label}
          placeholder={t`Search models`}
          input={input}
          onInputChange={setInput}
          options={query.data?.options ?? []}
          selected={selected}
          onToggle={toggle}
          onAdd={(value) => {
            onChange([...selected, value])
            setInput("")
          }}
          loading={query.isPending}
          hasMore={query.data?.hasMore ?? false}
        />
      </PopoverContent>
    </Popover>
  )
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

/**
 * Created-at range filter: preset ranges plus a lazily loaded calendar and
 * start/end times. The stored bounds are RFC3339 UTC strings.
 */
export function TimeRangeFilter({
  from,
  to,
  onChange,
}: {
  from: string | null
  to: string | null
  onChange: (from: string | null, to: string | null) => void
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

  const presets = [
    { label: t`Last 1 hour`, apply: () => selectLastHours(1) },
    { label: t`Last 12 hours`, apply: () => selectLastHours(12) },
    { label: t`Today`, apply: selectToday },
    { label: t`This week`, apply: selectThisWeek },
    { label: t`This month`, apply: selectThisMonth },
  ]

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
        <div className="flex flex-wrap items-center gap-2">
          {presets.map((preset) => (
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
            <Input
              type="time"
              step={1}
              value={startTime}
              onChange={(event) => setStartTime(event.target.value)}
              className="h-8 w-36"
            />
          </label>
          <label className="flex items-center gap-1.5 text-xs text-muted-foreground">
            {t`End`}
            <Input
              type="time"
              step={1}
              value={endTime}
              onChange={(event) => setEndTime(event.target.value)}
              className="h-8 w-36"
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
            disabled={!range?.from || !range.to}
          >
            {t`Apply`}
          </Button>
        </div>
      </PopoverContent>
    </Popover>
  )
}

/** Outlined trigger for an entity filter, with a clear button when set. */
export function EntityFilter({
  label,
  value,
  onOpen,
  onClear,
}: {
  label: string
  value: RequestLogEntity | null
  onOpen: () => void
  onClear: () => void
}) {
  const { t } = useLingui()
  return (
    <div className="flex items-center gap-1">
      <Button type="button" variant="outline" onClick={onOpen}>
        <ListFilter data-icon="inline-start" />
        <span className="max-w-40 truncate">{value ? value.name : label}</span>
      </Button>
      {value && (
        <IconButton
          icon={X}
          label={t`Clear filters`}
          onClick={onClear}
          variant="ghost"
          size="icon-sm"
        />
      )}
    </div>
  )
}

/**
 * Searchable, paginated single-select dialog shared by the entity filters,
 * laid out like the "add router policies" picker. Mounted only while open, so
 * search and page reset on every open.
 */
export function EntitySelectDialog<
  T extends { id: string; name: string; enable: boolean },
>({
  title,
  searchPlaceholder,
  selectedId,
  onSelect,
  onClose,
  queryKey,
  fetchPage,
  metaLabel,
  metaValue,
}: {
  title: string
  searchPlaceholder: string
  selectedId: string | null
  onSelect: (item: T) => void
  onClose: () => void
  queryKey: (page: number, q: string) => readonly unknown[]
  fetchPage: (page: number, q: string) => Promise<{ data: T[]; total: number }>
  /** Header of the metadata column rendered by `metaValue`, e.g. "Priority". */
  metaLabel?: string
  /** Value of the metadata column; the dialog adds the Enabled column itself. */
  metaValue?: (item: T) => ReactNode
}) {
  const { t } = useLingui()
  const [page, setPage] = useState(1)
  const [search, setSearch] = useState("")
  const q = useDebouncedValue(search.trim())

  const query = useQuery({
    queryKey: queryKey(page, q),
    queryFn: () => fetchPage(page, q),
    placeholderData: keepPreviousData,
    // Reopening the picker reuses the cached page; list mutations invalidate
    // the shared query roots.
    staleTime: 60_000,
  })

  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) {
          onClose()
        }
      }}
      disablePointerDismissal
    >
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>{title}</DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 py-2">
          <InputGroup className="w-full">
            <InputGroupAddon>
              <Search />
            </InputGroupAddon>
            <InputGroupInput
              autoFocus
              value={search}
              onChange={(event) => {
                setSearch(event.target.value)
                setPage(1)
              }}
              placeholder={searchPlaceholder}
              aria-label={searchPlaceholder}
            />
          </InputGroup>
          <div className="max-h-64 overflow-y-auto rounded-md border">
            {query.isPending ? (
              <p className="p-4 text-center text-sm text-muted-foreground">
                {t`Loading...`}
              </p>
            ) : query.isError && !query.data ? (
              <div className="flex flex-col items-center gap-2 p-4 text-sm text-muted-foreground">
                {t`Failed to load`}
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => query.refetch()}
                >
                  {t`Retry`}
                </Button>
              </div>
            ) : rows.length === 0 ? (
              <p className="p-4 text-center text-sm text-muted-foreground">
                {t`No data`}
              </p>
            ) : (
              <ul className="divide-y">
                {metaLabel && (
                  <li className="flex items-center gap-2 bg-muted/40 px-3 py-2 text-xs font-medium text-muted-foreground">
                    <span className="flex-1" />
                    <span className="w-20 text-right">{metaLabel}</span>
                    <span className="w-16 text-right">{t`Enabled`}</span>
                    <span className="w-6" aria-hidden />
                  </li>
                )}
                {rows.map((row) => (
                  <li key={row.id}>
                    <button
                      type="button"
                      className={cn(
                        "flex w-full items-center gap-2 px-3 py-2 text-left text-sm hover:bg-muted",
                        row.id === selectedId && "bg-muted"
                      )}
                      onClick={() => onSelect(row)}
                    >
                      <span
                        className="min-w-0 flex-1 truncate"
                        title={row.name}
                      >
                        {row.name}
                      </span>
                      <span className="w-20 text-right text-xs text-muted-foreground">
                        {metaValue?.(row)}
                      </span>
                      <span className="w-16 text-right text-xs text-muted-foreground">
                        {row.enable ? t`Enabled` : t`Disabled`}
                      </span>
                      <span className="w-6 shrink-0 text-right">
                        {row.id === selectedId && (
                          <Check className="ml-auto size-4" />
                        )}
                      </span>
                    </button>
                  </li>
                ))}
              </ul>
            )}
          </div>
          <PaginationControl
            compact
            page={page}
            size={DIALOG_PAGE_SIZE}
            total={total}
            onPageChange={setPage}
          />
        </div>
      </DialogContent>
    </Dialog>
  )
}

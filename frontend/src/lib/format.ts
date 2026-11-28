import { roundMoney } from "@/lib/money.ts"

// Formatters are expensive to construct, so keep one per locale.
const dateTimeFormats = new Map<string, Intl.DateTimeFormat>()
const dateTimeSecondsFormats = new Map<string, Intl.DateTimeFormat>()
const relativeFormats = new Map<string, Intl.RelativeTimeFormat>()
const secondFormats = new Map<string, Intl.NumberFormat>()
const integerFormats = new Map<string, Intl.NumberFormat>()
const decimalFormats = new Map<string, Intl.NumberFormat>()
const latencySecondFormats = new Map<string, Intl.NumberFormat>()
const percentFormats = new Map<string, Intl.NumberFormat>()
const wholePercentFormats = new Map<string, Intl.NumberFormat>()
const amountFormats = new Map<string, Intl.NumberFormat>()

/** Get the cached formatter for `locale`, building it on first use. */
function cached<T>(cache: Map<string, T>, locale: string, build: () => T) {
  let format = cache.get(locale)
  if (!format) {
    format = build()
    cache.set(locale, format)
  }
  return format
}

/** RFC3339 UTC → medium date + short time in the given locale. */
export function formatDateTime(locale: string, value: string) {
  return cached(
    dateTimeFormats,
    locale,
    () =>
      new Intl.DateTimeFormat(locale, {
        dateStyle: "medium",
        timeStyle: "short",
      })
  ).format(new Date(value))
}

/** RFC3339 UTC → medium date + medium time (with seconds) in the locale. */
export function formatDateTimeSeconds(locale: string, value: string) {
  return cached(
    dateTimeSecondsFormats,
    locale,
    () =>
      new Intl.DateTimeFormat(locale, {
        dateStyle: "medium",
        timeStyle: "medium",
      })
  ).format(new Date(value))
}

/**
 * Browser timezone of the current user, e.g. "Asia/Shanghai"; detected once.
 * The Intl formatters above render in it (the runtime zone), and this label
 * tells the reader which zone that is.
 */
let userTimeZone: string | undefined
export function getUserTimeZone() {
  userTimeZone ??= Intl.DateTimeFormat().resolvedOptions().timeZone || "UTC"
  return userTimeZone
}

/** Current UTC offset of the browser, in minutes (east of UTC positive). */
export function getUserUtcOffsetMinutes() {
  return -new Date().getTimezoneOffset()
}

/** Current browser UTC offset label, e.g. "UTC+8" or "UTC+5:30". */
export function getUserUtcOffsetLabel() {
  const offset = getUserUtcOffsetMinutes()
  const sign = offset >= 0 ? "+" : "-"
  const absolute = Math.abs(offset)
  const hours = Math.floor(absolute / 60)
  const minutes = absolute % 60
  return `UTC${sign}${hours}${
    minutes > 0 ? `:${String(minutes).padStart(2, "0")}` : ""
  }`
}

// Largest first: the first unit that fits the distance renders the value.
const RELATIVE_UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
  ["year", 31_536_000],
  ["month", 2_592_000],
  ["week", 604_800],
  ["day", 86_400],
  ["hour", 3_600],
  ["minute", 60],
  ["second", 1],
]

/**
 * Relative time; `now` is a parameter so callers can tick it. Future
 * timestamps clamp to the present.
 */
export function formatRelativeTime(
  locale: string,
  value: string,
  now = Date.now()
) {
  const format = cached(
    relativeFormats,
    locale,
    () => new Intl.RelativeTimeFormat(locale, { numeric: "auto" })
  )
  const seconds = Math.min(
    0,
    Math.round((new Date(value).getTime() - now) / 1000)
  )
  const [unit, size] =
    RELATIVE_UNITS.find(([, size]) => Math.abs(seconds) >= size) ??
    RELATIVE_UNITS[RELATIVE_UNITS.length - 1]
  return format.format(Math.round(seconds / size), unit)
}

/** Format a duration in seconds with a unit, e.g. 300 → "300 seconds". */
export function formatSeconds(locale: string, seconds: number) {
  return cached(
    secondFormats,
    locale,
    () =>
      new Intl.NumberFormat(locale, {
        style: "unit",
        unit: "second",
        unitDisplay: "long",
      })
  ).format(seconds)
}

/** Locale-formatted integer, e.g. 12345 → "12,345". */
export function formatInteger(locale: string, value: number) {
  return cached(
    integerFormats,
    locale,
    () => new Intl.NumberFormat(locale)
  ).format(value)
}

/** Locale-formatted number with at most one fraction digit, e.g. 1.25 → "1.3". */
export function formatDecimal(locale: string, value: number) {
  return cached(
    decimalFormats,
    locale,
    () => new Intl.NumberFormat(locale, { maximumFractionDigits: 1 })
  ).format(value)
}

/** Ratio as a percentage, e.g. 0.982 → "98.2%". */
export function formatPercent(locale: string, value: number) {
  return cached(
    percentFormats,
    locale,
    () =>
      new Intl.NumberFormat(locale, {
        style: "percent",
        maximumFractionDigits: 1,
      })
  ).format(value)
}

/** Ratio as a whole percentage, e.g. 0.982 → "98%". */
export function formatPercentWhole(locale: string, value: number) {
  return cached(
    wholePercentFormats,
    locale,
    () =>
      new Intl.NumberFormat(locale, {
        style: "percent",
        maximumFractionDigits: 0,
      })
  ).format(value)
}

/**
 * Decimal amount rounded half-up to two fraction digits, e.g. "12.345" →
 * "12.35"; the exact decimal string is rounded before formatting.
 */
export function formatAmount(locale: string, value: string) {
  const rounded = roundMoney(value, 2)
  return cached(
    amountFormats,
    locale,
    () =>
      new Intl.NumberFormat(locale, {
        minimumFractionDigits: 2,
        maximumFractionDigits: 2,
      })
  ).format(Number(rounded))
}

/**
 * Token count shortened with a K/M/B suffix from 1000 on, e.g. 1234 → "1.2 K",
 * 1_500_000 → "1.5 M" and 2_500_000_000 → "2.5 B".
 */
export function formatTokenCount(locale: string, value: number) {
  if (Math.abs(value) < 1000) {
    return formatInteger(locale, value)
  }
  const kilo = Math.round((value / 1000) * 10) / 10
  if (Math.abs(kilo) < 1000) {
    return `${formatDecimal(locale, kilo)} K`
  }
  const mega = Math.round((value / 1_000_000) * 10) / 10
  if (Math.abs(mega) < 1000) {
    return `${formatDecimal(locale, mega)} M`
  }
  return `${formatDecimal(locale, value / 1_000_000_000)} B`
}

/** Latency in milliseconds; switches to the literal unit `s` from 1000 ms. */
export function formatLatency(locale: string, ms: number) {
  if (Math.abs(ms) < 1000) {
    return `${formatInteger(locale, Math.round(ms))} ms`
  }
  return `${cached(
    latencySecondFormats,
    locale,
    () => new Intl.NumberFormat(locale, { maximumFractionDigits: 2 })
  ).format(ms / 1000)} s`
}

/** Locale latency, or an em dash when the value is missing. */
export function formatLatencyOrDash(
  locale: string,
  ms: number | null | undefined
) {
  return ms == null ? "—" : formatLatency(locale, ms)
}

/** `P50 … · P95 … · P99 …` for one latency distribution. */
export function formatLatencyPercentiles(
  locale: string,
  p50: number | null | undefined,
  p95: number | null | undefined,
  p99: number | null | undefined
) {
  return `P50 ${formatLatencyOrDash(locale, p50)} · P95 ${formatLatencyOrDash(
    locale,
    p95
  )} · P99 ${formatLatencyOrDash(locale, p99)}`
}

/** Output token rate, or an em dash when the value is missing. */
export function formatTpsOrDash(
  locale: string,
  value: number | null | undefined
) {
  return value == null ? "—" : `${formatDecimal(locale, value)} t/s`
}

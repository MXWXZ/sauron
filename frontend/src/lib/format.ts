// Formatters are expensive to construct, so keep one per locale.
const dateTimeFormats = new Map<string, Intl.DateTimeFormat>()
const dateTimeSecondsFormats = new Map<string, Intl.DateTimeFormat>()
const relativeFormats = new Map<string, Intl.RelativeTimeFormat>()
const secondFormats = new Map<string, Intl.NumberFormat>()
const integerFormats = new Map<string, Intl.NumberFormat>()
const tokenDecimalFormats = new Map<string, Intl.NumberFormat>()
const latencySecondFormats = new Map<string, Intl.NumberFormat>()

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
 * RFC3339 UTC → time relative to `now`, e.g. "30 minutes ago". `now` is a
 * parameter so callers can tick it and keep the label fresh. Timestamps ahead
 * of `now` (clock skew or a stale caller clock) render as the present.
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

/**
 * Token count shortened with a k/m suffix from 1000 on, e.g. 1234 → "1.2 k"
 * and 1_500_000 → "1.5 m".
 */
export function formatTokenCount(locale: string, value: number) {
  if (Math.abs(value) < 1000) {
    return formatInteger(locale, value)
  }
  const format = cached(
    tokenDecimalFormats,
    locale,
    () => new Intl.NumberFormat(locale, { maximumFractionDigits: 1 })
  )
  const kilo = Math.round((value / 1000) * 10) / 10
  if (Math.abs(kilo) < 1000) {
    return `${format.format(kilo)} k`
  }
  return `${format.format(value / 1_000_000)} m`
}

/**
 * Latency in milliseconds, switching to seconds from 1000 ms on. The unit
 * stays literal `ms`/`s` in every locale.
 */
export function formatLatency(locale: string, ms: number) {
  if (Math.abs(ms) < 1000) {
    return `${formatInteger(locale, ms)} ms`
  }
  return `${cached(
    latencySecondFormats,
    locale,
    () => new Intl.NumberFormat(locale, { maximumFractionDigits: 2 })
  ).format(ms / 1000)} s`
}

/**
 * Output token rate, e.g. 123 tokens over 2000 ms → "61.5 t/s". The unit
 * stays literal `t/s` in every locale.
 */
export function formatTokensPerSecond(
  locale: string,
  tokens: number,
  ms: number
) {
  return `${cached(
    tokenDecimalFormats,
    locale,
    () => new Intl.NumberFormat(locale, { maximumFractionDigits: 1 })
  ).format(tokens / (ms / 1000))} t/s`
}

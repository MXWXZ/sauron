// Formatters are expensive to construct, so keep one per locale.
const dateTimeFormats = new Map<string, Intl.DateTimeFormat>()
const secondFormats = new Map<string, Intl.NumberFormat>()

/** RFC3339 UTC → medium date + short time in the given locale. */
export function formatDateTime(locale: string, value: string) {
  let format = dateTimeFormats.get(locale)
  if (!format) {
    format = new Intl.DateTimeFormat(locale, {
      dateStyle: "medium",
      timeStyle: "short",
    })
    dateTimeFormats.set(locale, format)
  }
  return format.format(new Date(value))
}

/** Format a duration in seconds with a unit, e.g. 300 → "300 seconds". */
export function formatSeconds(locale: string, seconds: number) {
  let format = secondFormats.get(locale)
  if (!format) {
    format = new Intl.NumberFormat(locale, {
      style: "unit",
      unit: "second",
      unitDisplay: "long",
    })
    secondFormats.set(locale, format)
  }
  return format.format(seconds)
}

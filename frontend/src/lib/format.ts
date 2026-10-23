// Formatters are expensive to construct, so keep one per locale.
const dateTimeFormats = new Map<string, Intl.DateTimeFormat>()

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

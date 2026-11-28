/** RFC3339 UTC bounds for the trailing hour. */
export function lastHourRange(now = new Date()) {
  return {
    from: new Date(now.getTime() - 3_600_000).toISOString(),
    to: now.toISOString(),
  }
}

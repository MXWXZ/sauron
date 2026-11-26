import { isValidEndTime } from "@/lib/money.ts"

export const MINUTES_PER_DAY = 1440

/** `HH:MM` → minutes since midnight. */
export function timeToMinutes(time: string) {
  const [hours, minutes] = time.split(":").map(Number)
  return hours * 60 + minutes
}

/** Minutes since midnight → `HH:MM`, wrapping within the day. */
export function minutesToTime(total: number) {
  const minutes =
    ((total % MINUTES_PER_DAY) + MINUTES_PER_DAY) % MINUTES_PER_DAY
  return `${String(Math.floor(minutes / 60)).padStart(2, "0")}:${String(
    minutes % 60
  ).padStart(2, "0")}`
}

/**
 * Convert a local `HH:MM` wall-clock time to UTC, returning the UTC time and
 * the day shift (`-1`, `0` or `1`) for day-of-week/day-of-month fields.
 */
export function localTimeToUtc(time: string, offsetMinutes: number) {
  if (!isValidEndTime(time)) {
    return { time, dayShift: 0 }
  }
  const shifted = timeToMinutes(time) - offsetMinutes
  return {
    time: minutesToTime(shifted),
    dayShift: Math.floor(shifted / MINUTES_PER_DAY),
  }
}

/** Convert a UTC `HH:MM` wall-clock time to local, returning the day shift. */
export function utcTimeToLocal(time: string, offsetMinutes: number) {
  if (!isValidEndTime(time)) {
    return { time, dayShift: 0 }
  }
  const shifted = timeToMinutes(time) + offsetMinutes
  return {
    time: minutesToTime(shifted),
    dayShift: Math.floor(shifted / MINUTES_PER_DAY),
  }
}

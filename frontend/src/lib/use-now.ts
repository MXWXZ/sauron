import { useSyncExternalStore } from "react"

/** Shared clock tick used by relative-time labels. */
const TICK_MS = 30_000

let now = Date.now()
const listeners = new Set<() => void>()
let timer: ReturnType<typeof setInterval> | null = null

function emit() {
  now = Date.now()
  listeners.forEach((listener) => listener())
}

function subscribe(listener: () => void) {
  if (listeners.size === 0) {
    // Catch up before the first subscriber reads the snapshot.
    now = Date.now()
    timer = setInterval(emit, TICK_MS)
  }
  listeners.add(listener)
  return () => {
    listeners.delete(listener)
    if (listeners.size === 0 && timer !== null) {
      clearInterval(timer)
      timer = null
    }
  }
}

function getSnapshot() {
  return now
}

/** Current time, refreshed every 30 s and shared by every subscriber. */
export function useNow() {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot)
}

/**
 * Advance the shared clock to the current time and notify subscribers, e.g.
 * after a list refetch so relative labels follow the fresh data.
 */
export function refreshNow() {
  emit()
}

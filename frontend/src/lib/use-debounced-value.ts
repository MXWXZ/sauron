import { useEffect, useState } from "react"

/**
 * Track `value`, returning the latest copy only after `delay` ms without
 * changes. The initial value passes through immediately.
 */
export function useDebouncedValue<T>(value: T, delay = 300) {
  const [debounced, setDebounced] = useState(value)
  useEffect(() => {
    if (Object.is(debounced, value)) {
      return
    }
    const timer = setTimeout(() => setDebounced(value), delay)
    return () => clearTimeout(timer)
  }, [debounced, value, delay])
  return debounced
}

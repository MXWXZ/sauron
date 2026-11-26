import { useEffect, useState } from "react"

/** Latest value, updated after `delay` ms without changes. */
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

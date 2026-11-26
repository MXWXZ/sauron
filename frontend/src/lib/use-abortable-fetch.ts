import { useEffect, useRef, useState } from "react"

/**
 * Run an abortable request and abort it on unmount. `run` resolves to `null`
 * when the request was aborted (unmount, remount or a newer run), so callers
 * can ignore stale results; other errors are rethrown for the caller to
 * report.
 */
export function useAbortableFetch() {
  const [fetching, setFetching] = useState(false)
  const abortRef = useRef<AbortController | null>(null)

  useEffect(() => {
    return () => {
      abortRef.current?.abort()
      abortRef.current = null
    }
  }, [])

  async function run<T>(request: (signal: AbortSignal) => Promise<T>) {
    abortRef.current?.abort()
    const controller = new AbortController()
    abortRef.current = controller
    setFetching(true)
    try {
      const result = await request(controller.signal)
      return controller.signal.aborted ? null : result
    } catch (error) {
      if (controller.signal.aborted) {
        return null
      }
      throw error
    } finally {
      if (abortRef.current === controller) {
        abortRef.current = null
        setFetching(false)
      }
    }
  }

  return { fetching, run }
}

import { memo } from "react"

import { formatRelativeTime } from "@/lib/format.ts"
import { useNow } from "@/lib/use-now.ts"

/**
 * Relative label; only this leaf re-renders when the shared clock ticks, so
 * the surrounding rows stay memoized.
 */
export const RelativeTime = memo(function RelativeTime({
  locale,
  value,
}: {
  locale: string
  value: string
}) {
  const now = useNow()
  return <>{formatRelativeTime(locale, value, now)}</>
})

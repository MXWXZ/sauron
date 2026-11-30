import type { ReactNode } from "react"

import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import { formatInteger, formatTokenCount } from "@/lib/format.ts"

/**
 * Null-aware compact token count; hovering reveals the exact value, or
 * `detail` when supplied. `detail` is shown even for counts that need no
 * shortening, e.g. a full total/input/cached/output breakdown.
 */
export function TokenValue({
  locale,
  value,
  detail,
}: {
  locale: string
  value: number | null
  /** Tooltip content replacing the exact value. */
  detail?: ReactNode
}) {
  if (value === null) {
    return <span className="text-muted-foreground">—</span>
  }
  const compact = formatTokenCount(locale, value)
  const exact = formatInteger(locale, value)
  if (detail === undefined && compact === exact) {
    return <>{compact}</>
  }
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="cursor-help" />}>
        {compact}
      </TooltipTrigger>
      <TooltipContent>{detail ?? exact}</TooltipContent>
    </Tooltip>
  )
}

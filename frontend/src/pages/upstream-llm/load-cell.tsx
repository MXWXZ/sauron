import { useLingui } from "@lingui/react/macro"

import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import { formatInteger, formatPercent } from "@/lib/format.ts"

/**
 * Current scheduler load: a percentage in the cell (∞ when unlimited) and
 * in-flight / concurrency on hover, with unlimited concurrency rendered as ∞.
 */
export function UpstreamLoadCell({
  inFlight,
  maxConcurrency,
  load,
}: {
  /** Current in-flight gateway attempts. */
  inFlight: number
  /** Concurrency limit; 0 means unlimited. */
  maxConcurrency: number
  /** `in_flight / max_concurrency`; 0 when unlimited. */
  load: number
}) {
  const { i18n } = useLingui()
  const locale = i18n.locale
  const unlimited = maxConcurrency === 0
  return (
    <Tooltip>
      <TooltipTrigger
        render={<span className="inline-flex cursor-default tabular-nums" />}
      >
        {unlimited ? "∞" : formatPercent(locale, load)}
      </TooltipTrigger>
      <TooltipContent className="tabular-nums">
        {formatInteger(locale, inFlight)} /{" "}
        {unlimited ? "∞" : formatInteger(locale, maxConcurrency)}
      </TooltipContent>
    </Tooltip>
  )
}

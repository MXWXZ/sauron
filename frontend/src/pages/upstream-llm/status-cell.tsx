import { Trans, useLingui } from "@lingui/react/macro"
import { Hourglass } from "lucide-react"

import { StatusCell } from "@/components/status-cell.tsx"
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import { formatDateTimeSeconds } from "@/lib/format.ts"

/** Formatted inside the tooltip so the Intl call runs only once it opens. */
function CoolingUntil({ until }: { until: string }) {
  const { i18n } = useLingui()
  return (
    <Trans>
      Cooling down until {formatDateTimeSeconds(i18n.locale, until)}
    </Trans>
  )
}

/**
 * Upstream status: the shared last-error icon plus the breaker state. When
 * there are consecutive failures or an active cooldown, an amber hourglass
 * sits to its right and its tooltip shows both. A cooling upstream stays
 * enabled — routing only skips it until the deadline.
 */
export function UpstreamStatusCell({
  lastError,
  failureCount,
  cooldownUntil,
}: {
  lastError: string | null
  /** Consecutive failed upstream requests. */
  failureCount: number
  /** End of the current cooldown (RFC3339), when one is active. */
  cooldownUntil: string | null
}) {
  const { t } = useLingui()
  const hasBreakerState = failureCount > 0 || cooldownUntil !== null
  return (
    <span className="inline-flex items-center gap-1">
      <StatusCell lastError={lastError} />
      {hasBreakerState && (
        <Tooltip>
          <TooltipTrigger
            render={
              <span
                role="img"
                aria-label={t`Upstream health`}
                className="inline-flex"
              />
            }
          >
            <Hourglass className="size-4 text-amber-600 dark:text-amber-400" />
          </TooltipTrigger>
          <TooltipContent className="max-w-md">
            <span className="flex flex-col items-start gap-0.5">
              {failureCount > 0 && (
                <span>
                  <Trans>Failed {failureCount} times in a row</Trans>
                </span>
              )}
              {cooldownUntil !== null && (
                <span>
                  <CoolingUntil until={cooldownUntil} />
                </span>
              )}
            </span>
          </TooltipContent>
        </Tooltip>
      )}
    </span>
  )
}

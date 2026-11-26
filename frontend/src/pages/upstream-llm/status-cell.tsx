import { Trans, useLingui } from "@lingui/react/macro"
import { Coins, Hourglass } from "lucide-react"

import { StatusCell } from "@/components/status-cell.tsx"
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import { formatDateTimeSeconds, getUserTimeZone } from "@/lib/format.ts"

/** Formatted inside the tooltip so the Intl call runs only once it opens. */
function CoolingUntil({ until }: { until: string }) {
  const { i18n } = useLingui()
  const time = formatDateTimeSeconds(i18n.locale, until)
  const zone = getUserTimeZone()
  return (
    <Trans>
      Cooling down until {time} ({zone})
    </Trans>
  )
}

/** Quota cooldown tooltip body, formatted lazily when it opens. */
function QuotaCooldown({
  until,
  reason,
}: {
  until: string
  reason: string | null
}) {
  const { i18n } = useLingui()
  const time = formatDateTimeSeconds(i18n.locale, until)
  const zone = getUserTimeZone()
  return (
    <span className="flex flex-col items-start gap-0.5">
      <Trans>
        Quota cooldown until {time} ({zone})
      </Trans>
      {reason !== null && (
        <span>
          <Trans>Reason</Trans>: {reason}
        </span>
      )}
    </span>
  )
}

/**
 * Upstream status: the shared last-error icon plus breaker and quota state.
 * Consecutive failures/cooldown add an amber hourglass; an active
 * `limit_cooldown_until` adds a separate red coins icon so the two cooldowns
 * never mix. Cooling upstreams stay enabled — routing only skips them.
 */
export function UpstreamStatusCell({
  lastError,
  failureCount,
  cooldownUntil,
  limitCooldownUntil,
  limitReason,
}: {
  lastError: string | null
  /** Consecutive failed upstream requests. */
  failureCount: number
  /** End of the failure cooldown (RFC3339), when one is active. */
  cooldownUntil: string | null
  /** End of the quota cooldown (RFC3339 UTC), when one is active. */
  limitCooldownUntil: string | null
  /** Reason of the quota cooldown; currently "quota". */
  limitReason: string | null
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
      {limitCooldownUntil !== null && (
        <Tooltip>
          <TooltipTrigger
            render={
              <span
                role="img"
                aria-label={t`Quota cooldown`}
                className="inline-flex"
              />
            }
          >
            <Coins className="size-4 text-destructive" />
          </TooltipTrigger>
          <TooltipContent className="max-w-md">
            <QuotaCooldown until={limitCooldownUntil} reason={limitReason} />
          </TooltipContent>
        </Tooltip>
      )}
    </span>
  )
}

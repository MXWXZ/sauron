import { Trans, useLingui } from "@lingui/react/macro"
import type { ReactNode } from "react"

import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import {
  formatDateTimeSeconds,
  formatPercentWhole,
  getUserUtcOffsetLabel,
} from "@/lib/format.ts"
import { formatMoney, moneyProgress } from "@/lib/money.ts"
import { type QuotaData, type QuotaPeriod } from "@/lib/quota.ts"
import { cn } from "@/lib/utils"

/** One compact usage bar labelled D (daily) or M (monthly). */
function UsageBar({ label, bucket }: { label: string; bucket: QuotaPeriod }) {
  const { i18n } = useLingui()
  const { percent, over } = moneyProgress(bucket.used, bucket.limit)
  return (
    <span className="flex items-center gap-1">
      <span className="w-2 text-[10px] text-muted-foreground">{label}</span>
      {bucket.limit === null ? (
        <span className="flex w-14 justify-center text-xs leading-none text-muted-foreground">
          ∞
        </span>
      ) : (
        <>
          <span className="h-1.5 w-14 overflow-hidden rounded-full bg-muted">
            <span
              className={cn(
                "block h-full rounded-full",
                over ? "bg-destructive" : "bg-primary"
              )}
              style={{ width: `${percent}%` }}
            />
          </span>
          <span
            className={cn(
              "w-9 text-right text-xs leading-none tabular-nums",
              over ? "text-destructive" : "text-muted-foreground"
            )}
          >
            {formatPercentWhole(i18n.locale, percent / 100)}
          </span>
        </>
      )}
    </span>
  )
}

/** Full amount/limit/reset text of one quota period. */
function BucketDetail({
  label,
  bucket,
  currency,
}: {
  label: ReactNode
  bucket: QuotaPeriod
  currency: string
}) {
  const { i18n } = useLingui()
  const zone = getUserUtcOffsetLabel()
  return (
    <span className="flex flex-col gap-0.5">
      <span>
        {label}: {formatMoney(bucket.used, currency)}
        {bucket.limit === null ? (
          <>
            {" "}
            · <Trans>No limit</Trans>
          </>
        ) : (
          <> / {formatMoney(bucket.limit, currency)}</>
        )}
      </span>
      {bucket.limit !== null && bucket.reset_at !== null && (
        <span>
          <Trans>Resets</Trans>:{" "}
          {formatDateTimeSeconds(i18n.locale, bucket.reset_at)} ({zone})
        </span>
      )}
    </span>
  )
}

/**
 * Daily/monthly usage text with reset times; rendered inside a tooltip so the
 * date formatting only runs while it is open.
 */
export function QuotaUsageDetails({
  quota,
  currency,
}: {
  quota: QuotaData
  currency: string
}) {
  return (
    <span className="flex flex-col gap-1.5">
      <BucketDetail
        label={<Trans>Daily</Trans>}
        bucket={quota.daily}
        currency={currency}
      />
      <BucketDetail
        label={<Trans>Monthly</Trans>}
        bucket={quota.monthly}
        currency={currency}
      />
    </span>
  )
}

/**
 * Compact D/M usage bars for list cells, showing ∞ for an unlimited period;
 * hovering shows used/limit and, when limited, the reset time.
 */
export function QuotaUsageBars({
  quota,
  currency,
}: {
  quota: QuotaData
  currency: string
}) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={<span className="flex flex-col items-start gap-0.5" />}
      >
        <UsageBar label="D" bucket={quota.daily} />
        <UsageBar label="M" bucket={quota.monthly} />
      </TooltipTrigger>
      <TooltipContent className="max-w-md">
        <QuotaUsageDetails quota={quota} currency={currency} />
      </TooltipContent>
    </Tooltip>
  )
}

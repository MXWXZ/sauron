import { useLingui } from "@lingui/react/macro"
import { ArrowRightLeft, CircleAlert } from "lucide-react"

import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import type { RequestLogData } from "./api.ts"

/** Whether the request was converted to a different upstream endpoint. */
export function isConverted(
  log: Pick<RequestLogData, "request_endpoint" | "upstream_endpoint">
) {
  return (
    log.request_endpoint !== null &&
    log.upstream_endpoint !== null &&
    log.request_endpoint !== log.upstream_endpoint
  )
}

/** Small icon marking a non-passthrough (converted) route. */
export function ConversionIndicator() {
  const { t } = useLingui()
  const label = t`Protocol converted`
  return (
    <Tooltip>
      <TooltipTrigger
        render={<span role="img" aria-label={label} className="inline-flex" />}
      >
        <ArrowRightLeft className="size-3.5 text-muted-foreground" />
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  )
}

/** Small exclamation icon marking reported conversion losses. */
export function LossesIndicator({ count }: { count: number }) {
  const { t } = useLingui()
  const label = t`Conversion losses: ${count}`
  return (
    <Tooltip>
      <TooltipTrigger
        render={<span role="img" aria-label={label} className="inline-flex" />}
      >
        <CircleAlert className="size-3.5 text-amber-500" />
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  )
}

import { useLingui } from "@lingui/react/macro"
import { CircleCheck, CircleQuestionMark, CircleX } from "lucide-react"

import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import { UNKNOWN_LAST_ERROR } from "./api.ts"

/**
 * Health of the most recent upstream test: a green check when the backend
 * reports no error, a muted question mark while it is still "Unknown",
 * otherwise a red cross whose tooltip shows the error text.
 */
export function StatusCell({ lastError }: { lastError: string | null }) {
  const { t } = useLingui()
  const isUnknown = lastError === UNKNOWN_LAST_ERROR
  const label =
    lastError === null ? t`Normal` : isUnknown ? t`Unknown` : lastError
  return (
    <Tooltip>
      <TooltipTrigger render={<span role="img" aria-label={label} />}>
        {lastError === null ? (
          <CircleCheck className="size-4 text-success" />
        ) : isUnknown ? (
          <CircleQuestionMark className="size-4 text-muted-foreground" />
        ) : (
          <CircleX className="size-4 text-destructive" />
        )}
      </TooltipTrigger>
      <TooltipContent className="max-w-md">{label}</TooltipContent>
    </Tooltip>
  )
}

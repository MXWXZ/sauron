import { Trans, useLingui } from "@lingui/react/macro"
import { CircleQuestionMark } from "lucide-react"

import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"

/**
 * "Continue matching" with a help icon: hovering reveals what the flag does.
 * Shared by the list header and the create/edit form.
 */
export function ContinueMatchingLabel() {
  const { t } = useLingui()
  return (
    <span className="inline-flex items-center gap-1">
      <Trans>Continue matching</Trans>
      <Tooltip>
        <TooltipTrigger
          render={
            <span
              role="img"
              aria-label={t`Continue matching`}
              className="inline-flex cursor-help"
            />
          }
        >
          <CircleQuestionMark className="size-3.5 text-muted-foreground" />
        </TooltipTrigger>
        <TooltipContent className="max-w-md">
          <Trans>Whether to continue evaluating subsequent policies.</Trans>
        </TooltipContent>
      </Tooltip>
    </span>
  )
}

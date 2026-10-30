import { CircleQuestionMark } from "lucide-react"
import type { ReactNode } from "react"

import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"

/** Question-mark help icon with a tooltip, used next to field labels. */
export function HintIcon({
  label,
  children,
}: {
  /** Accessible name of the icon. */
  label: string
  /** Tooltip content. */
  children: ReactNode
}) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <span
            role="img"
            aria-label={label}
            className="inline-flex cursor-help"
          />
        }
      >
        <CircleQuestionMark className="size-3.5 text-muted-foreground" />
      </TooltipTrigger>
      <TooltipContent className="max-w-md">{children}</TooltipContent>
    </Tooltip>
  )
}

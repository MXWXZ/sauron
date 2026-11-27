import { Trans } from "@lingui/react/macro"
import { memo } from "react"

import { Badge } from "@/components/ui/badge"
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"

/** Number of tool badges shown before collapsing into a `+N` badge. */
const MAX_VISIBLE = 3

/** Full tool names for the overflow tooltip. */
function HiddenTools({ tools }: { tools: string[] }) {
  return (
    <span className="flex flex-col items-start gap-0.5 font-mono text-xs">
      {tools.map((tool) => (
        <span key={tool}>{tool}</span>
      ))}
    </span>
  )
}

/** Single-line tool badges for the list; overflow collapses into `+N`. */
export const ToolBadgeCell = memo(function ToolBadgeCell({
  tools,
}: {
  tools: string[]
}) {
  if (tools.length === 0) {
    return (
      <span className="flex justify-center text-muted-foreground">
        <Trans>No tools</Trans>
      </span>
    )
  }
  const visible = tools.slice(0, MAX_VISIBLE)
  const hidden = tools.slice(MAX_VISIBLE)

  return (
    <span className="flex w-full items-center justify-center gap-1 overflow-hidden">
      {visible.map((tool) => (
        <Tooltip key={tool}>
          <TooltipTrigger
            render={
              <Badge variant="secondary" className="max-w-28 font-mono" />
            }
          >
            <span className="min-w-0 truncate">{tool}</span>
          </TooltipTrigger>
          <TooltipContent className="max-w-md">
            <span className="font-mono">{tool}</span>
          </TooltipContent>
        </Tooltip>
      ))}
      {hidden.length > 0 && (
        <Tooltip>
          <TooltipTrigger
            render={
              <Badge variant="secondary" className="shrink-0 font-mono" />
            }
          >
            +{hidden.length}
          </TooltipTrigger>
          <TooltipContent className="max-w-md">
            <HiddenTools tools={hidden} />
          </TooltipContent>
        </Tooltip>
      )}
    </span>
  )
})

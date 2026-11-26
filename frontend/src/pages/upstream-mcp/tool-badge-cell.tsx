import { Trans, useLingui } from "@lingui/react/macro"
import { memo } from "react"

import { Badge } from "@/components/ui/badge"
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import { cn } from "@/lib/utils"
import type { UpstreamMcpToolSummary } from "./api.ts"

/** Number of tool badges shown before collapsing into a `+N` badge. */
const MAX_VISIBLE = 3

/** Full tool names, marking disabled ones, for the overflow tooltip. */
function HiddenTools({ tools }: { tools: UpstreamMcpToolSummary[] }) {
  return (
    <span className="flex flex-col items-start gap-0.5">
      {tools.map((tool) => (
        <span
          key={tool.name}
          className={cn(
            "font-mono text-xs",
            tool.disable && "text-muted-foreground line-through"
          )}
        >
          {tool.name}
        </span>
      ))}
    </span>
  )
}

/**
 * Single-line tool badges for the list: disabled tools are muted and struck
 * through, and overflow collapses into `+N`.
 */
export const ToolBadgeCell = memo(function ToolBadgeCell({
  tools,
}: {
  tools: UpstreamMcpToolSummary[]
}) {
  const { t } = useLingui()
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
        <Tooltip key={tool.name}>
          <TooltipTrigger
            render={
              <Badge
                variant={tool.disable ? "gray" : "secondary"}
                className={cn(
                  "max-w-28 font-mono",
                  tool.disable && "line-through"
                )}
              />
            }
          >
            <span className="min-w-0 truncate">{tool.name}</span>
          </TooltipTrigger>
          <TooltipContent className="max-w-md">
            <span className="font-mono">{tool.name}</span>
            {tool.disable && <span> · {t`Disabled`}</span>}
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

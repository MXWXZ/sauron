import ClaudeCode from "@thesvg/react/claude-code"
import Codex from "@thesvg/react/codex"
import Opencode from "@thesvg/react/opencode"
import type { ComponentType, SVGProps } from "react"

import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"

/** Recognized coding agents, shown with an icon in the user-agent field. */
const USER_AGENT_MATCHES: {
  match: string
  label: string
  icon: ComponentType<SVGProps<SVGSVGElement>>
}[] = [
  { match: "claude", label: "Claude Code", icon: ClaudeCode },
  { match: "codex", label: "Codex", icon: Codex },
  { match: "opencode", label: "OpenCode", icon: Opencode },
]

/**
 * Known agents show an icon plus their name; others show the first token.
 * The full user agent is always in the tooltip.
 */
export function UserAgent({ value }: { value: string | null | undefined }) {
  const trimmed = value?.trim() ?? ""
  if (trimmed === "") {
    return <span className="text-muted-foreground">—</span>
  }
  const lower = trimmed.toLowerCase()
  const known = USER_AGENT_MATCHES.find((item) => lower.includes(item.match))
  const Icon = known?.icon
  const label = known?.label ?? trimmed.split(/\s+/)[0]
  return (
    <Tooltip>
      <TooltipTrigger
        render={<span className="inline-flex items-center gap-1.5" />}
      >
        {Icon && <Icon aria-hidden className="size-3.5" />}
        {label}
      </TooltipTrigger>
      <TooltipContent className="max-w-md break-all">{trimmed}</TooltipContent>
    </Tooltip>
  )
}

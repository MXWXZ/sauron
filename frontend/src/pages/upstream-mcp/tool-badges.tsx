import { memo } from "react"

import { Badge } from "@/components/ui/badge"
import type { McpTools } from "./api.ts"

/** Badges for a tool map. */
export const ToolBadges = memo(function ToolBadges({
  tools,
}: {
  tools: McpTools
}) {
  return (
    <>
      {Object.keys(tools).map((name) => (
        <Badge
          key={name}
          variant="secondary"
          className="max-w-40 font-mono"
          title={name}
        >
          <span className="min-w-0 truncate">{name}</span>
        </Badge>
      ))}
    </>
  )
})

import { memo } from "react"

import { Badge } from "@/components/ui/badge"
import { cn } from "@/lib/utils"
import type { McpTools } from "./api.ts"

/** Badges for a tool map; disabled tools are muted and struck through. */
export const ToolBadges = memo(function ToolBadges({
  tools,
}: {
  tools: McpTools
}) {
  return (
    <>
      {Object.entries(tools).map(([name, tool]) => (
        <Badge
          key={name}
          variant={tool.disable ? "gray" : "secondary"}
          className={cn("max-w-40 font-mono", tool.disable && "line-through")}
          title={name}
        >
          <span className="min-w-0 truncate">{name}</span>
        </Badge>
      ))}
    </>
  )
})

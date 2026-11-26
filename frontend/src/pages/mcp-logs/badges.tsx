import { useLingui } from "@lingui/react/macro"

import { Badge } from "@/components/ui/badge"

/** Tool result `isError`; null renders a dash. */
export function ToolResultBadge({ isError }: { isError: boolean | null }) {
  const { t } = useLingui()
  if (isError === null) {
    return <span className="text-muted-foreground">—</span>
  }
  return (
    <Badge variant={isError ? "destructive" : "green"}>
      {isError ? t`Error` : t`Success`}
    </Badge>
  )
}

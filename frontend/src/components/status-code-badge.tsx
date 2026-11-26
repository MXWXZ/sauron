import { Badge } from "@/components/ui/badge"
import { statusCodeVariant } from "@/lib/status-code.ts"

/** HTTP status code tag colored by class; null renders a dash. */
export function StatusCodeBadge({ code }: { code: number | null }) {
  if (code === null) {
    return <span className="text-muted-foreground">—</span>
  }
  return <Badge variant={statusCodeVariant(code)}>{code}</Badge>
}

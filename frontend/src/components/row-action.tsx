import type { LucideIcon } from "lucide-react"

import { IconButton } from "@/components/icon-button.tsx"
import { cn } from "@/lib/utils"

/** Ghost icon button with a tooltip label, used for table-row actions. */
export function RowAction({
  icon,
  label,
  onClick,
  destructive = false,
}: {
  icon: LucideIcon
  label: string
  onClick: () => void
  /** Red icon for destructive actions (delete). */
  destructive?: boolean
}) {
  return (
    <IconButton
      icon={icon}
      label={label}
      onClick={onClick}
      variant="ghost"
      size="icon-xs"
      className={cn(destructive && "text-destructive")}
    />
  )
}

import type { ComponentProps } from "react"

import { IconButton } from "@/components/icon-button.tsx"
import { cn } from "@/lib/utils"

/** Ghost icon button with a tooltip label, used for table-row actions. */
export function RowAction({
  destructive = false,
  className,
  ...props
}: Omit<ComponentProps<typeof IconButton>, "variant" | "size"> & {
  /** Red icon for destructive actions (delete). */
  destructive?: boolean
}) {
  return (
    <IconButton
      {...props}
      variant="ghost"
      size="icon-xs"
      className={cn(destructive && "text-destructive", className)}
    />
  )
}

import type { LucideIcon } from "lucide-react"
import type { ComponentProps } from "react"

import { Button } from "@/components/ui/button"
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"

/** Icon-only button with a tooltip label, e.g. for toolbars and row actions. */
export function IconButton({
  icon: Icon,
  label,
  onClick,
  variant = "outline",
  size = "icon",
  ...props
}: {
  icon: LucideIcon
  label: string
  onClick: () => void
} & Omit<
  ComponentProps<typeof Button>,
  "children" | "onClick" | "aria-label"
>) {
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Button
            variant={variant}
            size={size}
            aria-label={label}
            onClick={onClick}
            {...props}
          />
        }
      >
        <Icon className="size-4" />
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  )
}

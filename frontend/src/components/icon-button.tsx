import type { LucideIcon } from "lucide-react"
import type { ComponentProps } from "react"

import { Button } from "@/components/ui/button"
import { Spinner } from "@/components/ui/spinner"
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
  loading = false,
  variant = "outline",
  size = "icon",
  disabled,
  ...props
}: {
  icon: LucideIcon
  label: string
  onClick: () => void
  /** Replace the icon with a spinner and disable the button. */
  loading?: boolean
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
            disabled={disabled || loading}
            {...props}
          />
        }
      >
        {loading ? <Spinner aria-hidden="true" /> : <Icon className="size-4" />}
      </TooltipTrigger>
      <TooltipContent>{label}</TooltipContent>
    </Tooltip>
  )
}

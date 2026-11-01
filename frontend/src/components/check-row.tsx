import type { ReactNode } from "react"

import { Checkbox } from "@/components/ui/checkbox"
import { cn } from "@/lib/utils"

/**
 * One selectable row of a checkbox list; clicking anywhere toggles it. A
 * disabled row renders checked but cannot be toggled (e.g. an item that is
 * already selected elsewhere).
 */
export function CheckRow({
  ariaLabel,
  checked,
  indeterminate,
  onToggle,
  disabled = false,
  children,
}: {
  ariaLabel: string
  checked: boolean
  indeterminate?: boolean
  onToggle: (checked: boolean) => void
  disabled?: boolean
  children: ReactNode
}) {
  return (
    <li>
      <div
        className={cn(
          "flex items-center gap-2 px-3 py-2",
          disabled ? "opacity-60" : "cursor-pointer hover:bg-muted"
        )}
        onClick={disabled ? undefined : () => onToggle(!checked)}
      >
        <Checkbox
          checked={checked}
          indeterminate={indeterminate}
          disabled={disabled}
          onCheckedChange={onToggle}
          onClick={(event) => event.stopPropagation()}
          aria-label={ariaLabel}
        />
        {children}
      </div>
    </li>
  )
}

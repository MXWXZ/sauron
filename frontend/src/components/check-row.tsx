import type { ReactNode } from "react"

import { Checkbox } from "@/components/ui/checkbox"

/** One selectable row of a checkbox list; clicking anywhere toggles it. */
export function CheckRow({
  ariaLabel,
  checked,
  indeterminate,
  onToggle,
  children,
}: {
  ariaLabel: string
  checked: boolean
  indeterminate?: boolean
  onToggle: (checked: boolean) => void
  children: ReactNode
}) {
  return (
    <li>
      <div
        className="flex cursor-pointer items-center gap-2 px-3 py-2 hover:bg-muted"
        onClick={() => onToggle(!checked)}
      >
        <Checkbox
          checked={checked}
          indeterminate={indeterminate}
          onCheckedChange={onToggle}
          onClick={(event) => event.stopPropagation()}
          aria-label={ariaLabel}
        />
        {children}
      </div>
    </li>
  )
}

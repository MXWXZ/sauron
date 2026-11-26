import type { ReactNode } from "react"

import { HintIcon } from "@/components/hint-icon.tsx"
import { FieldLabel, FieldTitle } from "@/components/ui/field"
import { cn } from "@/lib/utils"

/**
 * Label-left / control-right row shared by the data-entry forms; rows without
 * a labelable control use a `FieldTitle` and `labelId` instead.
 */
export function FormRow({
  htmlFor,
  labelId,
  label,
  required = false,
  hint,
  muted = false,
  invalid = false,
  children,
}: {
  /** Id of the labelable control; renders a `FieldLabel`. */
  htmlFor?: string
  /** Id of the group label; used when there is no `htmlFor`. */
  labelId?: string
  label: ReactNode
  required?: boolean
  hint?: { label: string; content: ReactNode }
  /** Render the label in the muted (secondary) color. */
  muted?: boolean
  /** Mark the row invalid; pairs with `aria-invalid` on the control. */
  invalid?: boolean
  children: ReactNode
}) {
  const labelClass = cn("pt-1.5", muted && "text-muted-foreground")
  const content = (
    <span className="inline-flex items-center gap-1">
      {label}
      {hint && <HintIcon label={hint.label}>{hint.content}</HintIcon>}
    </span>
  )
  return (
    <div
      data-invalid={invalid || undefined}
      style={{ gridTemplateColumns: "var(--form-row-label-width, 8rem) 1fr" }}
      className="grid items-start gap-x-3 data-[invalid=true]:text-destructive"
    >
      {htmlFor ? (
        <FieldLabel
          htmlFor={htmlFor}
          required={required}
          className={labelClass}
        >
          {content}
        </FieldLabel>
      ) : (
        <FieldTitle id={labelId} required={required} className={labelClass}>
          {content}
        </FieldTitle>
      )}
      <div className="flex min-w-0 flex-col gap-1.5">{children}</div>
    </div>
  )
}

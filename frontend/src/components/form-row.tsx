import type { ReactNode } from "react"

import { HintIcon } from "@/components/hint-icon.tsx"
import { FieldLabel, FieldTitle } from "@/components/ui/field"
import { cn } from "@/lib/utils"

/**
 * Horizontal form row shared by every form: a label (with an optional hint)
 * on the left and the control stack on the right. `compact` narrows the label
 * column for tight panels such as the login card. Rows without a labelable
 * control (a badge box or a group) render a `FieldTitle` instead of a label
 * and can expose its id through `labelId` for `aria-labelledby`.
 */
export function FormRow({
  htmlFor,
  labelId,
  label,
  required = false,
  hint,
  muted = false,
  compact = false,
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
  /** Narrow label column for tight panels. */
  compact?: boolean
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
      className={cn(
        "grid items-start data-[invalid=true]:text-destructive",
        compact
          ? "grid-cols-[6rem_1fr] gap-x-2"
          : "grid-cols-[8rem_1fr] gap-x-3"
      )}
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

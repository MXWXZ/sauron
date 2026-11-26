import { Trans, useLingui } from "@lingui/react/macro"
import type { ReactNode } from "react"

import { FormRow } from "@/components/form-row.tsx"
import { FieldError } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { MAX_PRIORITY, MIN_PRIORITY, parsePriority } from "@/lib/priority.ts"

/**
 * Signed 32-bit priority input shared by the virtual key and router policy
 * forms. An empty value is incomplete rather than invalid; only a non-empty
 * value that does not parse shows an error.
 */
export function PriorityField({
  id,
  label,
  value,
  onChange,
}: {
  id: string
  /** Field label; defaults to "Priority". */
  label?: ReactNode
  value: string
  onChange: (value: string) => void
}) {
  const { t } = useLingui()
  const invalid = value.trim() !== "" && parsePriority(value) === null
  return (
    <FormRow
      htmlFor={id}
      label={label ?? <Trans>Priority</Trans>}
      required
      invalid={invalid}
      hint={{
        label: t`Priority`,
        content: <Trans>Lower values have a higher priority.</Trans>,
      }}
    >
      <Input
        id={id}
        type="number"
        min={MIN_PRIORITY}
        max={MAX_PRIORITY}
        step={1}
        required
        value={value}
        aria-invalid={invalid}
        onChange={(event) => onChange(event.target.value)}
      />
      {invalid && (
        <FieldError>
          <Trans>Enter a signed 32-bit integer.</Trans>
        </FieldError>
      )}
    </FormRow>
  )
}

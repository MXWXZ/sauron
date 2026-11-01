import { Trans, useLingui } from "@lingui/react/macro"

import { HintIcon } from "@/components/hint-icon.tsx"
import { Field, FieldError, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { MAX_PRIORITY, MIN_PRIORITY, parsePriority } from "@/lib/priority.ts"

/**
 * Signed 32-bit priority input shared by the virtual key and router policy
 * forms. An empty value is incomplete rather than invalid; only a non-empty
 * value that does not parse shows an error.
 */
export function PriorityField({
  id,
  value,
  onChange,
}: {
  id: string
  value: string
  onChange: (value: string) => void
}) {
  const { t } = useLingui()
  const invalid = value.trim() !== "" && parsePriority(value) === null
  return (
    <Field data-invalid={invalid}>
      <FieldLabel htmlFor={id} required>
        <span className="inline-flex items-center gap-1">
          <Trans>Priority</Trans>
          <HintIcon label={t`Priority`}>
            <Trans>Lower values have a higher priority.</Trans>
          </HintIcon>
        </span>
      </FieldLabel>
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
    </Field>
  )
}

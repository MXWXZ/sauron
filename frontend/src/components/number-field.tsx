import type { ReactNode } from "react"

import { FormRow } from "@/components/form-row.tsx"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
  InputGroupText,
} from "@/components/ui/input-group"

/** Integer input with a unit suffix and a help hint. */
export function NumberField({
  id,
  title,
  hintLabel,
  hint,
  value,
  unit,
  min = 1,
  onChange,
}: {
  id: string
  title: ReactNode
  hintLabel: string
  hint: ReactNode
  value: string
  unit: ReactNode
  /** Smallest accepted value. */
  min?: number
  onChange: (value: string) => void
}) {
  return (
    <FormRow
      htmlFor={id}
      label={title}
      required
      hint={{ label: hintLabel, content: hint }}
    >
      <InputGroup>
        <InputGroupInput
          id={id}
          type="number"
          min={min}
          step={1}
          aria-required
          value={value}
          onChange={(event) => onChange(event.target.value)}
        />
        <InputGroupAddon align="inline-end">
          <InputGroupText>{unit}</InputGroupText>
        </InputGroupAddon>
      </InputGroup>
    </FormRow>
  )
}

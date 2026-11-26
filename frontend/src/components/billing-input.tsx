import { Trans } from "@lingui/react/macro"
import type { ReactNode } from "react"

import { FormRow } from "@/components/form-row.tsx"
import { HintIcon } from "@/components/hint-icon.tsx"
import { TimePicker } from "@/components/time-picker.tsx"
import { FieldError, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import {
  isValidEndTime,
  isValidMoney,
  isValidResetDay,
  isValidTime,
} from "@/lib/money.ts"

/**
 * Compact field shell for grouped rows: the label sits to the left of the
 * control, so several such pairs can share one line.
 */
function CompactField({
  id,
  label,
  required = false,
  error,
  children,
}: {
  id: string
  label: ReactNode
  required?: boolean
  error?: ReactNode
  children: ReactNode
}) {
  return (
    <div className="flex min-w-0 flex-1 flex-col gap-1">
      <div className="flex min-w-0 items-center gap-2">
        <FieldLabel
          htmlFor={id}
          required={required}
          className="shrink-0 text-xs text-muted-foreground"
        >
          {label}
        </FieldLabel>
        <div className="min-w-0 flex-1">{children}</div>
      </div>
      {error && <FieldError className="text-[10px]">{error}</FieldError>}
    </div>
  )
}

/**
 * Group label showing an optional question-mark hint beside its title and the
 * shared timezone once underneath.
 */
export function ZoneLabel({
  label,
  zone,
  hint,
}: {
  label: ReactNode
  zone: string
  hint?: { label: string; content: ReactNode }
}) {
  return (
    <span className="flex flex-col">
      <span className="inline-flex items-center gap-1">
        {label}
        {hint && <HintIcon label={hint.label}>{hint.content}</HintIcon>}
      </span>
      <span className="text-[10px] leading-tight font-normal text-muted-foreground">
        {zone}
      </span>
    </span>
  )
}

/** Small labelled money input used by pricing and quota editors. */
export function MoneyInput({
  id,
  label,
  value,
  placeholder = "0",
  required = false,
  compact = false,
  onChange,
}: {
  id: string
  label: ReactNode
  value: string
  /** Placeholder shown while empty; mirror a fallback price if any. */
  placeholder?: string
  /** Mark the amount required (empty is invalid). */
  required?: boolean
  /** Keep the label on the left of the input so fields can share a row. */
  compact?: boolean
  onChange: (value: string) => void
}) {
  const invalid = value !== "" && !isValidMoney(value)
  const missing = required && value === ""
  const error = invalid ? (
    <Trans>Enter a non-negative amount with up to 9 decimals.</Trans>
  ) : undefined
  const control = (
    <Input
      id={id}
      className="h-8"
      inputMode="decimal"
      placeholder={placeholder}
      value={value}
      aria-required={required}
      aria-invalid={invalid || missing}
      onChange={(event) => onChange(event.target.value)}
    />
  )
  if (compact) {
    return (
      <CompactField id={id} label={label} required={required} error={error}>
        {control}
      </CompactField>
    )
  }
  return (
    <FormRow
      htmlFor={id}
      label={label}
      required={required}
      invalid={invalid || missing}
    >
      {control}
      {error && <FieldError className="text-[10px]">{error}</FieldError>}
    </FormRow>
  )
}

/**
 * `HH:MM` time input in `zoneLabel` time, using the `TimePicker` popover.
 * Price end times and quota resets additionally accept `24:00`.
 */
export function TimeInput({
  id,
  label,
  value,
  required = false,
  endOfDay = false,
  compact = false,
  zoneLabel,
  onChange,
}: {
  id: string
  label: ReactNode
  value: string
  /** Mark the time required (empty is invalid). */
  required?: boolean
  /** Accept `24:00` (right-open range edge). */
  endOfDay?: boolean
  /** Keep the label on the left of the input so fields can share a row. */
  compact?: boolean
  /** Timezone shown to the user, e.g. "UTC+8"; hidden when omitted. */
  zoneLabel?: string
  onChange: (value: string) => void
}) {
  const invalid =
    value !== "" && !(endOfDay ? isValidEndTime(value) : isValidTime(value))
  const missing = required && value === ""
  const error = invalid ? (
    endOfDay ? (
      <Trans>Enter a time from 00:00 to 24:00.</Trans>
    ) : (
      <Trans>Enter a time from 00:00 to 23:59.</Trans>
    )
  ) : undefined
  const control = (
    <div className="flex min-w-0 items-center gap-1.5">
      <TimePicker
        id={id}
        value={value}
        endOfDay={endOfDay}
        invalid={invalid || missing}
        required={required}
        className="min-w-0 flex-1"
        onChange={onChange}
      />
      {zoneLabel && (
        <span className="text-xs text-muted-foreground">{zoneLabel}</span>
      )}
    </div>
  )
  if (compact) {
    return (
      <CompactField id={id} label={label} required={required} error={error}>
        {control}
      </CompactField>
    )
  }
  return (
    <FormRow
      htmlFor={id}
      label={label}
      required={required}
      invalid={invalid || missing}
    >
      {control}
      {error && <FieldError className="text-[10px]">{error}</FieldError>}
    </FormRow>
  )
}

/** Monthly quota reset day input (1-31). */
export function ResetDayInput({
  id,
  label,
  value,
  compact = false,
  onChange,
}: {
  id: string
  label: ReactNode
  value: string
  /** Keep the label on the left of the input so fields can share a row. */
  compact?: boolean
  onChange: (value: string) => void
}) {
  const invalid = value !== "" && !isValidResetDay(value)
  const error = invalid ? <Trans>Enter a day from 1 to 31.</Trans> : undefined
  const control = (
    <Input
      id={id}
      className="h-8"
      type="number"
      min={1}
      max={31}
      step={1}
      value={value}
      aria-invalid={invalid}
      onChange={(event) => onChange(event.target.value)}
    />
  )
  if (compact) {
    return (
      <CompactField id={id} label={label} error={error}>
        {control}
      </CompactField>
    )
  }
  return (
    <FormRow htmlFor={id} label={label} invalid={invalid}>
      {control}
      {error && <FieldError className="text-[10px]">{error}</FieldError>}
    </FormRow>
  )
}

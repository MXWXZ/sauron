import { Input } from "@/components/ui/input"
import { cn } from "@/lib/utils"

/**
 * Native `type="time"` input: the browser picker and manual typing in one
 * control, shared by the request-log range filter and the billing forms.
 * `step` is 60 for `HH:MM` values and 1 for `HH:MM:SS`.
 */
export function TimePickerInput({
  id,
  value,
  step = 60,
  invalid = false,
  required = false,
  className,
  onChange,
}: {
  id?: string
  value: string
  /** Seconds granularity of the input. */
  step?: number
  invalid?: boolean
  required?: boolean
  className?: string
  onChange: (value: string) => void
}) {
  return (
    <Input
      id={id}
      type="time"
      step={step}
      value={value}
      aria-invalid={invalid}
      aria-required={required}
      onChange={(event) => onChange(event.target.value)}
      className={cn("h-8 w-36", className)}
    />
  )
}

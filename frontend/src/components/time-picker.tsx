import { useLingui } from "@lingui/react/macro"
import { Clock } from "lucide-react"
import { useState } from "react"

import { Button } from "@/components/ui/button"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
} from "@/components/ui/input-group"
import {
  Popover,
  PopoverContent,
  PopoverTrigger,
} from "@/components/ui/popover"
import { isValidEndTime, isValidTime } from "@/lib/money.ts"
import { cn } from "@/lib/utils"

const HOURS = Array.from({ length: 24 }, (_, index) =>
  String(index).padStart(2, "0")
)
const MINUTES = Array.from({ length: 60 }, (_, index) =>
  String(index).padStart(2, "0")
)

/** One scrollable hour/minute column with the current value highlighted. */
function TimeColumn({
  label,
  values,
  selected,
  onSelect,
}: {
  label: string
  values: string[]
  selected: string | null
  onSelect: (value: string) => void
}) {
  return (
    <div className="flex flex-col gap-1">
      <span className="px-1 text-xs text-muted-foreground">{label}</span>
      <div className="flex max-h-52 w-14 flex-col overflow-y-auto rounded-md border p-0.5">
        {values.map((value) => (
          <button
            key={value}
            type="button"
            className={cn(
              "rounded-sm px-2 py-1 text-center text-xs tabular-nums hover:bg-accent",
              selected === value &&
                "bg-primary text-primary-foreground hover:bg-primary"
            )}
            aria-pressed={selected === value}
            onClick={() => onSelect(value)}
          >
            {value}
          </button>
        ))}
      </div>
    </div>
  )
}

/**
 * Time picker built from the shadcn popover primitives (shadcn has no
 * dedicated time-picker component): a typed `HH:MM` input plus a clock button
 * opening scrollable hour/minute columns. `endOfDay` allows `24:00` (the
 * open right edge of a range).
 */
export function TimePicker({
  id,
  value,
  endOfDay = false,
  invalid = false,
  required = false,
  className,
  onChange,
}: {
  id?: string
  value: string
  /** Allow `24:00` as the right-open range edge. */
  endOfDay?: boolean
  invalid?: boolean
  required?: boolean
  className?: string
  onChange: (value: string) => void
}) {
  const { t } = useLingui()
  const [open, setOpen] = useState(false)
  const valid = endOfDay ? isValidEndTime(value) : isValidTime(value)
  const [selectedHour, selectedMinute] = valid ? value.split(":") : [null, null]
  const hours = endOfDay ? [...HOURS, "24"] : HOURS
  const atEndOfDay = selectedHour === "24"

  function selectHour(hour: string) {
    if (hour === "24") {
      onChange("24:00")
      return
    }
    onChange(`${hour}:${atEndOfDay ? "00" : (selectedMinute ?? "00")}`)
  }

  function selectMinute(minute: string) {
    onChange(atEndOfDay ? "24:00" : `${selectedHour ?? "00"}:${minute}`)
  }

  return (
    <InputGroup className={className}>
      <InputGroupInput
        id={id}
        placeholder="HH:MM"
        maxLength={5}
        value={value}
        aria-invalid={invalid}
        aria-required={required}
        onClick={() => setOpen(true)}
        onChange={(event) => onChange(event.target.value)}
      />
      <InputGroupAddon align="inline-end">
        <Popover open={open} onOpenChange={setOpen}>
          <PopoverTrigger
            render={
              <Button
                type="button"
                variant="ghost"
                size="icon-xs"
                aria-label={t`Pick a time`}
              />
            }
          >
            <Clock className="size-3.5" />
          </PopoverTrigger>
          <PopoverContent align="end" className="w-auto p-2">
            <div className="flex gap-2">
              <TimeColumn
                label={t`Hour`}
                values={hours}
                selected={selectedHour}
                onSelect={selectHour}
              />
              <TimeColumn
                label={t`Minute`}
                values={atEndOfDay ? ["00"] : MINUTES}
                selected={atEndOfDay ? "00" : selectedMinute}
                onSelect={selectMinute}
              />
            </div>
          </PopoverContent>
        </Popover>
      </InputGroupAddon>
    </InputGroup>
  )
}

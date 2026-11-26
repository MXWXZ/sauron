import { useLingui } from "@lingui/react/macro"
import { ListFilter, X } from "lucide-react"

import { Badge, type BadgeVariant } from "@/components/ui/badge"
import { buttonVariants } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { cn } from "@/lib/utils"

export type MultiSelectFilterOption<T extends string = string> = {
  value: T
  /** Already-localized display label. */
  label: string
  badgeVariant?: BadgeVariant
}

export type FilterChip<T extends string = string> = {
  value: T
  label: string
  badgeVariant?: BadgeVariant
}

/** Chip/clear trigger content shared by every multi-select filter. */
export function FilterChips<T extends string>({
  label,
  items,
  onRemove,
  onClear,
}: {
  /** Shown when nothing is selected. */
  label: string
  /** Active selections, in display order. */
  items: readonly FilterChip<T>[]
  onRemove: (value: T) => void
  onClear: () => void
}) {
  const { t } = useLingui()
  return (
    <>
      <ListFilter data-icon="inline-start" />
      {items.length === 0 ? (
        label
      ) : (
        <>
          {items.map((item) => (
            <Badge
              key={item.value}
              variant={item.badgeVariant ?? "secondary"}
              className="max-w-48 gap-1 pr-1"
              title={item.label}
            >
              <span className="min-w-0 truncate">{item.label}</span>
              <button
                type="button"
                className="rounded-full p-0.5 hover:bg-foreground/10"
                aria-label={t`Remove filter`}
                onMouseDown={(event) => event.stopPropagation()}
                onClick={(event) => {
                  event.stopPropagation()
                  onRemove(item.value)
                }}
              >
                <X className="size-3" />
              </button>
            </Badge>
          ))}
          <button
            type="button"
            className="rounded-full p-0.5 hover:bg-foreground/10"
            aria-label={t`Clear filters`}
            onMouseDown={(event) => event.stopPropagation()}
            onClick={(event) => {
              event.stopPropagation()
              onClear()
            }}
          >
            <X className="size-3.5" />
          </button>
        </>
      )}
    </>
  )
}

/** Outlined trigger classes shared by all chip filters. */
export const filterTriggerClass = cn(
  buttonVariants({ variant: "outline" }),
  "h-auto min-h-8 flex-wrap gap-1 py-1"
)

/**
 * Checkbox dropdown filter whose trigger shows removable chips; the trigger
 * is non-native so the chips can carry their own buttons.
 */
export function MultiSelectFilter<T extends string>({
  label,
  options,
  selected,
  onChange,
}: {
  /** Shown when nothing is selected; also the trigger's accessible name. */
  label: string
  options: readonly MultiSelectFilterOption<T>[]
  selected: readonly T[]
  /** Receives the next selection, in `options` order. */
  onChange: (values: T[]) => void
}) {
  const active = options.filter((option) => selected.includes(option.value))

  function toggle(value: T, checked: boolean) {
    const next = new Set(selected)
    if (checked) {
      next.add(value)
    } else {
      next.delete(value)
    }
    onChange(
      options.filter((option) => next.has(option.value)).map((o) => o.value)
    )
  }

  return (
    <DropdownMenu>
      {/* Chip clicks must not reach the trigger, which opens the menu on
          mousedown. */}
      <DropdownMenuTrigger
        nativeButton={false}
        render={<div />}
        className={filterTriggerClass}
        aria-label={label}
      >
        <FilterChips
          label={label}
          items={active.map((option) => ({
            value: option.value,
            label: option.label,
            badgeVariant: option.badgeVariant,
          }))}
          onRemove={(value) => toggle(value, false)}
          onClear={() => onChange([])}
        />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="start" className="min-w-40">
        {options.map((option) => (
          <DropdownMenuCheckboxItem
            key={option.value}
            checked={selected.includes(option.value)}
            onCheckedChange={(checked) => toggle(option.value, checked)}
          >
            {option.label}
          </DropdownMenuCheckboxItem>
        ))}
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

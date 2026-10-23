import { useLingui } from "@lingui/react/macro"
import type { VariantProps } from "class-variance-authority"
import { ListFilter, X } from "lucide-react"

import { Badge, badgeVariants } from "@/components/ui/badge"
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
  badgeVariant?: VariantProps<typeof badgeVariants>["variant"]
}

/**
 * Multi-select list filter: a button-styled DropdownMenu whose label is
 * replaced by removable badges for the active conditions. The trigger is a
 * non-native element (a div) so the badges can contain their own buttons.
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
  const { t } = useLingui()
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
        className={cn(
          buttonVariants({ variant: "outline" }),
          "h-auto min-h-8 flex-wrap gap-1 py-1"
        )}
        aria-label={label}
      >
        <ListFilter data-icon="inline-start" />
        {active.length === 0 ? (
          label
        ) : (
          <>
            {active.map((option) => (
              <Badge
                key={option.value}
                variant={option.badgeVariant ?? "secondary"}
                className="gap-1 pr-1"
              >
                {option.label}
                <button
                  type="button"
                  className="rounded-full p-0.5 hover:bg-foreground/10"
                  aria-label={t`Remove filter`}
                  onMouseDown={(event) => event.stopPropagation()}
                  onClick={(event) => {
                    event.stopPropagation()
                    toggle(option.value, false)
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
                onChange([])
              }}
            >
              <X className="size-3.5" />
            </button>
          </>
        )}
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

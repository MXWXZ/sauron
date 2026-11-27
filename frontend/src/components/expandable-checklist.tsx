import { useLingui } from "@lingui/react/macro"
import { Check, Minus, Plus } from "lucide-react"
import type { ReactNode } from "react"

import type { GroupedSelection } from "@/lib/use-grouped-selection.ts"
import { cn } from "@/lib/utils"

/** One expandable group of the checklist. */
export type ChecklistGroup = {
  id: string
  title: ReactNode
  /** Extra content between the title and count, e.g. provider badges. */
  meta?: ReactNode
  /** Localized item count label. */
  count: ReactNode
  items: string[]
  /** Custom expanded rows; item checkbox rows render when omitted. */
  expandedContent?: ReactNode
}

/**
 * Expandable grouped checklist shared by the model-schema import picker and
 * the virtual-key MCP tool picker: a group row toggles all items, expanding
 * reveals individual items.
 */
export function ExpandableChecklist({
  groups,
  expandedId,
  onExpandedChange,
  selected,
  onToggleGroup,
  onToggleItem,
}: {
  groups: readonly ChecklistGroup[]
  expandedId: string | null
  onExpandedChange: (id: string | null) => void
  selected: GroupedSelection
  onToggleGroup: (
    groupId: string,
    items: string[],
    allSelected: boolean
  ) => void
  onToggleItem: (groupId: string, item: string) => void
}) {
  const { t } = useLingui()
  return (
    <ul className="divide-y">
      {groups.map((group) => {
        const selectedItems = selected[group.id] ?? []
        const empty = group.items.length === 0
        const expanded = expandedId === group.id
        const allSelected =
          !empty && selectedItems.length === group.items.length
        const someSelected = !allSelected && selectedItems.length > 0
        return (
          <li key={group.id}>
            <div className="flex items-stretch">
              {empty ? (
                <span className="w-9 shrink-0" aria-hidden />
              ) : (
                <button
                  type="button"
                  className="flex w-9 shrink-0 items-center justify-center text-muted-foreground hover:bg-muted"
                  aria-expanded={expanded}
                  aria-label={expanded ? t`Collapse` : t`Expand`}
                  title={expanded ? t`Collapse` : t`Expand`}
                  onClick={() => onExpandedChange(expanded ? null : group.id)}
                >
                  {expanded ? (
                    <Minus className="size-4" />
                  ) : (
                    <Plus className="size-4" />
                  )}
                </button>
              )}
              <button
                type="button"
                className={cn(
                  "flex min-w-0 flex-1 items-center gap-2 px-3 py-2 text-left text-sm",
                  empty ? "cursor-not-allowed opacity-60" : "hover:bg-muted",
                  someSelected && "bg-muted"
                )}
                disabled={empty}
                aria-pressed={allSelected}
                onClick={() =>
                  onToggleGroup(group.id, group.items, allSelected)
                }
              >
                <span className="min-w-0 flex-1">{group.title}</span>
                {group.meta}
                <span className="w-20 text-right text-xs text-muted-foreground">
                  {group.count}
                </span>
                {allSelected ? (
                  <Check className="size-4 shrink-0" />
                ) : someSelected ? (
                  <Minus className="size-4 shrink-0" />
                ) : (
                  <Check className="size-4 shrink-0 opacity-0" />
                )}
              </button>
            </div>
            {expanded &&
              (group.expandedContent ?? (
                <ul className="border-t bg-muted/30">
                  {group.items.map((item) => {
                    const itemSelected = selectedItems.includes(item)
                    return (
                      <li key={item}>
                        <button
                          type="button"
                          className={cn(
                            "flex w-full items-center gap-2 py-1.5 pr-3 pl-12 text-left text-xs",
                            itemSelected ? "bg-muted" : "hover:bg-muted/60"
                          )}
                          aria-pressed={itemSelected}
                          onClick={() => onToggleItem(group.id, item)}
                        >
                          <span className="min-w-0 flex-1 truncate font-mono">
                            {item}
                          </span>
                          <Check
                            className={cn(
                              "size-4 shrink-0",
                              itemSelected ? "opacity-100" : "opacity-0"
                            )}
                          />
                        </button>
                      </li>
                    )
                  })}
                </ul>
              ))}
          </li>
        )
      })}
    </ul>
  )
}

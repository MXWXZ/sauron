import { ArrowDown, ArrowUp, ChevronsUpDown } from "lucide-react"
import type { ReactNode } from "react"

import { Button } from "@/components/ui/button"
import { TableHead } from "@/components/ui/table"

/**
 * Next value of a column's three-state cycle: none → ascending → descending →
 * none. Clicking another column starts that column ascending.
 */
export function nextSort<T extends string>(
  sort: T | null,
  column: T
): T | null {
  const descending = `-${column}` as T
  if (sort === column) {
    return descending
  }
  if (sort === descending) {
    return null
  }
  return column
}

/**
 * Sortable table header: the button cycles ascending → descending → the
 * backend default, with the arrow showing the active state.
 */
export function SortableHead({
  column,
  label,
  sortLabel,
  className,
  sort,
  onSort,
}: {
  /** Column key used in `sort`; descending is `-<column>`. */
  column: string
  label: ReactNode
  /** Accessible label of the sort button. */
  sortLabel: string
  className?: string
  /** Current sort expression, e.g. `created_at` or `-created_at`. */
  sort: string | null
  onSort: () => void
}) {
  const ascending = sort === column
  const descending = sort === `-${column}`
  return (
    <TableHead
      className={className}
      aria-sort={ascending ? "ascending" : descending ? "descending" : "none"}
    >
      <span className="flex items-center justify-center gap-1">
        {label}
        <Button
          variant="ghost"
          size="icon-xs"
          aria-label={sortLabel}
          onClick={onSort}
        >
          {ascending ? (
            <ArrowUp />
          ) : descending ? (
            <ArrowDown />
          ) : (
            <ChevronsUpDown />
          )}
        </Button>
      </span>
    </TableHead>
  )
}

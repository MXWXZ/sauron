import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react"
import { Trans } from "@lingui/react/macro"
import { useMemo, useState } from "react"

import { Input } from "@/components/ui/input"
import {
  Pagination,
  PaginationContent,
  PaginationEllipsis,
  PaginationItem,
  PaginationLink,
  PaginationNext,
  PaginationPrevious,
} from "@/components/ui/pagination"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { cn } from "@/lib/utils"

function getPageNumbers(
  current: number,
  total: number
): (number | "ellipsis")[] {
  if (total <= 9) return Array.from({ length: total }, (_, i) => i + 1)
  const result: (number | "ellipsis")[] = []
  if (current <= 4) {
    for (let i = 1; i <= 6; i++) result.push(i)
    result.push("ellipsis")
    result.push(total - 1, total)
  } else if (current >= total - 3) {
    result.push(1, 2)
    result.push("ellipsis")
    for (let i = total - 5; i <= total; i++) result.push(i)
  } else {
    result.push(1, 2)
    result.push("ellipsis")
    result.push(current - 1, current, current + 1)
    result.push("ellipsis")
    result.push(total - 1, total)
  }
  return result
}

/** Content-sized page link shared by the active and inactive page buttons. */
const PAGE_LINK_CLASS = "h-8 w-auto min-w-8 px-2 tabular-nums"

function CurrentPageInput({
  page,
  totalPages,
  onPageChange,
}: {
  page: number
  totalPages: number
  onPageChange: (page: number) => void
}) {
  const { i18n } = useLingui()
  const [editing, setEditing] = useState(false)
  const [value, setValue] = useState("")

  function commit() {
    setEditing(false)
    const n = Number(value)
    if (Number.isInteger(n) && n >= 1 && n <= totalPages && n !== page) {
      onPageChange(n)
    }
  }

  if (editing) {
    return (
      <Input
        autoFocus
        aria-label={i18n._(msg`Page number`)}
        value={value}
        onChange={(e) => setValue(e.target.value.replace(/\D/g, ""))}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit()
          else if (e.key === "Escape") setEditing(false)
        }}
        style={{
          width: `calc(${Math.max(2, String(totalPages).length)}ch + 1rem)`,
        }}
        className="h-8 min-w-8 px-2 text-center tabular-nums"
      />
    )
  }

  return (
    <PaginationLink
      isActive
      className={PAGE_LINK_CLASS}
      onClick={() => {
        setValue(String(page))
        setEditing(true)
      }}
    >
      {page}
    </PaginationLink>
  )
}

/** Fixed page size used by compact (dialog) pagination. */
export const DIALOG_PAGE_SIZE = 10

export function PaginationControl({
  page,
  size,
  total,
  maxPageSize,
  onPageChange,
  onSizeChange,
  compact = false,
}: {
  page: number
  size: number
  total: number
  /** Backend bound for the size options; required when not compact. */
  maxPageSize?: number
  onPageChange: (page: number) => void
  /** Called when the page size changes; only used while the selector shows. */
  onSizeChange?: (size: number) => void
  /** Compact mode: fixed size, no selector, Previous/Next only. */
  compact?: boolean
}) {
  const { i18n } = useLingui()
  const totalPages = Math.max(1, Math.ceil(total / size))
  const sizeOptions = compact
    ? []
    : [...new Set([5, 10, 50, maxPageSize ?? size])].sort((a, b) => a - b)
  // One formatter per locale instead of one per render.
  const totalFormat = useMemo(
    () => new Intl.NumberFormat(i18n.locale),
    [i18n.locale]
  )

  /** The active page, editable in place; reused by both layouts. */
  function currentPageItem(key?: number) {
    return (
      <PaginationItem key={key}>
        <CurrentPageInput
          page={page}
          totalPages={totalPages}
          onPageChange={onPageChange}
        />
      </PaginationItem>
    )
  }

  return (
    <div className="flex flex-wrap items-center justify-between gap-2">
      <div className="flex items-center gap-2 text-sm whitespace-nowrap">
        {!compact && (
          <>
            {i18n._(msg`Per page`)}
            <Select
              value={String(size)}
              onValueChange={(v) => onSizeChange?.(Number(v))}
            >
              <SelectTrigger className="h-8 w-[70px]">
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {sizeOptions.map((s) => (
                  <SelectItem key={s} value={String(s)}>
                    {s}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
            <span aria-hidden>|</span>
          </>
        )}
        <Trans>Total {totalFormat.format(total)}</Trans>
      </div>
      <Pagination className="mx-0 w-auto">
        <PaginationContent>
          <PaginationItem>
            <PaginationPrevious
              text={i18n._(msg`Previous`)}
              onClick={() => page > 1 && onPageChange(page - 1)}
              className={
                page === 1 ? "pointer-events-none opacity-50" : "cursor-pointer"
              }
            />
          </PaginationItem>
          {compact ? (
            <>
              {currentPageItem()}
              <PaginationItem>
                <span className="px-1 text-sm text-muted-foreground">
                  / {totalPages}
                </span>
              </PaginationItem>
            </>
          ) : (
            getPageNumbers(page, totalPages).map((p, i) =>
              p === "ellipsis" ? (
                <PaginationItem key={`e${i}`}>
                  <PaginationEllipsis />
                </PaginationItem>
              ) : p === page ? (
                currentPageItem(p)
              ) : (
                <PaginationItem key={p}>
                  <PaginationLink
                    onClick={() => onPageChange(p)}
                    className={cn(PAGE_LINK_CLASS, "cursor-pointer")}
                  >
                    {p}
                  </PaginationLink>
                </PaginationItem>
              )
            )
          )}
          <PaginationItem>
            <PaginationNext
              text={i18n._(msg`Next`)}
              onClick={() => page < totalPages && onPageChange(page + 1)}
              className={
                page >= totalPages
                  ? "pointer-events-none opacity-50"
                  : "cursor-pointer"
              }
            />
          </PaginationItem>
        </PaginationContent>
      </Pagination>
    </div>
  )
}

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

import { MAX_PAGE_SIZE } from "./api.ts"

// The page-size picker mirrors the backend bound: the largest option is
// `MAX_PAGE_SIZE` from ./api.ts, so the two cannot drift.
const SIZE_OPTIONS = [5, 10, 50, MAX_PAGE_SIZE]

// Page-local for now — the only list page; promote to `src/components/`
// when a second list page needs it.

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
        className="h-8 w-12 text-center"
      />
    )
  }

  return (
    <PaginationLink
      isActive
      onClick={() => {
        setValue(String(page))
        setEditing(true)
      }}
    >
      {page}
    </PaginationLink>
  )
}

export function PaginationControl({
  page,
  size,
  total,
  onPageChange,
  onSizeChange,
}: {
  page: number
  size: number
  total: number
  onPageChange: (page: number) => void
  onSizeChange: (size: number) => void
}) {
  const { i18n } = useLingui()
  const totalPages = Math.max(1, Math.ceil(total / size))
  // One formatter per locale instead of one per render.
  const totalFormat = useMemo(
    () => new Intl.NumberFormat(i18n.locale),
    [i18n.locale]
  )

  return (
    <div className="flex items-center justify-between">
      <div className="flex items-center gap-2 text-sm whitespace-nowrap">
        {i18n._(msg`Per page`)}
        <Select
          value={String(size)}
          onValueChange={(v) => onSizeChange(Number(v))}
        >
          <SelectTrigger className="h-8 w-[70px]">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {SIZE_OPTIONS.map((s) => (
              <SelectItem key={s} value={String(s)}>
                {s}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
        <span aria-hidden>|</span>
        <Trans>Total {totalFormat.format(total)}</Trans>
      </div>
      <Pagination className="mx-0 w-auto">
        <PaginationContent>
          <PaginationItem>
            <PaginationPrevious
              text={i18n._(msg`Previous page`)}
              onClick={() => page > 1 && onPageChange(page - 1)}
              className={
                page === 1 ? "pointer-events-none opacity-50" : "cursor-pointer"
              }
            />
          </PaginationItem>
          {getPageNumbers(page, totalPages).map((p, i) =>
            p === "ellipsis" ? (
              <PaginationItem key={`e${i}`}>
                <PaginationEllipsis />
              </PaginationItem>
            ) : p === page ? (
              <PaginationItem key={p}>
                <CurrentPageInput
                  page={page}
                  totalPages={totalPages}
                  onPageChange={onPageChange}
                />
              </PaginationItem>
            ) : (
              <PaginationItem key={p}>
                <PaginationLink
                  onClick={() => onPageChange(p)}
                  className="cursor-pointer"
                >
                  {p}
                </PaginationLink>
              </PaginationItem>
            )
          )}
          <PaginationItem>
            <PaginationNext
              text={i18n._(msg`Next page`)}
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

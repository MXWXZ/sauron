import type { ReactNode } from "react"

import { TableCell, TableRow } from "@/components/ui/table"

/** Full-width centered table cell for the loading/error/empty states. */
export function StatusRow({
  colSpan,
  children,
}: {
  colSpan: number
  children: ReactNode
}) {
  return (
    <TableRow>
      <TableCell
        colSpan={colSpan}
        className="h-24 text-center text-muted-foreground"
      >
        {children}
      </TableCell>
    </TableRow>
  )
}

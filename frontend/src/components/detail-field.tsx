import type { ReactNode } from "react"

/** Label + value row; the label column is fixed-width. */
export function DetailField({
  label,
  children,
}: {
  label: string
  children: ReactNode
}) {
  return (
    <div className="grid grid-cols-[112px_1fr] items-center gap-2">
      <span className="text-muted-foreground">{label}</span>
      <span className="break-all">{children}</span>
    </div>
  )
}

import type { ReactNode } from "react"

import { cn } from "@/lib/utils"

/** One titled block inside a detail dialog. */
export function DetailSection({
  title,
  className,
  children,
}: {
  title: string
  /** Extra layout, e.g. `border-t pt-3` between sections. */
  className?: string
  children: ReactNode
}) {
  return (
    <section className={cn("flex flex-col gap-2", className)}>
      <h3 className="text-sm font-semibold">{title}</h3>
      {children}
    </section>
  )
}

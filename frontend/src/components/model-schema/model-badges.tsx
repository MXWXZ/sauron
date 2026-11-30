import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react/macro"
import { XIcon } from "lucide-react"
import type { ReactNode } from "react"

import { Badge } from "@/components/ui/badge"
import { cn } from "@/lib/utils"

/** Small round action inside a model badge; stops badge-level clicks. */
export function BadgeActionButton({
  label,
  className,
  onClick,
  children,
}: {
  label: string
  className?: string
  onClick: () => void
  children: ReactNode
}) {
  return (
    <button
      type="button"
      className={cn(
        "shrink-0 rounded-full p-0.5 hover:bg-foreground/10 focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-hidden",
        className
      )}
      aria-label={label}
      onClick={(event) => {
        event.stopPropagation()
        onClick()
      }}
    >
      {children}
    </button>
  )
}

/** Model ids as badges; `widths` optionally pins each badge width in px. */
export function ModelBadges({
  models,
  widths,
  onEdit,
  onRemove,
  badgeAction,
}: {
  models: string[]
  /** Per-badge width in px, aligned with `models`. */
  widths?: number[]
  onEdit?: (model: string) => void
  onRemove?: (model: string) => void
  /** Extra per-badge action rendered before the remove button. */
  badgeAction?: (model: string) => ReactNode
}) {
  const { i18n } = useLingui()
  return (
    <>
      {models.map((model, index) => {
        const width = widths?.[index]
        return (
          <Badge
            key={model}
            variant="secondary"
            className={cn("max-w-full font-mono", onEdit && "cursor-pointer")}
            style={width === undefined ? undefined : { width }}
            data-model-badge=""
            title={model}
            onClick={onEdit ? () => onEdit(model) : undefined}
          >
            {onEdit ? (
              <button
                type="button"
                className="min-w-0 cursor-pointer truncate text-left hover:underline focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-hidden"
                aria-label={i18n._(msg`Edit ${model}`)}
                onClick={(event) => {
                  event.stopPropagation()
                  onEdit(model)
                }}
              >
                {model}
              </button>
            ) : (
              <span className="min-w-0 truncate">{model}</span>
            )}
            {badgeAction?.(model)}
            {onRemove && (
              <BadgeActionButton
                label={i18n._(msg`Remove ${model}`)}
                className="-mr-1 text-muted-foreground hover:text-foreground"
                onClick={() => onRemove(model)}
              >
                <XIcon className="size-3" />
              </BadgeActionButton>
            )}
          </Badge>
        )
      })}
    </>
  )
}

import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react/macro"
import { XIcon } from "lucide-react"

import { Badge } from "@/components/ui/badge"
import { cn } from "@/lib/utils"

/**
 * Model ids rendered as badges. The caller owns the container; passing
 * `onEdit` makes the whole badge open the schema editor, and `onRemove` adds a
 * remove button. `widths` optionally pins each badge's width (px), aligned
 * with `models`.
 */
export function ModelBadges({
  models,
  widths,
  onEdit,
  onRemove,
}: {
  models: string[]
  /** Per-badge width in px, aligned with `models`. */
  widths?: number[]
  onEdit?: (model: string) => void
  onRemove?: (model: string) => void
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
            {onRemove && (
              <button
                type="button"
                className="-mr-1 shrink-0 rounded-full p-0.5 text-muted-foreground hover:bg-foreground/10 hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:outline-hidden"
                aria-label={i18n._(msg`Remove ${model}`)}
                onClick={(event) => {
                  event.stopPropagation()
                  onRemove(model)
                }}
              >
                <XIcon className="size-3" />
              </button>
            )}
          </Badge>
        )
      })}
    </>
  )
}

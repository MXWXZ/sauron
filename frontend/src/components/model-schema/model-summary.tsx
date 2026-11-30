import { Trans } from "@lingui/react/macro"
import type { ReactNode } from "react"

import { ModelBadges } from "./model-badges.tsx"

/** Inline model badges, or a muted "No models" fallback. */
export function ModelSummary({
  models,
  badgeAction,
}: {
  models: string[]
  /** Extra per-badge action rendered before the remove button. */
  badgeAction?: (model: string) => ReactNode
}) {
  if (models.length === 0) {
    return (
      <span className="text-muted-foreground">
        <Trans>No models</Trans>
      </span>
    )
  }
  return (
    <span className="inline-flex flex-wrap items-center gap-1">
      <ModelBadges models={models} badgeAction={badgeAction} />
    </span>
  )
}

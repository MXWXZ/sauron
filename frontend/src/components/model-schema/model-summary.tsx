import { Trans } from "@lingui/react/macro"

import { ModelBadges } from "./model-badges.tsx"

/** Inline model badges, or a muted "No models" fallback. */
export function ModelSummary({ models }: { models: string[] }) {
  if (models.length === 0) {
    return (
      <span className="text-muted-foreground">
        <Trans>No models</Trans>
      </span>
    )
  }
  return (
    <span className="inline-flex flex-wrap items-center gap-1">
      <ModelBadges models={models} />
    </span>
  )
}

import { Trans, useLingui } from "@lingui/react/macro"

import { HintIcon } from "@/components/hint-icon.tsx"

/**
 * Help icon next to the Model field: hovering explains that the model schemas
 * only affect the model list returned by the `/models` endpoint.
 */
export function ModelHint() {
  const { t } = useLingui()
  return (
    <HintIcon label={t`Model`}>
      <Trans>Only affects the value returned by the /models endpoint.</Trans>
    </HintIcon>
  )
}

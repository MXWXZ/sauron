import { Trans, useLingui } from "@lingui/react/macro"

import { HintIcon } from "@/components/hint-icon.tsx"

/**
 * "Trigger condition" with a help icon: the CEL expression fires the policy
 * when it evaluates to true.
 */
export function ConditionLabel() {
  const { t } = useLingui()
  return (
    <span className="inline-flex items-center gap-1">
      <Trans>Trigger condition</Trans>
      <HintIcon label={t`Trigger condition`}>
        <Trans>Triggered when the value is true.</Trans>
      </HintIcon>
    </span>
  )
}

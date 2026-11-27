import { Trans, useLingui } from "@lingui/react/macro"

import { HintIcon } from "@/components/hint-icon.tsx"

/**
 * "Policy" with a help icon: explains what each routing decision means and how
 * an `upstream` target list is resolved.
 */
export function PolicyLabel() {
  const { t } = useLingui()
  return (
    <span className="inline-flex items-center gap-1">
      <Trans>Policy</Trans>
      <HintIcon label={t`Policy`}>
        <span className="flex flex-col gap-1">
          <span>
            <Trans>reject: returns 403.</Trans>
          </span>
          <span>
            <Trans>
              continue: skips the current policy and keeps matching.
            </Trans>
          </span>
          <span>
            <Trans>
              upstream: a single target matches exactly; multiple targets are
              tried in order and fall back on failure.
            </Trans>
          </span>
          <span>
            <Trans>
              random: picks one target with probability proportional to its
              weight.
            </Trans>
          </span>
          <span>
            <Trans>
              optimize: orders targets by current upstream load, lowest first.
            </Trans>
          </span>
        </span>
      </HintIcon>
    </span>
  )
}

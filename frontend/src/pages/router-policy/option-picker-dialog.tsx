import { Trans, useLingui } from "@lingui/react/macro"
import { useMemo, useState } from "react"

import { CheckRow } from "@/components/check-row.tsx"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { useSelectionSet } from "@/lib/use-selection-set.ts"
import { parseWeight, pruneWeights, weightOf } from "./weight.ts"

/**
 * Editor for the quick-add multi-select's current selection: lists only the
 * selected values with a select-all row at the top, so entries can be dropped
 * before saving. When `weights` is given, every selected row also carries a
 * positive-integer weight (default 1). The parent mounts it on every open, so
 * the draft starts from the current selection.
 */
export function OptionPickerDialog({
  onClose,
  value,
  onSave,
  weights,
}: {
  onClose: () => void
  /** Current selection. */
  value: string[]
  /** Save the remaining selection and, in weighted mode, its weights. */
  onSave: (value: string[], weights?: Record<string, string>) => void
  /** Optional per-option weights; enables a weight input per selected row. */
  weights?: Record<string, string>
}) {
  const { i18n, t } = useLingui()
  const { selected, allSelected, someSelected, setSelection } = useSelectionSet(
    value,
    value
  )
  const [draftWeights, setDraftWeights] = useState<Record<string, string>>(
    weights ?? {}
  )
  const weighted = weights !== undefined
  // Parse every row once: the error state, probability denominator and the
  // rendered values all come from this pass.
  const rows = value.map((option) => {
    const checked = selected.has(option)
    return {
      option,
      checked,
      weight:
        weighted && checked
          ? parseWeight(weightOf(draftWeights, option))
          : null,
    }
  })
  const invalid =
    weighted && rows.some((row) => row.checked && row.weight === null)
  // Sum of the checked options' draft weights, used as the denominator of the
  // probability shown next to each weight.
  const totalWeight = rows.reduce((sum, row) => sum + (row.weight ?? 0), 0)
  const showProbabilities = weighted && !invalid && totalWeight > 0
  const percent = useMemo(
    () =>
      new Intl.NumberFormat(i18n.locale, {
        style: "percent",
        maximumFractionDigits: 1,
      }),
    [i18n.locale]
  )

  function handleSave() {
    const remaining = value.filter((option) => selected.has(option))
    onSave(
      remaining,
      weighted ? pruneWeights(draftWeights, remaining) : undefined
    )
    onClose()
  }

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) {
          onClose()
        }
      }}
      disablePointerDismissal
    >
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>
            <Trans>Edit selection</Trans>
          </DialogTitle>
        </DialogHeader>
        <div className="max-h-64 overflow-y-auto rounded-md border">
          <ul className="divide-y">
            <CheckRow
              ariaLabel={t`Select all`}
              checked={allSelected}
              indeterminate={someSelected}
              onToggle={(checked) => setSelection(value, checked)}
            >
              <span className="text-sm font-medium">
                <Trans>Select all</Trans>
              </span>
            </CheckRow>
            {rows.map(({ option, checked, weight }) => (
              <CheckRow
                key={option}
                ariaLabel={option}
                checked={checked}
                onToggle={(next) => setSelection([option], next)}
              >
                <span
                  className="min-w-0 flex-1 truncate font-mono text-xs"
                  title={option}
                >
                  {option}
                </span>
                {weighted && (
                  <span
                    className="flex shrink-0 items-center gap-1.5"
                    onClick={(event) => event.stopPropagation()}
                  >
                    <span className="text-xs text-muted-foreground">
                      <Trans>Weight</Trans>
                    </span>
                    <Input
                      className="h-7 w-20"
                      type="number"
                      min={1}
                      step={1}
                      value={weightOf(draftWeights, option)}
                      disabled={!checked}
                      aria-label={t`Weight`}
                      aria-invalid={checked && weight === null}
                      onChange={(event) =>
                        setDraftWeights((prev) => ({
                          ...prev,
                          [option]: event.target.value,
                        }))
                      }
                    />
                    {showProbabilities && weight !== null && (
                      <span className="w-14 text-right text-xs text-muted-foreground tabular-nums">
                        {percent.format(weight / totalWeight)}
                      </span>
                    )}
                  </span>
                )}
              </CheckRow>
            ))}
          </ul>
        </div>
        {invalid && (
          <p className="text-xs text-destructive">
            <Trans>Weights must be positive integers.</Trans>
          </p>
        )}
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            <Trans>Cancel</Trans>
          </Button>
          <Button disabled={invalid} onClick={handleSave}>
            <Trans>Save</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

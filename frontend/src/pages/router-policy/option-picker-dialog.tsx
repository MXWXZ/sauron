import { Trans, useLingui } from "@lingui/react/macro"

import { CheckRow } from "@/components/check-row.tsx"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { useSelectionSet } from "@/lib/use-selection-set.ts"

/**
 * Editor for the quick-add multi-select's current selection: lists only the
 * selected values with a select-all row at the top, so entries can be dropped
 * before saving. The parent mounts it on every open, so the draft starts from
 * the current selection.
 */
export function OptionPickerDialog({
  onClose,
  value,
  onSave,
}: {
  onClose: () => void
  /** Current selection. */
  value: string[]
  onSave: (value: string[]) => void
}) {
  const { t } = useLingui()
  const { selected, allSelected, someSelected, setSelection } = useSelectionSet(
    value,
    value
  )

  function handleSave() {
    onSave(value.filter((option) => selected.has(option)))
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
            {value.map((option) => (
              <CheckRow
                key={option}
                ariaLabel={option}
                checked={selected.has(option)}
                onToggle={(checked) => setSelection([option], checked)}
              >
                <span
                  className="min-w-0 truncate font-mono text-xs"
                  title={option}
                >
                  {option}
                </span>
              </CheckRow>
            ))}
          </ul>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            <Trans>Cancel</Trans>
          </Button>
          <Button onClick={handleSave}>
            <Trans>Save</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

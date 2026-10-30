import { Trans, useLingui } from "@lingui/react/macro"
import { Search } from "lucide-react"
import { useMemo, useState } from "react"

import { CheckRow } from "@/components/check-row.tsx"
import type { ModelSchema } from "@/components/model-schema/types.ts"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
} from "@/components/ui/input-group"
import { useSelectionSet } from "@/lib/use-selection-set.ts"

/**
 * Model picker opened by Auto-fetch: filters the fetched provider models by id
 * (case-insensitive substring) and merges only the checked entries into the
 * schema. The parent remounts it for every fetch, so the search resets and all
 * models start selected.
 */
export function AutoFetchDialog({
  open,
  onOpenChange,
  models,
  onAdd,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** Models returned by the provider, in response order. */
  models: ModelSchema[]
  onAdd: (models: ModelSchema[]) => void
}) {
  const { t } = useLingui()
  const [search, setSearch] = useState("")

  const query = search.trim().toLowerCase()
  const filtered = useMemo(
    () => models.filter((model) => model.id.toLowerCase().includes(query)),
    [models, query]
  )
  // Everything is selected by default; the top checkbox narrows the pick.
  const { selected, allSelected, someSelected, setSelection } = useSelectionSet(
    filtered.map((model) => model.id),
    models.map((model) => model.id)
  )

  function handleAdd() {
    onAdd(models.filter((model) => selected.has(model.id)))
    onOpenChange(false)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>
            <Trans>Select models</Trans>
          </DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 py-4">
          <InputGroup>
            <InputGroupAddon>
              <Search />
            </InputGroupAddon>
            <InputGroupInput
              placeholder={t`Search models`}
              aria-label={t`Search models`}
              autoFocus
              value={search}
              onChange={(event) => setSearch(event.target.value)}
            />
          </InputGroup>
          <div className="max-h-64 overflow-y-auto rounded-md border">
            {filtered.length === 0 ? (
              <p className="p-4 text-center text-sm text-muted-foreground">
                <Trans>No models found</Trans>
              </p>
            ) : (
              <ul className="divide-y">
                <CheckRow
                  ariaLabel={t`Select all`}
                  checked={allSelected}
                  indeterminate={someSelected}
                  onToggle={(checked) =>
                    setSelection(
                      filtered.map((model) => model.id),
                      checked
                    )
                  }
                >
                  <span className="text-sm font-medium">
                    <Trans>Select all</Trans>
                  </span>
                </CheckRow>
                {filtered.map((model) => (
                  <CheckRow
                    key={model.id}
                    ariaLabel={model.id}
                    checked={selected.has(model.id)}
                    onToggle={(checked) => setSelection([model.id], checked)}
                  >
                    <span
                      className="min-w-0 truncate font-mono text-xs"
                      title={model.id}
                    >
                      {model.id}
                    </span>
                  </CheckRow>
                ))}
              </ul>
            )}
          </div>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Cancel</Trans>
          </Button>
          <Button disabled={selected.size === 0} onClick={handleAdd}>
            <Trans>Add selected</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

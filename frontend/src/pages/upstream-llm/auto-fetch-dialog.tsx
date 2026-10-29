import { Trans, useLingui } from "@lingui/react/macro"
import { Search } from "lucide-react"
import { useMemo, useState, type ReactNode } from "react"

import { Button } from "@/components/ui/button"
import { Checkbox } from "@/components/ui/checkbox"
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
import type { UpstreamLlmModelSchema } from "./api.ts"

/** One selectable row of the picker list. */
function CheckRow({
  ariaLabel,
  checked,
  indeterminate,
  onToggle,
  children,
}: {
  ariaLabel: string
  checked: boolean
  indeterminate?: boolean
  onToggle: (checked: boolean) => void
  children: ReactNode
}) {
  return (
    <li>
      <div
        className="flex cursor-pointer items-center gap-2 px-3 py-2 hover:bg-muted"
        onClick={() => onToggle(!checked)}
      >
        <Checkbox
          checked={checked}
          indeterminate={indeterminate}
          onCheckedChange={onToggle}
          onClick={(event) => event.stopPropagation()}
          aria-label={ariaLabel}
        />
        {children}
      </div>
    </li>
  )
}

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
  models: UpstreamLlmModelSchema[]
  onAdd: (models: UpstreamLlmModelSchema[]) => void
}) {
  const { t } = useLingui()
  const [search, setSearch] = useState("")
  // Everything is selected by default; the top checkbox narrows the pick.
  const [selected, setSelected] = useState<Set<string>>(
    () => new Set(models.map((model) => model.id))
  )

  const query = search.trim().toLowerCase()
  const filtered = useMemo(
    () => models.filter((model) => model.id.toLowerCase().includes(query)),
    [models, query]
  )
  const allFilteredSelected =
    filtered.length > 0 && filtered.every((model) => selected.has(model.id))
  const someFilteredSelected =
    !allFilteredSelected && filtered.some((model) => selected.has(model.id))

  function setSelection(ids: string[], checked: boolean) {
    setSelected((prev) => {
      const next = new Set(prev)
      for (const id of ids) {
        if (checked) {
          next.add(id)
        } else {
          next.delete(id)
        }
      }
      return next
    })
  }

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
                  checked={allFilteredSelected}
                  indeterminate={someFilteredSelected}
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

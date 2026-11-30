import { Trans, useLingui } from "@lingui/react/macro"
import { Plus, X } from "lucide-react"
import { useMemo } from "react"

import { FormRow } from "@/components/form-row.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import { Button } from "@/components/ui/button"
import { FieldError } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { MAX_BATCH_SIZE, MAX_NAME_LENGTH } from "./api.ts"
import {
  batchCreateItemsValid,
  newBatchCreateItem,
  type BatchCreateItem,
} from "./batch-create.ts"

/**
 * Name/API-key rows of a batch create; every other field is shared by the
 * template. Row ids keep inputs stable while rows are added or removed.
 */
export function BatchCreateField({
  items,
  onChange,
  firstItem,
}: {
  items: BatchCreateItem[]
  onChange: (items: BatchCreateItem[]) => void
  /** Values carried into the first row when the list is still empty. */
  firstItem?: { name: string; apiKey: string }
}) {
  const { t } = useLingui()
  const valid = useMemo(() => batchCreateItemsValid(items), [items])
  const canAdd = items.length < MAX_BATCH_SIZE

  function update(index: number, patch: Partial<BatchCreateItem>) {
    onChange(
      items.map((item, itemIndex) =>
        itemIndex === index ? { ...item, ...patch } : item
      )
    )
  }

  function add() {
    const item =
      items.length === 0 && firstItem
        ? newBatchCreateItem(firstItem.name, firstItem.apiKey)
        : newBatchCreateItem()
    onChange([...items, item])
  }

  return (
    <FormRow label={<Trans>Upstreams</Trans>} required>
      <div className="flex flex-col gap-2">
        {items.map((item, index) => (
          <div
            key={item.id}
            className="grid grid-cols-[minmax(0,1fr)_minmax(0,1fr)_auto] items-center gap-2"
          >
            <Input
              aria-label={t`Name`}
              placeholder={t`Name`}
              maxLength={MAX_NAME_LENGTH}
              aria-required
              aria-invalid={item.name === ""}
              value={item.name}
              onChange={(event) => update(index, { name: event.target.value })}
            />
            <Input
              aria-label={t`API Key`}
              placeholder={t`API Key`}
              className="font-mono text-xs"
              type="password"
              autoComplete="off"
              value={item.apiKey}
              onChange={(event) =>
                update(index, { apiKey: event.target.value })
              }
            />
            <IconButton
              icon={X}
              label={t`Remove upstream`}
              variant="ghost"
              size="icon-xs"
              onClick={() =>
                onChange(items.filter((_, itemIndex) => itemIndex !== index))
              }
            />
          </div>
        ))}
        <div>
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={!canAdd}
            onClick={add}
          >
            <Plus data-icon="inline-start" />
            <Trans>Add upstream</Trans>
          </Button>
        </div>
        {items.length > 0 && !valid && (
          <FieldError>
            <Trans>Names must be unique and non-empty.</Trans>
          </FieldError>
        )}
      </div>
    </FormRow>
  )
}

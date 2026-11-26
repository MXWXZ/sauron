import { Trans } from "@lingui/react/macro"
import { useMutation } from "@tanstack/react-query"
import { useMemo, useState } from "react"

import { FormRow } from "@/components/form-row.tsx"
import { PriorityField } from "@/components/priority-field.tsx"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { FieldGroup } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import { parsePriority } from "@/lib/priority.ts"
import {
  MAX_LENGTH,
  updateVirtualKey,
  type VirtualKeyData,
  type VirtualKeyUpdateInput,
} from "./api.ts"
import { VkQuotaFields } from "./quota-fields.tsx"
import {
  quotaDraftFromVk,
  sameVkQuota,
  vkQuotaDraftValid,
  vkQuotaFromDraft,
  type VirtualKeyQuotaDraft,
} from "./quota.ts"

/**
 * Edit-virtual-key dialog. The parent remounts it (key) on every open, which
 * seeds the fields; only changed fields are submitted, and failures are
 * toasted by `apiRequest`.
 */
export function EditVirtualKeyDialog({
  open,
  onOpenChange,
  vk,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  vk: VirtualKeyData
  onSuccess: (updated: VirtualKeyData) => void
}) {
  const [name, setName] = useState(vk.name)
  const [priority, setPriority] = useState(String(vk.priority))
  const [quota, setQuota] = useState<VirtualKeyQuotaDraft>(() =>
    quotaDraftFromVk(vk.quota)
  )

  const mutation = useMutation({
    mutationFn: (values: VirtualKeyUpdateInput) =>
      updateVirtualKey(vk.id, values),
    onSuccess: ({ message, data }) => {
      toast.add({ title: message, type: "success" })
      onOpenChange(false)
      onSuccess(data)
    },
  })

  const parsedPriority = parsePriority(priority)
  const nameChanged = name !== vk.name
  const priorityChanged =
    parsedPriority !== null && parsedPriority !== vk.priority
  const quotaChanged = useMemo(
    () => !sameVkQuota(quota, vk.quota),
    [quota, vk.quota]
  )
  const canSave =
    name !== "" &&
    parsedPriority !== null &&
    vkQuotaDraftValid(quota) &&
    (nameChanged || priorityChanged || quotaChanged) &&
    !mutation.isPending

  function handleSubmit() {
    if (!canSave || parsedPriority === null) {
      return
    }
    // Send only the changed fields; omitted fields keep their current value.
    const values: VirtualKeyUpdateInput = {}
    if (nameChanged) {
      values.name = name
    }
    if (priorityChanged) {
      values.priority = parsedPriority
    }
    if (quotaChanged) {
      values.quota = vkQuotaFromDraft(quota)
    }
    mutation.mutate(values)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>
            <Trans>Edit virtual key</Trans>
          </DialogTitle>
        </DialogHeader>
        <FieldGroup className="gap-4 pt-4">
          <FormRow
            htmlFor="edit-virtual-key-name"
            label={<Trans>Name</Trans>}
            required
          >
            <Input
              id="edit-virtual-key-name"
              maxLength={MAX_LENGTH}
              aria-required
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </FormRow>
          <PriorityField
            id="edit-virtual-key-priority"
            value={priority}
            onChange={setPriority}
          />
          <VkQuotaFields
            idPrefix="edit-virtual-key-quota"
            draft={quota}
            onChange={(patch) => setQuota((prev) => ({ ...prev, ...patch }))}
          />
        </FieldGroup>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Cancel</Trans>
          </Button>
          <Button disabled={!canSave} onClick={handleSubmit}>
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            <Trans>Save</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

import { Trans } from "@lingui/react/macro"
import { useMutation, useQuery } from "@tanstack/react-query"
import { useEffect, useMemo, useState } from "react"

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
  virtualKeyDetailQuery,
  type VirtualKeyData,
  type VirtualKeyListItem,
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
 * Edit-virtual-key dialog. The parent remounts it (key) on every open. The
 * list row omits the quota configuration, so the dialog fetches the detail
 * first to seed the fields; only changed fields are submitted, and failures
 * are toasted by `apiRequest`.
 */
export function EditVirtualKeyDialog({
  open,
  onOpenChange,
  vk,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  vk: VirtualKeyListItem
  onSuccess: (updated: VirtualKeyData) => void
}) {
  const { data, isError } = useQuery({
    ...virtualKeyDetailQuery(vk.id),
    enabled: open,
  })

  useEffect(() => {
    if (isError) {
      onOpenChange(false)
    }
  }, [isError, onOpenChange])

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>
            <Trans>Edit virtual key</Trans>
          </DialogTitle>
        </DialogHeader>
        {data ? (
          <EditVirtualKeyForm
            vk={data}
            onClose={() => onOpenChange(false)}
            onSuccess={onSuccess}
          />
        ) : (
          <div className="flex justify-center py-8">
            <Spinner />
          </div>
        )}
      </DialogContent>
    </Dialog>
  )
}

function EditVirtualKeyForm({
  vk,
  onClose,
  onSuccess,
}: {
  vk: VirtualKeyData
  onClose: () => void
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
      onClose()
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
    <>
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
        <Button variant="outline" onClick={onClose}>
          <Trans>Cancel</Trans>
        </Button>
        <Button disabled={!canSave} onClick={handleSubmit}>
          {mutation.isPending && <Spinner data-icon="inline-start" />}
          <Trans>Save</Trans>
        </Button>
      </DialogFooter>
    </>
  )
}

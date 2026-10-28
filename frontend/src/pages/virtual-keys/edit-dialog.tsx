import { Trans } from "@lingui/react/macro"
import { useMutation } from "@tanstack/react-query"
import { useState } from "react"

import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Field, FieldGroup, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import { MAX_LENGTH, updateVirtualKey, type VirtualKeyData } from "./api.ts"

/**
 * Edit-virtual-key dialog. The parent remounts it (key) on every open, which
 * seeds the name field; only a changed name is submitted, and failures are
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

  const mutation = useMutation({
    mutationFn: (values: { name: string }) => updateVirtualKey(vk.id, values),
    onSuccess: ({ message, data }) => {
      toast.add({ title: message, type: "success" })
      onOpenChange(false)
      onSuccess(data)
    },
  })

  const canSave = name !== "" && name !== vk.name && !mutation.isPending

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            <Trans>Edit virtual key</Trans>
          </DialogTitle>
        </DialogHeader>
        <FieldGroup className="pt-4">
          <Field>
            <FieldLabel htmlFor="edit-virtual-key-name" required>
              <Trans>Name</Trans>
            </FieldLabel>
            <Input
              id="edit-virtual-key-name"
              maxLength={MAX_LENGTH}
              aria-required
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </Field>
        </FieldGroup>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Cancel</Trans>
          </Button>
          <Button disabled={!canSave} onClick={() => mutation.mutate({ name })}>
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            <Trans>Save</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react"
import { Trans } from "@lingui/react/macro"
import { useMutation } from "@tanstack/react-query"
import { useState } from "react"

import { PriorityField } from "@/components/priority-field.tsx"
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
import { parsePriority } from "@/lib/priority.ts"
import { MAX_LENGTH, createVirtualKey } from "./api.ts"

/**
 * Create-virtual-key dialog. The parent remounts it (key) on every open,
 * which resets the fields; failures are toasted by `apiRequest`.
 */
export function CreateVirtualKeyDialog({
  open,
  onOpenChange,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  onSuccess: () => void
}) {
  const { i18n } = useLingui()
  const [name, setName] = useState("")
  const [priority, setPriority] = useState("")
  const [key, setKey] = useState("")

  const mutation = useMutation({
    mutationFn: createVirtualKey,
    onSuccess: ({ message }) => {
      toast.add({ title: message, type: "success" })
      onOpenChange(false)
      onSuccess()
    },
  })

  const parsedPriority = parsePriority(priority)
  const canSubmit =
    name !== "" && parsedPriority !== null && !mutation.isPending

  function handleSubmit() {
    if (parsedPriority === null) {
      return
    }
    const values = { name, priority: parsedPriority }
    mutation.mutate(key === "" ? values : { ...values, key })
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>
            <Trans>New virtual key</Trans>
          </DialogTitle>
        </DialogHeader>
        <FieldGroup className="gap-4 pt-4">
          <Field>
            <FieldLabel htmlFor="virtual-key-name" required>
              <Trans>Name</Trans>
            </FieldLabel>
            <Input
              id="virtual-key-name"
              maxLength={MAX_LENGTH}
              aria-required
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </Field>
          <PriorityField
            id="virtual-key-priority"
            value={priority}
            onChange={setPriority}
          />
          <Field>
            <FieldLabel htmlFor="virtual-key-key">
              <Trans>Key</Trans>
            </FieldLabel>
            <Input
              id="virtual-key-key"
              className="font-mono"
              maxLength={MAX_LENGTH}
              placeholder={i18n._(msg`Auto-generated when left empty`)}
              value={key}
              onChange={(e) => setKey(e.target.value)}
            />
          </Field>
        </FieldGroup>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Cancel</Trans>
          </Button>
          <Button disabled={!canSubmit} onClick={handleSubmit}>
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            <Trans>Create</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

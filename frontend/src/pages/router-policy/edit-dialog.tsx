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
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import {
  updateRouterPolicy,
  type RouterPolicyData,
  type RouterPolicyUpdateInput,
} from "./api.ts"
import {
  ROUTER_POLICY_DIALOG_CLASS,
  RouterPolicyFields,
  draftToUpdateInput,
  type RouterPolicyDraft,
} from "./fields.tsx"

/**
 * Edit-router-policy dialog. The parent remounts it (key) on every open, which
 * seeds the draft; only changed fields are submitted and failures are toasted
 * by `apiRequest`.
 */
export function EditRouterPolicyDialog({
  open,
  onOpenChange,
  policy,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  policy: RouterPolicyData
  onSuccess: (updated: RouterPolicyData) => void
}) {
  const [draft, setDraft] = useState<RouterPolicyDraft>({
    name: policy.name,
    priority: String(policy.priority),
    condition: policy.condition,
    policy: policy.policy,
    continue: policy.continue,
  })

  const mutation = useMutation({
    mutationFn: (values: RouterPolicyUpdateInput) =>
      updateRouterPolicy(policy.id, values),
    onSuccess: ({ message, data }) => {
      toast.add({ title: message, type: "success" })
      onOpenChange(false)
      onSuccess(data)
    },
  })

  const values = draftToUpdateInput(draft, policy)
  const canSave = values !== null && !mutation.isPending

  function handleSubmit() {
    if (!canSave || values === null) {
      return
    }
    mutation.mutate(values)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className={ROUTER_POLICY_DIALOG_CLASS}>
        <DialogHeader>
          <DialogTitle>
            <Trans>Edit router policy</Trans>
          </DialogTitle>
        </DialogHeader>
        <RouterPolicyFields
          draft={draft}
          onChange={(patch) => setDraft((prev) => ({ ...prev, ...patch }))}
        />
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

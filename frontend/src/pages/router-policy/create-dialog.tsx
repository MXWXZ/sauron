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
import { createRouterPolicy, DEFAULT_CONVERSION } from "./api.ts"
import {
  ROUTER_POLICY_DIALOG_CLASS,
  RouterPolicyFields,
  draftToCreateInput,
  type RouterPolicyDraft,
} from "./fields.tsx"

const EMPTY_DRAFT: RouterPolicyDraft = {
  name: "",
  priority: "",
  modelSchema: {},
  modelSchemaDirty: false,
  condition: "true",
  policy: '"reject"',
  conversion: DEFAULT_CONVERSION,
}

/**
 * Create-router-policy dialog. The parent remounts it (key) on every open so
 * the fields reset to `initialDraft` (or the defaults); failures are toasted
 * by `apiRequest`.
 */
export function CreateRouterPolicyDialog({
  open,
  onOpenChange,
  onSuccess,
  initialDraft,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  onSuccess: () => void
  /** Prefilled draft, e.g. when cloning; defaults to the create defaults. */
  initialDraft?: RouterPolicyDraft
}) {
  const [draft, setDraft] = useState<RouterPolicyDraft>(
    initialDraft ?? EMPTY_DRAFT
  )

  const mutation = useMutation({
    mutationFn: createRouterPolicy,
    onSuccess: ({ message }) => {
      toast.add({ title: message, type: "success" })
      onOpenChange(false)
      onSuccess()
    },
  })

  const values = draftToCreateInput(draft)
  const canSubmit = values !== null && !mutation.isPending

  function handleSubmit() {
    if (!canSubmit || values === null) {
      return
    }
    mutation.mutate(values)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className={ROUTER_POLICY_DIALOG_CLASS}>
        <DialogHeader>
          <DialogTitle>
            <Trans>New router policy</Trans>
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
          <Button disabled={!canSubmit} onClick={handleSubmit}>
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            <Trans>Create</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

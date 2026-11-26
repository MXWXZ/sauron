import { Trans } from "@lingui/react/macro"
import { useMutation, useQuery } from "@tanstack/react-query"
import { useEffect, useState } from "react"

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
  routerPolicyDetailQuery,
  updateRouterPolicy,
  type RouterPolicyData,
  type RouterPolicyListItem,
  type RouterPolicyUpdateInput,
} from "./api.ts"
import {
  ROUTER_POLICY_DIALOG_CLASS,
  RouterPolicyFields,
  draftToUpdateInput,
  type RouterPolicyDraft,
} from "./fields.tsx"

/**
 * Edit-router-policy dialog. The parent remounts it (key) on every open. The
 * list row only carries model ids, so the dialog fetches the detail first to
 * seed the model schema. All fields are prefilled; only changed fields are
 * submitted and failures are toasted by `apiRequest`.
 */
export function EditRouterPolicyDialog({
  open,
  onOpenChange,
  policy,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  policy: RouterPolicyListItem
  onSuccess: (updated: RouterPolicyData) => void
}) {
  const { data, isError } = useQuery({
    ...routerPolicyDetailQuery(policy.id),
    enabled: open,
  })

  useEffect(() => {
    if (isError) {
      onOpenChange(false)
    }
  }, [isError, onOpenChange])

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className={ROUTER_POLICY_DIALOG_CLASS}>
        <DialogHeader>
          <DialogTitle>
            <Trans>Edit router policy</Trans>
          </DialogTitle>
        </DialogHeader>
        {data ? (
          <EditRouterPolicyForm
            policy={data}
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

function EditRouterPolicyForm({
  policy,
  onClose,
  onSuccess,
}: {
  policy: RouterPolicyData
  onClose: () => void
  onSuccess: (updated: RouterPolicyData) => void
}) {
  const [draft, setDraft] = useState<RouterPolicyDraft>({
    name: policy.name,
    priority: String(policy.priority),
    modelSchema: policy.model_schema,
    modelSchemaDirty: false,
    condition: policy.condition,
    policy: policy.policy,
    conversion: policy.conversion,
  })

  const mutation = useMutation({
    mutationFn: (values: RouterPolicyUpdateInput) =>
      updateRouterPolicy(policy.id, values),
    onSuccess: ({ message, data }) => {
      toast.add({ title: message, type: "success" })
      onClose()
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
    <>
      <RouterPolicyFields
        draft={draft}
        onChange={(patch) => setDraft((prev) => ({ ...prev, ...patch }))}
      />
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

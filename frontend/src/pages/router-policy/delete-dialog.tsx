import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react/macro"
import { useMutation } from "@tanstack/react-query"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import { toast } from "@/components/ui/toast"
import { deleteRouterPolicy, type RouterPolicyListItem } from "./api.ts"

/** Delete-router-policy confirmation dialog. */
export function DeleteRouterPolicyDialog({
  open,
  onOpenChange,
  policy,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  policy: RouterPolicyListItem
  onSuccess: () => void
}) {
  const { i18n, t } = useLingui()

  const mutation = useMutation({
    mutationFn: () => deleteRouterPolicy(policy.id),
    onSuccess: () => {
      // The 204 response carries no message, so confirm locally.
      toast.add({ title: i18n._(msg`Deleted`), type: "success" })
      onOpenChange(false)
      onSuccess()
    },
  })

  return (
    <ConfirmDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t`Delete router policy`}
      description={t`Are you sure you want to delete the router policy "${policy.name}"? This action cannot be undone.`}
      confirmLabel={t`Delete`}
      loading={mutation.isPending}
      onConfirm={() => mutation.mutate()}
    />
  )
}

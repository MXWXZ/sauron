import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react/macro"
import { useMutation } from "@tanstack/react-query"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import { toast } from "@/components/ui/toast"
import { deleteUpstreamLlm, type UpstreamLlmListItem } from "./api.ts"

/** Delete-upstream-LLM confirmation dialog. */
export function DeleteUpstreamLlmDialog({
  open,
  onOpenChange,
  llm,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  llm: UpstreamLlmListItem
  onSuccess: () => void
}) {
  const { i18n, t } = useLingui()

  const mutation = useMutation({
    mutationFn: () => deleteUpstreamLlm(llm.id),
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
      title={t`Delete upstream LLM`}
      description={t`Are you sure you want to delete the upstream LLM "${llm.name}"? This action cannot be undone.`}
      confirmLabel={t`Delete`}
      loading={mutation.isPending}
      onConfirm={() => mutation.mutate()}
    />
  )
}

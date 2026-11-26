import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react/macro"
import { useMutation } from "@tanstack/react-query"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import { toast } from "@/components/ui/toast"
import { deleteUpstreamMcps } from "./api.ts"

/** Batch-delete confirmation dialog. */
export function BatchDeleteUpstreamMcpsDialog({
  open,
  onOpenChange,
  ids,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  ids: string[]
  onSuccess: (ids: string[]) => void
}) {
  const { i18n, t } = useLingui()

  const mutation = useMutation({
    mutationFn: deleteUpstreamMcps,
    onSuccess: (_data, ids) => {
      // The 204 response carries no message, so confirm locally.
      toast.add({ title: i18n._(msg`Upstream MCPs deleted`), type: "success" })
      onOpenChange(false)
      onSuccess(ids)
    },
  })

  return (
    <ConfirmDialog
      open={open}
      onOpenChange={onOpenChange}
      title={t`Delete selected upstream MCPs`}
      description={t`Deleting ${ids.length} upstream MCPs takes effect immediately.`}
      confirmLabel={t`Delete`}
      loading={mutation.isPending}
      onConfirm={() => mutation.mutate(ids)}
    />
  )
}

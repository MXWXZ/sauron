import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react/macro"
import { useMutation } from "@tanstack/react-query"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import { toast } from "@/components/ui/toast"
import { deleteUpstreamMcp, type UpstreamMcpListItem } from "./api.ts"

/** Delete-upstream-MCP confirmation dialog. */
export function DeleteUpstreamMcpDialog({
  open,
  onOpenChange,
  mcp,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  mcp: UpstreamMcpListItem
  onSuccess: () => void
}) {
  const { i18n, t } = useLingui()

  const mutation = useMutation({
    mutationFn: () => deleteUpstreamMcp(mcp.id),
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
      title={t`Delete upstream MCP`}
      description={t`Are you sure you want to delete the upstream MCP "${mcp.name}"? This action cannot be undone.`}
      confirmLabel={t`Delete`}
      loading={mutation.isPending}
      onConfirm={() => mutation.mutate()}
    />
  )
}

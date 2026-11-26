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
  updateUpstreamMcp,
  upstreamMcpDetailQuery,
  type UpstreamMcpData,
  type UpstreamMcpListItem,
  type UpstreamMcpUpdateInput,
} from "./api.ts"
import {
  UPSTREAM_MCP_DIALOG_CLASS,
  McpFields,
  cloneDraft,
  draftToUpdateInput,
  type McpDraft,
} from "./fields.tsx"

/**
 * Edit-upstream-MCP dialog: fetches the detail to seed every field, then
 * submits only changed fields. A URL/header change clears the tool list, so
 * the user has to refetch it before saving.
 */
export function EditUpstreamMcpDialog({
  open,
  onOpenChange,
  mcp,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  mcp: UpstreamMcpListItem
  onSuccess: (updated: UpstreamMcpData) => void
}) {
  const { data, isError } = useQuery({
    ...upstreamMcpDetailQuery(mcp.id),
    enabled: open,
  })

  useEffect(() => {
    if (isError) {
      onOpenChange(false)
    }
  }, [isError, onOpenChange])

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className={UPSTREAM_MCP_DIALOG_CLASS}>
        <DialogHeader>
          <DialogTitle>
            <Trans>Edit upstream MCP</Trans>
          </DialogTitle>
        </DialogHeader>
        {data ? (
          <EditUpstreamMcpForm
            mcp={data}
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

function EditUpstreamMcpForm({
  mcp,
  onClose,
  onSuccess,
}: {
  mcp: UpstreamMcpData
  onClose: () => void
  onSuccess: (updated: UpstreamMcpData) => void
}) {
  const [draft, setDraft] = useState<McpDraft>(() => ({
    ...cloneDraft(mcp),
    name: mcp.name,
  }))

  const mutation = useMutation({
    mutationFn: (values: UpstreamMcpUpdateInput) =>
      updateUpstreamMcp(mcp.id, values),
    onSuccess: ({ message, data }) => {
      toast.add({ title: message, type: "success" })
      onClose()
      onSuccess(data)
    },
  })

  const values = draftToUpdateInput(draft, mcp)
  const canSave = values !== null && !mutation.isPending

  function handleSubmit() {
    if (!canSave || values === null) {
      return
    }
    mutation.mutate(values)
  }

  return (
    <>
      <McpFields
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

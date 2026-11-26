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
import { createUpstreamMcp } from "./api.ts"
import {
  DEFAULT_IDLE_TIMEOUT,
  DEFAULT_TIMEOUT,
  UPSTREAM_MCP_DIALOG_CLASS,
  McpFields,
  draftToCreateInput,
  type McpDraft,
} from "./fields.tsx"

const EMPTY_DRAFT: McpDraft = {
  name: "",
  url: "",
  headers: [],
  idleTimeout: String(DEFAULT_IDLE_TIMEOUT),
  timeout: String(DEFAULT_TIMEOUT),
  tools: {},
  toolsReady: false,
  toolsDirty: false,
}

/**
 * Create-upstream-MCP dialog. The parent remounts it (key) on every open so
 * the fields reset to `initialDraft` (or an empty form); failures are toasted
 * by `apiRequest`.
 */
export function CreateUpstreamMcpDialog({
  open,
  onOpenChange,
  onSuccess,
  initialDraft,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  onSuccess: () => void
  /** Prefilled draft, e.g. when cloning; defaults to an empty form. */
  initialDraft?: McpDraft
}) {
  const [draft, setDraft] = useState<McpDraft>(initialDraft ?? EMPTY_DRAFT)

  const mutation = useMutation({
    mutationFn: createUpstreamMcp,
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
      <DialogContent className={UPSTREAM_MCP_DIALOG_CLASS}>
        <DialogHeader>
          <DialogTitle>
            <Trans>New upstream MCP</Trans>
          </DialogTitle>
        </DialogHeader>
        <McpFields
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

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
import { createUpstreamLlm } from "./api.ts"
import { quotaDraftFromApi } from "@/lib/quota.ts"
import {
  DEFAULT_IDLE_TIMEOUT,
  DEFAULT_MAX_CONCURRENCY,
  DEFAULT_MAX_COOLDOWN,
  DEFAULT_MAX_RETRY,
  DEFAULT_TIMEOUT,
  UPSTREAM_LLM_DIALOG_CLASS,
  UpstreamLlmFields,
  draftToCreateInput,
  type UpstreamLlmDraft,
} from "./fields.tsx"

const EMPTY_DRAFT: UpstreamLlmDraft = {
  name: "",
  endpoints: [],
  modelEndpoints: {},
  modelSchema: {},
  modelSchemaDirty: false,
  openaiBase: "",
  anthropicBase: "",
  apiKey: "",
  idleTimeout: String(DEFAULT_IDLE_TIMEOUT),
  timeout: String(DEFAULT_TIMEOUT),
  maxRetry: String(DEFAULT_MAX_RETRY),
  maxCooldown: String(DEFAULT_MAX_COOLDOWN),
  maxConcurrency: String(DEFAULT_MAX_CONCURRENCY),
  pricing: {},
  quota: quotaDraftFromApi(null),
}

/**
 * Create-upstream-LLM dialog. The parent remounts it (key) on every open so
 * the fields reset to `initialDraft` (or an empty form); failures are toasted
 * by `apiRequest`.
 */
export function CreateUpstreamLlmDialog({
  open,
  onOpenChange,
  onSuccess,
  initialDraft,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  onSuccess: () => void
  /** Prefilled draft, e.g. when cloning; defaults to an empty form. */
  initialDraft?: UpstreamLlmDraft
}) {
  const [draft, setDraft] = useState<UpstreamLlmDraft>(
    initialDraft ?? EMPTY_DRAFT
  )

  const mutation = useMutation({
    mutationFn: createUpstreamLlm,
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
      <DialogContent className={UPSTREAM_LLM_DIALOG_CLASS}>
        <DialogHeader>
          <DialogTitle>
            <Trans>New upstream LLM</Trans>
          </DialogTitle>
        </DialogHeader>
        <UpstreamLlmFields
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

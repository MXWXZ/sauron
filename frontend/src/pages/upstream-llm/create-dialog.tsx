import { Plural, Trans } from "@lingui/react/macro"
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
import { quotaDraftFromApi } from "@/lib/quota.ts"
import {
  createUpstreamLlm,
  createUpstreamLlmsBatch,
  type UpstreamLlmBatchCreateInput,
  type UpstreamLlmCreateInput,
} from "./api.ts"
import { BatchCreateField } from "./batch-create-field.tsx"
import type { BatchCreateItem } from "./batch-create.ts"
import {
  DEFAULT_IDLE_TIMEOUT,
  DEFAULT_MAX_CONCURRENCY,
  DEFAULT_MAX_COOLDOWN,
  DEFAULT_MAX_RETRY,
  DEFAULT_TIMEOUT,
  UPSTREAM_LLM_DIALOG_CLASS,
  UpstreamLlmFields,
  draftToBatchCreateInput,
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

type CreatePayload =
  | { batch: false; values: UpstreamLlmCreateInput }
  | { batch: true; values: UpstreamLlmBatchCreateInput }

/** Rows switch the create to a batch; no rows keep the single flow. */
function buildCreatePayload(
  draft: UpstreamLlmDraft,
  items: BatchCreateItem[]
): CreatePayload | null {
  if (items.length > 0) {
    const values = draftToBatchCreateInput(draft, items)
    return values === null ? null : { batch: true, values }
  }
  const values = draftToCreateInput(draft)
  return values === null ? null : { batch: false, values }
}

/**
 * Create-upstream-LLM dialog. The parent remounts it (key) on every open so
 * the fields reset to `initialDraft` (or an empty form); failures are toasted
 * by `apiRequest`. Batch mode keeps the shared template and collects one
 * name/API-key row per upstream.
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
  const [batchItems, setBatchItems] = useState<BatchCreateItem[]>([])
  /** Rows make the create a batch; no rows keep the single-upstream flow. */
  const batchMode = batchItems.length > 0

  const payload = buildCreatePayload(draft, batchItems)
  const mutation = useMutation({
    mutationFn: async (payload: CreatePayload): Promise<{ message: string }> =>
      payload.batch
        ? createUpstreamLlmsBatch(payload.values)
        : createUpstreamLlm(payload.values),
    onSuccess: ({ message }) => {
      toast.add({ title: message, type: "success" })
      onOpenChange(false)
      onSuccess()
    },
  })
  const canSubmit = payload !== null && !mutation.isPending

  function handleSubmit() {
    if (payload !== null) {
      mutation.mutate(payload)
    }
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
          showIdentity={!batchMode}
          batchTabContent={
            <div className="flex flex-col gap-3">
              <BatchCreateField
                items={batchItems}
                onChange={setBatchItems}
                firstItem={{ name: draft.name, apiKey: draft.apiKey }}
              />
              <p className="text-xs text-muted-foreground">
                <Trans>
                  One row per upstream creates them in a batch; every row shares
                  the settings from Basic info, Pricing and Quota.
                </Trans>
              </p>
            </div>
          }
          autoFetchApiKey={batchItems[0]?.apiKey}
        />
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Cancel</Trans>
          </Button>
          <Button disabled={!canSubmit} onClick={handleSubmit}>
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            {batchMode ? (
              <Plural
                value={batchItems.length}
                one="Create # upstream"
                other="Create # upstreams"
              />
            ) : (
              <Trans>Create</Trans>
            )}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

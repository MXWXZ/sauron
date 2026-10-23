import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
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
import {
  updateUpstreamLlm,
  type UpstreamLlmData,
  type UpstreamLlmUpdateInput,
} from "./api.ts"
import {
  UpstreamLlmFields,
  draftToUpdateInput,
  type UpstreamLlmDraft,
} from "./fields.tsx"

/**
 * Edit-upstream-LLM dialog. The parent remounts it (key) on every open, which
 * seeds the draft; only changed fields are submitted, the API key is never
 * prefilled (empty means unchanged), and failures are toasted by
 * `apiRequest`.
 */
export function EditUpstreamLlmDialog({
  open,
  onOpenChange,
  llm,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  llm: UpstreamLlmData
  onSuccess: (updated: UpstreamLlmData) => void
}) {
  const { i18n } = useLingui()
  const [draft, setDraft] = useState<UpstreamLlmDraft>({
    name: llm.name,
    provider: llm.provider,
    model: llm.model,
    baseUrl: llm.base_url,
    apiKey: "",
    maxConcurrent:
      llm.max_concurrent === null ? "" : String(llm.max_concurrent),
  })

  const mutation = useMutation({
    mutationFn: (values: UpstreamLlmUpdateInput) =>
      updateUpstreamLlm(llm.id, values),
    onSuccess: ({ message, data }) => {
      toast.add({ title: message, type: "success" })
      onOpenChange(false)
      onSuccess(data)
    },
  })

  const values = draftToUpdateInput(draft, llm)
  const canSave = values !== null && !mutation.isPending

  function handleSubmit() {
    if (!canSave || values === null) {
      return
    }
    mutation.mutate(values)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-md">
        <DialogHeader>
          <DialogTitle>
            <Trans>Edit upstream LLM</Trans>
          </DialogTitle>
        </DialogHeader>
        <UpstreamLlmFields
          draft={draft}
          onChange={(patch) => setDraft((prev) => ({ ...prev, ...patch }))}
          apiKeyPlaceholder={i18n._(msg`Leave empty to keep unchanged`)}
          storedApiKey={llm.api_key}
        />
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Cancel</Trans>
          </Button>
          <Button disabled={!canSave} onClick={handleSubmit}>
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            <Trans>Save</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

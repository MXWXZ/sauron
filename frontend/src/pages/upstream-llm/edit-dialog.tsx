import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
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
  updateUpstreamLlm,
  upstreamLlmDetailQuery,
  type UpstreamLlmData,
  type UpstreamLlmListItem,
  type UpstreamLlmUpdateInput,
} from "./api.ts"
import {
  UpstreamLlmFields,
  draftToUpdateInput,
  type UpstreamLlmDraft,
} from "./fields.tsx"

/**
 * Edit-upstream-LLM dialog. The parent remounts it (key) on every open. The
 * list row only carries model ids, so the dialog fetches the detail first to
 * seed the model schema, base URL and API key. Only changed fields are
 * submitted, and the API key is never prefilled (empty means unchanged);
 * failures are toasted by `apiRequest`.
 */
export function EditUpstreamLlmDialog({
  open,
  onOpenChange,
  llm,
  onSuccess,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  llm: UpstreamLlmListItem
  onSuccess: (updated: UpstreamLlmData) => void
}) {
  const { data, isError } = useQuery({
    ...upstreamLlmDetailQuery(llm.id),
    enabled: open,
  })

  useEffect(() => {
    if (isError) {
      onOpenChange(false)
    }
  }, [isError, onOpenChange])

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-md">
        <DialogHeader>
          <DialogTitle>
            <Trans>Edit upstream LLM</Trans>
          </DialogTitle>
        </DialogHeader>
        {data ? (
          <EditUpstreamLlmForm
            llm={data}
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

function EditUpstreamLlmForm({
  llm,
  onClose,
  onSuccess,
}: {
  llm: UpstreamLlmData
  onClose: () => void
  onSuccess: (updated: UpstreamLlmData) => void
}) {
  const { i18n } = useLingui()
  const [draft, setDraft] = useState<UpstreamLlmDraft>({
    name: llm.name,
    provider: llm.provider,
    modelSchema: llm.model_schema,
    modelSchemaDirty: false,
    baseUrl: llm.base_url,
    apiKey: "",
  })

  const mutation = useMutation({
    mutationFn: (values: UpstreamLlmUpdateInput) =>
      updateUpstreamLlm(llm.id, values),
    onSuccess: ({ message, data }) => {
      toast.add({ title: message, type: "success" })
      onClose()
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
    <>
      <UpstreamLlmFields
        draft={draft}
        onChange={(patch) => setDraft((prev) => ({ ...prev, ...patch }))}
        apiKeyPlaceholder={i18n._(msg`Leave empty to keep unchanged`)}
        storedApiKey={llm.api_key}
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

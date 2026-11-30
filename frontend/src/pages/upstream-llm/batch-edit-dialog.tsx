import { Trans } from "@lingui/react/macro"
import { useMutation, useQuery } from "@tanstack/react-query"
import { useEffect, useState } from "react"

import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import {
  updateUpstreamLlmsBatch,
  upstreamLlmDetailQuery,
  type UpstreamLlmBatchUpdateInput,
  type UpstreamLlmData,
} from "./api.ts"
import {
  UPSTREAM_LLM_DIALOG_CLASS,
  UpstreamLlmFields,
  draftToBatchUpdateInput,
  editDraft,
  type UpstreamLlmDraft,
} from "./fields.tsx"

/**
 * Apply one shared patch to the selected upstreams. The first selected entry
 * supplies the template; names and API keys are never part of the patch.
 */
export function BatchEditUpstreamLlmDialog({
  ids,
  onClose,
  onSuccess,
}: {
  ids: string[]
  onClose: () => void
  /** Called after a successful update with the affected ids. */
  onSuccess: (ids: string[]) => void
}) {
  const templateId = ids[0]
  const { data, isError } = useQuery(upstreamLlmDetailQuery(templateId))

  useEffect(() => {
    if (isError) {
      onClose()
    }
  }, [isError, onClose])

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) {
          onClose()
        }
      }}
      disablePointerDismissal
    >
      <DialogContent className={UPSTREAM_LLM_DIALOG_CLASS}>
        <DialogHeader>
          <DialogTitle>
            <Trans>Batch edit upstream LLMs</Trans>
          </DialogTitle>
          <DialogDescription>
            {data ? (
              <Trans>
                Using {data.name} as the template; names and API keys are
                unchanged.
              </Trans>
            ) : null}
          </DialogDescription>
        </DialogHeader>
        {data ? (
          <BatchEditForm
            ids={ids}
            detail={data}
            onClose={onClose}
            onSuccess={onSuccess}
          />
        ) : isError ? null : (
          <div className="flex justify-center py-8">
            <Spinner />
          </div>
        )}
      </DialogContent>
    </Dialog>
  )
}

function BatchEditForm({
  ids,
  detail,
  onClose,
  onSuccess,
}: {
  ids: string[]
  detail: UpstreamLlmData
  onClose: () => void
  onSuccess: (ids: string[]) => void
}) {
  const [draft, setDraft] = useState<UpstreamLlmDraft>(() => editDraft(detail))
  const mutation = useMutation({
    mutationFn: (patch: UpstreamLlmBatchUpdateInput["patch"]) =>
      updateUpstreamLlmsBatch({ ids, patch }),
    onSuccess: ({ message }) => {
      toast.add({ title: message, type: "success" })
      onSuccess(ids)
      onClose()
    },
  })

  const patch = draftToBatchUpdateInput(draft, detail)
  const canSave = patch !== null && !mutation.isPending

  function handleSubmit() {
    if (!canSave) {
      return
    }
    mutation.mutate(patch)
  }

  return (
    <>
      <UpstreamLlmFields
        draft={draft}
        onChange={(next) => setDraft((prev) => ({ ...prev, ...next }))}
        showIdentity={false}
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

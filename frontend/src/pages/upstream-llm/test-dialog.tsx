import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { useMutation } from "@tanstack/react-query"
import { useId, useState } from "react"

import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  Field,
  FieldDescription,
  FieldGroup,
  FieldLabel,
} from "@/components/ui/field"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import {
  testFailureReason,
  testUpstreamLlm,
  type UpstreamLlmListItem,
} from "./api.ts"

/**
 * Test-upstream-LLM dialog: picks one of the upstream's model ids, then sends
 * the backend's probe prompt with it. The outcome is reported through
 * `onTested` (the failure reason, or `null` on success); on failure the dialog
 * stays open so another model can be tried. The parent remounts it on every
 * open so the selection resets to the first model.
 */
export function TestUpstreamLlmDialog({
  open,
  onOpenChange,
  llm,
  onTested,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  llm: UpstreamLlmListItem
  onTested: (lastError: string | null) => void
}) {
  const { i18n } = useLingui()
  const id = useId()
  const [model, setModel] = useState(llm.models[0] ?? "")

  const mutation = useMutation({
    // The loading toast turns into the result in place, then counts down.
    mutationFn: (model: string) =>
      toast.promise(testUpstreamLlm(llm.id, model), {
        loading: { title: i18n._(msg`LLM test in progress`) },
        success: { title: i18n._(msg`LLM test succeeded`) },
        error: (error: Error) => ({
          title: error.message,
          description: testFailureReason(error),
        }),
      }),
    onSuccess: () => {
      onTested(null)
      onOpenChange(false)
    },
    onError: (error) => {
      const reason = testFailureReason(error)
      if (reason !== undefined) {
        onTested(reason)
      }
    },
  })

  const canTest = model !== "" && !mutation.isPending

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            <Trans>Test upstream LLM</Trans>
          </DialogTitle>
        </DialogHeader>
        <FieldGroup className="py-4">
          <Field>
            <FieldLabel htmlFor={`${id}-model`} required>
              <Trans>Model</Trans>
            </FieldLabel>
            {llm.models.length > 0 ? (
              <Select
                value={model}
                onValueChange={(value) => {
                  if (value !== null) {
                    setModel(value)
                  }
                }}
              >
                <SelectTrigger
                  id={`${id}-model`}
                  className="w-full"
                  aria-required
                >
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {llm.models.map((item) => (
                    <SelectItem key={item} value={item}>
                      {item}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            ) : (
              <FieldDescription>
                <Trans>This upstream has no models.</Trans>
              </FieldDescription>
            )}
          </Field>
        </FieldGroup>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Cancel</Trans>
          </Button>
          <Button disabled={!canTest} onClick={() => mutation.mutate(model)}>
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            <Trans>Test</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

import { Trans } from "@lingui/react/macro"
import { useMutation } from "@tanstack/react-query"
import { CircleCheck, CircleX } from "lucide-react"
import { useId, useState } from "react"

import { FormRow } from "@/components/form-row.tsx"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { FieldDescription, FieldGroup } from "@/components/ui/field"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { Spinner } from "@/components/ui/spinner"
import {
  testFailureResults,
  testUpstreamLlm,
  type UpstreamLlmListItem,
  type UpstreamLlmTestResult,
} from "./api.ts"
import { EndpointBadge } from "./provider-badge.tsx"

/**
 * Test-upstream-LLM dialog: picks one of the upstream's model ids, then asks
 * the backend to test every declared endpoint with it. The per-endpoint
 * outcome (`[{ endpoint, error }]`) renders inside the dialog, which stays
 * open so another model can be tried; `onTested` refreshes the stored
 * `last_error` summary after every attempt, successful or not. The parent
 * remounts it on every open so the selection and results reset.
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
  /** Called after every attempted test with the tested upstream's id. */
  onTested: (id: string) => void
}) {
  const id = useId()
  const [model, setModel] = useState(llm.models[0] ?? "")
  const [results, setResults] = useState<UpstreamLlmTestResult[] | null>(null)
  /** Non-result failure, e.g. a network error, shown when no results came back. */
  const [failure, setFailure] = useState<string | null>(null)

  const mutation = useMutation({
    mutationFn: (model: string) => testUpstreamLlm(llm.id, model),
    onMutate: () => {
      setResults(null)
      setFailure(null)
    },
    onSuccess: ({ data }) => {
      setResults(data ?? [])
      onTested(llm.id)
    },
    onError: (error) => {
      const results = testFailureResults(error)
      setResults(results.length > 0 ? results : null)
      setFailure(results.length > 0 ? null : error.message)
      onTested(llm.id)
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
          <FormRow
            htmlFor={`${id}-model`}
            label={<Trans>Model</Trans>}
            required
          >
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
          </FormRow>
          {results !== null && (
            <div className="rounded-md border">
              <ul className="divide-y">
                {results.map((result) => (
                  <li
                    key={result.endpoint}
                    className="flex items-start gap-2 px-3 py-2 text-sm"
                  >
                    <EndpointBadge endpoint={result.endpoint} />
                    {result.error === null ? (
                      <>
                        <span className="ml-auto text-xs text-success">
                          <Trans>Passed</Trans>
                        </span>
                        <CircleCheck
                          aria-hidden
                          className="size-4 shrink-0 text-success"
                        />
                      </>
                    ) : (
                      <>
                        <span className="min-w-0 flex-1 text-right text-xs break-all text-destructive">
                          {result.error}
                        </span>
                        <CircleX
                          aria-hidden
                          className="size-4 shrink-0 text-destructive"
                        />
                      </>
                    )}
                  </li>
                ))}
              </ul>
            </div>
          )}
          {failure !== null && (
            <p className="text-sm break-all text-destructive">{failure}</p>
          )}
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

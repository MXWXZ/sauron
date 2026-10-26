import { Autocomplete } from "@base-ui/react/autocomplete"
import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { Sparkles } from "lucide-react"
import { useState } from "react"

import { Button } from "@/components/ui/button"
import { Field, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import { MAX_MODEL_LENGTH, type UpstreamLlmProvider } from "./api.ts"
import { fetchProviderModels } from "./models.ts"

/**
 * Model input with an "Auto-fetch" button: requests the form's Model URL
 * (`<baseUrl>/models` unless edited) from the provider in the browser, then
 * turns the input into a filtered dropdown of the returned ids. The typed
 * value is never discarded on failure.
 */
export function ModelField({
  id,
  value,
  onChange,
  provider,
  modelsUrl,
  apiKey,
}: {
  id: string
  value: string
  onChange: (value: string) => void
  provider: UpstreamLlmProvider
  /** URL queried by Auto-fetch. */
  modelsUrl: string
  apiKey: string
}) {
  const { i18n } = useLingui()
  const [models, setModels] = useState<string[]>([])
  const [fetching, setFetching] = useState(false)
  const [open, setOpen] = useState(false)
  const canFetch = modelsUrl.trim() !== "" && apiKey.trim() !== "" && !fetching

  async function handleFetch() {
    if (!canFetch) {
      return
    }
    setFetching(true)
    try {
      setModels(await fetchProviderModels(provider, modelsUrl, apiKey))
      setOpen(true)
    } catch {
      // Keep the input and any previously fetched suggestions untouched.
      toast.add({ title: i18n._(msg`Failed to fetch models`), type: "error" })
    } finally {
      setFetching(false)
    }
  }

  return (
    <Field>
      {/* The action sits on the label row, right-aligned. */}
      <div className="flex items-center justify-between gap-2">
        <FieldLabel htmlFor={id}>
          <Trans>Model</Trans>
        </FieldLabel>
        <Button
          type="button"
          variant="outline"
          size="sm"
          disabled={!canFetch}
          onClick={handleFetch}
        >
          {fetching ? <Spinner /> : <Sparkles />}
          <Trans>Auto-fetch</Trans>
        </Button>
      </div>
      <Autocomplete.Root
        items={models}
        value={value}
        onValueChange={onChange}
        open={open}
        onOpenChange={setOpen}
        openOnInputClick
        autoHighlight
      >
        <Autocomplete.Input
          id={id}
          maxLength={MAX_MODEL_LENGTH}
          render={<Input className="font-mono" />}
        />
        {models.length > 0 && (
          <Autocomplete.Portal>
            <Autocomplete.Positioner
              side="bottom"
              sideOffset={4}
              align="start"
              // Keep the list below the input instead of flipping upward.
              collisionAvoidance={{ side: "shift", fallbackAxisSide: "none" }}
              className="isolate z-50"
            >
              <Autocomplete.Popup className="max-h-(--available-height) w-(--anchor-width) min-w-36 origin-(--transform-origin) overflow-x-hidden overflow-y-auto rounded-lg bg-popover p-1 text-popover-foreground shadow-md ring-1 ring-foreground/10 duration-100 data-empty:hidden data-[side=bottom]:slide-in-from-top-2 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95">
                <Autocomplete.List>
                  {(model: string) => (
                    <Autocomplete.Item
                      key={model}
                      value={model}
                      className="cursor-default truncate rounded-md px-2 py-1.5 text-sm outline-hidden select-none data-highlighted:bg-accent data-highlighted:text-accent-foreground"
                    >
                      {model}
                    </Autocomplete.Item>
                  )}
                </Autocomplete.List>
              </Autocomplete.Popup>
            </Autocomplete.Positioner>
          </Autocomplete.Portal>
        )}
      </Autocomplete.Root>
    </Field>
  )
}

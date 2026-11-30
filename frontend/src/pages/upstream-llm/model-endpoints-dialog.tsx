import { Radio } from "@base-ui/react/radio"
import { RadioGroup } from "@base-ui/react/radio-group"
import { Trans, useLingui } from "@lingui/react/macro"
import { useState } from "react"

import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { FieldError } from "@/components/ui/field"
import type { UpstreamLlmEndpoint } from "./api.ts"
import { EndpointsSelect } from "./endpoints-field.tsx"
import { EndpointBadges } from "./provider-badge.tsx"

type EndpointMode = "default" | "custom"

const RADIO_CLASS =
  "mt-0.5 flex size-4 shrink-0 items-center justify-center rounded-full border border-input outline-none transition-colors focus-visible:border-ring focus-visible:ring-3 focus-visible:ring-ring/50 data-checked:border-primary dark:bg-input/30"

const OPTION_CLASS =
  "flex flex-col gap-2 rounded-lg border p-3 has-data-checked:border-primary/30 has-data-checked:bg-primary/5"

/**
 * Per-model endpoint override: either inherit the upstream's default endpoints
 * or declare a custom list. An empty custom list is not saveable.
 */
export function ModelEndpointsDialog({
  open,
  onOpenChange,
  model,
  defaultEndpoints,
  value,
  onSave,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  model: string
  /** Upstream-level endpoints shown by the default option. */
  defaultEndpoints: UpstreamLlmEndpoint[]
  /** Current override; `null` inherits the default endpoints. */
  value: UpstreamLlmEndpoint[] | null
  onSave: (endpoints: UpstreamLlmEndpoint[] | null) => void
}) {
  const { t } = useLingui()
  const [mode, setMode] = useState<EndpointMode>(
    value === null ? "default" : "custom"
  )
  const [selected, setSelected] = useState<UpstreamLlmEndpoint[]>(
    value ?? defaultEndpoints
  )
  const canSave = mode === "default" || selected.length > 0

  function handleSave() {
    if (!canSave) {
      return
    }
    onSave(mode === "default" ? null : selected)
    onOpenChange(false)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>
            <Trans>Model endpoints</Trans>
          </DialogTitle>
          <DialogDescription className="font-mono break-all">
            {model}
          </DialogDescription>
        </DialogHeader>
        <RadioGroup
          value={mode}
          onValueChange={(next) => setMode(next as EndpointMode)}
          aria-label={t`Model endpoints`}
          className="flex flex-col gap-3 py-2"
        >
          <div className={OPTION_CLASS}>
            <label className="flex cursor-pointer items-start gap-2">
              <Radio.Root value="default" className={RADIO_CLASS}>
                <Radio.Indicator className="size-2 rounded-full bg-primary" />
              </Radio.Root>
              <span className="flex min-w-0 flex-col gap-1.5">
                <span className="text-sm font-medium">
                  <Trans>Use default endpoints</Trans>
                </span>
                {defaultEndpoints.length === 0 ? (
                  <span className="text-xs text-muted-foreground">—</span>
                ) : (
                  <EndpointBadges
                    endpoints={defaultEndpoints}
                    className="items-center"
                  />
                )}
              </span>
            </label>
          </div>
          <div className={OPTION_CLASS}>
            <label className="flex cursor-pointer items-start gap-2">
              <Radio.Root value="custom" className={RADIO_CLASS}>
                <Radio.Indicator className="size-2 rounded-full bg-primary" />
              </Radio.Root>
              <span className="text-sm font-medium">
                <Trans>Custom endpoints</Trans>
              </span>
            </label>
            {mode === "custom" && (
              <div className="flex flex-col gap-1.5 pl-6">
                <EndpointsSelect
                  value={selected}
                  onChange={setSelected}
                  label={t`Custom endpoints`}
                />
                {selected.length === 0 && (
                  <FieldError className="text-xs">
                    <Trans>Select at least one endpoint.</Trans>
                  </FieldError>
                )}
              </div>
            )}
          </div>
        </RadioGroup>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Cancel</Trans>
          </Button>
          <Button disabled={!canSave} onClick={handleSave}>
            <Trans>Save</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

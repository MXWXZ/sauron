import { Trans } from "@lingui/react/macro"

import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import type { UpstreamLlmEndpoint } from "./api.ts"
import { EndpointBadges } from "./provider-badge.tsx"

/** Read-only endpoints of one model: its override or the inherited default. */
export function ModelEndpointsViewDialog({
  open,
  onOpenChange,
  model,
  endpoints,
  overridden,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  model: string
  /** Effective endpoints: the override when present, otherwise the default. */
  endpoints: UpstreamLlmEndpoint[]
  /** Whether the model declares its own list instead of inheriting. */
  overridden: boolean
}) {
  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>
            <Trans>Model endpoints</Trans>
          </DialogTitle>
          <DialogDescription className="font-mono break-all">
            {model}
          </DialogDescription>
        </DialogHeader>
        <div className="flex flex-col gap-1.5 py-2">
          <span className="text-sm text-muted-foreground">
            {overridden ? (
              <Trans>Custom endpoints</Trans>
            ) : (
              <Trans>Use default endpoints</Trans>
            )}
          </span>
          {endpoints.length === 0 ? (
            <span className="text-muted-foreground">—</span>
          ) : (
            <EndpointBadges endpoints={endpoints} className="items-center" />
          )}
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Close</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

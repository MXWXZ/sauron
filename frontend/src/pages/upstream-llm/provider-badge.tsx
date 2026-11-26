import { useLingui } from "@lingui/react/macro"
import { X } from "lucide-react"
import { memo } from "react"

import type { MultiSelectFilterOption } from "@/components/multi-select-filter.tsx"
import { Badge } from "@/components/ui/badge"
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import { cn } from "@/lib/utils"
import {
  ENDPOINTS,
  ENDPOINT_LABELS,
  PROVIDERS,
  PROVIDER_LABELS,
  endpointProvider,
  type EndpointProvider,
  type UpstreamLlmEndpoint,
} from "./api.ts"

/** Provider colors, shared by the provider cell, detail dialog and filter. */
export const PROVIDER_BADGE_VARIANTS: Record<
  EndpointProvider,
  "green" | "orange"
> = {
  openai: "green",
  anthropic: "orange",
}

/** Badge color of one endpoint, derived from its protocol. */
function endpointBadgeVariant(endpoint: UpstreamLlmEndpoint) {
  return PROVIDER_BADGE_VARIANTS[endpointProvider(endpoint)]
}

/**
 * Endpoint badge: the compact endpoint label colored by its protocol; the
 * full endpoint id (`openai.chat_completions` / `openai.responses` /
 * `anthropic.messages`) shows in a tooltip. A null endpoint renders a muted dash; `onRemove` adds a remove
 * button inside the badge (the upstream form's chip).
 */
export function EndpointBadge({
  endpoint,
  onRemove,
}: {
  endpoint: UpstreamLlmEndpoint | null
  /** When provided, renders a remove button inside the badge. */
  onRemove?: () => void
}) {
  const { t } = useLingui()
  if (endpoint === null) {
    return <span className="text-muted-foreground">—</span>
  }
  return (
    <Tooltip>
      <TooltipTrigger
        render={
          <Badge
            variant={endpointBadgeVariant(endpoint)}
            className={onRemove ? "gap-1 pr-1" : undefined}
          />
        }
      >
        {ENDPOINT_LABELS[endpoint]}
        {onRemove && (
          <button
            type="button"
            className="rounded-full p-0.5 hover:bg-foreground/10"
            aria-label={t`Remove endpoint`}
            onMouseDown={(event) => event.stopPropagation()}
            onClick={(event) => {
              event.stopPropagation()
              onRemove()
            }}
          >
            <X className="size-3" />
          </button>
        )}
      </TooltipTrigger>
      <TooltipContent className="max-w-md">{endpoint}</TooltipContent>
    </Tooltip>
  )
}

/** Endpoint filter options shared by the upstream list and request-log filters. */
export const ENDPOINT_FILTER_OPTIONS: MultiSelectFilterOption<UpstreamLlmEndpoint>[] =
  ENDPOINTS.map((endpoint) => ({
    value: endpoint,
    label: ENDPOINT_LABELS[endpoint],
    badgeVariant: endpointBadgeVariant(endpoint),
  }))

/**
 * One provider badge per protocol declared by `endpoints`, in display order;
 * hovering a badge lists the full endpoint ids that protocol serves.
 * Memoized: list rows re-render on every search keystroke while the cached
 * `endpoints` array keeps its identity.
 */
export const ProviderBadges = memo(function ProviderBadges({
  endpoints,
  className,
}: {
  endpoints: readonly UpstreamLlmEndpoint[]
  className?: string
}) {
  const providers = PROVIDERS.filter((provider) =>
    endpoints.some((endpoint) => endpointProvider(endpoint) === provider)
  )
  return (
    <span className={cn("inline-flex flex-wrap items-center gap-1", className)}>
      {providers.map((provider) => (
        <Tooltip key={provider}>
          <TooltipTrigger
            render={<Badge variant={PROVIDER_BADGE_VARIANTS[provider]} />}
          >
            {PROVIDER_LABELS[provider]}
          </TooltipTrigger>
          <TooltipContent className="max-w-md">
            <span className="flex flex-col items-start gap-1">
              {endpoints
                .filter((endpoint) => endpointProvider(endpoint) === provider)
                .map((endpoint) => (
                  <span key={endpoint}>{endpoint}</span>
                ))}
            </span>
          </TooltipContent>
        </Tooltip>
      ))}
    </span>
  )
})

import { Badge } from "@/components/ui/badge"
import { PROVIDER_LABELS, type UpstreamLlmProvider } from "./api.ts"

/** Provider colors, shared by the provider cell, detail dialog and filter. */
export const PROVIDER_BADGE_VARIANTS: Record<
  UpstreamLlmProvider,
  "green" | "orange"
> = {
  openai: "green",
  anthropic: "orange",
}

export function ProviderBadge({ provider }: { provider: UpstreamLlmProvider }) {
  return (
    <Badge variant={PROVIDER_BADGE_VARIANTS[provider]}>
      {PROVIDER_LABELS[provider]}
    </Badge>
  )
}

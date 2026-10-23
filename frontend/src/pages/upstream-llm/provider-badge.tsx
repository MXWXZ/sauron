import { Badge } from "@/components/ui/badge"
import { PROVIDER_LABELS, type UpstreamLlmProvider } from "./api.ts"

/** Color-coded provider label, shared by the list and the detail dialog. */
const PROVIDER_VARIANTS: Record<UpstreamLlmProvider, "green" | "orange"> = {
  openai: "green",
  anthropic: "orange",
}

export function ProviderBadge({ provider }: { provider: UpstreamLlmProvider }) {
  return (
    <Badge variant={PROVIDER_VARIANTS[provider]}>
      {PROVIDER_LABELS[provider]}
    </Badge>
  )
}

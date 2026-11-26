import type { BadgeVariant } from "@/components/ui/badge"

/** Status code tag color by class: 2xx green, 3xx blue, 4xx orange, 5xx red. */
const STATUS_CODE_TONES: Record<number, BadgeVariant> = {
  2: "green",
  3: "blue",
  4: "orange",
  5: "destructive",
}

export function statusCodeVariant(code: number): BadgeVariant {
  return STATUS_CODE_TONES[Math.floor(code / 100)] ?? "gray"
}

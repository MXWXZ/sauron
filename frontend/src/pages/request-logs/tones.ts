import type { BadgeVariant } from "@/components/ui/badge"
import type { UpstreamLlmProvider } from "../upstream-llm/api.ts"
import { PROVIDER_BADGE_VARIANTS } from "../upstream-llm/provider-badge.tsx"
import type { RequestLogStatus } from "./api.ts"

/** Badge color of each lifecycle state. */
export const STATUS_TONES: Record<RequestLogStatus, BadgeVariant> = {
  created: "gray",
  queued: "orange",
  awaked: "amber",
  sent: "blue",
  outputting: "violet",
  completed: "green",
}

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

/** Provider color derived from a path segment, falling back to gray. */
export function providerTone(provider: string): BadgeVariant {
  return PROVIDER_BADGE_VARIANTS[provider as UpstreamLlmProvider] ?? "gray"
}

/** HTTP method tag colors. */
const METHOD_TONES: Record<string, BadgeVariant> = {
  GET: "blue",
  POST: "green",
  PUT: "orange",
  PATCH: "violet",
  DELETE: "destructive",
}

export function methodTone(method: string): BadgeVariant {
  return METHOD_TONES[method.toUpperCase()] ?? "gray"
}

/** Token split colors, shared by the list row and the detail usage bar. */
export const TOKEN_BARS = {
  input: "bg-blue-500",
  cached: "bg-orange-500",
  output: "bg-violet-500",
} as const

/** Text colors of the token breakdown, matching the bar segments. */
export const TOKEN_TEXTS = {
  input: "text-blue-600 dark:text-blue-400",
  cached: "text-orange-600 dark:text-orange-400",
  output: "text-violet-600 dark:text-violet-400",
} as const

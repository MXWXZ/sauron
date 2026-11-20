import { parsePositiveInt } from "@/lib/parse-int.ts"

/** Default weight for a newly selected target. */
const DEFAULT_WEIGHT = "1"

/** Parse a `random` weight; a positive integer, or `null`. */
export function parseWeight(value: string) {
  return parsePositiveInt(value, Number.MAX_SAFE_INTEGER)
}

/** Weight of `target` as entered, defaulting to `DEFAULT_WEIGHT`. */
export function weightOf(weights: Record<string, string>, target: string) {
  return weights[target] ?? DEFAULT_WEIGHT
}

/** Keep weights for the surviving targets and default new ones to 1. */
export function pruneWeights(
  weights: Record<string, string>,
  targets: string[]
) {
  const next: Record<string, string> = {}
  for (const target of targets) {
    next[target] = weightOf(weights, target)
  }
  return next
}

import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react"
import { Eye, EyeOff } from "lucide-react"
import { useState } from "react"

import { RowAction } from "./row-action.tsx"

/** How many leading characters of the key stay visible while masked. */
const VISIBLE_CHARS = 10

/** Fixed-width mask, so the hidden length doesn't leak the key's length. */
const MASK = "••••••••"

/**
 * List-cell key: shows only the first 10 characters, masks the rest, and
 * reveals the full value in place via the eye toggle (short keys have nothing
 * to hide, so they render as-is without the toggle).
 */
export function KeyValue({ value }: { value: string }) {
  const { i18n } = useLingui()
  const [revealed, setRevealed] = useState(false)

  if (value.length <= VISIBLE_CHARS) {
    return <span className="font-mono text-xs">{value}</span>
  }

  const showLabel = i18n._(msg`Show key`)
  const hideLabel = i18n._(msg`Hide key`)

  return (
    <span className="flex min-w-0 items-center gap-1">
      {revealed ? (
        <span className="min-w-0 font-mono text-xs break-all">{value}</span>
      ) : (
        <span className="font-mono text-xs">
          {value.slice(0, VISIBLE_CHARS)}
          {MASK}
        </span>
      )}
      <RowAction
        icon={revealed ? EyeOff : Eye}
        label={revealed ? hideLabel : showLabel}
        onClick={() => setRevealed((v) => !v)}
      />
    </span>
  )
}

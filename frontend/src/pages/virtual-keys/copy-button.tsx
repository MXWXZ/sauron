import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react"
import copy from "copy-to-clipboard"
import { Copy } from "lucide-react"

import { toast } from "@/components/ui/toast"
import { RowAction } from "./row-action.tsx"

/** Ghost icon button that copies a value to the clipboard. */
export function CopyButton({
  text,
  label,
}: {
  text: string
  /** Tooltip and aria-label, already localized by the caller. */
  label: string
}) {
  const { i18n } = useLingui()

  return (
    <RowAction
      icon={Copy}
      label={label}
      onClick={() => {
        copy(text)
        toast.add({ title: i18n._(msg`Copied`), type: "success" })
      }}
    />
  )
}

import { useLingui } from "@lingui/react/macro"
import { RefreshCw } from "lucide-react"
import { useId } from "react"

import { IconButton } from "./icon-button.tsx"
import { Switch } from "./ui/switch.tsx"

/** Polling interval shared by every page with an auto-refresh switch. */
export const AUTO_REFRESH_MS = 15_000

/** Auto-refresh switch and manual refresh button for polling pages. */
export function AutoRefreshControls({
  autoRefresh,
  onAutoRefreshChange,
  onRefresh,
  loading = false,
}: {
  autoRefresh: boolean
  onAutoRefreshChange: (checked: boolean) => void
  onRefresh: () => void
  /** Show a spinner on the refresh button while a request is in flight. */
  loading?: boolean
}) {
  const { t } = useLingui()
  const id = useId()
  const seconds = AUTO_REFRESH_MS / 1000
  return (
    <>
      <Switch
        id={id}
        checked={autoRefresh}
        onCheckedChange={onAutoRefreshChange}
      />
      <label htmlFor={id} className="text-sm text-muted-foreground">
        {t`Auto refresh (${seconds}s)`}
      </label>
      <IconButton
        icon={RefreshCw}
        label={t`Refresh`}
        onClick={onRefresh}
        loading={loading}
      />
    </>
  )
}

import { Trans } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"

import { Button } from "@/components/ui/button"
import { Spinner } from "@/components/ui/spinner"
import { settingsQuery } from "./api.ts"
import { SettingsForm } from "./settings-form.tsx"

export function SettingsPage() {
  const query = useQuery(settingsQuery())

  if (query.isPending) {
    return (
      <div className="flex flex-1 items-center justify-center p-4">
        <Spinner className="size-6" />
      </div>
    )
  }

  if (query.isError) {
    return (
      <div className="flex flex-1 flex-col items-center justify-center gap-4 p-4">
        <p className="text-sm text-muted-foreground">
          <Trans>Failed to load settings.</Trans>
        </p>
        <Button variant="outline" onClick={() => query.refetch()}>
          <Trans>Retry</Trans>
        </Button>
      </div>
    )
  }

  return (
    <div className="flex flex-1 flex-col gap-8 p-4">
      <SettingsForm settings={query.data} />
    </div>
  )
}

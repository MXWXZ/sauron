import { Trans } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"

import { Button } from "@/components/ui/button"
import { Spinner } from "@/components/ui/spinner"
import { getSettings, settingsQueryKey } from "./api.ts"
import { SettingsForm } from "./settings-form.tsx"

export function SettingsPage() {
  const query = useQuery({
    queryKey: settingsQueryKey,
    queryFn: async () => (await getSettings()).data,
    // The form seeds its state once, so a background refetch could not
    // reach the input; skip focus refetches.
    refetchOnWindowFocus: false,
  })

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
    <div className="flex max-w-xl flex-1 flex-col gap-4 p-4">
      <SettingsForm settings={query.data} />
    </div>
  )
}

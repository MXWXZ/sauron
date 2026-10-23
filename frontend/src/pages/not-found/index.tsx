import { Trans } from "@lingui/react/macro"
import { Link } from "react-router"

import { LocaleSwitcher } from "@/components/locale-switcher.tsx"
import { Button } from "@/components/ui/button"
import { routes } from "@/lib/routes"
import { cn } from "@/lib/utils"

export function NotFoundPage({ fullscreen = false }: { fullscreen?: boolean }) {
  return (
    <div
      className={cn(
        "flex flex-col items-center justify-center gap-4",
        fullscreen ? "relative min-h-svh bg-muted p-6" : "flex-1 p-4"
      )}
    >
      {fullscreen && <LocaleSwitcher className="absolute top-4 right-4" />}
      <div className="flex flex-col items-center gap-2 text-center">
        <h1 className="text-5xl font-bold tracking-tight">404</h1>
        <p className="text-lg font-medium">
          <Trans>Page not found</Trans>
        </p>
        <p className="text-sm text-muted-foreground">
          <Trans>The page you're looking for doesn't exist.</Trans>
        </p>
      </div>
      <Button render={<Link to={routes.login} />}>
        <Trans>Back to home</Trans>
      </Button>
    </div>
  )
}

import { Trans, useLingui } from "@lingui/react/macro"
import { BookOpen } from "lucide-react"
import { useState, type ReactNode } from "react"

import { CopyButton } from "@/components/copy-button.tsx"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"

/** One protocol's endpoint URL. */
function EndpointGuide({
  title,
  url,
  copyLabel,
  note,
}: {
  title: ReactNode
  /** Endpoint URL; may contain a placeholder such as `<name>`. */
  url: string
  copyLabel: string
  /** Optional explanatory line below the URL. */
  note?: ReactNode
}) {
  return (
    <div className="flex flex-col gap-1.5 rounded-lg border p-3">
      <span className="text-sm font-medium">{title}</span>
      <span className="flex min-w-0 items-center gap-1">
        <code className="min-w-0 flex-1 font-mono text-xs break-all">
          {url}
        </code>
        <CopyButton text={url} label={copyLabel} />
      </span>
      {note && <p className="text-xs text-muted-foreground">{note}</p>}
    </div>
  )
}

/** Dashboard shortcut to the gateway's OpenAI/Anthropic base URLs. */
export function IntegrationGuideButton() {
  const { t } = useLingui()
  const [open, setOpen] = useState(false)
  const origin = window.location.origin

  return (
    <>
      <Button variant="outline" onClick={() => setOpen(true)}>
        <BookOpen data-icon="inline-start" />
        <Trans>Integration guide</Trans>
      </Button>
      <Dialog open={open} onOpenChange={setOpen}>
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>
              <Trans>Integration guide</Trans>
            </DialogTitle>
            <DialogDescription>
              <Trans>
                Point OpenAI- or Anthropic-compatible clients at the base URLs
                below.
              </Trans>
            </DialogDescription>
          </DialogHeader>
          <div className="flex flex-col gap-3 py-2">
            <EndpointGuide
              title={<Trans>OpenAI-compatible</Trans>}
              url={`${origin}/openai/`}
              copyLabel={t`Copy OpenAI base URL`}
            />
            <EndpointGuide
              title={<Trans>Anthropic-compatible</Trans>}
              url={`${origin}/anthropic/`}
              copyLabel={t`Copy Anthropic base URL`}
            />
            <EndpointGuide
              title={<Trans>MCP</Trans>}
              url={`${origin}/mcp/<name>`}
              copyLabel={t`Copy MCP URL`}
              note={
                <Trans>
                  Replace the placeholder with the upstream MCP name.
                </Trans>
              }
            />
            <p className="text-xs text-muted-foreground">
              <Trans>
                The /v1 segment is automatically compatible; add it or omit it.
              </Trans>
            </p>
          </div>
          <DialogFooter>
            <Button variant="outline" onClick={() => setOpen(false)}>
              <Trans>Close</Trans>
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>
    </>
  )
}

import { Trans, useLingui } from "@lingui/react/macro"
import { Braces } from "lucide-react"
import { useState } from "react"

import { IconButton } from "@/components/icon-button.tsx"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { cn } from "@/lib/utils"
import type { McpTools } from "./api.ts"
import { ToolSchemaDialog } from "./tool-schema-dialog.tsx"

/** Read-only tool table, opened from the detail dialog. */
export function ToolListDialog({
  open,
  onOpenChange,
  tools,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  tools: McpTools
}) {
  const { t } = useLingui()
  const [schemaTool, setSchemaTool] = useState<string | null>(null)
  const entries = Object.entries(tools)
  const disabledCount = entries.filter(([, tool]) => tool.disable).length
  const enabledCount = entries.length - disabledCount

  /** Drop the schema view when the list closes. */
  function handleOpenChange(next: boolean) {
    if (!next) {
      setSchemaTool(null)
    }
    onOpenChange(next)
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>
            <Trans>Tools</Trans>
          </DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 py-2">
          <p className="text-sm text-muted-foreground">
            <Trans>
              Enabled {enabledCount} · Disabled {disabledCount}
            </Trans>
          </p>
          {entries.length === 0 ? (
            <p className="py-8 text-center text-sm text-muted-foreground">
              <Trans>No tools</Trans>
            </p>
          ) : (
            <ul className="max-h-96 divide-y overflow-y-auto rounded-md border">
              {entries.map(([name, entry]) => (
                <li key={name} className="flex items-center gap-2 px-3 py-2">
                  <span className="flex min-w-0 flex-1 flex-col gap-0.5">
                    <span
                      className={cn(
                        "font-mono text-xs break-all",
                        entry.disable && "text-muted-foreground line-through"
                      )}
                    >
                      {name}
                    </span>
                    {entry.description && (
                      <span className="text-xs break-words text-muted-foreground">
                        {entry.description}
                      </span>
                    )}
                  </span>
                  <Badge
                    variant={entry.disable ? "gray" : "green"}
                    className="shrink-0"
                  >
                    {entry.disable ? t`Disabled` : t`Enabled`}
                  </Badge>
                  <IconButton
                    icon={Braces}
                    label={t`View tool schema`}
                    variant="ghost"
                    size="icon-xs"
                    onClick={() => setSchemaTool(name)}
                  />
                </li>
              ))}
            </ul>
          )}
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Close</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
      {schemaTool !== null && tools[schemaTool] && (
        <ToolSchemaDialog
          open
          onOpenChange={(open) => {
            if (!open) {
              setSchemaTool(null)
            }
          }}
          name={schemaTool}
          tool={tools[schemaTool]}
        />
      )}
    </Dialog>
  )
}

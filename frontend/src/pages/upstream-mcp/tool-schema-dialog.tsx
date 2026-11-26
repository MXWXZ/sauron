import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { Suspense, useMemo } from "react"

import { LazyJsonEditor } from "@/components/model-schema/lazy-json-editor.tsx"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Spinner } from "@/components/ui/spinner"
import type { McpTool } from "./api.ts"

/** Read-only view of one tool's input schema, as discovered from the server. */
export function ToolSchemaDialog({
  open,
  onOpenChange,
  name,
  tool,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  name: string
  tool: McpTool
}) {
  const { i18n } = useLingui()
  const schema = tool.input_schema
  const schemaText = useMemo(
    () =>
      schema === undefined || schema === null
        ? ""
        : JSON.stringify(schema, null, 2),
    [schema]
  )

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle className="font-mono text-sm break-all">
            {name}
          </DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 py-2">
          {tool.description && (
            <p className="text-sm break-words text-muted-foreground">
              {tool.description}
            </p>
          )}
          {schema === undefined || schema === null ? (
            <p className="py-8 text-center text-sm text-muted-foreground">
              <Trans>This tool has no input schema.</Trans>
            </p>
          ) : (
            <Suspense
              fallback={
                <div className="flex h-40 items-center justify-center">
                  <Spinner />
                </div>
              }
            >
              <LazyJsonEditor
                ariaLabel={i18n._(msg`Tool schema`)}
                value={schemaText}
                onChange={() => {}}
                invalid={false}
                readOnly
                wrap
              />
            </Suspense>
          )}
        </div>
      </DialogContent>
    </Dialog>
  )
}

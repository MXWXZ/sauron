import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { ListChecks, RefreshCw } from "lucide-react"
import { useId, useState } from "react"

import { FormRow } from "@/components/form-row.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import { Button } from "@/components/ui/button"
import { InputGroup } from "@/components/ui/input-group"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import { apiErrorDetail } from "@/lib/api"
import { useAbortableFetch } from "@/lib/use-abortable-fetch.ts"
import { cn } from "@/lib/utils"
import {
  fetchUpstreamMcpTools,
  type McpTools,
  type UpstreamMcpToolsFetchInput,
} from "./api.ts"
import { ToolBadges } from "./tool-badges.tsx"
import { ToolSelectDialog } from "./tool-select-dialog.tsx"

/** Tool list update produced by a fetch or by enable/disable changes. */
export type ToolsPatch = {
  tools: McpTools
  toolsReady: boolean
  toolsDirty: boolean
}

/**
 * Tool field: tools can only come from the MCP server. Fetching opens a
 * picker with every tool enabled; unchecked tools are stored as disabled.
 */
export function ToolsField({
  url,
  headers,
  headersValid,
  tools,
  ready,
  onChange,
}: {
  /** Current draft URL; fetching is disabled while empty. */
  url: string
  /** Current draft headers, converted and deduplicated. */
  headers: Record<string, string>
  /** False while the header rows are invalid. */
  headersValid: boolean
  tools: McpTools
  /** Whether `tools` may be saved (loaded from the server or fetched). */
  ready: boolean
  onChange: (patch: ToolsPatch) => void
}) {
  const { i18n, t } = useLingui()
  const labelId = useId()
  const { fetching, run } = useAbortableFetch()
  // Tools waiting for the picker; null while the dialog is closed.
  const [selection, setSelection] = useState<McpTools | null>(null)
  const entries = Object.entries(tools)
  const canFetch = url.trim() !== "" && headersValid && !fetching

  async function handleFetch() {
    if (!canFetch) {
      return
    }
    try {
      const input: UpstreamMcpToolsFetchInput = { url, headers }
      const response = await run((signal) =>
        fetchUpstreamMcpTools(input, signal)
      )
      if (response === null) {
        return
      }
      // Keep the user's disable choices for tools that still exist; every new
      // tool starts enabled.
      const merged: McpTools = {}
      for (const [name, tool] of Object.entries(response.data.tools)) {
        const previous = tools[name]
        merged[name] = previous ? { ...tool, disable: previous.disable } : tool
      }
      setSelection(merged)
    } catch (error) {
      toast.add({
        title:
          error instanceof Error
            ? error.message
            : i18n._(msg`Failed to fetch tools`),
        description: apiErrorDetail(error),
        type: "error",
      })
    }
  }

  /** Persist the picked tool set into the draft. */
  function handleApply(next: McpTools) {
    onChange({ tools: next, toolsReady: true, toolsDirty: true })
  }

  return (
    <FormRow
      labelId={labelId}
      label={<Trans>Tools</Trans>}
      required
      hint={{
        label: t`Tools`,
        content: (
          <Trans>
            Fetched from the MCP server. Disabled tools stay hidden and cannot
            be called.
          </Trans>
        ),
      }}
    >
      <div className="flex min-w-0 items-center gap-2">
        <InputGroup
          aria-labelledby={labelId}
          className={cn(
            "h-auto min-h-8 min-w-0 flex-1 flex-wrap gap-1.5 py-1 pl-2 text-base md:text-sm",
            ready && entries.length > 0 ? "pr-9" : "pr-2"
          )}
        >
          {entries.length > 0 ? (
            <ToolBadges tools={tools} />
          ) : (
            <span className="px-1 text-muted-foreground">
              {ready ? (
                <Trans>No tools</Trans>
              ) : (
                <Trans>Fetch tools to load the list.</Trans>
              )}
            </span>
          )}
          {ready && entries.length > 0 && (
            <span className="absolute inset-y-0 right-1.5 flex items-center">
              <IconButton
                icon={ListChecks}
                label={t`Edit selection`}
                variant="ghost"
                size="icon-xs"
                onClick={() => setSelection(tools)}
              />
            </span>
          )}
        </InputGroup>
        <Button
          variant="outline"
          size="sm"
          disabled={!canFetch}
          onClick={handleFetch}
        >
          {fetching ? (
            <Spinner data-icon="inline-start" />
          ) : (
            <RefreshCw data-icon="inline-start" />
          )}
          <Trans>Fetch tools</Trans>
        </Button>
      </div>
      {selection !== null && (
        <ToolSelectDialog
          open
          onOpenChange={(open) => {
            if (!open) {
              setSelection(null)
            }
          }}
          tools={selection}
          onApply={handleApply}
        />
      )}
    </FormRow>
  )
}

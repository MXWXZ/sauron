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
import { cn } from "@/lib/utils"
import { useAbortableFetch } from "@/lib/use-abortable-fetch.ts"
import {
  fetchUpstreamMcpTools,
  type McpTools,
  type UpstreamMcpToolsFetchInput,
} from "./api.ts"
import { ToolBadges } from "./tool-badges.tsx"
import { ToolListDialog } from "./tool-list-dialog.tsx"

/** Tool list update produced by a fetch. */
type ToolsPatch = {
  tools: McpTools
  toolsReady: boolean
}

/**
 * Tool field: tools can only come from the MCP server. Fetching replaces the
 * cached set; tool access is authorized per virtual key.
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
  const [viewOpen, setViewOpen] = useState(false)
  const { fetching, run } = useAbortableFetch()
  const hasTools = Object.keys(tools).length > 0
  const showView = ready && hasTools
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
      onChange({ tools: response.data.tools, toolsReady: true })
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

  return (
    <>
      <FormRow
        labelId={labelId}
        label={<Trans>Tools</Trans>}
        required
        hint={{
          label: t`Tools`,
          content: (
            <Trans>
              Fetched from the MCP server. Tools are authorized per virtual key.
            </Trans>
          ),
        }}
      >
        <div className="flex min-w-0 items-center gap-2">
          <InputGroup
            aria-labelledby={labelId}
            className={cn(
              "h-auto min-h-8 min-w-0 flex-1 flex-wrap gap-1.5 py-1 pl-2 text-base md:text-sm",
              showView ? "pr-9" : "pr-2"
            )}
          >
            {hasTools ? (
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
            {showView && (
              <span className="absolute inset-y-0 right-1.5 flex items-center">
                <IconButton
                  icon={ListChecks}
                  label={t`View tools`}
                  variant="ghost"
                  size="icon-xs"
                  onClick={() => setViewOpen(true)}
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
      </FormRow>
      <ToolListDialog
        open={viewOpen}
        onOpenChange={setViewOpen}
        tools={tools}
      />
    </>
  )
}

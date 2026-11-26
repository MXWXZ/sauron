import { Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import { useState } from "react"

import { CopyButton } from "@/components/copy-button.tsx"
import { DetailField } from "@/components/detail-field.tsx"
import { DetailSection } from "@/components/detail-section.tsx"
import { NameLink } from "@/components/name-link.tsx"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Spinner } from "@/components/ui/spinner"
import { UserAgent } from "@/components/user-agent.tsx"
import { formatDateTimeSeconds, formatLatency } from "@/lib/format.ts"
import { ViewUpstreamMcpDialog } from "../upstream-mcp/view-dialog.tsx"
import { ViewVirtualKeyDialog } from "../virtual-keys/view-dialog.tsx"
import { getMcpLog, mcpLogDetailQueryKey } from "./api.ts"
import { ToolResultBadge } from "./badges.tsx"

/** Read-only MCP log detail, including the list-only omitted request metadata. */
export function McpLogDetailDialog({
  id,
  onClose,
}: {
  id: string
  onClose: () => void
}) {
  const { i18n, t } = useLingui()
  const [upstreamOpen, setUpstreamOpen] = useState(false)
  const [vkOpen, setVkOpen] = useState(false)
  const query = useQuery({
    queryKey: mcpLogDetailQueryKey(id),
    queryFn: async () => (await getMcpLog(id)).data,
    staleTime: 30_000,
  })
  const log = query.data

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) {
          onClose()
        }
      }}
    >
      <DialogContent className="sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>
            <Trans>MCP log</Trans>
          </DialogTitle>
        </DialogHeader>
        {query.isPending ? (
          <div className="flex h-40 items-center justify-center">
            <Spinner className="size-6" />
          </div>
        ) : query.isError && !log ? (
          <div className="flex flex-col items-center gap-2 py-8 text-sm text-muted-foreground">
            <Trans>Failed to load MCP log.</Trans>
            <Button variant="outline" size="sm" onClick={() => query.refetch()}>
              <Trans>Retry</Trans>
            </Button>
          </div>
        ) : log ? (
          <div className="flex flex-col gap-5 pb-2">
            <div className="flex flex-wrap items-center gap-2">
              {log.http_code !== null && (
                <Badge
                  variant={
                    log.http_code >= 200 && log.http_code <= 299
                      ? "green"
                      : "destructive"
                  }
                >
                  {log.http_code}
                </Badge>
              )}
              {log.jsonrpc_code !== null && (
                <Badge variant="destructive">JSON-RPC {log.jsonrpc_code}</Badge>
              )}
              {log.tool_is_error !== null && (
                <ToolResultBadge isError={log.tool_is_error} />
              )}
              <span className="ml-auto text-xs text-muted-foreground">
                {formatDateTimeSeconds(i18n.locale, log.created_at)}
              </span>
            </div>
            <DetailSection title={t`Request`}>
              <div className="grid gap-x-6 gap-y-2 sm:grid-cols-2">
                <DetailField label={t`ID`}>
                  <span className="inline-flex items-center gap-1">
                    <span className="font-mono text-xs break-all">
                      {log.id}
                    </span>
                    <CopyButton text={log.id} label={t`Copy ID`} />
                  </span>
                </DetailField>
                <DetailField label={t`Virtual Key`}>
                  <NameLink onClick={() => setVkOpen(true)}>
                    {log.virtual_key_name}
                  </NameLink>
                </DetailField>
                <DetailField label={t`Session ID`}>
                  {log.session_id === null ? (
                    "—"
                  ) : (
                    <span className="inline-flex items-center gap-1">
                      <span className="font-mono text-xs break-all">
                        {log.session_id}
                      </span>
                      <CopyButton
                        text={log.session_id}
                        label={t`Copy session ID`}
                      />
                    </span>
                  )}
                </DetailField>
                <DetailField label={t`Client IP`}>
                  {log.client_ip ?? "—"}
                </DetailField>
                <DetailField label={t`User Agent`}>
                  <UserAgent value={log.user_agent} />
                </DetailField>
              </div>
            </DetailSection>
            <DetailSection title={t`Routing`}>
              <div className="grid gap-x-6 gap-y-2 sm:grid-cols-2">
                <DetailField label={t`Tool`}>
                  <span className="font-mono text-xs break-all">
                    {log.tool_name}
                  </span>
                </DetailField>
                <DetailField label={t`Upstream MCP`}>
                  <NameLink onClick={() => setUpstreamOpen(true)}>
                    {log.upstream_mcp_name}
                  </NameLink>
                </DetailField>
                <DetailField label={t`Latency`}>
                  {log.duration_ms === null
                    ? "—"
                    : formatLatency(i18n.locale, log.duration_ms)}
                </DetailField>
              </div>
            </DetailSection>
            {log.error !== null && (
              <DetailSection title={t`Error`}>
                <pre className="overflow-x-auto rounded-md border border-destructive/40 bg-destructive/5 p-3 text-xs break-all whitespace-pre-wrap text-destructive">
                  {log.error}
                </pre>
              </DetailSection>
            )}
          </div>
        ) : null}
        {log && (
          <>
            <ViewUpstreamMcpDialog
              open={upstreamOpen}
              onOpenChange={setUpstreamOpen}
              mcpId={log.upstream_mcp_id}
            />
            <ViewVirtualKeyDialog
              open={vkOpen}
              onOpenChange={setVkOpen}
              vkId={log.virtual_key_id}
            />
          </>
        )}
      </DialogContent>
    </Dialog>
  )
}

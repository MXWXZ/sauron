import { Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import { ListChecks } from "lucide-react"
import { useEffect, useState } from "react"

import { CopyButton } from "@/components/copy-button.tsx"
import { DetailField } from "@/components/detail-field.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import { KeyValue } from "@/components/key-value.tsx"
import { StatusCell } from "@/components/status-cell.tsx"
import { Badge } from "@/components/ui/badge"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { InputGroup } from "@/components/ui/input-group"
import { Spinner } from "@/components/ui/spinner"
import { formatDateTime, formatSeconds } from "@/lib/format.ts"
import { upstreamMcpDetailQuery, type UpstreamMcpListItem } from "./api.ts"
import { ToolBadges } from "./tool-badges.tsx"
import { ToolListDialog } from "./tool-list-dialog.tsx"

/** Placeholder for detail-only fields while the full entry is loading. */
function LoadingValue() {
  return (
    <span className="inline-block h-4 w-40 animate-pulse rounded-md bg-muted" />
  )
}

/**
 * Read-only upstream MCP detail: renders the placeholder row, then fetches
 * the detail-only fields while open.
 */
export function ViewUpstreamMcpDialog({
  open,
  onOpenChange,
  mcpId,
  placeholder,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  mcpId: string
  /** List row rendered until the detail loads. */
  placeholder?: UpstreamMcpListItem
}) {
  const { i18n, t } = useLingui()
  const [toolsOpen, setToolsOpen] = useState(false)
  const {
    data: detail,
    isError,
    isPending,
  } = useQuery({
    ...upstreamMcpDetailQuery(mcpId),
    enabled: open,
  })
  const summary = detail ?? placeholder
  const toolEntries = detail ? Object.entries(detail.tools) : []

  useEffect(() => {
    if (isError) {
      onOpenChange(false)
    }
  }, [isError, onOpenChange])

  /** Drop the tool list when the parent dialog closes. */
  function handleOpenChange(next: boolean) {
    if (!next) {
      setToolsOpen(false)
    }
    onOpenChange(next)
  }

  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>
            <Trans>Upstream MCP details</Trans>
          </DialogTitle>
        </DialogHeader>
        {summary ? (
          <div className="flex flex-col gap-3 py-2 text-sm">
            <DetailField label={t`ID`}>
              <span className="inline-flex items-center gap-1">
                <span className="font-mono text-xs break-all">
                  {summary.id}
                </span>
                <CopyButton text={summary.id} label={t`Copy ID`} />
              </span>
            </DetailField>
            <DetailField label={t`Name`}>{summary.name}</DetailField>
            <DetailField label={t`URL`}>
              <span className="break-all">{summary.url}</span>
            </DetailField>
            <DetailField label={t`Headers`}>
              {detail ? (
                Object.keys(detail.headers).length === 0 ? (
                  <span className="text-muted-foreground">
                    <Trans>Not set</Trans>
                  </span>
                ) : (
                  <span className="flex flex-col gap-1">
                    {Object.entries(detail.headers).map(([name, value]) => (
                      <span
                        key={name}
                        className="flex min-w-0 items-center gap-1"
                      >
                        <span className="min-w-0 font-mono text-xs break-all">
                          {name}:
                        </span>
                        <KeyValue value={value} />
                        <CopyButton text={value} label={t`Copy header value`} />
                      </span>
                    ))}
                  </span>
                )
              ) : (
                <LoadingValue />
              )}
            </DetailField>
            {/* Tools mirror the form's badge box and open the read-only table. */}
            <div className="grid grid-cols-[112px_1fr] items-center gap-2">
              <span className="text-muted-foreground">{t`Tools`}</span>
              <div className="min-w-0">
                {detail ? (
                  toolEntries.length === 0 ? (
                    <span className="text-muted-foreground">
                      <Trans>No tools</Trans>
                    </span>
                  ) : (
                    <InputGroup className="h-auto min-h-8 flex-wrap gap-1.5 py-1 pr-9 pl-2 text-base md:text-sm">
                      <ToolBadges tools={detail.tools} />
                      <span className="absolute inset-y-0 right-1.5 flex items-center">
                        <IconButton
                          icon={ListChecks}
                          label={t`View tools`}
                          variant="ghost"
                          size="icon-xs"
                          onClick={() => setToolsOpen(true)}
                        />
                      </span>
                    </InputGroup>
                  )
                ) : (
                  <LoadingValue />
                )}
              </div>
            </div>
            <DetailField label={t`Idle timeout`}>
              {detail ? (
                formatSeconds(i18n.locale, detail.idle_timeout)
              ) : (
                <LoadingValue />
              )}
            </DetailField>
            <DetailField label={t`Total timeout`}>
              {detail ? (
                formatSeconds(i18n.locale, detail.timeout)
              ) : (
                <LoadingValue />
              )}
            </DetailField>
            <DetailField label={t`Status`}>
              <StatusCell lastError={summary.last_error} />
            </DetailField>
            <DetailField label={t`Enabled`}>
              <Badge variant={summary.enable ? "green" : "gray"}>
                {summary.enable ? t`Enabled` : t`Disabled`}
              </Badge>
            </DetailField>
            <DetailField label={t`Created At`}>
              {formatDateTime(i18n.locale, summary.created_at)}
            </DetailField>
            <DetailField label={t`Updated At`}>
              {detail ? (
                formatDateTime(i18n.locale, detail.updated_at)
              ) : (
                <LoadingValue />
              )}
            </DetailField>
          </div>
        ) : isPending ? (
          <div className="flex h-32 items-center justify-center">
            <Spinner className="size-5" />
          </div>
        ) : null}
        {detail && (
          <ToolListDialog
            open={toolsOpen}
            onOpenChange={setToolsOpen}
            tools={detail.tools}
          />
        )}
      </DialogContent>
    </Dialog>
  )
}

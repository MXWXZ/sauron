import { Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import { useEffect } from "react"

import { CopyButton } from "@/components/copy-button.tsx"
import { DetailField } from "@/components/detail-field.tsx"
import { KeyValue } from "@/components/key-value.tsx"
import { ModelSummary } from "@/components/model-schema/model-summary.tsx"
import { Badge } from "@/components/ui/badge"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Spinner } from "@/components/ui/spinner"
import { formatDateTime, formatInteger, formatSeconds } from "@/lib/format.ts"
import { upstreamLlmDetailQuery, type UpstreamLlmListItem } from "./api.ts"
import { EndpointBadge } from "./provider-badge.tsx"
import { UpstreamStatusCell } from "./status-cell.tsx"

/** Placeholder for detail-only fields while the full entry is loading. */
function LoadingValue() {
  return (
    <span className="inline-block h-4 w-40 animate-pulse rounded-md bg-muted" />
  )
}

/**
 * Read-only upstream-LLM detail dialog: renders the optional placeholder row's
 * fields immediately and fetches the detail for the model schema, base URL and
 * API key while open, closing itself on failure (`apiRequest` has already
 * toasted it).
 */
export function ViewUpstreamLlmDialog({
  open,
  onOpenChange,
  llmId,
  placeholder,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  llmId: string
  /** List row rendered until the detail loads. */
  placeholder?: UpstreamLlmListItem
}) {
  const { i18n, t } = useLingui()
  const {
    data: detail,
    isError,
    isPending,
  } = useQuery({
    ...upstreamLlmDetailQuery(llmId),
    enabled: open,
  })
  const summary = detail ?? placeholder
  const models = detail
    ? Object.keys(detail.model_schema)
    : (placeholder?.models ?? [])

  useEffect(() => {
    if (isError) {
      onOpenChange(false)
    }
  }, [isError, onOpenChange])

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-md">
        <DialogHeader>
          <DialogTitle>
            <Trans>Upstream LLM details</Trans>
          </DialogTitle>
        </DialogHeader>
        {summary ? (
          <div className="flex flex-col gap-3 py-4 text-sm">
            <DetailField label={t`ID`}>
              <span className="inline-flex items-center gap-1">
                <span className="font-mono text-xs break-all">
                  {summary.id}
                </span>
                <CopyButton text={summary.id} label={t`Copy ID`} />
              </span>
            </DetailField>
            <DetailField label={t`Name`}>{summary.name}</DetailField>
            <DetailField label={t`Endpoints`}>
              <span className="inline-flex flex-wrap gap-1">
                {summary.endpoints.map((endpoint) => (
                  <EndpointBadge key={endpoint} endpoint={endpoint} />
                ))}
              </span>
            </DetailField>
            <DetailField label={t`Base URL`}>
              {detail ? (
                <span className="break-all">{detail.base_url}</span>
              ) : (
                <LoadingValue />
              )}
            </DetailField>
            <DetailField label={t`API Key`}>
              {detail ? (
                detail.api_key === "" ? (
                  <span className="text-muted-foreground">
                    <Trans>Not set</Trans>
                  </span>
                ) : (
                  <span className="inline-flex items-center gap-1">
                    <KeyValue value={detail.api_key} />
                    <CopyButton text={detail.api_key} label={t`Copy API key`} />
                  </span>
                )
              ) : (
                <LoadingValue />
              )}
            </DetailField>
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
            <DetailField label={t`Max retries`}>
              {formatInteger(i18n.locale, summary.max_retry)}
            </DetailField>
            <DetailField label={t`Max cooldown`}>
              {formatSeconds(i18n.locale, summary.max_cooldown)}
            </DetailField>
            <DetailField label={t`Model`}>
              <ModelSummary models={models} />
            </DetailField>
            <DetailField label={t`Status`}>
              <UpstreamStatusCell
                lastError={summary.last_error}
                failureCount={summary.failure_count}
                cooldownUntil={summary.cooldown_until}
              />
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
              {formatDateTime(i18n.locale, summary.updated_at)}
            </DetailField>
          </div>
        ) : isPending ? (
          <div className="flex h-32 items-center justify-center">
            <Spinner className="size-5" />
          </div>
        ) : null}
      </DialogContent>
    </Dialog>
  )
}

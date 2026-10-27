import { Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import { useEffect } from "react"

import { CopyButton } from "@/components/copy-button.tsx"
import { DetailField } from "@/components/detail-field.tsx"
import { KeyValue } from "@/components/key-value.tsx"
import { StatusCell } from "@/components/status-cell.tsx"
import { Badge } from "@/components/ui/badge"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { formatDateTime } from "@/lib/format.ts"
import {
  getUpstreamLlm,
  upstreamLlmQueryKey,
  type UpstreamLlmData,
} from "./api.ts"
import { ProviderBadge } from "./provider-badge.tsx"

/**
 * Read-only upstream-LLM detail dialog: renders the list row immediately and
 * refetches the entry by id while open, closing itself on failure
 * (`apiRequest` has already toasted it).
 */
export function ViewUpstreamLlmDialog({
  open,
  onOpenChange,
  llm,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  llm: UpstreamLlmData
}) {
  const { i18n, t } = useLingui()
  const { data, isError } = useQuery({
    queryKey: upstreamLlmQueryKey(llm.id),
    queryFn: async () => (await getUpstreamLlm(llm.id)).data,
    enabled: open,
    // Render the row from the list until the fresh fetch lands.
    placeholderData: llm,
  })
  const detail = data ?? llm

  useEffect(() => {
    if (isError) {
      onOpenChange(false)
    }
  }, [isError, onOpenChange])

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>
            <Trans>Upstream LLM details</Trans>
          </DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 py-4 text-sm">
          <DetailField label={t`ID`}>
            <span className="inline-flex items-center gap-1">
              <span className="font-mono text-xs break-all">{detail.id}</span>
              <CopyButton text={detail.id} label={t`Copy ID`} />
            </span>
          </DetailField>
          <DetailField label={t`Name`}>{detail.name}</DetailField>
          <DetailField label={t`Provider`}>
            <ProviderBadge provider={detail.provider} />
          </DetailField>
          <DetailField label={t`Base URL`}>
            <span className="font-mono break-all">{detail.base_url}</span>
          </DetailField>
          <DetailField label={t`API Key`}>
            <span className="inline-flex items-center gap-1">
              <KeyValue value={detail.api_key} />
              <CopyButton text={detail.api_key} label={t`Copy API key`} />
            </span>
          </DetailField>
          <DetailField label={t`Model`}>
            <span className="font-mono break-all">{detail.model}</span>
          </DetailField>
          <DetailField label={t`Status`}>
            <StatusCell lastError={detail.last_error} />
          </DetailField>
          <DetailField label={t`Enabled`}>
            <Badge variant={detail.enable ? "green" : "gray"}>
              {detail.enable ? t`Enabled` : t`Disabled`}
            </Badge>
          </DetailField>
          <DetailField label={t`Created At`}>
            {formatDateTime(i18n.locale, detail.created_at)}
          </DetailField>
          <DetailField label={t`Updated At`}>
            {formatDateTime(i18n.locale, detail.updated_at)}
          </DetailField>
        </div>
      </DialogContent>
    </Dialog>
  )
}

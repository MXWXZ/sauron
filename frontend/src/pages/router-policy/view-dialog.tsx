import { Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import { useEffect } from "react"

import { CopyButton } from "@/components/copy-button.tsx"
import { DetailField } from "@/components/detail-field.tsx"
import { ModelSummary } from "@/components/model-schema/model-summary.tsx"
import { StatusCell } from "@/components/status-cell.tsx"
import { Badge } from "@/components/ui/badge"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Spinner } from "@/components/ui/spinner"
import { formatDateTime } from "@/lib/format.ts"
import { routerPolicyDetailQuery, type RouterPolicyListItem } from "./api.ts"
import { CONVERSION_LABELS } from "./conversion.ts"

/** Placeholder for detail-only fields while the full entry is loading. */
function LoadingValue() {
  return (
    <span className="inline-block h-4 w-40 animate-pulse rounded-md bg-muted" />
  )
}

/**
 * Read-only router-policy detail dialog: renders the optional placeholder row
 * immediately and fetches the detail for the model schemas while open, closing
 * itself on failure (`apiRequest` has already toasted it).
 */
export function ViewRouterPolicyDialog({
  open,
  onOpenChange,
  policyId,
  placeholder,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  policyId: string
  /** List row rendered until the detail loads. */
  placeholder?: RouterPolicyListItem
}) {
  const { i18n, t } = useLingui()
  const {
    data: detail,
    isError,
    isPending,
  } = useQuery({
    ...routerPolicyDetailQuery(policyId),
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
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>
            <Trans>Router policy details</Trans>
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
            <DetailField label={t`Priority`}>
              <span className="font-mono">{summary.priority}</span>
            </DetailField>
            <DetailField label={t`Model`}>
              <ModelSummary models={models} />
            </DetailField>
            <DetailField label={t`Conversion`}>
              {i18n._(CONVERSION_LABELS[summary.conversion])}
            </DetailField>
            <DetailField label={t`Trigger condition`}>
              {detail ? (
                <span className="font-mono text-xs whitespace-pre-wrap">
                  {detail.condition}
                </span>
              ) : (
                <LoadingValue />
              )}
            </DetailField>
            <DetailField label={t`Policy`}>
              {detail ? (
                <span className="font-mono text-xs whitespace-pre-wrap">
                  {detail.policy}
                </span>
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

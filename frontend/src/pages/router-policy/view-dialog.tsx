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
import { formatDateTime } from "@/lib/format.ts"
import { routerPolicyDetailQuery, type RouterPolicyListItem } from "./api.ts"

/**
 * Read-only router-policy detail dialog: renders the list row immediately and
 * fetches the detail for the model schemas while open, closing itself on
 * failure (`apiRequest` has already toasted it).
 */
export function ViewRouterPolicyDialog({
  open,
  onOpenChange,
  policy,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  policy: RouterPolicyListItem
}) {
  const { i18n, t } = useLingui()
  const { data: detail, isError } = useQuery({
    ...routerPolicyDetailQuery(policy.id),
    enabled: open,
  })
  const summary = detail ?? policy
  const models = detail ? Object.keys(detail.model_schema) : policy.models

  useEffect(() => {
    if (isError) {
      onOpenChange(false)
    }
  }, [isError, onOpenChange])

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>
            <Trans>Router policy details</Trans>
          </DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 py-4 text-sm">
          <DetailField label={t`ID`}>
            <span className="inline-flex items-center gap-1">
              <span className="font-mono text-xs break-all">{summary.id}</span>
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
          <DetailField label={t`Trigger condition`}>
            <span className="font-mono text-xs whitespace-pre-wrap">
              {summary.condition}
            </span>
          </DetailField>
          <DetailField label={t`Policy`}>
            <span className="font-mono text-xs whitespace-pre-wrap">
              {summary.policy}
            </span>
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
      </DialogContent>
    </Dialog>
  )
}

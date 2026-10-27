import { Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import { useEffect } from "react"

import { CopyButton } from "@/components/copy-button.tsx"
import { DetailField } from "@/components/detail-field.tsx"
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
  getRouterPolicy,
  routerPolicyQueryKey,
  type RouterPolicyData,
} from "./api.ts"

/**
 * Read-only router-policy detail dialog: renders the list row immediately and
 * refetches the entry by id while open, closing itself on failure
 * (`apiRequest` has already toasted it).
 */
export function ViewRouterPolicyDialog({
  open,
  onOpenChange,
  policy,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  policy: RouterPolicyData
}) {
  const { i18n, t } = useLingui()
  const { data, isError } = useQuery({
    queryKey: routerPolicyQueryKey(policy.id),
    queryFn: async () => (await getRouterPolicy(policy.id)).data,
    enabled: open,
    // Render the row from the list until the fresh fetch lands.
    placeholderData: policy,
  })
  const detail = data ?? policy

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
              <span className="font-mono text-xs break-all">{detail.id}</span>
              <CopyButton text={detail.id} label={t`Copy ID`} />
            </span>
          </DetailField>
          <DetailField label={t`Name`}>{detail.name}</DetailField>
          <DetailField label={t`Priority`}>
            <span className="font-mono">{detail.priority}</span>
          </DetailField>
          <DetailField label={t`Trigger condition`}>
            <span className="font-mono text-xs whitespace-pre-wrap">
              {detail.condition}
            </span>
          </DetailField>
          <DetailField label={t`Policy`}>
            <span className="font-mono text-xs whitespace-pre-wrap">
              {detail.policy}
            </span>
          </DetailField>
          <DetailField label={t`Continue matching`}>
            <Badge variant={detail.continue ? "green" : "gray"}>
              {detail.continue ? t`Yes` : t`No`}
            </Badge>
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

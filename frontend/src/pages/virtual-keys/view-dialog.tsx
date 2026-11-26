import { Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import { useEffect } from "react"

import { CopyButton } from "@/components/copy-button.tsx"
import { DetailField } from "@/components/detail-field.tsx"
import { KeyValue } from "@/components/key-value.tsx"
import { QuotaUsageDetails } from "@/components/quota-usage.tsx"
import { Badge } from "@/components/ui/badge"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Spinner } from "@/components/ui/spinner"
import { formatDateTime } from "@/lib/format.ts"
import { useBillingCurrency } from "../settings/api.ts"
import { virtualKeyDetailQuery, type VirtualKeyListItem } from "./api.ts"

/**
 * Read-only virtual-key detail dialog: renders the optional placeholder row
 * immediately and refetches the key by id while open, closing itself on
 * failure (`apiRequest` has already toasted it).
 */
export function ViewVirtualKeyDialog({
  open,
  onOpenChange,
  vkId,
  placeholder,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  vkId: string
  /** List row rendered until the fresh detail loads. */
  placeholder?: VirtualKeyListItem
}) {
  const { i18n, t } = useLingui()
  const currency = useBillingCurrency()
  const { data, isError, isPending } = useQuery({
    ...virtualKeyDetailQuery(vkId),
    enabled: open,
    // Render the list row until the fresh fetch lands; the quota configuration
    // is detail-only and appears with the fresh data.
    placeholderData: placeholder ? { ...placeholder, quota: null } : undefined,
  })
  const detail = data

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
            <Trans>Virtual key details</Trans>
          </DialogTitle>
        </DialogHeader>
        {detail ? (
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
            <DetailField label={t`Key`}>
              <span className="inline-flex items-center gap-1">
                <KeyValue value={detail.key} />
                <CopyButton text={detail.key} label={t`Copy key`} />
              </span>
            </DetailField>
            <DetailField label={t`Enabled`}>
              <Badge variant={detail.enable ? "green" : "gray"}>
                {detail.enable ? t`Enabled` : t`Disabled`}
              </Badge>
            </DetailField>
            <DetailField label={t`Quota`}>
              <div className="flex flex-col gap-1.5">
                <QuotaUsageDetails
                  usage={detail.quota_usage}
                  currency={currency}
                />
                {(detail.quota?.daily || detail.quota?.monthly) && (
                  <span>
                    {t`Over limit`}:{" "}
                    {detail.quota?.over_limit === "degrade" ? (
                      <>
                        {t`Degrade`}
                        {detail.quota.degraded_priority !== null &&
                          detail.quota.degraded_priority !== undefined && (
                            <>
                              {" · "}
                              {t`Priority`}{" "}
                              <span className="font-mono">
                                {detail.quota.degraded_priority}
                              </span>
                            </>
                          )}
                      </>
                    ) : (
                      t`Reject`
                    )}
                  </span>
                )}
              </div>
            </DetailField>
            <DetailField label={t`Created At`}>
              {formatDateTime(i18n.locale, detail.created_at)}
            </DetailField>
            <DetailField label={t`Updated At`}>
              {formatDateTime(i18n.locale, detail.updated_at)}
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

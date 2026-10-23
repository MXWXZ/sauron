import { Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import { useEffect, type ReactNode } from "react"

import { Badge } from "@/components/ui/badge"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  getVirtualKey,
  virtualKeyQueryKey,
  type VirtualKeyData,
} from "./api.ts"
import { CopyButton } from "./copy-button.tsx"
import { formatDateTime } from "./format.ts"
import { KeyValue } from "./key-value.tsx"

/**
 * Read-only virtual-key detail dialog: renders the list row immediately and
 * refetches the key by id while open, closing itself on failure
 * (`apiRequest` has already toasted it).
 */
export function ViewVirtualKeyDialog({
  open,
  onOpenChange,
  vk,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  vk: VirtualKeyData
}) {
  const { i18n, t } = useLingui()
  const { data, isError } = useQuery({
    queryKey: virtualKeyQueryKey(vk.id),
    queryFn: async () => (await getVirtualKey(vk.id)).data,
    enabled: open,
    // Render the row from the list until the fresh fetch lands.
    placeholderData: vk,
  })
  const detail = data ?? vk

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
            <Trans>Virtual key details</Trans>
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
          <DetailField label={t`Key`}>
            <span className="inline-flex items-center gap-1">
              {/* Remount per key so a reveal never carries over to another
                  target when the dialog is reused. */}
              <KeyValue key={detail.id} value={detail.key} />
              <CopyButton text={detail.key} label={t`Copy key`} />
            </span>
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

/** Label + value row; the label column is fixed-width. */
function DetailField({
  label,
  children,
}: {
  label: string
  children: ReactNode
}) {
  return (
    <div className="grid grid-cols-[88px_1fr] items-center gap-2">
      <span className="text-muted-foreground">{label}</span>
      <span className="break-all">{children}</span>
    </div>
  )
}

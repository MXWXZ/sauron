import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react"
import { Trans } from "@lingui/react/macro"

import { FormRow } from "@/components/form-row.tsx"
import { PriorityField } from "@/components/priority-field.tsx"
import {
  DailyQuotaFields,
  MonthlyQuotaFields,
} from "@/components/quota-fields.tsx"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { useBillingCurrency } from "../settings/api.ts"
import type { QuotaOverLimit } from "./api.ts"
import type { VirtualKeyQuotaDraft } from "./quota.ts"

/**
 * Virtual-key quota fields shared by the create and edit dialogs: daily and
 * monthly limits (UTC resets) plus the over-limit behavior and, for
 * "degrade", the degraded priority.
 */
export function VkQuotaFields({
  idPrefix,
  draft,
  onChange,
}: {
  idPrefix: string
  draft: VirtualKeyQuotaDraft
  onChange: (patch: Partial<VirtualKeyQuotaDraft>) => void
}) {
  const { i18n } = useLingui()
  const currency = useBillingCurrency()
  const overLimitItems: { value: QuotaOverLimit; label: string }[] = [
    { value: "reject", label: i18n._(msg`Reject`) },
    { value: "degrade", label: i18n._(msg`Degrade`) },
  ]

  return (
    <>
      <DailyQuotaFields
        idPrefix={idPrefix}
        draft={draft}
        currency={currency}
        onChange={onChange}
      />
      <MonthlyQuotaFields
        idPrefix={idPrefix}
        draft={draft}
        currency={currency}
        onChange={onChange}
      />
      <FormRow
        htmlFor={`${idPrefix}-over-limit`}
        label={<Trans>Over limit</Trans>}
        hint={{
          label: i18n._(msg`Over limit`),
          content: (
            <Trans>Applied when a daily or monthly limit is reached.</Trans>
          ),
        }}
      >
        <Select
          value={draft.overLimit}
          items={overLimitItems}
          onValueChange={(value) => {
            if (value !== null) {
              onChange({ overLimit: value as QuotaOverLimit })
            }
          }}
        >
          <SelectTrigger id={`${idPrefix}-over-limit`} className="w-full">
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {overLimitItems.map((item) => (
              <SelectItem key={item.value} value={item.value}>
                {item.label}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </FormRow>
      {draft.overLimit === "degrade" && (
        <PriorityField
          id={`${idPrefix}-degraded-priority`}
          label={<Trans>Degraded priority</Trans>}
          value={draft.degradedPriority}
          onChange={(degradedPriority) => onChange({ degradedPriority })}
        />
      )}
    </>
  )
}

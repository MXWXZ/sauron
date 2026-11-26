import { Trans, useLingui } from "@lingui/react/macro"

import {
  MoneyInput,
  ResetDayInput,
  TimeInput,
  ZoneLabel,
} from "@/components/billing-input.tsx"
import { FormRow } from "@/components/form-row.tsx"
import { getUserUtcOffsetLabel } from "@/lib/format.ts"
import type { QuotaDraft } from "@/lib/quota.ts"

/** Shared explanation shown by the quota labels' question-mark hint. */
function QuotaHint({ currency }: { currency: string }) {
  return (
    <Trans>
      Leave a limit empty to leave that period unlimited. Limits are in{" "}
      {currency}.
    </Trans>
  )
}

/** Daily limit and reset time on one row; an empty limit is unlimited. */
export function DailyQuotaFields({
  idPrefix,
  draft,
  currency,
  onChange,
}: {
  idPrefix: string
  draft: QuotaDraft
  currency: string
  onChange: (patch: Partial<QuotaDraft>) => void
}) {
  const { t } = useLingui()
  return (
    <FormRow
      label={
        <ZoneLabel
          label={<Trans>Daily</Trans>}
          zone={getUserUtcOffsetLabel()}
          hint={{ label: t`Daily`, content: <QuotaHint currency={currency} /> }}
        />
      }
    >
      <div className="grid grid-cols-2 gap-2">
        <MoneyInput
          compact
          id={`${idPrefix}-daily-limit`}
          label={<Trans>Limit</Trans>}
          value={draft.dailyLimit}
          onChange={(dailyLimit) => onChange({ dailyLimit })}
        />
        <TimeInput
          compact
          id={`${idPrefix}-daily-reset`}
          label={<Trans>Reset</Trans>}
          value={draft.dailyReset}
          endOfDay
          onChange={(dailyReset) => onChange({ dailyReset })}
        />
      </div>
    </FormRow>
  )
}

/** Monthly limit, reset day and reset time on one row. */
export function MonthlyQuotaFields({
  idPrefix,
  draft,
  currency,
  onChange,
}: {
  idPrefix: string
  draft: QuotaDraft
  currency: string
  onChange: (patch: Partial<QuotaDraft>) => void
}) {
  const { t } = useLingui()
  return (
    <FormRow
      label={
        <ZoneLabel
          label={<Trans>Monthly</Trans>}
          zone={getUserUtcOffsetLabel()}
          hint={{
            label: t`Monthly`,
            content: <QuotaHint currency={currency} />,
          }}
        />
      }
    >
      <div className="grid grid-cols-3 gap-2">
        <MoneyInput
          compact
          id={`${idPrefix}-monthly-limit`}
          label={<Trans>Limit</Trans>}
          value={draft.monthlyLimit}
          onChange={(monthlyLimit) => onChange({ monthlyLimit })}
        />
        <ResetDayInput
          compact
          id={`${idPrefix}-monthly-reset-day`}
          label={<Trans>Reset day</Trans>}
          value={draft.monthlyResetDay}
          onChange={(monthlyResetDay) => onChange({ monthlyResetDay })}
        />
        <TimeInput
          compact
          id={`${idPrefix}-monthly-reset`}
          label={<Trans>Reset</Trans>}
          value={draft.monthlyReset}
          endOfDay
          onChange={(monthlyReset) => onChange({ monthlyReset })}
        />
      </div>
    </FormRow>
  )
}

/**
 * Both quota periods used by the upstream quota tab. An empty daily or
 * monthly limit leaves that period unlimited.
 */
export function QuotaLimitFields({
  idPrefix,
  draft,
  currency,
  onChange,
}: {
  idPrefix: string
  draft: QuotaDraft
  currency: string
  onChange: (patch: Partial<QuotaDraft>) => void
}) {
  return (
    <div className="flex flex-col gap-4">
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
    </div>
  )
}

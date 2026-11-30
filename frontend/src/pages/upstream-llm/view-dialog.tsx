import { Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import { ChevronDown } from "lucide-react"
import { Fragment, useEffect, useState, type ReactNode } from "react"

import { CopyButton } from "@/components/copy-button.tsx"
import { DetailField } from "@/components/detail-field.tsx"
import { KeyValue } from "@/components/key-value.tsx"
import { BadgeActionButton } from "@/components/model-schema/model-badges.tsx"
import { ModelSummary } from "@/components/model-schema/model-summary.tsx"
import { QuotaUsageDetails } from "@/components/quota-usage.tsx"
import { Badge } from "@/components/ui/badge"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Spinner } from "@/components/ui/spinner"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import {
  formatDateTime,
  formatInteger,
  formatSeconds,
  getUserUtcOffsetLabel,
} from "@/lib/format.ts"
import { formatMoney } from "@/lib/money.ts"
import { useBillingCurrency } from "../settings/api.ts"
import {
  upstreamLlmDetailQuery,
  type UpstreamLlmListItem,
  type UpstreamPricing,
} from "./api.ts"
import { ModelEndpointsViewDialog } from "./model-endpoints-view-dialog.tsx"
import {
  effectivePeriodPrices,
  isEveryDay,
  pricingDraftFromApi,
} from "./pricing.ts"
import { EndpointBadges } from "./provider-badge.tsx"
import { UpstreamStatusCell } from "./status-cell.tsx"

/** Placeholder for detail-only fields while the full entry is loading. */
function LoadingValue() {
  return (
    <span className="inline-block h-4 w-40 animate-pulse rounded-md bg-muted" />
  )
}

/** `" · "`-joined price fragments, skipping empty amounts. */
function PriceText({
  items,
  currency,
  prefix = false,
}: {
  items: { label: ReactNode; amount: string | null | undefined }[]
  currency: string
  /** Prefix a `" · "` when at least one price is set. */
  prefix?: boolean
}) {
  const set = items.filter(
    (item) => item.amount != null && item.amount !== ""
  ) as { label: ReactNode; amount: string }[]
  return (
    <>
      {prefix && set.length > 0 && " · "}
      {set.map((item, index) => (
        <Fragment key={index}>
          {index > 0 && " · "}
          {item.label}: {formatMoney(item.amount, currency)}
        </Fragment>
      ))}
    </>
  )
}

/** Per-model base prices and their ordered time periods (user timezone). */
function PricingSummary({
  pricing,
  currency,
}: {
  pricing: UpstreamPricing | null
  currency: string
}) {
  const draft = pricingDraftFromApi(pricing)
  const models = Object.entries(draft)
  const zone = getUserUtcOffsetLabel()
  if (models.length === 0) {
    return (
      <p className="text-muted-foreground">
        <Trans>No pricing configured.</Trans>
      </p>
    )
  }
  return (
    <div className="flex flex-col gap-2">
      <p className="text-xs text-muted-foreground">
        <Trans>Prices are per 1M tokens.</Trans>
      </p>
      <ul className="flex flex-col gap-2">
        {models.map(([model, entry]) => (
          <li
            key={model}
            className="flex flex-col gap-1 rounded-md border p-2 text-xs"
          >
            <span className="font-mono break-all">{model}</span>
            <span>
              <PriceText
                currency={currency}
                items={[
                  { label: <Trans>Input</Trans>, amount: entry.input },
                  { label: <Trans>Output</Trans>, amount: entry.output },
                  { label: <Trans>Cached</Trans>, amount: entry.cachedInput },
                ]}
              />
            </span>
            {entry.periods.length > 0 && (
              <ul className="flex flex-col gap-0.5 text-muted-foreground">
                {entry.periods.map((period, index) => {
                  const prices = effectivePeriodPrices(entry, period)
                  const everyDay = isEveryDay(period.days)
                  return (
                    <li key={index}>
                      {everyDay ? (
                        <Trans>Every day</Trans>
                      ) : (
                        period.days.join(", ")
                      )}{" "}
                      {period.start}–{period.end} {zone}
                      <PriceText
                        prefix
                        currency={currency}
                        items={[
                          {
                            label: <Trans>Input</Trans>,
                            amount: prices.input,
                          },
                          {
                            label: <Trans>Output</Trans>,
                            amount: prices.output,
                          },
                          {
                            label: <Trans>Cached</Trans>,
                            amount: prices.cachedInput,
                          },
                        ]}
                      />
                    </li>
                  )
                })}
              </ul>
            )}
          </li>
        ))}
      </ul>
    </div>
  )
}

/**
 * Read-only upstream detail: renders the placeholder row, then fetches the
 * detail-only fields while open.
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
  const currency = useBillingCurrency()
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
  /** Model whose read-only endpoint view is open. */
  const [endpointsModel, setEndpointsModel] = useState<string | null>(null)

  useEffect(() => {
    if (isError) {
      onOpenChange(false)
    }
  }, [isError, onOpenChange])

  return (
    <>
      <Dialog
        open={open}
        onOpenChange={(next) => {
          if (!next) {
            setEndpointsModel(null)
          }
          onOpenChange(next)
        }}
      >
        <DialogContent className="sm:max-w-lg">
          <DialogHeader>
            <DialogTitle>
              <Trans>Upstream LLM details</Trans>
            </DialogTitle>
          </DialogHeader>
          {summary ? (
            <Tabs defaultValue="basic" className="pb-2">
              <TabsList variant="line">
                <TabsTrigger value="basic">
                  <Trans>Basic info</Trans>
                </TabsTrigger>
                <TabsTrigger value="pricing">
                  <Trans>Pricing</Trans>
                </TabsTrigger>
                <TabsTrigger value="quota">
                  <Trans>Quota</Trans>
                </TabsTrigger>
              </TabsList>
              <TabsContent value="basic" className="py-4">
                <div className="flex flex-col gap-3 text-sm">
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
                    <EndpointBadges endpoints={summary.endpoints} />
                  </DetailField>
                  <DetailField label={t`OpenAI Base`}>
                    {detail ? (
                      detail.openai_base === "" ? (
                        <span className="text-muted-foreground">
                          <Trans>Not set</Trans>
                        </span>
                      ) : (
                        <span className="break-all">{detail.openai_base}</span>
                      )
                    ) : (
                      <LoadingValue />
                    )}
                  </DetailField>
                  <DetailField label={t`Anthropic Base`}>
                    {detail ? (
                      detail.anthropic_base === "" ? (
                        <span className="text-muted-foreground">
                          <Trans>Not set</Trans>
                        </span>
                      ) : (
                        <span className="break-all">
                          {detail.anthropic_base}
                        </span>
                      )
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
                          <CopyButton
                            text={detail.api_key}
                            label={t`Copy API key`}
                          />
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
                    {detail ? (
                      formatInteger(i18n.locale, detail.max_retry)
                    ) : (
                      <LoadingValue />
                    )}
                  </DetailField>
                  <DetailField label={t`Max cooldown`}>
                    {detail ? (
                      formatSeconds(i18n.locale, detail.max_cooldown)
                    ) : (
                      <LoadingValue />
                    )}
                  </DetailField>
                  <DetailField label={t`Max concurrency`}>
                    {detail ? (
                      detail.max_concurrency === 0 ? (
                        t`Unlimited`
                      ) : (
                        formatInteger(i18n.locale, detail.max_concurrency)
                      )
                    ) : (
                      <LoadingValue />
                    )}
                  </DetailField>
                  <DetailField label={t`Model`}>
                    <ModelSummary
                      models={models}
                      badgeAction={
                        detail
                          ? (model) => (
                              <BadgeActionButton
                                label={t`Model endpoints for ${model}`}
                                className={
                                  Object.hasOwn(detail.model_endpoints, model)
                                    ? "text-primary"
                                    : "text-muted-foreground"
                                }
                                onClick={() => setEndpointsModel(model)}
                              >
                                <ChevronDown className="size-3" />
                              </BadgeActionButton>
                            )
                          : undefined
                      }
                    />
                  </DetailField>
                  <DetailField label={t`Status`}>
                    <UpstreamStatusCell
                      lastError={summary.last_error}
                      failureCount={summary.failure_count}
                      cooldownUntil={summary.cooldown_until}
                      limitCooldownUntil={summary.limit_cooldown_until}
                      limitReason={summary.limit_reason}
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
                    {detail ? (
                      formatDateTime(i18n.locale, detail.updated_at)
                    ) : (
                      <LoadingValue />
                    )}
                  </DetailField>
                </div>
              </TabsContent>
              <TabsContent value="pricing" className="py-4">
                {detail ? (
                  <PricingSummary
                    pricing={detail.pricing}
                    currency={currency}
                  />
                ) : (
                  <LoadingValue />
                )}
              </TabsContent>
              <TabsContent value="quota" className="py-4 text-sm">
                <QuotaUsageDetails quota={summary.quota} currency={currency} />
              </TabsContent>
            </Tabs>
          ) : isPending ? (
            <div className="flex h-32 items-center justify-center">
              <Spinner className="size-5" />
            </div>
          ) : null}
        </DialogContent>
      </Dialog>
      {endpointsModel !== null && detail && (
        <ModelEndpointsViewDialog
          open
          onOpenChange={(next) => {
            if (!next) {
              setEndpointsModel(null)
            }
          }}
          model={endpointsModel}
          endpoints={detail.model_endpoints[endpointsModel] ?? detail.endpoints}
          overridden={Object.hasOwn(detail.model_endpoints, endpointsModel)}
        />
      )}
    </>
  )
}

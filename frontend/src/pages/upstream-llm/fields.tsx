import { Trans, useLingui } from "@lingui/react/macro"
import { EyeIcon, EyeOffIcon } from "lucide-react"
import { useId, useMemo, useState } from "react"

import { FormRow } from "@/components/form-row.tsx"
import { NumberField } from "@/components/number-field.tsx"
import type { ModelSchemas } from "@/components/model-schema/types.ts"
import { QuotaLimitFields } from "@/components/quota-fields.tsx"
import {
  DropdownMenu,
  DropdownMenuCheckboxItem,
  DropdownMenuContent,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { FieldGroup } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/components/ui/input-group"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import {
  quotaDraftFromApi,
  quotaDraftToApi,
  quotaDraftValid,
  sameQuota,
  type QuotaDraft,
} from "@/lib/quota.ts"
import {
  MAX_INT32,
  parseNonNegativeInt,
  parsePositiveInt,
} from "@/lib/parse-int.ts"
import { useBillingCurrency } from "../settings/api.ts"
import {
  ENDPOINTS,
  MAX_BASE_URL_LENGTH,
  MAX_NAME_LENGTH,
  endpointProvider,
  type UpstreamLlmCreateInput,
  type UpstreamLlmData,
  type UpstreamLlmEndpoint,
  type UpstreamLlmUpdateInput,
} from "./api.ts"
import { ModelField } from "./model-field.tsx"
import {
  pricingDraftFromApi,
  pricingDraftValid,
  pricingFromDraft,
  samePricing,
  type PricingDraft,
} from "./pricing.ts"
import { PricingEditor } from "./pricing-editor.tsx"
import { EndpointBadge } from "./provider-badge.tsx"

/** Form draft shared by the create and edit dialogs (all values as strings). */
export type UpstreamLlmDraft = {
  name: string
  endpoints: UpstreamLlmEndpoint[]
  modelSchema: ModelSchemas
  /** Set when the user edits the badge box; a background detail refetch
   *  replaces the schema object and must not count as a user change. */
  modelSchemaDirty: boolean
  /** Base URL of the OpenAI-compatible endpoints. */
  openaiBase: string
  /** Base URL of the Anthropic `messages` endpoint. */
  anthropicBase: string
  apiKey: string
  /** Idle timeout, in seconds, as entered. */
  idleTimeout: string
  /** Total timeout, in seconds, as entered. */
  timeout: string
  /** Consecutive failures allowed before cooldown, as entered. */
  maxRetry: string
  /** Maximum cooldown, in seconds, as entered. */
  maxCooldown: string
  /** Maximum concurrent requests, as entered; empty/0 means unlimited. */
  maxConcurrency: string
  pricing: PricingDraft
  quota: QuotaDraft
}

/** Create-form defaults for the two timeouts, in seconds. */
export const DEFAULT_IDLE_TIMEOUT = 300
export const DEFAULT_TIMEOUT = 900
/** Create-form defaults for the breaker thresholds. */
export const DEFAULT_MAX_RETRY = 3
export const DEFAULT_MAX_COOLDOWN = 600
/** Create-form default for the concurrency cap (unlimited). */
export const DEFAULT_MAX_CONCURRENCY = 0
/** Shared content sizing for the create and edit dialogs. */
export const UPSTREAM_LLM_DIALOG_CLASS =
  "sm:max-w-xl [--form-row-label-width:9rem]"

/** Parse a duration in seconds; a positive signed 32-bit integer, or `null`. */
function parseSeconds(value: string) {
  return parsePositiveInt(value, MAX_INT32)
}

/** Default model-list URL; empty while the base URL is still empty. */
function modelsEndpointUrl(base: string) {
  const trimmed = base.trim().replace(/\/+$/, "")
  return trimmed === "" ? "" : `${trimmed}/models`
}

/** Parsed and validated draft values shared by both payload builders. */
function parseDraft(draft: UpstreamLlmDraft) {
  const idleTimeout = parseSeconds(draft.idleTimeout)
  const timeout = parseSeconds(draft.timeout)
  const maxCooldown = parseSeconds(draft.maxCooldown)
  const maxRetry = parseNonNegativeInt(draft.maxRetry, MAX_INT32)
  const maxConcurrency =
    draft.maxConcurrency === ""
      ? 0
      : parseNonNegativeInt(draft.maxConcurrency, MAX_INT32)
  const needsOpenAI = draft.endpoints.some(
    (endpoint) => endpointProvider(endpoint) === "openai"
  )
  const needsAnthropic = draft.endpoints.some(
    (endpoint) => endpointProvider(endpoint) === "anthropic"
  )
  if (
    draft.name === "" ||
    draft.endpoints.length === 0 ||
    Object.keys(draft.modelSchema).length === 0 ||
    (needsOpenAI && draft.openaiBase.trim() === "") ||
    (needsAnthropic && draft.anthropicBase.trim() === "") ||
    idleTimeout === null ||
    timeout === null ||
    maxRetry === null ||
    maxCooldown === null ||
    maxConcurrency === null ||
    !pricingDraftValid(draft.pricing) ||
    !quotaDraftValid(draft.quota)
  ) {
    return null
  }
  return { idleTimeout, timeout, maxRetry, maxCooldown, maxConcurrency }
}

/** Clone draft: copy every value except the name, which must be unique. */
export function cloneDraft(llm: UpstreamLlmData): UpstreamLlmDraft {
  return {
    name: "",
    endpoints: [...llm.endpoints],
    modelSchema: llm.model_schema,
    modelSchemaDirty: false,
    openaiBase: llm.openai_base,
    anthropicBase: llm.anthropic_base,
    apiKey: llm.api_key,
    idleTimeout: String(llm.idle_timeout),
    timeout: String(llm.timeout),
    maxRetry: String(llm.max_retry),
    maxCooldown: String(llm.max_cooldown),
    maxConcurrency: String(llm.max_concurrency),
    pricing: pricingDraftFromApi(llm.pricing),
    quota: quotaDraftFromApi(llm.quota),
  }
}

/**
 * Build the create payload from the draft, or `null` while required fields are
 * missing. At least one endpoint and one model are required; the API key may
 * be empty.
 */
export function draftToCreateInput(
  draft: UpstreamLlmDraft
): UpstreamLlmCreateInput | null {
  const parsed = parseDraft(draft)
  if (parsed === null) {
    return null
  }
  return {
    name: draft.name,
    endpoints: draft.endpoints,
    model_schema: draft.modelSchema,
    openai_base: draft.openaiBase,
    anthropic_base: draft.anthropicBase,
    api_key: draft.apiKey,
    idle_timeout: parsed.idleTimeout,
    timeout: parsed.timeout,
    max_retry: parsed.maxRetry,
    max_cooldown: parsed.maxCooldown,
    max_concurrency: parsed.maxConcurrency,
    pricing: pricingFromDraft(draft.pricing),
    quota: quotaDraftToApi(draft.quota),
  }
}

/** Whether two endpoint selections contain the same set (order-insensitive). */
function sameEndpoints(
  left: UpstreamLlmEndpoint[],
  right: UpstreamLlmEndpoint[]
) {
  return (
    left.length === right.length &&
    left.every((endpoint) => right.includes(endpoint))
  )
}

/**
 * Build the PATCH payload with only the changed fields, or `null` when the
 * form is invalid or nothing changed. The API key is prefilled from the saved
 * entry, so an untouched key is never sent while clearing it sends `""`.
 */
export function draftToUpdateInput(
  draft: UpstreamLlmDraft,
  llm: UpstreamLlmData
): UpstreamLlmUpdateInput | null {
  const parsed = parseDraft(draft)
  if (parsed === null) {
    return null
  }
  const input: UpstreamLlmUpdateInput = {}
  if (draft.name !== llm.name) {
    input.name = draft.name
  }
  if (!sameEndpoints(draft.endpoints, llm.endpoints)) {
    input.endpoints = draft.endpoints
  }
  if (draft.modelSchemaDirty) {
    input.model_schema = draft.modelSchema
  }
  if (draft.apiKey !== llm.api_key) {
    input.api_key = draft.apiKey
  }
  if (parsed.idleTimeout !== llm.idle_timeout) {
    input.idle_timeout = parsed.idleTimeout
  }
  if (parsed.timeout !== llm.timeout) {
    input.timeout = parsed.timeout
  }
  if (parsed.maxRetry !== llm.max_retry) {
    input.max_retry = parsed.maxRetry
  }
  if (parsed.maxCooldown !== llm.max_cooldown) {
    input.max_cooldown = parsed.maxCooldown
  }
  if (parsed.maxConcurrency !== llm.max_concurrency) {
    input.max_concurrency = parsed.maxConcurrency
  }
  if (!samePricing(draft.pricing, llm.pricing)) {
    input.pricing = pricingFromDraft(draft.pricing)
  }
  if (!sameQuota(draft.quota, llm.quota)) {
    input.quota = quotaDraftToApi(draft.quota)
  }
  if (
    Object.keys(input).length === 0 &&
    draft.openaiBase === llm.openai_base &&
    draft.anthropicBase === llm.anthropic_base
  ) {
    return null
  }
  // Whenever anything is submitted, send both bases so the backend validates
  // the merged state; an unused base is submitted as "".
  input.openai_base = draft.openaiBase
  input.anthropic_base = draft.anthropicBase
  return input
}

/**
 * Endpoint multi-select: the dropdown lists the gateway endpoint ids, and the
 * selected ones render as protocol-colored badges with a remove button.
 */
function EndpointsField({
  value,
  onChange,
}: {
  value: UpstreamLlmEndpoint[]
  onChange: (endpoints: UpstreamLlmEndpoint[]) => void
}) {
  const { t } = useLingui()
  const selected = new Set(value)

  function toggle(endpoint: UpstreamLlmEndpoint, checked: boolean) {
    const next = new Set(value)
    if (checked) {
      next.add(endpoint)
    } else {
      next.delete(endpoint)
    }
    onChange(ENDPOINTS.filter((item) => next.has(item)))
  }

  return (
    <FormRow label={<Trans>Endpoints</Trans>} required>
      <DropdownMenu>
        {/* Non-native trigger so the badges can carry their own buttons. */}
        <DropdownMenuTrigger
          nativeButton={false}
          render={<div />}
          aria-label={t`Endpoints`}
          aria-required
          className="flex min-h-9 w-full cursor-pointer flex-wrap items-center gap-1 rounded-md border border-input bg-transparent px-2.5 py-1 text-sm shadow-xs transition-[color,box-shadow] outline-none focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
        >
          {value.length === 0 ? (
            <span className="px-1 text-muted-foreground">
              <Trans>Select endpoints</Trans>
            </span>
          ) : (
            value.map((endpoint) => (
              <EndpointBadge
                key={endpoint}
                endpoint={endpoint}
                onRemove={() => toggle(endpoint, false)}
              />
            ))
          )}
        </DropdownMenuTrigger>
        <DropdownMenuContent align="start" className="min-w-52">
          {ENDPOINTS.map((endpoint) => (
            <DropdownMenuCheckboxItem
              key={endpoint}
              checked={selected.has(endpoint)}
              onCheckedChange={(checked) => toggle(endpoint, checked)}
            >
              {endpoint}
            </DropdownMenuCheckboxItem>
          ))}
        </DropdownMenuContent>
      </DropdownMenu>
    </FormRow>
  )
}

/** The shared field set of the create and edit dialogs. */
export function UpstreamLlmFields({
  draft,
  onChange,
}: {
  draft: UpstreamLlmDraft
  onChange: (patch: Partial<UpstreamLlmDraft>) => void
}) {
  const { t } = useLingui()
  const id = useId()
  const [showApiKey, setShowApiKey] = useState(false)
  // Dialog-local override of the derived Model URL; never submitted. Changing
  // an endpoint or base resets it so the URL follows the configured base again.
  const [modelsUrlOverride, setModelsUrlOverride] = useState<string | null>(
    null
  )
  const needsOpenAI = draft.endpoints.some(
    (endpoint) => endpointProvider(endpoint) === "openai"
  )
  const needsAnthropic = draft.endpoints.some(
    (endpoint) => endpointProvider(endpoint) === "anthropic"
  )
  // Auto-fetch prefers a declared protocol with a base, then any filled base.
  const modelFetchBase =
    [
      needsOpenAI ? draft.openaiBase : "",
      needsAnthropic ? draft.anthropicBase : "",
      draft.openaiBase,
      draft.anthropicBase,
    ].find((base) => base.trim() !== "") ?? ""
  const modelsUrl = modelsUrlOverride ?? modelsEndpointUrl(modelFetchBase)
  const currency = useBillingCurrency()
  const pricingValid = useMemo(
    () => pricingDraftValid(draft.pricing),
    [draft.pricing]
  )
  const quotaValid = useMemo(() => quotaDraftValid(draft.quota), [draft.quota])

  /** Endpoint/base changes invalidate a manual Model URL override. */
  function changeModelSource(patch: Partial<UpstreamLlmDraft>) {
    setModelsUrlOverride(null)
    onChange(patch)
  }

  return (
    <Tabs defaultValue="basic">
      <TabsList variant="line">
        <TabsTrigger value="basic">
          <Trans>Basic info</Trans>
        </TabsTrigger>
        <TabsTrigger value="pricing">
          <Trans>Pricing</Trans>
          {!pricingValid && (
            <span
              aria-hidden
              className="size-1.5 rounded-full bg-destructive"
            />
          )}
        </TabsTrigger>
        <TabsTrigger value="quota">
          <Trans>Quota</Trans>
          {!quotaValid && (
            <span
              aria-hidden
              className="size-1.5 rounded-full bg-destructive"
            />
          )}
        </TabsTrigger>
      </TabsList>
      <TabsContent value="basic" className="pt-4">
        <FieldGroup className="gap-4">
          <FormRow htmlFor={`${id}-name`} label={<Trans>Name</Trans>} required>
            <Input
              id={`${id}-name`}
              maxLength={MAX_NAME_LENGTH}
              aria-required
              value={draft.name}
              onChange={(e) => onChange({ name: e.target.value })}
            />
          </FormRow>
          <EndpointsField
            value={draft.endpoints}
            onChange={(endpoints) => changeModelSource({ endpoints })}
          />
          <FormRow
            htmlFor={`${id}-openai-base`}
            label={<Trans>OpenAI Base</Trans>}
            required={needsOpenAI}
            hint={{
              label: t`OpenAI Base`,
              content: <Trans>Used for chat/completions and responses.</Trans>,
            }}
          >
            <Input
              id={`${id}-openai-base`}
              maxLength={MAX_BASE_URL_LENGTH}
              placeholder="https://api.openai.com/v1"
              aria-required={needsOpenAI}
              value={draft.openaiBase}
              onChange={(e) =>
                changeModelSource({ openaiBase: e.target.value })
              }
            />
          </FormRow>
          <FormRow
            htmlFor={`${id}-anthropic-base`}
            label={<Trans>Anthropic Base</Trans>}
            required={needsAnthropic}
            hint={{
              label: t`Anthropic Base`,
              content: <Trans>Used for Anthropic APIs.</Trans>,
            }}
          >
            <Input
              id={`${id}-anthropic-base`}
              maxLength={MAX_BASE_URL_LENGTH}
              placeholder="https://api.anthropic.com"
              aria-required={needsAnthropic}
              value={draft.anthropicBase}
              onChange={(e) =>
                changeModelSource({ anthropicBase: e.target.value })
              }
            />
          </FormRow>
          <FormRow
            htmlFor={`${id}-models-url`}
            label={<Trans>Model URL</Trans>}
            muted
            hint={{
              label: t`Model URL`,
              content: (
                <span className="flex flex-col gap-1">
                  <Trans>
                    Full URL queried by Auto-fetch; defaults to the selected
                    base plus /models.
                  </Trans>
                  <Trans>This value is not saved.</Trans>
                </span>
              ),
            }}
          >
            <Input
              id={`${id}-models-url`}
              className="font-mono text-xs text-muted-foreground"
              maxLength={MAX_BASE_URL_LENGTH}
              placeholder="https://api.openai.com/v1/models"
              value={modelsUrl}
              onChange={(e) => setModelsUrlOverride(e.target.value)}
            />
          </FormRow>
          <FormRow htmlFor={`${id}-api-key`} label={<Trans>API Key</Trans>}>
            <InputGroup>
              <InputGroupInput
                id={`${id}-api-key`}
                className="font-mono text-xs"
                type={showApiKey ? "text" : "password"}
                autoComplete="off"
                value={draft.apiKey}
                onChange={(e) => onChange({ apiKey: e.target.value })}
              />
              <InputGroupAddon align="inline-end">
                <InputGroupButton
                  size="icon-xs"
                  aria-label={showApiKey ? t`Hide API key` : t`Show API key`}
                  onClick={() => setShowApiKey((v) => !v)}
                >
                  {showApiKey ? <EyeOffIcon /> : <EyeIcon />}
                </InputGroupButton>
              </InputGroupAddon>
            </InputGroup>
          </FormRow>
          <div className="grid grid-cols-2 gap-x-6 gap-y-4">
            <NumberField
              id={`${id}-idle-timeout`}
              title={<Trans>Idle timeout</Trans>}
              hintLabel={t`Idle timeout`}
              hint={
                <Trans>
                  Maximum time to wait for new data before closing the request.
                </Trans>
              }
              value={draft.idleTimeout}
              unit={<Trans>seconds</Trans>}
              onChange={(idleTimeout) => onChange({ idleTimeout })}
            />
            <NumberField
              id={`${id}-timeout`}
              title={<Trans>Total timeout</Trans>}
              hintLabel={t`Total timeout`}
              hint={
                <Trans>Total time limit for one request to the upstream.</Trans>
              }
              value={draft.timeout}
              unit={<Trans>seconds</Trans>}
              onChange={(timeout) => onChange({ timeout })}
            />
            <NumberField
              id={`${id}-max-retry`}
              title={<Trans>Max retries</Trans>}
              hintLabel={t`Max retries`}
              hint={
                <Trans>
                  Consecutive failures allowed before the upstream enters
                  cooldown.
                </Trans>
              }
              value={draft.maxRetry}
              unit={<Trans>times</Trans>}
              min={0}
              onChange={(maxRetry) => onChange({ maxRetry })}
            />
            <NumberField
              id={`${id}-max-cooldown`}
              title={<Trans>Max cooldown</Trans>}
              hintLabel={t`Max cooldown`}
              hint={<Trans>Upper bound of the exponential cooldown.</Trans>}
              value={draft.maxCooldown}
              unit={<Trans>seconds</Trans>}
              onChange={(maxCooldown) => onChange({ maxCooldown })}
            />
            <NumberField
              id={`${id}-max-concurrency`}
              title={<Trans>Max concurrency</Trans>}
              hintLabel={t`Max concurrency`}
              hint={
                <Trans>Maximum concurrent requests; 0 means unlimited.</Trans>
              }
              value={draft.maxConcurrency}
              unit={<Trans>requests</Trans>}
              min={0}
              onChange={(maxConcurrency) => onChange({ maxConcurrency })}
            />
          </div>
          <ModelField
            id={`${id}-model`}
            schema={draft.modelSchema}
            onChange={(modelSchema) =>
              onChange({ modelSchema, modelSchemaDirty: true })
            }
            url={modelsUrl}
            apiKey={draft.apiKey}
          />
        </FieldGroup>
      </TabsContent>
      <TabsContent value="pricing">
        <PricingEditor
          draft={draft.pricing}
          modelIds={Object.keys(draft.modelSchema)}
          onChange={(pricing) => onChange({ pricing })}
        />
      </TabsContent>
      <TabsContent value="quota" className="pt-4">
        <QuotaLimitFields
          idPrefix={`${id}-quota`}
          draft={draft.quota}
          currency={currency}
          onChange={(patch) =>
            onChange({ quota: { ...draft.quota, ...patch } })
          }
        />
      </TabsContent>
    </Tabs>
  )
}

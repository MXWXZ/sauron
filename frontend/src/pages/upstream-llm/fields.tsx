import { Trans, useLingui } from "@lingui/react/macro"
import { EyeIcon, EyeOffIcon } from "lucide-react"
import { useId, useMemo, useState, type ReactNode } from "react"

import { FormRow } from "@/components/form-row.tsx"
import { NumberField } from "@/components/number-field.tsx"
import type { ModelSchemas } from "@/components/model-schema/types.ts"
import { QuotaLimitFields } from "@/components/quota-fields.tsx"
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
  MAX_BASE_URL_LENGTH,
  MAX_NAME_LENGTH,
  canonicalEndpoints,
  hasEndpointProvider,
  type EndpointProvider,
  type UpstreamLlmBatchCreateInput,
  type UpstreamLlmBatchTemplate,
  type UpstreamLlmBatchUpdateInput,
  type UpstreamLlmCreateInput,
  type UpstreamLlmData,
  type UpstreamLlmEndpoint,
  type UpstreamLlmModelEndpoints,
  type UpstreamLlmUpdateInput,
} from "./api.ts"
import { batchCreateItemsValid, type BatchCreateItem } from "./batch-create.ts"
import { EndpointsField } from "./endpoints-field.tsx"
import { ModelField } from "./model-field.tsx"
import {
  pricingDraftFromApi,
  pricingDraftValid,
  pricingFromDraft,
  samePricing,
  type PricingDraft,
} from "./pricing.ts"
import { PricingEditor } from "./pricing-editor.tsx"

/** Form draft shared by the create and edit dialogs (all values as strings). */
export type UpstreamLlmDraft = {
  name: string
  endpoints: UpstreamLlmEndpoint[]
  /** Per-model endpoint overrides; models absent here use `endpoints`. */
  modelEndpoints: UpstreamLlmModelEndpoints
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

/** Whether the default or any per-model selection needs `provider`. */
function draftNeedsProvider(
  draft: UpstreamLlmDraft,
  provider: EndpointProvider
) {
  return (
    hasEndpointProvider(draft.endpoints, provider) ||
    Object.values(draft.modelEndpoints).some((endpoints) =>
      hasEndpointProvider(endpoints, provider)
    )
  )
}

/**
 * Drop overrides for models no longer declared by the schema: the backend
 * rejects them, and an override without a model has no effect.
 */
function pruneModelEndpoints(
  schema: ModelSchemas,
  modelEndpoints: UpstreamLlmModelEndpoints
): UpstreamLlmModelEndpoints {
  const models = new Set(Object.keys(schema))
  return Object.fromEntries(
    Object.entries(modelEndpoints).filter(([model]) => models.has(model))
  )
}

/** Parsed numeric fields shared by single and batch create payloads. */
type ParsedDraft = {
  idleTimeout: number
  timeout: number
  maxRetry: number
  maxCooldown: number
  maxConcurrency: number
}

/** Parsed values shared by single and batch create payloads. */
function parseTemplate(draft: UpstreamLlmDraft): ParsedDraft | null {
  const idleTimeout = parseSeconds(draft.idleTimeout)
  const timeout = parseSeconds(draft.timeout)
  const maxCooldown = parseSeconds(draft.maxCooldown)
  const maxRetry = parseNonNegativeInt(draft.maxRetry, MAX_INT32)
  const maxConcurrency =
    draft.maxConcurrency === ""
      ? 0
      : parseNonNegativeInt(draft.maxConcurrency, MAX_INT32)
  const needsOpenAI = draftNeedsProvider(draft, "openai")
  const needsAnthropic = draftNeedsProvider(draft, "anthropic")
  if (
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

/** Parsed values of a single create/update; a name is required. */
function parseDraft(draft: UpstreamLlmDraft) {
  return draft.name === "" ? null : parseTemplate(draft)
}

/** Full draft of a stored upstream, including its name and API key. */
function draftFromApi(llm: UpstreamLlmData): UpstreamLlmDraft {
  return {
    name: llm.name,
    endpoints: [...llm.endpoints],
    modelEndpoints: { ...llm.model_endpoints },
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

/** Seed an edit draft from a stored upstream. */
export function editDraft(llm: UpstreamLlmData): UpstreamLlmDraft {
  return draftFromApi(llm)
}

/** Clone draft: copy the configuration but clear the name and API key. */
export function cloneDraft(llm: UpstreamLlmData): UpstreamLlmDraft {
  return { ...draftFromApi(llm), name: "", apiKey: "" }
}

/** Fields shared by every upstream of a create or batch create. */
function draftToTemplate(
  draft: UpstreamLlmDraft,
  parsed: ParsedDraft
): UpstreamLlmBatchTemplate {
  return {
    endpoints: draft.endpoints,
    model_endpoints: canonicalModelEndpoints(draft.modelEndpoints),
    model_schema: draft.modelSchema,
    openai_base: draft.openaiBase,
    anthropic_base: draft.anthropicBase,
    idle_timeout: parsed.idleTimeout,
    timeout: parsed.timeout,
    max_retry: parsed.maxRetry,
    max_cooldown: parsed.maxCooldown,
    max_concurrency: parsed.maxConcurrency,
    pricing: pricingFromDraft(draft.pricing),
    quota: quotaDraftToApi(draft.quota),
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
    api_key: draft.apiKey,
    ...draftToTemplate(draft, parsed),
  }
}

/**
 * Build the batch create payload from the shared template and per-upstream
 * name/API-key rows, or `null` while either is invalid.
 */
export function draftToBatchCreateInput(
  draft: UpstreamLlmDraft,
  items: BatchCreateItem[]
): UpstreamLlmBatchCreateInput | null {
  const parsed = parseTemplate(draft)
  if (parsed === null || !batchCreateItemsValid(items)) {
    return null
  }
  return {
    template: draftToTemplate(draft, parsed),
    items: items.map(({ name, apiKey }) => ({ name, api_key: apiKey })),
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

/** Whether two override maps hold the same models and endpoint sets. */
function sameModelEndpoints(
  left: UpstreamLlmModelEndpoints,
  right: UpstreamLlmModelEndpoints
) {
  const models = Object.keys(left)
  return (
    models.length === Object.keys(right).length &&
    models.every(
      (model) =>
        Object.hasOwn(right, model) && sameEndpoints(left[model], right[model])
    )
  )
}

/** Canonicalize each override to the gateway's endpoint order. */
function canonicalModelEndpoints(
  modelEndpoints: UpstreamLlmModelEndpoints
): UpstreamLlmModelEndpoints {
  return Object.fromEntries(
    Object.entries(modelEndpoints).map(([model, endpoints]) => [
      model,
      canonicalEndpoints(endpoints),
    ])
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
  if (!sameModelEndpoints(draft.modelEndpoints, llm.model_endpoints)) {
    input.model_endpoints = canonicalModelEndpoints(draft.modelEndpoints)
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
 * Build the shared patch of a batch update from the template's draft, or
 * `null` when nothing changed. Name and API key are never part of the patch.
 */
export function draftToBatchUpdateInput(
  draft: UpstreamLlmDraft,
  llm: UpstreamLlmData
): UpstreamLlmBatchUpdateInput["patch"] | null {
  const input = draftToUpdateInput(draft, llm)
  if (input === null) {
    return null
  }
  const patch: UpstreamLlmUpdateInput = { ...input }
  delete patch.name
  delete patch.api_key
  // A single update always carries both bases for merged-state validation; a
  // shared batch patch only carries the bases the user actually changed.
  if (draft.openaiBase === llm.openai_base) {
    delete patch.openai_base
  }
  if (draft.anthropicBase === llm.anthropic_base) {
    delete patch.anthropic_base
  }
  return Object.keys(patch).length === 0 ? null : patch
}

/** The shared field set of the create and edit dialogs. */
export function UpstreamLlmFields({
  draft,
  onChange,
  batchTabContent,
  showIdentity = true,
  autoFetchApiKey,
}: {
  draft: UpstreamLlmDraft
  onChange: (patch: Partial<UpstreamLlmDraft>) => void
  /** Create-only "Batch add" tab content. */
  batchTabContent?: ReactNode
  /** Render the Name and API Key rows; hidden for shared batch edits. */
  showIdentity?: boolean
  /** API key used by Auto-fetch; defaults to the draft's key. */
  autoFetchApiKey?: string
}) {
  const { t } = useLingui()
  const id = useId()
  const [showApiKey, setShowApiKey] = useState(false)

  // Dialog-local override of the derived Model URL; never submitted. Changing
  // an endpoint or base resets it so the URL follows the configured base again.
  const [modelsUrlOverride, setModelsUrlOverride] = useState<string | null>(
    null
  )
  const needsOpenAI = draftNeedsProvider(draft, "openai")
  const needsAnthropic = draftNeedsProvider(draft, "anthropic")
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
        {batchTabContent != null && (
          <TabsTrigger value="batch">
            <Trans>Batch add</Trans>
          </TabsTrigger>
        )}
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
          {showIdentity && (
            <FormRow
              htmlFor={`${id}-name`}
              label={<Trans>Name</Trans>}
              required
            >
              <Input
                id={`${id}-name`}
                maxLength={MAX_NAME_LENGTH}
                aria-required
                value={draft.name}
                onChange={(e) => onChange({ name: e.target.value })}
              />
            </FormRow>
          )}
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
          {showIdentity && (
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
          )}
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
              onChange({
                modelSchema,
                modelSchemaDirty: true,
                modelEndpoints: pruneModelEndpoints(
                  modelSchema,
                  draft.modelEndpoints
                ),
              })
            }
            url={modelsUrl}
            apiKey={autoFetchApiKey ?? draft.apiKey}
            defaultEndpoints={draft.endpoints}
            modelEndpoints={draft.modelEndpoints}
            onModelEndpointsChange={(modelEndpoints) =>
              onChange({ modelEndpoints })
            }
          />
        </FieldGroup>
      </TabsContent>
      {batchTabContent != null && (
        <TabsContent value="batch" className="pt-4">
          {batchTabContent}
        </TabsContent>
      )}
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

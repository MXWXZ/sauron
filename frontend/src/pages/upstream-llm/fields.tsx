import { Trans, useLingui } from "@lingui/react/macro"
import { EyeIcon, EyeOffIcon } from "lucide-react"
import { useId, useState, type ReactNode } from "react"

import { FormRow } from "@/components/form-row.tsx"
import type { ModelSchemas } from "@/components/model-schema/types.ts"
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
  InputGroupText,
} from "@/components/ui/input-group"
import {
  MAX_INT32,
  parseNonNegativeInt,
  parsePositiveInt,
} from "@/lib/parse-int.ts"
import {
  ENDPOINTS,
  MAX_BASE_URL_LENGTH,
  MAX_NAME_LENGTH,
  type UpstreamLlmCreateInput,
  type UpstreamLlmData,
  type UpstreamLlmEndpoint,
  type UpstreamLlmUpdateInput,
} from "./api.ts"
import { ModelField } from "./model-field.tsx"
import { modelsEndpointUrl } from "./models.ts"
import { EndpointBadge } from "./provider-badge.tsx"

/** Form draft shared by the create and edit dialogs (all values as strings). */
export type UpstreamLlmDraft = {
  name: string
  endpoints: UpstreamLlmEndpoint[]
  modelSchema: ModelSchemas
  /** Set when the user edits the badge box; a background detail refetch
   *  replaces the schema object and must not count as a user change. */
  modelSchemaDirty: boolean
  baseUrl: string
  apiKey: string
  /** Idle timeout, in seconds, as entered. */
  idleTimeout: string
  /** Total timeout, in seconds, as entered. */
  timeout: string
  /** Consecutive failures allowed before cooldown, as entered. */
  maxRetry: string
  /** Maximum cooldown, in seconds, as entered. */
  maxCooldown: string
}

/** Create-form defaults for the two timeouts, in seconds. */
export const DEFAULT_IDLE_TIMEOUT = 300
export const DEFAULT_TIMEOUT = 900
/** Create-form defaults for the breaker thresholds. */
export const DEFAULT_MAX_RETRY = 3
export const DEFAULT_MAX_COOLDOWN = 600
/** Shared content sizing for the create and edit dialogs. */
export const UPSTREAM_LLM_DIALOG_CLASS = "sm:max-w-2xl"

/** Parse a duration in seconds; a positive signed 32-bit integer, or `null`. */
function parseSeconds(value: string) {
  return parsePositiveInt(value, MAX_INT32)
}

/** Parsed and validated draft values shared by both payload builders. */
function parseDraft(draft: UpstreamLlmDraft) {
  const idleTimeout = parseSeconds(draft.idleTimeout)
  const timeout = parseSeconds(draft.timeout)
  const maxCooldown = parseSeconds(draft.maxCooldown)
  const maxRetry = parseNonNegativeInt(draft.maxRetry, MAX_INT32)
  if (
    draft.name === "" ||
    draft.endpoints.length === 0 ||
    Object.keys(draft.modelSchema).length === 0 ||
    draft.baseUrl === "" ||
    idleTimeout === null ||
    timeout === null ||
    maxRetry === null ||
    maxCooldown === null
  ) {
    return null
  }
  return { idleTimeout, timeout, maxRetry, maxCooldown }
}

/** Clone draft: copy every value except the name, which must be unique. */
export function cloneDraft(llm: UpstreamLlmData): UpstreamLlmDraft {
  return {
    name: "",
    endpoints: [...llm.endpoints],
    modelSchema: llm.model_schema,
    modelSchemaDirty: false,
    baseUrl: llm.base_url,
    apiKey: llm.api_key,
    idleTimeout: String(llm.idle_timeout),
    timeout: String(llm.timeout),
    maxRetry: String(llm.max_retry),
    maxCooldown: String(llm.max_cooldown),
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
    base_url: draft.baseUrl,
    api_key: draft.apiKey,
    idle_timeout: parsed.idleTimeout,
    timeout: parsed.timeout,
    max_retry: parsed.maxRetry,
    max_cooldown: parsed.maxCooldown,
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
  if (draft.baseUrl !== llm.base_url) {
    input.base_url = draft.baseUrl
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
  return Object.keys(input).length > 0 ? input : null
}

/** Integer input with a unit suffix and a help hint. */
function NumberField({
  id,
  title,
  hintLabel,
  hint,
  value,
  unit,
  min = 1,
  onChange,
}: {
  id: string
  title: ReactNode
  hintLabel: string
  hint: ReactNode
  value: string
  unit: ReactNode
  /** Smallest accepted value. */
  min?: number
  onChange: (value: string) => void
}) {
  return (
    <FormRow
      htmlFor={id}
      label={title}
      required
      hint={{ label: hintLabel, content: hint }}
    >
      <InputGroup>
        <InputGroupInput
          id={id}
          type="number"
          min={min}
          step={1}
          aria-required
          value={value}
          onChange={(event) => onChange(event.target.value)}
        />
        <InputGroupAddon align="inline-end">
          <InputGroupText>{unit}</InputGroupText>
        </InputGroupAddon>
      </InputGroup>
    </FormRow>
  )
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
  // A dialog-local override of the derived Model URL; never submitted.
  // Editing the base URL clears it, so the URL follows the base again.
  const [modelsUrlOverride, setModelsUrlOverride] = useState<string | null>(
    null
  )
  const modelsUrl = modelsUrlOverride ?? modelsEndpointUrl(draft.baseUrl)

  return (
    <FieldGroup className="gap-4 pt-4">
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
        onChange={(endpoints) => onChange({ endpoints })}
      />
      <FormRow
        htmlFor={`${id}-base-url`}
        label={<Trans>Base URL</Trans>}
        required
      >
        <Input
          id={`${id}-base-url`}
          maxLength={MAX_BASE_URL_LENGTH}
          aria-required
          value={draft.baseUrl}
          onChange={(e) => {
            onChange({ baseUrl: e.target.value })
            setModelsUrlOverride(null)
          }}
        />
      </FormRow>
      <FormRow
        htmlFor={`${id}-models-url`}
        label={<Trans>Model URL</Trans>}
        muted
        hint={{
          label: t`Model URL`,
          content: <Trans>Not saved; only used for Auto-fetch.</Trans>,
        }}
      >
        <Input
          id={`${id}-models-url`}
          className="text-muted-foreground"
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
              Consecutive failures allowed before the upstream enters cooldown.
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
      </div>
      <ModelField
        // The fetched schemas belong to one Model URL; remount to abort an
        // in-flight fetch and reset its state when the URL changes.
        key={modelsUrl}
        id={`${id}-model`}
        schema={draft.modelSchema}
        onChange={(modelSchema) =>
          onChange({ modelSchema, modelSchemaDirty: true })
        }
        modelsUrl={modelsUrl}
        apiKey={draft.apiKey}
      />
    </FieldGroup>
  )
}

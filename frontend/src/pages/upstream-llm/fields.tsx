import { Trans, useLingui } from "@lingui/react/macro"
import { EyeIcon, EyeOffIcon } from "lucide-react"
import { useId, useState, type ReactNode } from "react"

import { HintIcon } from "@/components/hint-icon.tsx"
import type { ModelSchemas } from "@/components/model-schema/types.ts"
import {
  Field,
  FieldDescription,
  FieldGroup,
  FieldLabel,
} from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
  InputGroupText,
} from "@/components/ui/input-group"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { parsePositiveInt } from "@/lib/parse-int.ts"
import {
  MAX_BASE_URL_LENGTH,
  MAX_NAME_LENGTH,
  PROVIDERS,
  PROVIDER_LABELS,
  type UpstreamLlmCreateInput,
  type UpstreamLlmData,
  type UpstreamLlmProvider,
  type UpstreamLlmUpdateInput,
} from "./api.ts"
import { ModelField } from "./model-field.tsx"
import { chatEndpointUrl, modelsEndpointUrl } from "./models.ts"

/** Form draft shared by the create and edit dialogs (all values as strings). */
export type UpstreamLlmDraft = {
  name: string
  provider: UpstreamLlmProvider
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
}

/** Create-form defaults for the two timeouts, in seconds. */
export const DEFAULT_IDLE_TIMEOUT = 300
export const DEFAULT_TIMEOUT = 900

/** Largest timeout accepted by the backend (the field is a signed 32-bit int). */
const MAX_TIMEOUT = 2_147_483_647

/** Parse a timeout in seconds; a positive signed 32-bit integer, or `null`. */
function parseTimeout(value: string) {
  return parsePositiveInt(value, MAX_TIMEOUT)
}

/** Parsed and validated draft values shared by both payload builders. */
function parseDraft(draft: UpstreamLlmDraft) {
  const idleTimeout = parseTimeout(draft.idleTimeout)
  const timeout = parseTimeout(draft.timeout)
  if (
    draft.name === "" ||
    Object.keys(draft.modelSchema).length === 0 ||
    draft.baseUrl === "" ||
    idleTimeout === null ||
    timeout === null
  ) {
    return null
  }
  return { idleTimeout, timeout }
}

/** Clone draft: copy every value except the name, which must be unique. */
export function cloneDraft(llm: UpstreamLlmData): UpstreamLlmDraft {
  return {
    name: "",
    provider: llm.provider,
    modelSchema: llm.model_schema,
    modelSchemaDirty: false,
    baseUrl: llm.base_url,
    apiKey: llm.api_key,
    idleTimeout: String(llm.idle_timeout),
    timeout: String(llm.timeout),
  }
}

/**
 * Build the create payload from the draft, or `null` while required fields are
 * missing. At least one model is required; the API key may be empty.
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
    provider: draft.provider,
    model_schema: draft.modelSchema,
    base_url: draft.baseUrl,
    api_key: draft.apiKey,
    idle_timeout: parsed.idleTimeout,
    timeout: parsed.timeout,
  }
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
  if (draft.provider !== llm.provider) {
    input.provider = draft.provider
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
  return Object.keys(input).length > 0 ? input : null
}

/** Positive-integer timeout input with a seconds suffix and a help hint. */
function TimeoutField({
  id,
  title,
  hintLabel,
  hint,
  value,
  onChange,
}: {
  id: string
  title: ReactNode
  hintLabel: string
  hint: ReactNode
  value: string
  onChange: (value: string) => void
}) {
  return (
    <Field>
      <FieldLabel htmlFor={id} required>
        <span className="inline-flex items-center gap-1">
          {title}
          <HintIcon label={hintLabel}>{hint}</HintIcon>
        </span>
      </FieldLabel>
      <InputGroup>
        <InputGroupInput
          id={id}
          type="number"
          min={1}
          step={1}
          aria-required
          value={value}
          onChange={(event) => onChange(event.target.value)}
        />
        <InputGroupAddon align="inline-end">
          <InputGroupText>
            <Trans>seconds</Trans>
          </InputGroupText>
        </InputGroupAddon>
      </InputGroup>
    </Field>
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
  const finalUrl = chatEndpointUrl(draft.provider, draft.baseUrl)
  const modelsUrl = modelsUrlOverride ?? modelsEndpointUrl(draft.baseUrl)

  return (
    <FieldGroup className="gap-4 pt-4">
      <Field>
        <FieldLabel htmlFor={`${id}-name`} required>
          <Trans>Name</Trans>
        </FieldLabel>
        <Input
          id={`${id}-name`}
          maxLength={MAX_NAME_LENGTH}
          aria-required
          value={draft.name}
          onChange={(e) => onChange({ name: e.target.value })}
        />
      </Field>
      <Field>
        <FieldLabel htmlFor={`${id}-provider`} required>
          <Trans>Provider</Trans>
        </FieldLabel>
        <Select
          value={draft.provider}
          // Without `items`, Select.Value renders the raw lowercase value.
          items={PROVIDER_LABELS}
          onValueChange={(value) => {
            if (value !== null) {
              onChange({ provider: value })
            }
          }}
        >
          <SelectTrigger id={`${id}-provider`} className="w-full" aria-required>
            <SelectValue />
          </SelectTrigger>
          <SelectContent>
            {PROVIDERS.map((p) => (
              <SelectItem key={p} value={p}>
                {PROVIDER_LABELS[p]}
              </SelectItem>
            ))}
          </SelectContent>
        </Select>
      </Field>
      <Field>
        <FieldLabel htmlFor={`${id}-base-url`} required>
          <Trans>Base URL</Trans>
        </FieldLabel>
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
        <FieldDescription className="break-all">
          <Trans>Final URL: {finalUrl}</Trans>
        </FieldDescription>
        <FieldDescription className="flex flex-wrap items-center gap-1.5">
          <label htmlFor={`${id}-models-url`} className="shrink-0">
            <Trans>Model URL:</Trans>
          </label>
          <Input
            id={`${id}-models-url`}
            className="h-7 min-w-0 flex-1"
            value={modelsUrl}
            onChange={(e) => setModelsUrlOverride(e.target.value)}
          />
        </FieldDescription>
      </Field>
      <Field>
        <FieldLabel htmlFor={`${id}-api-key`}>
          <Trans>API Key</Trans>
        </FieldLabel>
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
      </Field>
      <div className="grid grid-cols-2 gap-4">
        <TimeoutField
          id={`${id}-idle-timeout`}
          title={<Trans>Idle timeout</Trans>}
          hintLabel={t`Idle timeout`}
          hint={
            <Trans>
              Maximum time to wait for new data before closing the request.
            </Trans>
          }
          value={draft.idleTimeout}
          onChange={(idleTimeout) => onChange({ idleTimeout })}
        />
        <TimeoutField
          id={`${id}-timeout`}
          title={<Trans>Total timeout</Trans>}
          hintLabel={t`Total timeout`}
          hint={
            <Trans>Total time limit for one request to the upstream.</Trans>
          }
          value={draft.timeout}
          onChange={(timeout) => onChange({ timeout })}
        />
      </div>
      <ModelField
        // Fetched schemas belong to one provider + Model URL; remount to abort
        // an in-flight fetch and reset its state when either changes.
        key={`${draft.provider}|${modelsUrl}`}
        id={`${id}-model`}
        schema={draft.modelSchema}
        onChange={(modelSchema) =>
          onChange({ modelSchema, modelSchemaDirty: true })
        }
        provider={draft.provider}
        modelsUrl={modelsUrl}
        apiKey={draft.apiKey}
      />
    </FieldGroup>
  )
}

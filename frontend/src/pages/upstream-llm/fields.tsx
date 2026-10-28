import { Trans, useLingui } from "@lingui/react/macro"
import { EyeIcon, EyeOffIcon } from "lucide-react"
import { useId, useState } from "react"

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
} from "@/components/ui/input-group"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import {
  MAX_BASE_URL_LENGTH,
  MAX_NAME_LENGTH,
  PROVIDERS,
  PROVIDER_LABELS,
  type UpstreamLlmCreateInput,
  type UpstreamLlmData,
  type UpstreamLlmModelSchemas,
  type UpstreamLlmProvider,
  type UpstreamLlmUpdateInput,
} from "./api.ts"
import { ModelField } from "./model-field.tsx"
import { chatEndpointUrl, modelsEndpointUrl } from "./models.ts"

/** Form draft shared by the create and edit dialogs (all values as strings). */
export type UpstreamLlmDraft = {
  name: string
  provider: UpstreamLlmProvider
  modelSchema: UpstreamLlmModelSchemas
  /** Set when the user edits the badge box; a background detail refetch
   *  replaces the schema object and must not count as a user change. */
  modelSchemaDirty: boolean
  baseUrl: string
  apiKey: string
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
  }
}

/**
 * Build the create payload from the draft, or `null` while required fields are
 * missing. At least one model is required; the API key may be empty.
 */
export function draftToCreateInput(
  draft: UpstreamLlmDraft
): UpstreamLlmCreateInput | null {
  if (
    draft.name === "" ||
    Object.keys(draft.modelSchema).length === 0 ||
    draft.baseUrl === ""
  ) {
    return null
  }
  return {
    name: draft.name,
    provider: draft.provider,
    model_schema: draft.modelSchema,
    base_url: draft.baseUrl,
    api_key: draft.apiKey,
  }
}

/**
 * Build the PATCH payload with only the changed fields, or `null` when the
 * form is invalid or nothing changed. An untouched API key is never sent.
 */
export function draftToUpdateInput(
  draft: UpstreamLlmDraft,
  llm: UpstreamLlmData
): UpstreamLlmUpdateInput | null {
  if (
    draft.name === "" ||
    Object.keys(draft.modelSchema).length === 0 ||
    draft.baseUrl === ""
  ) {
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
  if (draft.apiKey !== "") {
    input.api_key = draft.apiKey
  }
  return Object.keys(input).length > 0 ? input : null
}

/** The shared field set of the create and edit dialogs. */
export function UpstreamLlmFields({
  draft,
  onChange,
  apiKeyPlaceholder,
  storedApiKey,
}: {
  draft: UpstreamLlmDraft
  onChange: (patch: Partial<UpstreamLlmDraft>) => void
  apiKeyPlaceholder?: string
  /** Saved key used for auto-fetch when the edit form leaves the field empty. */
  storedApiKey?: string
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
  // The edit form intentionally keeps the API key blank until it is replaced,
  // so auto-fetch falls back to the saved key.
  const effectiveApiKey =
    draft.apiKey.trim() === "" ? (storedApiKey ?? "") : draft.apiKey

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
          className="font-mono"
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
            className="h-7 min-w-0 flex-1 font-mono text-xs"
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
            className="font-mono"
            type={showApiKey ? "text" : "password"}
            autoComplete="off"
            placeholder={apiKeyPlaceholder}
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
        apiKey={effectiveApiKey}
      />
    </FieldGroup>
  )
}

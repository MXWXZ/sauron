import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { EyeIcon, EyeOffIcon } from "lucide-react"
import { useId, useState } from "react"

import {
  Field,
  FieldDescription,
  FieldError,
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
  MAX_U32,
  PROVIDERS,
  PROVIDER_LABELS,
  parseOptionalCount,
  type UpstreamLlmCreateInput,
  type UpstreamLlmData,
  type UpstreamLlmProvider,
  type UpstreamLlmUpdateInput,
} from "./api.ts"
import { ModelField } from "./model-field.tsx"
import { chatEndpointUrl } from "./models.ts"

/** Form draft shared by the create and edit dialogs (all values as strings). */
export type UpstreamLlmDraft = {
  name: string
  provider: UpstreamLlmProvider
  model: string
  baseUrl: string
  apiKey: string
  maxConcurrent: string
}

/**
 * Build the create payload from the draft, or `null` while required fields are
 * missing or the limit is invalid.
 */
export function draftToCreateInput(
  draft: UpstreamLlmDraft
): UpstreamLlmCreateInput | null {
  const maxConcurrent = parseOptionalCount(draft.maxConcurrent)
  if (
    draft.name === "" ||
    draft.model === "" ||
    draft.baseUrl === "" ||
    draft.apiKey === "" ||
    maxConcurrent === undefined
  ) {
    return null
  }
  const input: UpstreamLlmCreateInput = {
    name: draft.name,
    provider: draft.provider,
    model: draft.model,
    base_url: draft.baseUrl,
    api_key: draft.apiKey,
  }
  // An empty limit means "no limit", so leave it out entirely.
  if (typeof maxConcurrent === "number") {
    input.max_concurrent = maxConcurrent
  }
  return input
}

/**
 * Build the PATCH payload with only the changed fields, or `null` when the
 * form is invalid or nothing changed. An untouched API key is never sent, and
 * an emptied limit sends `null` to clear it.
 */
export function draftToUpdateInput(
  draft: UpstreamLlmDraft,
  llm: UpstreamLlmData
): UpstreamLlmUpdateInput | null {
  const maxConcurrent = parseOptionalCount(draft.maxConcurrent)
  if (
    draft.name === "" ||
    draft.model === "" ||
    draft.baseUrl === "" ||
    maxConcurrent === undefined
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
  if (draft.model !== llm.model) {
    input.model = draft.model
  }
  if (draft.baseUrl !== llm.base_url) {
    input.base_url = draft.baseUrl
  }
  if (draft.apiKey !== "") {
    input.api_key = draft.apiKey
  }
  if (maxConcurrent !== llm.max_concurrent) {
    input.max_concurrent = maxConcurrent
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
  const { i18n, t } = useLingui()
  const id = useId()
  const [showApiKey, setShowApiKey] = useState(false)
  const maxConcurrentInvalid =
    parseOptionalCount(draft.maxConcurrent) === undefined
  const finalUrl = chatEndpointUrl(draft.provider, draft.baseUrl)
  // The edit form intentionally keeps the API key blank until it is replaced,
  // so auto-fetch falls back to the saved key.
  const effectiveApiKey =
    draft.apiKey.trim() === "" ? (storedApiKey ?? "") : draft.apiKey

  return (
    <FieldGroup className="gap-4 pt-4">
      <Field>
        <FieldLabel htmlFor={`${id}-name`}>
          <Trans>Name</Trans>
        </FieldLabel>
        <Input
          id={`${id}-name`}
          maxLength={MAX_NAME_LENGTH}
          value={draft.name}
          onChange={(e) => onChange({ name: e.target.value })}
        />
      </Field>
      <Field>
        <FieldLabel htmlFor={`${id}-provider`}>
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
          <SelectTrigger id={`${id}-provider`} className="w-full">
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
        <FieldLabel htmlFor={`${id}-base-url`}>
          <Trans>Base URL</Trans>
        </FieldLabel>
        <Input
          id={`${id}-base-url`}
          className="font-mono"
          maxLength={MAX_BASE_URL_LENGTH}
          value={draft.baseUrl}
          onChange={(e) => onChange({ baseUrl: e.target.value })}
        />
        <FieldDescription className="break-all">
          <Trans>Final URL: {finalUrl}</Trans>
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
        // Fetched models belong to one provider + base URL; remount to drop
        // stale suggestions when either changes.
        key={`${draft.provider}|${draft.baseUrl}`}
        id={`${id}-model`}
        value={draft.model}
        onChange={(model) => onChange({ model })}
        provider={draft.provider}
        baseUrl={draft.baseUrl}
        apiKey={effectiveApiKey}
      />
      <Field data-invalid={maxConcurrentInvalid}>
        <FieldLabel htmlFor={`${id}-max-concurrent`}>
          <Trans>Max concurrent</Trans>
        </FieldLabel>
        <Input
          id={`${id}-max-concurrent`}
          type="number"
          min={0}
          step={1}
          placeholder={i18n._(msg`No limit`)}
          value={draft.maxConcurrent}
          aria-invalid={maxConcurrentInvalid}
          onChange={(e) => onChange({ maxConcurrent: e.target.value })}
        />
        {maxConcurrentInvalid && (
          <FieldError>
            <Trans>Enter a whole number between 0 and {MAX_U32}.</Trans>
          </FieldError>
        )}
      </Field>
    </FieldGroup>
  )
}

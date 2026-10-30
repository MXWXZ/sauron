import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { Braces } from "lucide-react"
import { lazy, Suspense, useId, useState } from "react"

import { IconButton } from "@/components/icon-button.tsx"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  Field,
  FieldError,
  FieldGroup,
  FieldLabel,
  FieldTitle,
} from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { InputGroup } from "@/components/ui/input-group"
import { Spinner } from "@/components/ui/spinner"
import type { ModelSchema, ModelSchemas } from "./types.ts"

// CodeMirror is heavy; load the editor only when the dialog is first opened.
const JsonEditor = lazy(() =>
  import("./json-editor.tsx").then((module) => ({
    default: module.JsonEditor,
  }))
)

/** Non-negative safe integer, as required by the numeric schema fields. */
function isNonNegativeInteger(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0
}

/** Non-negative integer typed into an input; `""` is the empty draft. */
function isValidIntegerInput(value: string) {
  return /^\d+$/.test(value) && Number.isSafeInteger(Number(value))
}

/** A non-empty numeric draft that is not a valid non-negative integer. */
function isInvalidIntegerInput(value: string) {
  return value !== "" && !isValidIntegerInput(value)
}

/** The four schema fields editable on the left side. */
type SchemaFields = {
  id: string
  name: string
  contextWindow: string
  maxOutputTokens: string
}

/** Default schema shown when creating a model, tagged with its owner. */
function defaultSchema(defaultOwner: string): ModelSchema {
  return {
    id: "",
    object: "model",
    owned_by: defaultOwner,
    input_modalities: ["text"],
    output_modalities: ["text"],
    effort: {
      supported_levels: ["low", "high", "max"],
      default_level: "high",
    },
    api_capabilities: {
      anthropic_messages: {
        system_prompt_update: "in-history",
      },
    },
  }
}

/** Initial editor schema: the existing entry, or the owner template. */
function initialEditorSchema(
  defaultOwner: string,
  existing: ModelSchema | undefined,
  initialId: string | undefined
): ModelSchema {
  if (!existing) {
    return defaultSchema(defaultOwner)
  }
  return { ...existing, id: initialId ?? existing.id }
}

/** Read the four editable fields out of a schema. */
function fieldsOf(schema: ModelSchema): SchemaFields {
  return {
    id: schema.id,
    name: typeof schema.name === "string" ? schema.name : "",
    contextWindow: isNonNegativeInteger(schema.context_window)
      ? String(schema.context_window)
      : "",
    maxOutputTokens: isNonNegativeInteger(schema.max_output_tokens)
      ? String(schema.max_output_tokens)
      : "",
  }
}

/** Apply the four editable fields to `schema`, preserving every other key. */
function schemaWithFields(
  schema: ModelSchema,
  fields: SchemaFields
): ModelSchema {
  const next: ModelSchema = { ...schema, id: fields.id }
  if (fields.name === "") {
    delete next.name
  } else {
    next.name = fields.name
  }
  if (fields.contextWindow === "") {
    delete next.context_window
  } else {
    next.context_window = Number(fields.contextWindow)
  }
  if (fields.maxOutputTokens === "") {
    delete next.max_output_tokens
  } else {
    next.max_output_tokens = Number(fields.maxOutputTokens)
  }
  return next
}

type EditorState = {
  /** Full schema; extra keys are preserved and saved. */
  schema: ModelSchema
  fields: SchemaFields
  jsonText: string
  jsonError: string | null
}

/**
 * Create/edit dialog for one model schema. The left form and the right JSON
 * editor stay in sync through the same four fields (`id`, `name`,
 * `context_window`, `max_output_tokens`); every other JSON key is kept in the
 * schema and saved as-is but has no form control. The parent remounts the
 * dialog on every open so it starts from the latest entry.
 */
export function ModelSchemaDialog({
  open,
  onOpenChange,
  defaultOwner,
  initialId,
  modelSchema,
  onSubmit,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  /** `owned_by` of a newly created schema's template. */
  defaultOwner: string
  /** Map key being edited; undefined when creating a model. */
  initialId?: string
  /** Current map, used to seed the editor and for the duplicate check. */
  modelSchema: ModelSchemas
  onSubmit: (id: string, schema: ModelSchema) => void
}) {
  const { i18n } = useLingui()
  const fieldId = useId()
  const existingSchema =
    initialId === undefined ? undefined : modelSchema[initialId]
  const [editor, setEditor] = useState<EditorState>(() => {
    const schema = initialEditorSchema(defaultOwner, existingSchema, initialId)
    return {
      schema,
      fields: fieldsOf(schema),
      jsonText: JSON.stringify(schema, null, 2),
      jsonError: null,
    }
  })
  // The parent remounts this dialog on every open, so seeding the latch from
  // `open` keeps the lazy editor mounted through the close animation and
  // avoids a loading flash on the first open.
  const [openedOnce] = useState(open)
  const showEditor = open || openedOnce

  const fields = editor.fields
  const trimmedId = fields.id.trim()
  const duplicate =
    trimmedId !== "" &&
    trimmedId !== initialId &&
    Object.hasOwn(modelSchema, trimmedId)
  const contextWindowInvalid = isInvalidIntegerInput(fields.contextWindow)
  const maxOutputTokensInvalid = isInvalidIntegerInput(fields.maxOutputTokens)
  const canSubmit =
    trimmedId !== "" &&
    !duplicate &&
    !contextWindowInvalid &&
    !maxOutputTokensInvalid &&
    editor.jsonError === null

  /** Apply a left-side field change to both the schema object and the JSON. */
  function updateFields(patch: Partial<SchemaFields>) {
    setEditor((prev) => {
      const nextFields = { ...prev.fields, ...patch }
      const schema = schemaWithFields(prev.schema, nextFields)
      return {
        schema,
        fields: nextFields,
        jsonText: JSON.stringify(schema, null, 2),
        jsonError: null,
      }
    })
  }

  function handleNumericChange(
    key: "contextWindow" | "maxOutputTokens",
    value: string
  ) {
    // Keep an invalid draft visible only in the input; the schema and JSON
    // keep their last valid value until the input is corrected.
    if (isInvalidIntegerInput(value)) {
      setEditor((prev) => ({
        ...prev,
        fields: { ...prev.fields, [key]: value },
      }))
      return
    }
    updateFields({ [key]: value })
  }

  /** Localized type error for one of the four editable JSON fields. */
  function schemaFieldError(value: Record<string, unknown>): string | null {
    if (value.id !== undefined && typeof value.id !== "string") {
      return i18n._(msg`"id" must be a string.`)
    }
    if (value.name !== undefined && typeof value.name !== "string") {
      return i18n._(msg`"name" must be a string.`)
    }
    if (
      value.context_window !== undefined &&
      !isNonNegativeInteger(value.context_window)
    ) {
      return i18n._(msg`"context_window" must be a non-negative integer.`)
    }
    if (
      value.max_output_tokens !== undefined &&
      !isNonNegativeInteger(value.max_output_tokens)
    ) {
      return i18n._(msg`"max_output_tokens" must be a non-negative integer.`)
    }
    return null
  }

  /** Parse the right-hand JSON and sync the four fields back to the left.
   *  `format` pretty-prints the JSON text itself when it parses. */
  function applyJsonText(text: string, format = false) {
    setEditor((prev) => {
      let parsed: unknown
      try {
        parsed = JSON.parse(text)
      } catch {
        return {
          ...prev,
          jsonText: text,
          jsonError: i18n._(msg`Invalid JSON.`),
        }
      }
      if (
        typeof parsed !== "object" ||
        parsed === null ||
        Array.isArray(parsed)
      ) {
        return {
          ...prev,
          jsonText: text,
          jsonError: i18n._(msg`Schema must be a JSON object.`),
        }
      }
      const value = parsed as Record<string, unknown>
      // Formatting is purely syntactic, so it still applies when a field has
      // the wrong type (the error stays visible).
      const output = format ? JSON.stringify(value, null, 2) : text
      const error = schemaFieldError(value)
      if (error !== null) {
        return {
          ...prev,
          jsonText: output,
          jsonError: error,
        }
      }
      const schema: ModelSchema = {
        ...value,
        id: typeof value.id === "string" ? value.id : "",
      }
      return {
        schema,
        fields: fieldsOf(schema),
        jsonText: output,
        jsonError: null,
      }
    })
  }

  function handleFormat() {
    applyJsonText(editor.jsonText, true)
  }

  function handleSubmit() {
    if (!canSubmit) {
      return
    }
    onSubmit(
      trimmedId,
      schemaWithFields(editor.schema, { ...fields, id: trimmedId })
    )
    onOpenChange(false)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="sm:max-w-[min(48rem,calc(100%-2rem))]">
        <DialogHeader>
          <DialogTitle>
            {initialId === undefined ? (
              <Trans>New model</Trans>
            ) : (
              <Trans>Edit model</Trans>
            )}
          </DialogTitle>
        </DialogHeader>
        <div className="grid gap-6 py-4 sm:grid-cols-[3fr_7fr]">
          <FieldGroup className="gap-4">
            <Field data-invalid={duplicate}>
              <FieldLabel htmlFor={`${fieldId}-id`} required>
                <Trans>ID</Trans>
              </FieldLabel>
              <Input
                id={`${fieldId}-id`}
                className="font-mono text-xs"
                value={fields.id}
                onChange={(event) => updateFields({ id: event.target.value })}
                aria-invalid={duplicate}
                aria-required
                autoFocus
              />
              {duplicate && (
                <FieldError>
                  <Trans>A model with this ID already exists.</Trans>
                </FieldError>
              )}
            </Field>
            <Field>
              <FieldLabel htmlFor={`${fieldId}-name`}>
                <Trans>Name</Trans>
              </FieldLabel>
              <Input
                id={`${fieldId}-name`}
                value={fields.name}
                onChange={(event) => updateFields({ name: event.target.value })}
              />
            </Field>
            <Field data-invalid={contextWindowInvalid}>
              <FieldLabel htmlFor={`${fieldId}-context-window`}>
                <Trans>Context Window</Trans>
              </FieldLabel>
              <Input
                id={`${fieldId}-context-window`}
                type="number"
                min={0}
                step={1}
                inputMode="numeric"
                value={fields.contextWindow}
                onChange={(event) =>
                  handleNumericChange("contextWindow", event.target.value)
                }
                aria-invalid={contextWindowInvalid}
              />
              {contextWindowInvalid && (
                <FieldError>
                  <Trans>Enter a non-negative integer.</Trans>
                </FieldError>
              )}
            </Field>
            <Field data-invalid={maxOutputTokensInvalid}>
              <FieldLabel htmlFor={`${fieldId}-max-output-tokens`}>
                <Trans>Max Output Tokens</Trans>
              </FieldLabel>
              <Input
                id={`${fieldId}-max-output-tokens`}
                type="number"
                min={0}
                step={1}
                inputMode="numeric"
                value={fields.maxOutputTokens}
                onChange={(event) =>
                  handleNumericChange("maxOutputTokens", event.target.value)
                }
                aria-invalid={maxOutputTokensInvalid}
              />
              {maxOutputTokensInvalid && (
                <FieldError>
                  <Trans>Enter a non-negative integer.</Trans>
                </FieldError>
              )}
            </Field>
          </FieldGroup>
          <Field
            data-invalid={editor.jsonError !== null}
            className="border-t border-border pt-6 sm:border-t-0 sm:border-l sm:pt-0 sm:pl-6"
          >
            <div className="flex items-center justify-between gap-2">
              <FieldTitle>
                <Trans>Schema</Trans>
              </FieldTitle>
              <IconButton
                icon={Braces}
                label={i18n._(msg`Format JSON`)}
                variant="ghost"
                size="icon-xs"
                onClick={handleFormat}
              />
            </div>
            {showEditor && (
              <Suspense
                fallback={
                  <InputGroup className="h-80 justify-center">
                    <Spinner />
                  </InputGroup>
                }
              >
                <JsonEditor
                  ariaLabel={i18n._(msg`Schema`)}
                  value={editor.jsonText}
                  onChange={applyJsonText}
                  invalid={editor.jsonError !== null}
                />
              </Suspense>
            )}
            {editor.jsonError && <FieldError>{editor.jsonError}</FieldError>}
          </Field>
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={() => onOpenChange(false)}>
            <Trans>Cancel</Trans>
          </Button>
          <Button disabled={!canSubmit} onClick={handleSubmit}>
            {initialId === undefined ? (
              <Trans>Create</Trans>
            ) : (
              <Trans>Save</Trans>
            )}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

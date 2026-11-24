import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { useMutation } from "@tanstack/react-query"
import { RefreshCw, ShieldCheck } from "lucide-react"
import { useId, useLayoutEffect, useRef, type ReactNode } from "react"

import { ModelSchemaField } from "@/components/model-schema/model-schema-field.tsx"
import type { ModelSchemas } from "@/components/model-schema/types.ts"
import { PriorityField } from "@/components/priority-field.tsx"
import { Button } from "@/components/ui/button"
import { Field, FieldGroup, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Spinner } from "@/components/ui/spinner"
import { Textarea } from "@/components/ui/textarea"
import { toast } from "@/components/ui/toast"
import { apiErrorDetail } from "@/lib/api"
import { parsePriority } from "@/lib/priority.ts"
import {
  MAX_NAME_LENGTH,
  checkRouterPolicyCel,
  type RouterPolicyCreateInput,
  type RouterPolicyData,
  type RouterPolicyUpdateInput,
} from "./api.ts"
import { ConditionLabel } from "./condition-label.tsx"
import { modelMatchExpression } from "./cel.ts"
import { ImportSchemaButton } from "./import-schema-button.tsx"
import { ModelHint } from "./model-hint.tsx"
import { PolicyLabel } from "./policy-label.tsx"
import { CelQuickAdd, PolicyQuickAdd } from "./quick-add.tsx"

/** Shared content sizing for the create and edit dialogs. */
export const ROUTER_POLICY_DIALOG_CLASS = "sm:max-w-xl"

/** Form draft shared by the create and edit dialogs (priority as a string). */
export type RouterPolicyDraft = {
  name: string
  priority: string
  modelSchema: ModelSchemas
  /** Set when the user edits the badge box; a background detail refetch
   *  replaces the schema object and must not count as a user change. */
  modelSchemaDirty: boolean
  condition: string
  policy: string
}

/**
 * Clone draft: copy every value except the name, which must be unique, and
 * bump the priority so the copy does not collide with the source.
 */
export function cloneDraft(policy: RouterPolicyData): RouterPolicyDraft {
  return {
    name: "",
    priority: String(policy.priority + 1),
    modelSchema: policy.model_schema,
    modelSchemaDirty: false,
    condition: policy.condition,
    policy: policy.policy,
  }
}

/**
 * Build the create payload from the draft, or `null` while required fields are
 * missing or the priority is not a signed 32-bit integer.
 */
export function draftToCreateInput(
  draft: RouterPolicyDraft
): RouterPolicyCreateInput | null {
  const priority = parsePriority(draft.priority)
  if (
    draft.name === "" ||
    priority === null ||
    draft.condition === "" ||
    draft.policy === ""
  ) {
    return null
  }
  return {
    name: draft.name,
    priority,
    model_schema: draft.modelSchema,
    condition: draft.condition,
    policy: draft.policy,
  }
}

/**
 * Build the PATCH payload with only the changed fields, or `null` when the
 * form is invalid or nothing changed.
 */
export function draftToUpdateInput(
  draft: RouterPolicyDraft,
  policy: RouterPolicyData
): RouterPolicyUpdateInput | null {
  const priority = parsePriority(draft.priority)
  if (
    draft.name === "" ||
    priority === null ||
    draft.condition === "" ||
    draft.policy === ""
  ) {
    return null
  }
  const input: RouterPolicyUpdateInput = {}
  if (draft.name !== policy.name) {
    input.name = draft.name
  }
  if (priority !== policy.priority) {
    input.priority = priority
  }
  if (draft.modelSchemaDirty) {
    input.model_schema = draft.modelSchema
  }
  if (draft.condition !== policy.condition) {
    input.condition = draft.condition
  }
  if (draft.policy !== policy.policy) {
    input.policy = draft.policy
  }
  return Object.keys(input).length > 0 ? input : null
}

/** CEL textarea with a per-field backend syntax check. */
function CelField({
  id,
  label,
  value,
  onChange,
  required = false,
  quickAdd,
  onSyncModels,
  syncDisabled = false,
}: {
  id: string
  label: ReactNode
  value: string
  onChange: (value: string) => void
  required?: boolean
  /** Show the matching statement builder above the textarea. */
  quickAdd?: "condition" | "policy"
  /** Fill the field from the current models; adds the Sync models button. */
  onSyncModels?: () => void
  syncDisabled?: boolean
}) {
  const { i18n } = useLingui()
  const textareaRef = useRef<HTMLTextAreaElement>(null)
  // The browser keeps selectionStart/End after blur, so the caret can still be
  // read when Insert is clicked; only a never-focused field falls back to the
  // end of the text.
  const hasFocusedRef = useRef(false)
  const pendingCaretRef = useRef<number | null>(null)

  // Restore the caret after the controlled value has been committed.
  useLayoutEffect(() => {
    const caret = pendingCaretRef.current
    if (caret === null) {
      return
    }
    pendingCaretRef.current = null
    const textarea = textareaRef.current
    if (textarea) {
      textarea.focus()
      textarea.setSelectionRange(caret, caret)
    }
  }, [value])

  const mutation = useMutation({
    // The loading toast turns into the result in place, then counts down.
    mutationFn: (expr: string) =>
      toast.promise(checkRouterPolicyCel(expr), {
        loading: { title: i18n._(msg`Checking CEL expression`) },
        success: { title: i18n._(msg`CEL expression is valid`) },
        error: (error: Error) => ({
          title: error.message,
          description: apiErrorDetail(error),
        }),
      }),
  })
  const canCheck = value.trim() !== "" && !mutation.isPending

  function insert(expression: string) {
    const textarea = textareaRef.current
    const start =
      hasFocusedRef.current && textarea ? textarea.selectionStart : value.length
    const end =
      hasFocusedRef.current && textarea ? textarea.selectionEnd : value.length
    pendingCaretRef.current = start + expression.length
    onChange(value.slice(0, start) + expression + value.slice(end))
  }

  return (
    <Field>
      {/* The action sits on the label row, right-aligned. */}
      <div className="flex items-center justify-between gap-2">
        <FieldLabel htmlFor={id} required={required}>
          {label}
        </FieldLabel>
        <div className="flex items-center gap-2">
          {onSyncModels && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={syncDisabled}
              onClick={onSyncModels}
            >
              <RefreshCw />
              <Trans>Sync models</Trans>
            </Button>
          )}
          <Button
            type="button"
            variant="outline"
            size="sm"
            disabled={!canCheck}
            onClick={() => mutation.mutate(value)}
          >
            {mutation.isPending ? <Spinner /> : <ShieldCheck />}
            <Trans>Validate</Trans>
          </Button>
        </div>
      </div>
      {quickAdd === "condition" && <CelQuickAdd onInsert={insert} />}
      {quickAdd === "policy" && <PolicyQuickAdd onInsert={insert} />}
      <Textarea
        ref={textareaRef}
        id={id}
        rows={3}
        className="font-mono text-xs"
        value={value}
        placeholder={i18n._(msg`CEL expression`)}
        aria-required={required}
        onChange={(event) => onChange(event.target.value)}
        onFocus={() => {
          hasFocusedRef.current = true
        }}
      />
    </Field>
  )
}

/** The shared field set of the create and edit dialogs. */
export function RouterPolicyFields({
  draft,
  onChange,
}: {
  draft: RouterPolicyDraft
  onChange: (patch: Partial<RouterPolicyDraft>) => void
}) {
  const id = useId()
  const modelIds = Object.keys(draft.modelSchema)

  /** Any model-schema edit (manual or imported) marks the field dirty so the
   *  edit dialog submits it. */
  function handleModelSchemaChange(modelSchema: ModelSchemas) {
    onChange({ modelSchema, modelSchemaDirty: true })
  }

  /** Replace the trigger condition with an exact model match. */
  function syncModels() {
    onChange({ condition: modelMatchExpression(modelIds) })
  }

  return (
    <FieldGroup className="gap-4 pt-4">
      <div className="grid grid-cols-2 gap-4">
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
        <PriorityField
          id={`${id}-priority`}
          value={draft.priority}
          onChange={(priority) => onChange({ priority })}
        />
      </div>
      <ModelSchemaField
        id={`${id}-model`}
        schema={draft.modelSchema}
        onChange={handleModelSchemaChange}
        defaultOwner="sauron"
        emptyLabel={<Trans>No models</Trans>}
        actions={
          <ImportSchemaButton
            schema={draft.modelSchema}
            onChange={handleModelSchemaChange}
          />
        }
        actionsFirst
        help={<ModelHint />}
      />
      <CelField
        id={`${id}-condition`}
        label={<ConditionLabel />}
        value={draft.condition}
        onChange={(condition) => onChange({ condition })}
        required
        quickAdd="condition"
        onSyncModels={syncModels}
        syncDisabled={modelIds.length === 0}
      />
      <CelField
        id={`${id}-policy`}
        label={<PolicyLabel />}
        value={draft.policy}
        onChange={(policy) => onChange({ policy })}
        required
        quickAdd="policy"
      />
    </FieldGroup>
  )
}

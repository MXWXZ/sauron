import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { useMutation } from "@tanstack/react-query"
import { ShieldCheck } from "lucide-react"
import { useId, useLayoutEffect, useRef, type ReactNode } from "react"

import { Button } from "@/components/ui/button"
import {
  Field,
  FieldContent,
  FieldError,
  FieldGroup,
  FieldLabel,
  FieldTitle,
} from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { Spinner } from "@/components/ui/spinner"
import { Switch } from "@/components/ui/switch"
import { Textarea } from "@/components/ui/textarea"
import { toast } from "@/components/ui/toast"
import { apiErrorDetail } from "@/lib/api"
import {
  MAX_NAME_LENGTH,
  MAX_PRIORITY,
  MIN_PRIORITY,
  checkRouterPolicyCel,
  parsePriority,
  type RouterPolicyCreateInput,
  type RouterPolicyData,
  type RouterPolicyUpdateInput,
} from "./api.ts"
import { ContinueMatchingLabel } from "./continue-matching-label.tsx"
import { CelQuickAdd } from "./quick-add.tsx"

/** Shared content sizing for the create and edit dialogs. */
export const ROUTER_POLICY_DIALOG_CLASS =
  "max-h-[calc(100dvh-2rem)] overflow-y-auto sm:max-w-xl"

/** Form draft shared by the create and edit dialogs (priority as a string). */
export type RouterPolicyDraft = {
  name: string
  priority: string
  condition: string
  policy: string
  continue: boolean
}

/**
 * Clone draft: copy every value except the name, which must be unique, and
 * bump the priority so the copy does not collide with the source.
 */
export function cloneDraft(policy: RouterPolicyData): RouterPolicyDraft {
  return {
    name: "",
    priority: String(policy.priority + 1),
    condition: policy.condition,
    policy: policy.policy,
    continue: policy.continue,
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
    condition: draft.condition,
    policy: draft.policy,
    continue: draft.continue,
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
  if (draft.condition !== policy.condition) {
    input.condition = draft.condition
  }
  if (draft.policy !== policy.policy) {
    input.policy = draft.policy
  }
  if (draft.continue !== policy.continue) {
    input.continue = draft.continue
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
  quickAdd = false,
}: {
  id: string
  label: ReactNode
  value: string
  onChange: (value: string) => void
  required?: boolean
  /** Show the statement builder above the textarea (condition field only). */
  quickAdd?: boolean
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
      {quickAdd && <CelQuickAdd onInsert={insert} />}
      <Textarea
        ref={textareaRef}
        id={id}
        className="min-h-24 font-mono text-xs"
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
  const { i18n } = useLingui()
  const id = useId()
  // An empty priority is incomplete rather than invalid; only a non-empty
  // value that does not parse shows an error.
  const priorityInvalid =
    draft.priority.trim() !== "" && parsePriority(draft.priority) === null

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
      <Field data-invalid={priorityInvalid}>
        <FieldLabel htmlFor={`${id}-priority`} required>
          <Trans>Priority</Trans>
        </FieldLabel>
        <Input
          id={`${id}-priority`}
          type="number"
          min={MIN_PRIORITY}
          max={MAX_PRIORITY}
          step={1}
          required
          value={draft.priority}
          aria-invalid={priorityInvalid}
          onChange={(e) => onChange({ priority: e.target.value })}
        />
        {priorityInvalid && (
          <FieldError>
            <Trans>Enter a signed 32-bit integer.</Trans>
          </FieldError>
        )}
      </Field>
      <CelField
        id={`${id}-condition`}
        label={<Trans>Trigger condition</Trans>}
        value={draft.condition}
        onChange={(condition) => onChange({ condition })}
        required
        quickAdd
      />
      <CelField
        id={`${id}-policy`}
        label={<Trans>Policy</Trans>}
        value={draft.policy}
        onChange={(policy) => onChange({ policy })}
        required
      />
      <Field orientation="horizontal">
        <FieldContent>
          <FieldTitle>
            <ContinueMatchingLabel />
          </FieldTitle>
        </FieldContent>
        <Switch
          checked={draft.continue}
          aria-label={i18n._(msg`Continue matching`)}
          onCheckedChange={(checked) => onChange({ continue: checked })}
        />
      </Field>
    </FieldGroup>
  )
}

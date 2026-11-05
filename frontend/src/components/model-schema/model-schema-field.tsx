import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { Plus, XIcon } from "lucide-react"
import { useMemo, useState, type ReactNode } from "react"

import { IconButton } from "@/components/icon-button.tsx"
import { Button } from "@/components/ui/button"
import { Field, FieldTitle } from "@/components/ui/field"
import { InputGroup } from "@/components/ui/input-group"
import { ModelBadges } from "./model-badges.tsx"
import { ModelSchemaDialog } from "./model-schema-dialog.tsx"
import type { ModelSchema, ModelSchemas } from "./types.ts"

/**
 * Editable model badge box shared by upstream LLMs and router policies: every
 * id renders as a badge, New opens the schema editor, clicking a badge edits
 * it, and an in-box X clears the whole schema. Extra label-row controls (such
 * as Auto-fetch) can be passed through `actions`.
 */
export function ModelSchemaField({
  id,
  schema,
  onChange,
  defaultOwner,
  required = false,
  emptyLabel,
  actions,
  actionsFirst = false,
  help,
}: {
  id: string
  schema: ModelSchemas
  onChange: (schema: ModelSchemas) => void
  /** `owned_by` of a newly created schema's template. */
  defaultOwner: string
  /** Mark the field required (red asterisk on the label). */
  required?: boolean
  /** Placeholder shown while the schema is empty. */
  emptyLabel: ReactNode
  /** Extra controls on the label row, rendered after New by default. */
  actions?: ReactNode
  /** Render `actions` before New, so New sits on the right. */
  actionsFirst?: boolean
  /** Help control shown next to the field label. */
  help?: ReactNode
}) {
  const { i18n } = useLingui()
  const [editorOpen, setEditorOpen] = useState(false)
  // Id of the badge being edited; `null` opens an empty "new model" form.
  const [editingId, setEditingId] = useState<string | null>(null)
  // Bumped on every open so the dialog remounts with fresh state.
  const [editorVersion, setEditorVersion] = useState(0)
  const models = useMemo(() => Object.keys(schema), [schema])

  /** Open the schema dialog with the owner template or an existing badge. */
  function openEditor(model: string | null) {
    setEditingId(model)
    setEditorVersion((v) => v + 1)
    setEditorOpen(true)
  }

  /** Insert or replace one schema; a changed id renames its map key. */
  function handleSchemaSubmit(nextId: string, nextSchema: ModelSchema) {
    const next = { ...schema }
    if (editingId !== null && editingId !== nextId) {
      delete next[editingId]
    }
    next[nextId] = nextSchema
    onChange(next)
  }

  return (
    <>
      <Field>
        {/* The actions sit on the label row, right-aligned. */}
        <div className="flex items-center justify-between gap-2">
          <FieldTitle id={`${id}-label`} required={required}>
            <span className="inline-flex items-center gap-1">
              <Trans>Model</Trans>
              {help}
            </span>
          </FieldTitle>
          <div className="flex items-center gap-2">
            {actionsFirst && actions}
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => openEditor(null)}
            >
              <Plus />
              <Trans>New</Trans>
            </Button>
            {!actionsFirst && actions}
          </div>
        </div>
        <InputGroup
          aria-labelledby={`${id}-label`}
          className="h-auto min-h-8 flex-wrap gap-1.5 py-1 pr-9 pl-2 text-base md:text-sm"
        >
          {models.length > 0 ? (
            <ModelBadges
              models={models}
              onEdit={openEditor}
              onRemove={(model) => {
                const next = { ...schema }
                delete next[model]
                onChange(next)
              }}
            />
          ) : (
            <span className="text-muted-foreground">{emptyLabel}</span>
          )}
          {models.length > 0 && (
            <IconButton
              icon={XIcon}
              label={i18n._(msg`Clear all models`)}
              variant="ghost"
              size="icon-xs"
              className="absolute inset-y-0 right-1.5 my-auto"
              onClick={() => onChange({})}
            />
          )}
        </InputGroup>
      </Field>
      <ModelSchemaDialog
        key={editorVersion}
        open={editorOpen}
        onOpenChange={setEditorOpen}
        defaultOwner={defaultOwner}
        initialId={editingId ?? undefined}
        modelSchema={schema}
        onSubmit={handleSchemaSubmit}
      />
    </>
  )
}

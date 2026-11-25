import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { Plus, XIcon } from "lucide-react"
import { useMemo, useState, type ReactNode } from "react"

import { IconButton } from "@/components/icon-button.tsx"
import { FormRow } from "@/components/form-row.tsx"
import { InputGroup } from "@/components/ui/input-group"
import { cn } from "@/lib/utils"
import { ModelBadges } from "./model-badges.tsx"
import { ModelSchemaDialog } from "./model-schema-dialog.tsx"
import type { ModelSchema, ModelSchemas } from "./types.ts"

/**
 * Editable model badge box shared by upstream LLMs and router policies: every
 * id renders as a badge, clicking a badge edits it, the in-box plus opens the
 * schema editor for a new entry, and an in-box X clears the whole schema.
 * Extra controls (such as Auto-fetch or Import) render to the right of the
 * box; the label sits on the left like every form row.
 */
export function ModelSchemaField({
  id,
  schema,
  onChange,
  defaultOwner,
  required = false,
  emptyLabel,
  actions,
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
  /** Extra controls rendered to the right of the badge box. */
  actions?: ReactNode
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
      <FormRow
        labelId={`${id}-label`}
        label={
          <>
            <Trans>Model</Trans>
            {help}
          </>
        }
        required={required}
      >
        <div className="flex min-w-0 items-center gap-2">
          <InputGroup
            aria-labelledby={`${id}-label`}
            className={cn(
              "h-auto min-h-8 min-w-0 flex-1 flex-wrap gap-1.5 py-1 pl-2 text-base md:text-sm",
              models.length > 0 ? "pr-16" : "pr-9"
            )}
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
            <span className="absolute inset-y-0 right-1.5 flex items-center gap-0.5">
              <IconButton
                icon={Plus}
                label={i18n._(msg`New model`)}
                variant="ghost"
                size="icon-xs"
                onClick={() => openEditor(null)}
              />
              {models.length > 0 && (
                <IconButton
                  icon={XIcon}
                  label={i18n._(msg`Clear all models`)}
                  variant="ghost"
                  size="icon-xs"
                  onClick={() => onChange({})}
                />
              )}
            </span>
          </InputGroup>
          {actions && (
            <span className="flex shrink-0 items-center gap-2">{actions}</span>
          )}
        </div>
      </FormRow>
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

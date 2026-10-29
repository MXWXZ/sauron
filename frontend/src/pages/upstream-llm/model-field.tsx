import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { Plus, Sparkles, XIcon } from "lucide-react"
import { useEffect, useRef, useState } from "react"

import { IconButton } from "@/components/icon-button.tsx"
import { Button } from "@/components/ui/button"
import { Field, FieldTitle } from "@/components/ui/field"
import { InputGroup } from "@/components/ui/input-group"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import {
  type UpstreamLlmModelSchema,
  type UpstreamLlmModelSchemas,
  type UpstreamLlmProvider,
} from "./api.ts"
import { AutoFetchDialog } from "./auto-fetch-dialog.tsx"
import { ModelBadges } from "./model-badges.tsx"
import { ModelSchemaDialog } from "./model-schema-dialog.tsx"
import { fetchProviderModels } from "./models.ts"

/**
 * Model badge box with "New" and "Auto-fetch" buttons and an in-box clear-all
 * control: Auto-fetch requests the form's Model URL (`<baseUrl>/models` unless
 * edited) from the provider in the browser, then opens a picker where some of
 * the returned entries can be merged into the model schema. Existing badges
 * survive a fetch, open the schema editor when clicked, and can be removed
 * individually; New opens the same editor with the provider's default
 * template.
 */
export function ModelField({
  id,
  schema,
  onChange,
  provider,
  modelsUrl,
  apiKey,
}: {
  id: string
  schema: UpstreamLlmModelSchemas
  onChange: (schema: UpstreamLlmModelSchemas) => void
  provider: UpstreamLlmProvider
  /** URL queried by Auto-fetch. */
  modelsUrl: string
  apiKey: string
}) {
  const { i18n } = useLingui()
  const [fetching, setFetching] = useState(false)
  /** Provider models waiting for the user to pick which ones to add. */
  const [fetched, setFetched] = useState<UpstreamLlmModelSchema[] | null>(null)
  const abortRef = useRef<AbortController | null>(null)
  const [editorOpen, setEditorOpen] = useState(false)
  // Id of the badge being edited; `null` opens an empty "new model" form.
  const [editingId, setEditingId] = useState<string | null>(null)
  // Bumped on every open so the dialog remounts with fresh state.
  const [editorVersion, setEditorVersion] = useState(0)
  // The key may be empty (providers without authentication); the request then
  // carries an empty credential and the provider decides whether to accept it.
  const canFetch = modelsUrl.trim() !== "" && !fetching
  const models = Object.keys(schema)

  // Abort an in-flight fetch when the field unmounts (a provider or Model URL
  // change remounts it), so stale results never reach the new schema.
  useEffect(() => {
    return () => {
      abortRef.current?.abort()
      abortRef.current = null
    }
  }, [])

  async function handleFetch() {
    if (!canFetch) {
      return
    }
    const controller = new AbortController()
    abortRef.current = controller
    setFetching(true)
    try {
      const results = await fetchProviderModels(
        provider,
        modelsUrl,
        apiKey,
        controller.signal
      )
      if (controller.signal.aborted) {
        return
      }
      setFetched(results)
    } catch (error) {
      if (!controller.signal.aborted) {
        toast.add({
          title: i18n._(msg`Failed to fetch models`),
          description: error instanceof Error ? error.message : undefined,
          type: "error",
        })
      }
    } finally {
      if (abortRef.current === controller) {
        abortRef.current = null
        setFetching(false)
      }
    }
  }

  /** Open the schema dialog with the provider template or an existing badge. */
  function openEditor(model: string | null) {
    setEditingId(model)
    setEditorVersion((v) => v + 1)
    setEditorOpen(true)
  }

  /** Insert or replace one schema; a changed id renames its map key. */
  function handleSchemaSubmit(
    nextId: string,
    nextSchema: UpstreamLlmModelSchema
  ) {
    const next = { ...schema }
    if (editingId !== null && editingId !== nextId) {
      delete next[editingId]
    }
    next[nextId] = nextSchema
    onChange(next)
  }

  /** Merge the models picked in the Auto-fetch dialog into the schema. */
  function handleAddFetched(picked: UpstreamLlmModelSchema[]) {
    const next = { ...schema }
    for (const model of picked) {
      next[model.id] = model
    }
    onChange(next)
  }

  return (
    <>
      <Field>
        {/* The actions sit on the label row, right-aligned. */}
        <div className="flex items-center justify-between gap-2">
          <FieldTitle id={`${id}-label`} required>
            <Trans>Model</Trans>
          </FieldTitle>
          <div className="flex items-center gap-2">
            <Button
              type="button"
              variant="outline"
              size="sm"
              onClick={() => openEditor(null)}
            >
              <Plus />
              <Trans>New</Trans>
            </Button>
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={!canFetch}
              onClick={handleFetch}
            >
              {fetching ? <Spinner /> : <Sparkles />}
              <Trans>Auto-fetch</Trans>
            </Button>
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
            <span className="text-muted-foreground">
              <Trans>No models fetched yet</Trans>
            </span>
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
        provider={provider}
        initialId={editingId ?? undefined}
        modelSchema={schema}
        onSubmit={handleSchemaSubmit}
      />
      {fetched !== null && (
        <AutoFetchDialog
          open
          onOpenChange={(open) => {
            if (!open) {
              setFetched(null)
            }
          }}
          models={fetched}
          onAdd={handleAddFetched}
        />
      )}
    </>
  )
}

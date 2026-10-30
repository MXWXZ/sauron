import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { Sparkles } from "lucide-react"
import { useEffect, useRef, useState } from "react"

import { ModelSchemaField } from "@/components/model-schema/model-schema-field.tsx"
import type {
  ModelSchema,
  ModelSchemas,
} from "@/components/model-schema/types.ts"
import { Button } from "@/components/ui/button"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import type { UpstreamLlmProvider } from "./api.ts"
import { AutoFetchDialog } from "./auto-fetch-dialog.tsx"
import { fetchProviderModels } from "./models.ts"

/**
 * Upstream LLM model field: the shared badge box plus Auto-fetch, which
 * requests the form's Model URL (`<baseUrl>/models` unless edited) from the
 * provider in the browser and opens a picker where some of the returned
 * entries can be merged into the model schema. Existing badges survive a
 * fetch.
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
  schema: ModelSchemas
  onChange: (schema: ModelSchemas) => void
  provider: UpstreamLlmProvider
  /** URL queried by Auto-fetch. */
  modelsUrl: string
  apiKey: string
}) {
  const { i18n } = useLingui()
  const [fetching, setFetching] = useState(false)
  /** Provider models waiting for the user to pick which ones to add. */
  const [fetched, setFetched] = useState<ModelSchema[] | null>(null)
  const abortRef = useRef<AbortController | null>(null)
  // The key may be empty (providers without authentication); the request then
  // carries an empty credential and the provider decides whether to accept it.
  const canFetch = modelsUrl.trim() !== "" && !fetching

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

  /** Merge the models picked in the Auto-fetch dialog into the schema. */
  function handleAddFetched(picked: ModelSchema[]) {
    const next = { ...schema }
    for (const model of picked) {
      next[model.id] = model
    }
    onChange(next)
  }

  return (
    <>
      <ModelSchemaField
        id={id}
        schema={schema}
        onChange={onChange}
        defaultOwner={provider}
        required
        emptyLabel={<Trans>No models fetched yet</Trans>}
        actions={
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
        }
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

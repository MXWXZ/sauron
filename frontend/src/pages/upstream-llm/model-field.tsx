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
import { apiErrorDetail } from "@/lib/api"
import { useAbortableFetch } from "@/lib/use-abortable-fetch.ts"
import { fetchUpstreamLlmModels } from "./api.ts"
import { AutoFetchDialog } from "./auto-fetch-dialog.tsx"

/**
 * Model badge box plus Auto-fetch, which asks the backend to query the
 * configured model-list URL and merges picked entries into the schema.
 */
export function ModelField({
  id,
  schema,
  onChange,
  url,
  apiKey,
}: {
  id: string
  schema: ModelSchemas
  onChange: (schema: ModelSchemas) => void
  /** Full URL of the model-list endpoint used by Auto-fetch. */
  url: string
  apiKey: string
}) {
  const { i18n } = useLingui()
  const { fetching, run } = useAbortableFetch()
  /** Provider models waiting for the user to pick which ones to add. */
  const [fetched, setFetched] = useState<ModelSchema[] | null>(null)
  // Ignore a response whose URL was edited while the request was in flight.
  const urlRef = useRef(url)
  useEffect(() => {
    urlRef.current = url
  }, [url])
  // The key may be empty (providers without authentication); the backend then
  // sends no credential and the provider decides whether to accept it.
  const canFetch = url.trim() !== "" && !fetching

  async function handleFetch() {
    if (!canFetch) {
      return
    }
    const requestedUrl = url
    try {
      const response = await run((signal) =>
        fetchUpstreamLlmModels({ url: requestedUrl, api_key: apiKey }, signal)
      )
      if (response === null || urlRef.current !== requestedUrl) {
        return
      }
      const models = Object.values(response.data.model_schema)
      if (models.length === 0) {
        throw new Error(i18n._(msg`The provider returned no model entries.`))
      }
      setFetched(models)
    } catch (error) {
      toast.add({
        title:
          error instanceof Error
            ? error.message
            : i18n._(msg`Failed to fetch models`),
        description: apiErrorDetail(error),
        type: "error",
      })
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
        defaultOwner="sauron"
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

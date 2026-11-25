import { msg } from "@lingui/core/macro"
import { Plural, Trans, useLingui } from "@lingui/react/macro"
import {
  keepPreviousData,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query"
import { Check, Import, Minus, Plus, Search } from "lucide-react"
import { useEffect, useState } from "react"

import type { ModelSchemas } from "@/components/model-schema/types.ts"
import {
  DIALOG_PAGE_SIZE,
  PaginationControl,
} from "@/components/pagination-control.tsx"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
} from "@/components/ui/input-group"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import { TruncatedTooltip } from "@/components/truncated-tooltip.tsx"
import { cn } from "@/lib/utils"
import {
  getUpstreamLlms,
  upstreamLlmDetailQuery,
  upstreamLlmsQueryKey,
} from "../upstream-llm/api.ts"
import { ProviderBadges } from "../upstream-llm/provider-badge.tsx"

/**
 * Model-field action that imports the model schema of an existing upstream
 * LLM — either the whole schema or a single model picked from the expanded
 * row. Importing merges: entries with the same id are replaced by the imported
 * schema, while other models already in the draft are kept.
 */
export function ImportSchemaButton({
  schema,
  onChange,
}: {
  schema: ModelSchemas
  onChange: (schema: ModelSchemas) => void
}) {
  const [open, setOpen] = useState(false)
  return (
    <>
      <Button
        type="button"
        variant="outline"
        size="sm"
        onClick={() => setOpen(true)}
      >
        <Import />
        <Trans>Import</Trans>
      </Button>
      {open && (
        <ImportSchemaDialog
          onClose={() => setOpen(false)}
          onImport={(imported) => onChange({ ...schema, ...imported })}
        />
      )}
    </>
  )
}

/** Selected model ids per upstream id. */
type ImportSelection = Record<string, string[]>

/**
 * Upstream picker: the list endpoint only carries model ids, so the selected
 * rows' details are fetched for their `model_schema` before closing. Rows
 * expand into their model list; selecting an upstream selects all of its
 * models. The selection accumulates across pages and imports only the
 * selected models.
 */
function ImportSchemaDialog({
  onClose,
  onImport,
}: {
  onClose: () => void
  onImport: (schema: ModelSchemas) => void
}) {
  const { i18n, t } = useLingui()
  const [page, setPage] = useState(1)
  const [search, setSearch] = useState("")
  // Debounced search term actually sent to the backend.
  const [q, setQ] = useState("")
  const [selected, setSelected] = useState<ImportSelection>({})
  const [expandedId, setExpandedId] = useState<string | null>(null)

  // Debounce the search box; a changed term always restarts from page 1.
  useEffect(() => {
    const next = search.trim()
    if (next === q) {
      return
    }
    const timer = setTimeout(() => {
      setQ(next)
      setPage(1)
      setExpandedId(null)
    }, 300)
    return () => clearTimeout(timer)
  }, [search, q])

  const query = useQuery({
    queryKey: upstreamLlmsQueryKey(page, DIALOG_PAGE_SIZE, q, null, [], []),
    queryFn: async () =>
      (await getUpstreamLlms(page, DIALOG_PAGE_SIZE, q)).data,
    placeholderData: keepPreviousData,
    // Reopening the picker reuses the cached page; upstream mutations
    // invalidate the shared query root.
    staleTime: 60_000,
  })
  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0
  const failed = query.isError && !query.data

  const queryClient = useQueryClient()
  const mutation = useMutation({
    mutationFn: async (selection: ImportSelection) => {
      const imported: ModelSchemas = {}
      // Fetch every selected upstream in parallel; models that disappeared
      // from the detail since the list was cached are skipped.
      const details = await Promise.all(
        Object.entries(selection).map(async ([upstreamId, models]) => ({
          models,
          detail: await queryClient.fetchQuery(
            upstreamLlmDetailQuery(upstreamId)
          ),
        }))
      )
      for (const { models, detail } of details) {
        for (const model of models) {
          if (model in detail.model_schema) {
            imported[model] = detail.model_schema[model]
          }
        }
      }
      return imported
    },
    onSuccess: (imported) => {
      if (Object.keys(imported).length === 0) {
        toast.add({
          title: i18n._(msg`Model not found`),
          type: "error",
        })
        return
      }
      onImport(imported)
      toast.add({
        title: i18n._(msg`Model schema imported`),
        type: "success",
      })
      onClose()
    },
  })

  const selectedCount = Object.values(selected).reduce(
    (total, models) => total + models.length,
    0
  )

  /** Apply an update to one upstream's selection; empty lists drop the entry. */
  function updateModels(
    upstreamId: string,
    update: (models: string[]) => string[]
  ) {
    setSelected((prev) => {
      const models = update(prev[upstreamId] ?? [])
      const next = { ...prev }
      if (models.length === 0) {
        delete next[upstreamId]
      } else {
        next[upstreamId] = models
      }
      return next
    })
  }

  function toggleModel(upstreamId: string, model: string) {
    updateModels(upstreamId, (models) =>
      models.includes(model)
        ? models.filter((item) => item !== model)
        : [...models, model]
    )
  }

  /** Select every model of the upstream, or clear them all. */
  function toggleUpstream(
    upstreamId: string,
    models: string[],
    allSelected: boolean
  ) {
    updateModels(upstreamId, () => (allSelected ? [] : models))
  }

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) {
          onClose()
        }
      }}
      disablePointerDismissal
    >
      <DialogContent className="sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>
            <Trans>Import model schema</Trans>
          </DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 py-2">
          <InputGroup>
            <InputGroupAddon>
              <Search />
            </InputGroupAddon>
            <InputGroupInput
              placeholder={t`Search upstream LLMs`}
              aria-label={t`Search upstream LLMs`}
              autoFocus
              value={search}
              onChange={(event) => setSearch(event.target.value)}
            />
          </InputGroup>
          <div className="max-h-64 overflow-y-auto rounded-md border">
            {query.isPending ? (
              <p className="p-4 text-center text-sm text-muted-foreground">
                <Trans>Loading...</Trans>
              </p>
            ) : failed ? (
              <div className="flex flex-col items-center gap-2 p-4 text-sm text-muted-foreground">
                <Trans>Failed to load upstream LLMs.</Trans>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => query.refetch()}
                >
                  <Trans>Retry</Trans>
                </Button>
              </div>
            ) : rows.length === 0 ? (
              <p className="p-4 text-center text-sm text-muted-foreground">
                <Trans>No upstream LLMs found</Trans>
              </p>
            ) : (
              <ul className="divide-y">
                {rows.map((llm) => {
                  // An upstream without models has nothing to import.
                  const empty = llm.models.length === 0
                  const expanded = expandedId === llm.id
                  const selectedModels = selected[llm.id] ?? []
                  const allSelected =
                    llm.models.length > 0 &&
                    llm.models.every((model) => selectedModels.includes(model))
                  const someSelected = selectedModels.length > 0
                  return (
                    <li key={llm.id}>
                      <div className="flex items-stretch">
                        {empty ? (
                          <span className="w-9 shrink-0" aria-hidden />
                        ) : (
                          <button
                            type="button"
                            className="flex w-9 shrink-0 items-center justify-center text-muted-foreground hover:bg-muted"
                            aria-expanded={expanded}
                            aria-label={expanded ? t`Collapse` : t`Expand`}
                            title={expanded ? t`Collapse` : t`Expand`}
                            onClick={() =>
                              setExpandedId(expanded ? null : llm.id)
                            }
                          >
                            {expanded ? (
                              <Minus className="size-4" />
                            ) : (
                              <Plus className="size-4" />
                            )}
                          </button>
                        )}
                        <button
                          type="button"
                          className={cn(
                            "flex min-w-0 flex-1 items-center gap-2 px-3 py-2 text-left text-sm",
                            empty
                              ? "cursor-not-allowed opacity-60"
                              : "hover:bg-muted",
                            someSelected && "bg-muted"
                          )}
                          disabled={empty}
                          aria-pressed={allSelected}
                          onClick={() =>
                            toggleUpstream(llm.id, llm.models, allSelected)
                          }
                        >
                          <span className="min-w-0 flex-1">
                            <TruncatedTooltip text={llm.name} />
                          </span>
                          <ProviderBadges endpoints={llm.endpoints} />
                          <span className="w-20 text-right text-xs text-muted-foreground">
                            <Plural
                              value={llm.models.length}
                              one="# model"
                              other="# models"
                            />
                          </span>
                          {allSelected ? (
                            <Check className="size-4 shrink-0" />
                          ) : someSelected ? (
                            <Minus className="size-4 shrink-0" />
                          ) : (
                            <Check className="size-4 shrink-0 opacity-0" />
                          )}
                        </button>
                      </div>
                      {expanded && (
                        <ul className="border-t bg-muted/30">
                          {llm.models.map((model) => {
                            const modelSelected = selectedModels.includes(model)
                            return (
                              <li key={model}>
                                <button
                                  type="button"
                                  className={cn(
                                    "flex w-full items-center gap-2 py-1.5 pr-3 pl-12 text-left text-xs",
                                    modelSelected
                                      ? "bg-muted"
                                      : "hover:bg-muted/60"
                                  )}
                                  aria-pressed={modelSelected}
                                  onClick={() => toggleModel(llm.id, model)}
                                >
                                  <span className="min-w-0 flex-1 truncate font-mono">
                                    {model}
                                  </span>
                                  <Check
                                    className={cn(
                                      "size-4 shrink-0",
                                      modelSelected
                                        ? "opacity-100"
                                        : "opacity-0"
                                    )}
                                  />
                                </button>
                              </li>
                            )
                          })}
                        </ul>
                      )}
                    </li>
                  )
                })}
              </ul>
            )}
          </div>
          <PaginationControl
            page={page}
            size={DIALOG_PAGE_SIZE}
            total={total}
            compact
            onPageChange={(next) => {
              setExpandedId(null)
              setPage(next)
            }}
          />
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            <Trans>Cancel</Trans>
          </Button>
          <Button
            disabled={selectedCount === 0 || mutation.isPending}
            onClick={() => mutation.mutate(selected)}
          >
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            <Trans>Import</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

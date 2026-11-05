import { msg } from "@lingui/core/macro"
import { Plural, Trans, useLingui } from "@lingui/react/macro"
import {
  keepPreviousData,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query"
import { Check, Import, Search } from "lucide-react"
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
import { ProviderBadge } from "../upstream-llm/provider-badge.tsx"

/**
 * Model-field action that imports the model schema of an existing upstream
 * LLM. Importing merges: entries with the same id are replaced by the imported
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

/**
 * Upstream picker: the list endpoint only carries model ids, so the selected
 * row's detail is fetched for its `model_schema` before closing.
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
  const [selectedId, setSelectedId] = useState<string | null>(null)

  // Debounce the search box; a changed term always restarts from page 1.
  useEffect(() => {
    const next = search.trim()
    if (next === q) {
      return
    }
    const timer = setTimeout(() => {
      setQ(next)
      setPage(1)
      setSelectedId(null)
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
    mutationFn: (id: string) =>
      queryClient.fetchQuery(upstreamLlmDetailQuery(id)),
    onSuccess: ({ model_schema }) => {
      onImport(model_schema)
      toast.add({
        title: i18n._(msg`Model schema imported`),
        type: "success",
      })
      onClose()
    },
  })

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
                  const selected = selectedId === llm.id
                  // An upstream without models has nothing to import.
                  const empty = llm.models.length === 0
                  return (
                    <li key={llm.id}>
                      <button
                        type="button"
                        className={cn(
                          "flex w-full items-center gap-2 px-3 py-2 text-left text-sm",
                          empty
                            ? "cursor-not-allowed opacity-60"
                            : "hover:bg-muted",
                          selected && "bg-muted"
                        )}
                        disabled={empty}
                        aria-pressed={selected}
                        onClick={() => setSelectedId(llm.id)}
                      >
                        <span className="min-w-0 flex-1">
                          <TruncatedTooltip text={llm.name} />
                        </span>
                        <ProviderBadge provider={llm.provider} />
                        <span className="w-20 text-right text-xs text-muted-foreground">
                          <Plural
                            value={llm.models.length}
                            one="# model"
                            other="# models"
                          />
                        </span>
                        <Check
                          className={cn(
                            "size-4 shrink-0",
                            selected ? "opacity-100" : "opacity-0"
                          )}
                        />
                      </button>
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
              setSelectedId(null)
              setPage(next)
            }}
          />
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            <Trans>Cancel</Trans>
          </Button>
          <Button
            disabled={selectedId === null || mutation.isPending}
            onClick={() => {
              if (selectedId !== null) {
                mutation.mutate(selectedId)
              }
            }}
          >
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            <Trans>Import</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

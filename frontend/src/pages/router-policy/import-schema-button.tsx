import { msg } from "@lingui/core/macro"
import { Plural, Trans, useLingui } from "@lingui/react/macro"
import {
  keepPreviousData,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query"
import { Import, Search } from "lucide-react"
import { useEffect, useState } from "react"

import {
  ExpandableChecklist,
  type ChecklistGroup,
} from "@/components/expandable-checklist.tsx"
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
import { useGroupedSelection } from "@/lib/use-grouped-selection.ts"
import {
  getUpstreamLlms,
  upstreamLlmDetailQuery,
  upstreamLlmsQueryKey,
} from "../upstream-llm/api.ts"
import { ProviderBadges } from "../upstream-llm/provider-badge.tsx"

/**
 * Import model schemas from an upstream LLM; imported ids replace existing
 * entries while other draft models stay.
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
 * Upstream picker: rows expand into their models, selection accumulates
 * across pages, and the chosen upstreams' details supply the schemas.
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
  const [expandedId, setExpandedId] = useState<string | null>(null)
  const { selected, toggleItem, toggleGroup, selectedCount } =
    useGroupedSelection()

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
  const groups: ChecklistGroup[] = rows.map((llm) => ({
    id: llm.id,
    title: <TruncatedTooltip text={llm.name} />,
    meta: <ProviderBadges endpoints={llm.endpoints} />,
    count: <Plural value={llm.models.length} one="# model" other="# models" />,
    items: llm.models,
  }))

  const queryClient = useQueryClient()
  const mutation = useMutation({
    mutationFn: async (selection: Record<string, string[]>) => {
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
              <ExpandableChecklist
                groups={groups}
                expandedId={expandedId}
                onExpandedChange={setExpandedId}
                selected={selected}
                onToggleGroup={toggleGroup}
                onToggleItem={toggleItem}
              />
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

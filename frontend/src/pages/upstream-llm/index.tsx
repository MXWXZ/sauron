import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react"
import { Trans } from "@lingui/react/macro"
import {
  keepPreviousData,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query"
import {
  ChartLine,
  CopyPlus,
  Eye,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  RotateCcw,
  Search,
  Trash2,
} from "lucide-react"
import { useEffect, useMemo, useState } from "react"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import { EnabledFilter } from "@/components/enabled-filter.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import { ModelBadgeCell } from "@/components/model-schema/model-badge-cell.tsx"
import { QuotaUsageBars } from "@/components/quota-usage.tsx"
import { MultiSelectFilter } from "@/components/multi-select-filter.tsx"
import { PaginationControl } from "@/components/pagination-control.tsx"
import { RowAction } from "@/components/row-action.tsx"
import { StatusRow } from "@/components/status-row.tsx"
import { TruncatedTooltip } from "@/components/truncated-tooltip.tsx"
import { Button } from "@/components/ui/button"
import { Checkbox } from "@/components/ui/checkbox"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
} from "@/components/ui/input-group"
import { Switch } from "@/components/ui/switch"
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table"
import { toast } from "@/components/ui/toast"
import { isInteractiveTarget } from "@/lib/dom.ts"
import {
  MAX_PAGE_SIZE,
  getUpstreamLlms,
  resetUpstreamLlmUsage,
  toUpstreamLlmListItem,
  updateUpstreamLlm,
  upstreamLlmDetailQuery,
  upstreamLlmQueryKey,
  upstreamLlmsQueryKey,
  upstreamLlmsQueryRoot,
  type UpstreamLlmData,
  type UpstreamLlmEndpoint,
  type UpstreamLlmListItem,
  type UpstreamLlmPageData,
} from "./api.ts"
import { BatchDeleteUpstreamLlmsDialog } from "./batch-delete-dialog.tsx"
import { BatchEditUpstreamLlmDialog } from "./batch-edit-dialog.tsx"
import { CreateUpstreamLlmDialog } from "./create-dialog.tsx"
import { DeleteUpstreamLlmDialog } from "./delete-dialog.tsx"
import { EditUpstreamLlmDialog } from "./edit-dialog.tsx"
import { cloneDraft } from "./fields.tsx"
import { UpstreamLoadCell } from "./load-cell.tsx"
import { ENDPOINT_FILTER_OPTIONS, ProviderBadges } from "./provider-badge.tsx"
import { UpstreamStatusCell } from "./status-cell.tsx"
import { TestUpstreamLlmDialog } from "./test-dialog.tsx"
import { UpstreamLlmTrendDialog } from "./trend-dialog.tsx"
import { ViewUpstreamLlmDialog } from "./view-dialog.tsx"
import { useBillingCurrency } from "../settings/api.ts"

const COLS = 9

export function UpstreamLlmsPage() {
  const { i18n } = useLingui()
  const currency = useBillingCurrency()
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(10)
  const [search, setSearch] = useState("")
  // Debounced search term actually sent to the backend.
  const [q, setQ] = useState("")
  // Selected endpoints and enable states; empty means all (no filter).
  const [endpointFilter, setEndpointFilter] = useState<UpstreamLlmEndpoint[]>(
    []
  )
  const [enableFilter, setEnableFilter] = useState<boolean[]>([])
  const [selected, setSelected] = useState<Set<string>>(new Set())
  // Snapshot of the selection taken when the batch-delete dialog opens, so
  // the confirmation keeps showing the count while it animates out.
  const [batchIds, setBatchIds] = useState<string[]>([])
  const [batchDeleteOpen, setBatchDeleteOpen] = useState(false)
  // Selection snapshotted when the batch-edit dialog opens; null when closed.
  const [batchEditIds, setBatchEditIds] = useState<string[] | null>(null)
  const [createOpen, setCreateOpen] = useState(false)
  // Row copied into the create dialog; `null` opens an empty create form.
  const [cloneSource, setCloneSource] = useState<UpstreamLlmData | null>(null)
  // Bumped on every open so the dialog remounts with empty or seeded fields.
  const [createVersion, setCreateVersion] = useState(0)
  // Targets survive closing so the exit animation still has content.
  const [viewTarget, setViewTarget] = useState<UpstreamLlmListItem | null>(null)
  const [viewOpen, setViewOpen] = useState(false)
  const [trendTarget, setTrendTarget] = useState<UpstreamLlmListItem | null>(
    null
  )
  const [trendOpen, setTrendOpen] = useState(false)
  const [editTarget, setEditTarget] = useState<UpstreamLlmListItem | null>(null)
  const [editOpen, setEditOpen] = useState(false)
  // Bumped on every open so the edit dialog remounts with a fresh draft.
  const [editVersion, setEditVersion] = useState(0)
  const [testTarget, setTestTarget] = useState<UpstreamLlmListItem | null>(null)
  const [testOpen, setTestOpen] = useState(false)
  // Bumped on every open so the model selection resets to the first model.
  const [testVersion, setTestVersion] = useState(0)
  const [deleteTarget, setDeleteTarget] = useState<UpstreamLlmListItem | null>(
    null
  )
  const [deleteOpen, setDeleteOpen] = useState(false)
  const [disableTarget, setDisableTarget] =
    useState<UpstreamLlmListItem | null>(null)
  const [disableOpen, setDisableOpen] = useState(false)
  const [resetTarget, setResetTarget] = useState<UpstreamLlmListItem | null>(
    null
  )
  const [resetOpen, setResetOpen] = useState(false)

  // Debounce the search box; a changed term always restarts from page 1.
  useEffect(() => {
    const next = search.trim()
    if (next === q) {
      return
    }
    const timer = setTimeout(() => {
      setQ(next)
      setPage(1)
      clearSelection()
    }, 300)
    return () => clearTimeout(timer)
  }, [search, q])

  const queryKey = upstreamLlmsQueryKey(
    page,
    size,
    q,
    null,
    endpointFilter,
    enableFilter
  )
  const query = useQuery({
    queryKey,
    queryFn: async () =>
      (await getUpstreamLlms(page, size, q, null, endpointFilter, enableFilter))
        .data,
    placeholderData: keepPreviousData,
  })

  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0
  const pageIds = rows.map((llm) => llm.id)
  // Selection is page-scoped; deriving it from the rows also drops ids that
  // disappeared after an individual delete or a refetch.
  const selectedIds = pageIds.filter((id) => selected.has(id))
  const selectedCount = selectedIds.length
  const allSelected = rows.length > 0 && selectedCount === pageIds.length
  const partiallySelected = !allSelected && selectedCount > 0

  const queryClient = useQueryClient()

  /** A selection only applies to the current list query; drop it whenever
   *  the page, page size, search term or filters change. */
  function clearSelection() {
    setSelected(new Set())
  }

  /** Apply a patch to one row in the current list page. */
  function patchListRow(
    id: string,
    patch: (row: UpstreamLlmListItem) => UpstreamLlmListItem
  ) {
    queryClient.setQueryData<UpstreamLlmPageData>(queryKey, (old) =>
      old
        ? {
            ...old,
            data: old.data.map((row) => (row.id === id ? patch(row) : row)),
          }
        : old
    )
  }

  /** Write one updated detail row into both caches; the PATCH response carries
   *  the full entry, so neither the list page nor the detail view needs a
   *  refetch. */
  function updateRow(updated: UpstreamLlmData) {
    const item = toUpstreamLlmListItem(updated)
    patchListRow(item.id, (row) => ({
      ...item,
      // The detail response has no live counters: keep the row's snapshot and
      // recompute the ratio when the concurrency limit changed.
      in_flight: row.in_flight,
      load: item.max_concurrency > 0 ? row.in_flight / item.max_concurrency : 0,
    }))
    queryClient.setQueryData<UpstreamLlmData>(
      upstreamLlmQueryKey(item.id),
      updated
    )
  }

  /** A test rewrites the stored `last_error` summary of one upstream; refetch
   *  only the visible page and that upstream's detail, leaving unrelated
   *  cached details and pickers intact. */
  function handleTested(id: string) {
    queryClient.invalidateQueries({ queryKey })
    queryClient.invalidateQueries({ queryKey: upstreamLlmQueryKey(id) })
  }

  function handleCreated() {
    if (page === 1) {
      handleDeleted()
      return
    }
    // New upstream LLMs sort first (created_at DESC), so jump to page 1.
    clearSelection()
    leaveList(1)
  }

  /** Refresh every cached page after a create or delete. */
  function handleDeleted() {
    queryClient.invalidateQueries({ queryKey: upstreamLlmsQueryRoot })
  }

  /** Mark every cached page stale without refetching the page being left
   *  (its observer is still active); the target page refetches on mount. */
  function leaveList(nextPage: number) {
    queryClient.invalidateQueries({
      queryKey: upstreamLlmsQueryRoot,
      refetchType: "none",
    })
    setPage(nextPage)
  }

  function handleBatchDeleted(ids: string[]) {
    clearSelection()
    // Deleting the last rows of the final page: clamp back to the last page
    // that still has data instead of showing a freshly emptied one.
    const lastPage = Math.max(1, Math.ceil((total - ids.length) / size))
    if (page > lastPage) {
      leaveList(lastPage)
    } else {
      handleDeleted()
    }
  }

  /** A batch edit changes shared fields; refresh the visible page and the
   *  affected details, leaving unrelated cached details intact. */
  function handleBatchUpdated(ids: string[]) {
    queryClient.invalidateQueries({ queryKey })
    for (const id of ids) {
      queryClient.invalidateQueries({ queryKey: upstreamLlmQueryKey(id) })
    }
  }

  const toggleMutation = useMutation({
    mutationFn: (vars: { id: string; enable: boolean }) =>
      updateUpstreamLlm(vars.id, { enable: vars.enable }),
    onSuccess: ({ data }, vars) => {
      toast.add({
        title: vars.enable
          ? i18n._(msg`Upstream LLM enabled`)
          : i18n._(msg`Upstream LLM disabled`),
        type: "success",
      })
      setDisableOpen(false)
      updateRow(data)
    },
  })

  const resetUsageMutation = useMutation({
    mutationFn: (id: string) => resetUpstreamLlmUsage(id),
    onSuccess: ({ data }) => {
      toast.add({
        title: i18n._(msg`Usage reset`),
        type: "success",
      })
      setResetOpen(false)
      updateRow(data)
    },
  })

  /** Clone needs the detail-only fields; fetchQuery fills the cache first. */
  const cloneMutation = useMutation({
    mutationFn: (id: string) =>
      queryClient.fetchQuery(upstreamLlmDetailQuery(id)),
    onSuccess: (detail) => {
      setCloneSource(detail)
      setCreateVersion((v) => v + 1)
      setCreateOpen(true)
    },
  })

  /** Add or remove one row id from the selection. */
  function toggleRow(id: string, checked: boolean) {
    setSelected((prev) => {
      const next = new Set(prev)
      if (checked) {
        next.add(id)
      } else {
        next.delete(id)
      }
      return next
    })
  }

  /** Enabling applies directly; disabling asks for confirmation first. */
  function handleToggle(llm: UpstreamLlmListItem, enable: boolean) {
    if (enable) {
      toggleMutation.mutate({ id: llm.id, enable: true })
    } else {
      setDisableTarget(llm)
      setDisableOpen(true)
    }
  }

  function openView(llm: UpstreamLlmListItem) {
    setViewTarget(llm)
    setViewOpen(true)
  }

  function openTrend(llm: UpstreamLlmListItem) {
    setTrendTarget(llm)
    setTrendOpen(true)
  }

  function openEdit(llm: UpstreamLlmListItem) {
    setEditTarget(llm)
    setEditVersion((v) => v + 1)
    setEditOpen(true)
  }

  function openTest(llm: UpstreamLlmListItem) {
    setTestTarget(llm)
    setTestVersion((v) => v + 1)
    setTestOpen(true)
  }

  function openDelete(llm: UpstreamLlmListItem) {
    setDeleteTarget(llm)
    setDeleteOpen(true)
  }

  function openResetUsage(llm: UpstreamLlmListItem) {
    setResetTarget(llm)
    setResetOpen(true)
  }

  // Build the clone draft once per cloned row, not on every page render.
  const clonedDraft = useMemo(
    () => (cloneSource ? cloneDraft(cloneSource) : undefined),
    [cloneSource]
  )

  /** Any filter change restarts from page 1 and drops the page-scoped
   *  selection. */
  function changeEndpointFilter(values: UpstreamLlmEndpoint[]) {
    setEndpointFilter(values)
    setPage(1)
    clearSelection()
  }

  /** Any filter change restarts from page 1 and drops the page-scoped
   *  selection. */
  function changeEnableFilter(values: boolean[]) {
    setEnableFilter(values)
    setPage(1)
    clearSelection()
  }

  return (
    <div className="flex flex-1 flex-col gap-4 p-4">
      {/* Toolbar — search + filters left, actions right; all wrap on narrow
          screens. */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          {/* Definite width: a percentage width inside the wrapping group
              would claim the whole line and push the filters down even when
              there is room. */}
          <InputGroup className="w-80">
            <InputGroupAddon>
              <Search />
            </InputGroupAddon>
            <InputGroupInput
              value={search}
              onChange={(event) => setSearch(event.target.value)}
              placeholder={i18n._(msg`search`)}
              aria-label={i18n._(msg`Search by name`)}
            />
          </InputGroup>
          <MultiSelectFilter
            label={i18n._(msg`Endpoint`)}
            options={ENDPOINT_FILTER_OPTIONS}
            selected={endpointFilter}
            onChange={changeEndpointFilter}
          />
          <EnabledFilter
            selected={enableFilter}
            onChange={changeEnableFilter}
          />
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {selectedCount > 1 && (
            <Button
              variant="outline"
              onClick={() => setBatchEditIds(selectedIds)}
            >
              <Pencil data-icon="inline-start" />
              <Trans>Edit All ({selectedCount})</Trans>
            </Button>
          )}
          {selectedCount > 0 && (
            <Button
              variant="destructive"
              onClick={() => {
                setBatchIds(selectedIds)
                setBatchDeleteOpen(true)
              }}
            >
              <Trash2 data-icon="inline-start" />
              <Trans>Delete All ({selectedCount})</Trans>
            </Button>
          )}
          <IconButton
            icon={RefreshCw}
            label={i18n._(msg`Refresh`)}
            onClick={() => query.refetch()}
          />
          <Button
            onClick={() => {
              setCloneSource(null)
              setCreateVersion((v) => v + 1)
              setCreateOpen(true)
            }}
          >
            <Plus data-icon="inline-start" />
            <Trans>New</Trans>
          </Button>
        </div>
      </div>

      {/* List */}
      <div className="rounded-lg border">
        <Table className="table-fixed">
          <TableHeader>
            <TableRow>
              <TableHead className="w-10">
                <Checkbox
                  className="mx-auto"
                  checked={allSelected}
                  indeterminate={partiallySelected}
                  disabled={rows.length === 0}
                  onCheckedChange={(checked) => {
                    setSelected(checked ? new Set(pageIds) : new Set())
                  }}
                  aria-label={i18n._(msg`Select all`)}
                />
              </TableHead>
              <TableHead className="w-40">
                <Trans>Name</Trans>
              </TableHead>
              <TableHead className="w-40">
                <Trans>Provider</Trans>
              </TableHead>
              <TableHead>
                <Trans>Model</Trans>
              </TableHead>
              <TableHead className="w-20">
                <Trans>Status</Trans>
              </TableHead>
              <TableHead className="w-32">
                <Trans>Usage</Trans>
              </TableHead>
              <TableHead className="w-24">
                <Trans>Load</Trans>
              </TableHead>
              <TableHead className="w-24">
                <Trans>Enabled</Trans>
              </TableHead>
              <TableHead className="w-48">
                <Trans>Actions</Trans>
              </TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {query.isPending ? (
              <StatusRow colSpan={COLS}>
                <Trans>Loading...</Trans>
              </StatusRow>
            ) : query.isError && !query.data ? (
              <StatusRow colSpan={COLS}>
                <Trans>Failed to load upstream LLMs.</Trans>{" "}
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => query.refetch()}
                >
                  <Trans>Retry</Trans>
                </Button>
              </StatusRow>
            ) : rows.length === 0 ? (
              <StatusRow colSpan={COLS}>
                <Trans>No data</Trans>
              </StatusRow>
            ) : (
              rows.map((llm) => (
                <TableRow
                  key={llm.id}
                  data-state={selected.has(llm.id) ? "selected" : undefined}
                  className="cursor-pointer"
                  onClick={(event) => {
                    if (!isInteractiveTarget(event.target)) {
                      toggleRow(llm.id, !selected.has(llm.id))
                    }
                  }}
                >
                  <TableCell>
                    <Checkbox
                      className="mx-auto"
                      checked={selected.has(llm.id)}
                      onCheckedChange={(checked) => toggleRow(llm.id, checked)}
                      aria-label={i18n._(msg`Select ${llm.name}`)}
                    />
                  </TableCell>
                  <TableCell>
                    <TruncatedTooltip text={llm.name} />
                  </TableCell>
                  <TableCell>
                    <span className="flex justify-center">
                      <ProviderBadges endpoints={llm.endpoints} />
                    </span>
                  </TableCell>
                  <TableCell>
                    <ModelBadgeCell models={llm.models} />
                  </TableCell>
                  <TableCell>
                    <span className="flex items-center justify-center">
                      <UpstreamStatusCell
                        lastError={llm.last_error}
                        failureCount={llm.failure_count}
                        cooldownUntil={llm.cooldown_until}
                        limitCooldownUntil={llm.limit_cooldown_until}
                        limitReason={llm.limit_reason}
                      />
                    </span>
                  </TableCell>
                  <TableCell>
                    <span className="flex justify-center">
                      <QuotaUsageBars quota={llm.quota} currency={currency} />
                    </span>
                  </TableCell>
                  <TableCell>
                    <span className="flex items-center justify-center">
                      <UpstreamLoadCell
                        inFlight={llm.in_flight}
                        maxConcurrency={llm.max_concurrency}
                        load={llm.load}
                      />
                    </span>
                  </TableCell>
                  <TableCell>
                    {/* Block wrapper so the inline-flex switch centers like
                        the other cells instead of sitting on the baseline. */}
                    <span className="flex items-center justify-center">
                      <Switch
                        checked={llm.enable}
                        onCheckedChange={(checked) =>
                          handleToggle(llm, checked)
                        }
                        disabled={toggleMutation.isPending}
                        aria-label={i18n._(msg`Enabled`)}
                      />
                    </span>
                  </TableCell>
                  <TableCell>
                    <span className="flex items-center justify-center">
                      <RowAction
                        icon={Eye}
                        label={i18n._(msg`View`)}
                        onClick={() => openView(llm)}
                      />
                      <RowAction
                        icon={CopyPlus}
                        label={i18n._(msg`Clone`)}
                        loading={
                          cloneMutation.isPending &&
                          cloneMutation.variables === llm.id
                        }
                        disabled={cloneMutation.isPending}
                        onClick={() => cloneMutation.mutate(llm.id)}
                      />
                      <RowAction
                        icon={Pencil}
                        label={i18n._(msg`Edit`)}
                        onClick={() => openEdit(llm)}
                      />
                      <RowAction
                        icon={ChartLine}
                        label={i18n._(msg`Trend`)}
                        onClick={() => openTrend(llm)}
                      />
                      <RowAction
                        icon={Play}
                        label={i18n._(msg`Test`)}
                        onClick={() => openTest(llm)}
                      />
                      <RowAction
                        icon={RotateCcw}
                        label={i18n._(msg`Reset usage`)}
                        onClick={() => openResetUsage(llm)}
                      />
                      <RowAction
                        icon={Trash2}
                        label={i18n._(msg`Delete`)}
                        destructive
                        onClick={() => openDelete(llm)}
                      />
                    </span>
                  </TableCell>
                </TableRow>
              ))
            )}
          </TableBody>
        </Table>
      </div>

      <PaginationControl
        page={page}
        size={size}
        total={total}
        maxPageSize={MAX_PAGE_SIZE}
        onPageChange={(next) => {
          clearSelection()
          setPage(next)
        }}
        onSizeChange={(next) => {
          clearSelection()
          setSize(next)
          setPage(1)
        }}
      />

      <CreateUpstreamLlmDialog
        key={`create-${createVersion}`}
        open={createOpen}
        onOpenChange={setCreateOpen}
        initialDraft={clonedDraft}
        onSuccess={handleCreated}
      />

      {viewTarget && (
        <ViewUpstreamLlmDialog
          open={viewOpen}
          onOpenChange={setViewOpen}
          llmId={viewTarget.id}
          placeholder={viewTarget}
        />
      )}

      {trendTarget && (
        <UpstreamLlmTrendDialog
          open={trendOpen}
          onOpenChange={setTrendOpen}
          onClosed={() => setTrendTarget(null)}
          llm={trendTarget}
        />
      )}

      {editTarget && (
        <EditUpstreamLlmDialog
          key={`edit-${editVersion}`}
          open={editOpen}
          onOpenChange={setEditOpen}
          llm={editTarget}
          onSuccess={updateRow}
        />
      )}

      {testTarget && (
        <TestUpstreamLlmDialog
          key={`test-${testVersion}`}
          open={testOpen}
          onOpenChange={setTestOpen}
          llm={testTarget}
          onTested={handleTested}
        />
      )}

      {deleteTarget && (
        <DeleteUpstreamLlmDialog
          open={deleteOpen}
          onOpenChange={setDeleteOpen}
          llm={deleteTarget}
          onSuccess={handleDeleted}
        />
      )}

      {disableTarget && (
        <ConfirmDialog
          open={disableOpen}
          onOpenChange={setDisableOpen}
          title={i18n._(msg`Disable upstream LLM`)}
          description={i18n._(
            msg`Disabling "${disableTarget.name}" takes effect immediately.`
          )}
          confirmLabel={i18n._(msg`Disable`)}
          loading={toggleMutation.isPending}
          destructive={false}
          onConfirm={() =>
            toggleMutation.mutate({ id: disableTarget.id, enable: false })
          }
        />
      )}

      {resetTarget && (
        <ConfirmDialog
          open={resetOpen}
          onOpenChange={setResetOpen}
          title={i18n._(msg`Reset usage`)}
          description={i18n._(
            msg`Reset the daily and monthly usage of "${resetTarget.name}" to zero and clear its quota cooldown? This cannot be undone.`
          )}
          confirmLabel={i18n._(msg`Reset`)}
          loading={resetUsageMutation.isPending}
          onConfirm={() => resetUsageMutation.mutate(resetTarget.id)}
        />
      )}

      {batchEditIds !== null && (
        <BatchEditUpstreamLlmDialog
          ids={batchEditIds}
          onClose={() => setBatchEditIds(null)}
          onSuccess={handleBatchUpdated}
        />
      )}

      <BatchDeleteUpstreamLlmsDialog
        open={batchDeleteOpen}
        onOpenChange={setBatchDeleteOpen}
        ids={batchIds}
        onSuccess={handleBatchDeleted}
      />
    </div>
  )
}

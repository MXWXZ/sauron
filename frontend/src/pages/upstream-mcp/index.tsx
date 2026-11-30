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
  CopyPlus,
  Eye,
  Pencil,
  Play,
  Plus,
  RefreshCw,
  Search,
  Trash2,
} from "lucide-react"
import { useEffect, useMemo, useState } from "react"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import { EnabledFilter } from "@/components/enabled-filter.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import { PaginationControl } from "@/components/pagination-control.tsx"
import { RowAction } from "@/components/row-action.tsx"
import { SortableHead, nextSort } from "@/components/sortable-head.tsx"
import { StatusCell } from "@/components/status-cell.tsx"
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
import { formatDateTime } from "@/lib/format.ts"
import {
  MAX_PAGE_SIZE,
  getUpstreamMcps,
  testFailureReason,
  testUpstreamMcp,
  toUpstreamMcpListItem,
  updateUpstreamMcp,
  upstreamMcpDetailQuery,
  upstreamMcpQueryKey,
  upstreamMcpsQueryKey,
  upstreamMcpsQueryRoot,
  type UpstreamMcpData,
  type UpstreamMcpListItem,
  type UpstreamMcpPageData,
  type UpstreamMcpSort,
} from "./api.ts"
import { BatchDeleteUpstreamMcpsDialog } from "./batch-delete-dialog.tsx"
import { CreateUpstreamMcpDialog } from "./create-dialog.tsx"
import { DeleteUpstreamMcpDialog } from "./delete-dialog.tsx"
import { EditUpstreamMcpDialog } from "./edit-dialog.tsx"
import { cloneDraft } from "./fields.tsx"
import { ToolBadgeCell } from "./tool-badge-cell.tsx"
import { ViewUpstreamMcpDialog } from "./view-dialog.tsx"

const COLS = 8

export function UpstreamMcpsPage() {
  const { i18n } = useLingui()
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(10)
  const [search, setSearch] = useState("")
  // Debounced search term actually sent to the backend.
  const [q, setQ] = useState("")
  const [sort, setSort] = useState<UpstreamMcpSort | null>(null)
  // Selected enable states; empty means all (no filter).
  const [enableFilter, setEnableFilter] = useState<boolean[]>([])
  const [selected, setSelected] = useState<Set<string>>(new Set())
  // Snapshot of the selection taken when the batch-delete dialog opens, so
  // the confirmation keeps showing the count while it animates out.
  const [batchIds, setBatchIds] = useState<string[]>([])
  const [batchDeleteOpen, setBatchDeleteOpen] = useState(false)
  const [createOpen, setCreateOpen] = useState(false)
  // Row copied into the create dialog; `null` opens an empty create form.
  const [cloneSource, setCloneSource] = useState<UpstreamMcpData | null>(null)
  // Bumped on every open so the dialog remounts with empty or seeded fields.
  const [createVersion, setCreateVersion] = useState(0)
  // Targets survive closing so the exit animation still has content.
  const [viewTarget, setViewTarget] = useState<UpstreamMcpListItem | null>(null)
  const [viewOpen, setViewOpen] = useState(false)
  const [editTarget, setEditTarget] = useState<UpstreamMcpListItem | null>(null)
  const [editOpen, setEditOpen] = useState(false)
  // Bumped on every open so the edit dialog remounts with a fresh draft.
  const [editVersion, setEditVersion] = useState(0)
  const [deleteTarget, setDeleteTarget] = useState<UpstreamMcpListItem | null>(
    null
  )
  const [deleteOpen, setDeleteOpen] = useState(false)
  const [disableTarget, setDisableTarget] =
    useState<UpstreamMcpListItem | null>(null)
  const [disableOpen, setDisableOpen] = useState(false)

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

  const queryKey = upstreamMcpsQueryKey(page, size, q, sort, enableFilter)
  const query = useQuery({
    queryKey,
    queryFn: async () =>
      (await getUpstreamMcps(page, size, q, sort, enableFilter)).data,
    placeholderData: keepPreviousData,
  })

  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0
  const pageIds = rows.map((mcp) => mcp.id)
  // Selection is page-scoped; deriving it from the rows also drops ids that
  // disappeared after an individual delete or a refetch.
  const selectedIds = pageIds.filter((id) => selected.has(id))
  const selectedCount = selectedIds.length
  const allSelected = rows.length > 0 && selectedCount === pageIds.length
  const partiallySelected = !allSelected && selectedCount > 0

  const queryClient = useQueryClient()

  /** A selection only applies to the current list query; drop it whenever
   *  the page, page size, search term or sort order changes. */
  function clearSelection() {
    setSelected(new Set())
  }

  /** Apply a patch to one row in the current list page. */
  function patchListRow(
    id: string,
    patch: (row: UpstreamMcpListItem) => UpstreamMcpListItem
  ) {
    queryClient.setQueryData<UpstreamMcpPageData>(queryKey, (old) =>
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
  function updateRow(updated: UpstreamMcpData) {
    const item = toUpstreamMcpListItem(updated)
    patchListRow(item.id, () => item)
    queryClient.setQueryData<UpstreamMcpData>(
      upstreamMcpQueryKey(item.id),
      updated
    )
  }

  /** The backend stores each test outcome in `last_error`; mirror it into the
   *  cached list row and detail so neither needs a refetch. */
  function updateLastError(id: string, lastError: string | null) {
    patchListRow(id, (row) => ({ ...row, last_error: lastError }))
    queryClient.setQueryData<UpstreamMcpData>(upstreamMcpQueryKey(id), (old) =>
      old ? { ...old, last_error: lastError } : old
    )
  }

  function handleCreated() {
    if (page === 1) {
      handleDeleted()
      return
    }
    // New upstream MCPs sort first (created_at DESC), so jump to page 1.
    clearSelection()
    leaveList(1)
  }

  /** Refresh every cached page after a create or delete. */
  function handleDeleted() {
    queryClient.invalidateQueries({ queryKey: upstreamMcpsQueryRoot })
  }

  /** Mark every cached page stale without refetching the page being left
   *  (its observer is still active); the target page refetches on mount. */
  function leaveList(nextPage: number) {
    queryClient.invalidateQueries({
      queryKey: upstreamMcpsQueryRoot,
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

  const toggleMutation = useMutation({
    mutationFn: (vars: { id: string; enable: boolean }) =>
      updateUpstreamMcp(vars.id, { enable: vars.enable }),
    onSuccess: ({ data }, vars) => {
      toast.add({
        title: vars.enable
          ? i18n._(msg`Upstream MCP enabled`)
          : i18n._(msg`Upstream MCP disabled`),
        type: "success",
      })
      setDisableOpen(false)
      updateRow(data)
    },
  })

  const testMutation = useMutation({
    // The loading toast turns into the result in place, then counts down.
    mutationFn: (id: string) =>
      toast.promise(testUpstreamMcp(id), {
        loading: { title: i18n._(msg`Upstream MCP test in progress`) },
        success: { title: i18n._(msg`Upstream MCP test succeeded`) },
        error: (error: Error) => ({
          title: error.message,
          description: testFailureReason(error),
        }),
      }),
    onSuccess: (_result, id) => updateLastError(id, null),
    onError: (error, id) => {
      const reason = testFailureReason(error)
      if (reason !== undefined) {
        updateLastError(id, reason)
      }
    },
  })

  /** Clone needs the detail-only fields; fetchQuery fills the cache first. */
  const cloneMutation = useMutation({
    mutationFn: (id: string) =>
      queryClient.fetchQuery(upstreamMcpDetailQuery(id)),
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
  function handleToggle(mcp: UpstreamMcpListItem, enable: boolean) {
    if (enable) {
      toggleMutation.mutate({ id: mcp.id, enable: true })
    } else {
      setDisableTarget(mcp)
      setDisableOpen(true)
    }
  }

  function openView(mcp: UpstreamMcpListItem) {
    setViewTarget(mcp)
    setViewOpen(true)
  }

  function openEdit(mcp: UpstreamMcpListItem) {
    setEditTarget(mcp)
    setEditVersion((v) => v + 1)
    setEditOpen(true)
  }

  function openDelete(mcp: UpstreamMcpListItem) {
    setDeleteTarget(mcp)
    setDeleteOpen(true)
  }

  /** Any filter change restarts from page 1 and drops the page-scoped
   *  selection. */
  function changeEnableFilter(values: boolean[]) {
    setEnableFilter(values)
    setPage(1)
    clearSelection()
  }

  /** Cycle created_at sorting: none → ascending → descending → none. */
  function cycleSort() {
    setSort(nextSort(sort, "created_at"))
    setPage(1)
    clearSelection()
  }

  // Build the clone draft once per cloned row, not on every page render.
  const clonedDraft = useMemo(
    () => (cloneSource ? cloneDraft(cloneSource) : undefined),
    [cloneSource]
  )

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
              aria-label={i18n._(msg`Search by name, ID or tool`)}
            />
          </InputGroup>
          <EnabledFilter
            selected={enableFilter}
            onChange={changeEnableFilter}
          />
        </div>
        <div className="flex flex-wrap items-center gap-2">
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
              <TableHead>
                <Trans>URL</Trans>
              </TableHead>
              <TableHead>
                <Trans>Tools</Trans>
              </TableHead>
              <TableHead className="w-20">
                <Trans>Status</Trans>
              </TableHead>
              <TableHead className="w-24">
                <Trans>Enabled</Trans>
              </TableHead>
              <SortableHead
                column="created_at"
                label={<Trans>Created At</Trans>}
                sortLabel={i18n._(msg`Sort by Created At`)}
                className="w-44"
                sort={sort}
                onSort={cycleSort}
              />
              <TableHead className="w-40">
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
                <Trans>Failed to load upstream MCPs.</Trans>{" "}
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
              rows.map((mcp) => (
                <TableRow
                  key={mcp.id}
                  data-state={selected.has(mcp.id) ? "selected" : undefined}
                  className="cursor-pointer"
                  onClick={(event) => {
                    if (!isInteractiveTarget(event.target)) {
                      toggleRow(mcp.id, !selected.has(mcp.id))
                    }
                  }}
                >
                  <TableCell>
                    <Checkbox
                      className="mx-auto"
                      checked={selected.has(mcp.id)}
                      onCheckedChange={(checked) => toggleRow(mcp.id, checked)}
                      aria-label={i18n._(msg`Select ${mcp.name}`)}
                    />
                  </TableCell>
                  <TableCell>
                    <TruncatedTooltip text={mcp.name} />
                  </TableCell>
                  <TableCell>
                    <TruncatedTooltip text={mcp.url} />
                  </TableCell>
                  <TableCell>
                    <ToolBadgeCell tools={mcp.tools} />
                  </TableCell>
                  <TableCell>
                    <span className="flex items-center justify-center">
                      <StatusCell lastError={mcp.last_error} />
                    </span>
                  </TableCell>
                  <TableCell>
                    {/* Block wrapper so the inline-flex switch centers like
                        the other cells instead of sitting on the baseline. */}
                    <span className="flex items-center justify-center">
                      <Switch
                        checked={mcp.enable}
                        onCheckedChange={(checked) =>
                          handleToggle(mcp, checked)
                        }
                        disabled={toggleMutation.isPending}
                        aria-label={i18n._(msg`Enabled`)}
                      />
                    </span>
                  </TableCell>
                  <TableCell>
                    {formatDateTime(i18n.locale, mcp.created_at)}
                  </TableCell>
                  <TableCell>
                    <span className="flex items-center justify-center">
                      <RowAction
                        icon={Eye}
                        label={i18n._(msg`View`)}
                        onClick={() => openView(mcp)}
                      />
                      <RowAction
                        icon={CopyPlus}
                        label={i18n._(msg`Clone`)}
                        loading={
                          cloneMutation.isPending &&
                          cloneMutation.variables === mcp.id
                        }
                        disabled={cloneMutation.isPending}
                        onClick={() => cloneMutation.mutate(mcp.id)}
                      />
                      <RowAction
                        icon={Pencil}
                        label={i18n._(msg`Edit`)}
                        onClick={() => openEdit(mcp)}
                      />
                      <RowAction
                        icon={Play}
                        label={i18n._(msg`Test`)}
                        loading={
                          testMutation.isPending &&
                          testMutation.variables === mcp.id
                        }
                        disabled={testMutation.isPending}
                        onClick={() => testMutation.mutate(mcp.id)}
                      />
                      <RowAction
                        icon={Trash2}
                        label={i18n._(msg`Delete`)}
                        destructive
                        onClick={() => openDelete(mcp)}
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

      <CreateUpstreamMcpDialog
        key={`create-${createVersion}`}
        open={createOpen}
        onOpenChange={setCreateOpen}
        initialDraft={clonedDraft}
        onSuccess={handleCreated}
      />

      {viewTarget && (
        <ViewUpstreamMcpDialog
          open={viewOpen}
          onOpenChange={setViewOpen}
          mcpId={viewTarget.id}
          placeholder={viewTarget}
        />
      )}

      {editTarget && (
        <EditUpstreamMcpDialog
          key={`edit-${editVersion}`}
          open={editOpen}
          onOpenChange={setEditOpen}
          mcp={editTarget}
          onSuccess={updateRow}
        />
      )}

      {deleteTarget && (
        <DeleteUpstreamMcpDialog
          open={deleteOpen}
          onOpenChange={setDeleteOpen}
          mcp={deleteTarget}
          onSuccess={handleDeleted}
        />
      )}

      {disableTarget && (
        <ConfirmDialog
          open={disableOpen}
          onOpenChange={setDisableOpen}
          title={i18n._(msg`Disable upstream MCP`)}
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

      <BatchDeleteUpstreamMcpsDialog
        open={batchDeleteOpen}
        onOpenChange={setBatchDeleteOpen}
        ids={batchIds}
        onSuccess={handleBatchDeleted}
      />
    </div>
  )
}

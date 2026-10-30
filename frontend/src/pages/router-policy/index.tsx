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
  ArrowDown,
  ArrowUp,
  ChevronsUpDown,
  CopyPlus,
  Eye,
  Pencil,
  Plus,
  RefreshCw,
  Search,
  Trash2,
} from "lucide-react"
import { useEffect, useState } from "react"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import { EnabledFilter } from "@/components/enabled-filter.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import { ModelBadgeCell } from "@/components/model-schema/model-badge-cell.tsx"
import { PaginationControl } from "@/components/pagination-control.tsx"
import { RowAction } from "@/components/row-action.tsx"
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
  getRouterPolicies,
  routerPoliciesQueryKey,
  routerPoliciesQueryRoot,
  routerPolicyDetailQuery,
  routerPolicyQueryKey,
  toRouterPolicyListItem,
  updateRouterPolicy,
  type RouterPolicyData,
  type RouterPolicyListItem,
  type RouterPolicyPageData,
  type RouterPolicySort,
} from "./api.ts"
import { BatchDeleteRouterPoliciesDialog } from "./batch-delete-dialog.tsx"
import { CreateRouterPolicyDialog } from "./create-dialog.tsx"
import { DeleteRouterPolicyDialog } from "./delete-dialog.tsx"
import { EditRouterPolicyDialog } from "./edit-dialog.tsx"
import { cloneDraft } from "./fields.tsx"
import { ViewRouterPolicyDialog } from "./view-dialog.tsx"

const COLS = 8

export function RouterPoliciesPage() {
  const { i18n } = useLingui()
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(10)
  const [search, setSearch] = useState("")
  // Debounced search term actually sent to the backend.
  const [q, setQ] = useState("")
  const [sort, setSort] = useState<RouterPolicySort | null>(null)
  // Selected enable states; empty means both (no filter).
  const [enableFilter, setEnableFilter] = useState<boolean[]>([])
  const [selected, setSelected] = useState<Set<string>>(new Set())
  // Snapshot of the selection taken when the batch-delete dialog opens, so
  // the confirmation keeps showing the count while it animates out.
  const [batchIds, setBatchIds] = useState<string[]>([])
  const [batchDeleteOpen, setBatchDeleteOpen] = useState(false)
  const [createOpen, setCreateOpen] = useState(false)
  // Bumped on every open so the dialog remounts with a fresh draft.
  const [createVersion, setCreateVersion] = useState(0)
  // Row copied into the create dialog; `null` opens an empty create form.
  const [cloneSource, setCloneSource] = useState<RouterPolicyData | null>(null)
  // Each dialog's target survives closing (only `open` flips) so the exit
  // animation plays and the dialog keeps rendering its content while
  // animating out.
  const [viewTarget, setViewTarget] = useState<RouterPolicyListItem | null>(
    null
  )
  const [viewOpen, setViewOpen] = useState(false)
  const [editTarget, setEditTarget] = useState<RouterPolicyListItem | null>(
    null
  )
  const [editOpen, setEditOpen] = useState(false)
  // Bumped on every open so the edit dialog remounts with a fresh draft.
  const [editVersion, setEditVersion] = useState(0)
  const [deleteTarget, setDeleteTarget] = useState<RouterPolicyListItem | null>(
    null
  )
  const [deleteOpen, setDeleteOpen] = useState(false)
  const [disableTarget, setDisableTarget] =
    useState<RouterPolicyListItem | null>(null)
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

  const queryKey = routerPoliciesQueryKey(page, size, q, sort, enableFilter)
  const query = useQuery({
    queryKey,
    queryFn: async () =>
      (await getRouterPolicies(page, size, q, sort, enableFilter)).data,
    placeholderData: keepPreviousData,
  })

  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0
  const pageIds = rows.map((policy) => policy.id)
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

  /** Write one updated detail row into both caches; the PATCH response carries
   *  the full entry, so neither the list page nor the detail view needs a
   *  refetch. */
  function updateRow(updated: RouterPolicyData) {
    const item = toRouterPolicyListItem(updated)
    queryClient.setQueryData<RouterPolicyPageData>(queryKey, (old) =>
      old
        ? {
            ...old,
            data: old.data.map((row) => (row.id === item.id ? item : row)),
          }
        : old
    )
    queryClient.setQueryData<RouterPolicyData>(
      routerPolicyQueryKey(item.id),
      updated
    )
  }

  function handleCreated() {
    if (page === 1) {
      handleDeleted()
      return
    }
    // New router policies sort first (created_at DESC), so jump to page 1.
    clearSelection()
    leaveList(1)
  }

  /** Refresh every cached page after a create or delete. */
  function handleDeleted() {
    queryClient.invalidateQueries({ queryKey: routerPoliciesQueryRoot })
  }

  /** Mark every cached page stale without refetching the page being left
   *  (its observer is still active); the target page refetches on mount. */
  function leaveList(nextPage: number) {
    queryClient.invalidateQueries({
      queryKey: routerPoliciesQueryRoot,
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
      updateRouterPolicy(vars.id, { enable: vars.enable }),
    onSuccess: ({ data }, vars) => {
      toast.add({
        title: vars.enable
          ? i18n._(msg`Router policy enabled`)
          : i18n._(msg`Router policy disabled`),
        type: "success",
      })
      setDisableOpen(false)
      updateRow(data)
    },
  })

  /** Clone needs the model schemas the list omits; fetchQuery reuses cached or
   *  in-flight detail data and fills the cache, then the create dialog opens
   *  seeded from it. */
  const cloneMutation = useMutation({
    mutationFn: (id: string) =>
      queryClient.fetchQuery(routerPolicyDetailQuery(id)),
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
  function handleToggle(policy: RouterPolicyListItem, enable: boolean) {
    if (enable) {
      toggleMutation.mutate({ id: policy.id, enable: true })
    } else {
      setDisableTarget(policy)
      setDisableOpen(true)
    }
  }

  function openView(policy: RouterPolicyListItem) {
    setViewTarget(policy)
    setViewOpen(true)
  }

  function openEdit(policy: RouterPolicyListItem) {
    setEditTarget(policy)
    setEditVersion((v) => v + 1)
    setEditOpen(true)
  }

  function openDelete(policy: RouterPolicyListItem) {
    setDeleteTarget(policy)
    setDeleteOpen(true)
  }

  /** Any filter change restarts from page 1 and drops the page-scoped
   *  selection. */
  function changeEnableFilter(values: boolean[]) {
    setEnableFilter(values)
    setPage(1)
    clearSelection()
  }

  /** Cycle one column's sorting: none → ascending → descending → none. With
   *  no explicit sort the backend orders by priority ascending. */
  function cycleSort(column: "priority" | "created_at") {
    const ascending: RouterPolicySort = column
    const descending: RouterPolicySort = `-${column}`
    setSort(
      sort === ascending ? descending : sort === descending ? null : ascending
    )
    setPage(1)
    clearSelection()
  }

  return (
    <div className="flex flex-1 flex-col gap-4 p-4">
      {/* Toolbar — search + filter left, actions right; all wrap on narrow
          screens. */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-2">
          {/* Definite width: a percentage width inside the wrapping group
              would claim the whole line and push the filter down even when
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
              <TableHead
                className="w-24"
                aria-sort={
                  sort === "priority"
                    ? "ascending"
                    : sort === "-priority"
                      ? "descending"
                      : "none"
                }
              >
                <span className="flex items-center justify-center gap-1">
                  <Trans>Priority</Trans>
                  <Button
                    variant="ghost"
                    size="icon-xs"
                    aria-label={i18n._(msg`Sort by Priority`)}
                    onClick={() => cycleSort("priority")}
                  >
                    {sort === "priority" ? (
                      <ArrowUp />
                    ) : sort === "-priority" ? (
                      <ArrowDown />
                    ) : (
                      <ChevronsUpDown />
                    )}
                  </Button>
                </span>
              </TableHead>
              <TableHead>
                <Trans>Model</Trans>
              </TableHead>
              <TableHead className="w-20">
                <Trans>Status</Trans>
              </TableHead>
              <TableHead className="w-24">
                <Trans>Enabled</Trans>
              </TableHead>
              <TableHead
                className="w-44"
                aria-sort={
                  sort === "created_at"
                    ? "ascending"
                    : sort === "-created_at"
                      ? "descending"
                      : "none"
                }
              >
                <span className="flex items-center justify-center gap-1">
                  <Trans>Created At</Trans>
                  <Button
                    variant="ghost"
                    size="icon-xs"
                    aria-label={i18n._(msg`Sort by Created At`)}
                    onClick={() => cycleSort("created_at")}
                  >
                    {sort === "created_at" ? (
                      <ArrowUp />
                    ) : sort === "-created_at" ? (
                      <ArrowDown />
                    ) : (
                      <ChevronsUpDown />
                    )}
                  </Button>
                </span>
              </TableHead>
              <TableHead className="w-36">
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
                <Trans>Failed to load router policies.</Trans>{" "}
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
              rows.map((policy) => (
                <TableRow
                  key={policy.id}
                  data-state={selected.has(policy.id) ? "selected" : undefined}
                  className="cursor-pointer"
                  onClick={(event) => {
                    if (!isInteractiveTarget(event.target)) {
                      toggleRow(policy.id, !selected.has(policy.id))
                    }
                  }}
                >
                  <TableCell>
                    <Checkbox
                      className="mx-auto"
                      checked={selected.has(policy.id)}
                      onCheckedChange={(checked) =>
                        toggleRow(policy.id, checked)
                      }
                      aria-label={i18n._(msg`Select ${policy.name}`)}
                    />
                  </TableCell>
                  <TableCell>
                    <TruncatedTooltip text={policy.name} />
                  </TableCell>
                  <TableCell>
                    <span className="font-mono">{policy.priority}</span>
                  </TableCell>
                  <TableCell>
                    <ModelBadgeCell models={policy.models} />
                  </TableCell>
                  <TableCell>
                    <span className="flex items-center justify-center">
                      <StatusCell lastError={policy.last_error} />
                    </span>
                  </TableCell>
                  <TableCell>
                    {/* Block wrapper so the inline-flex switch centers like
                        the other cells instead of sitting on the baseline. */}
                    <span className="flex items-center justify-center">
                      <Switch
                        checked={policy.enable}
                        onCheckedChange={(checked) =>
                          handleToggle(policy, checked)
                        }
                        disabled={toggleMutation.isPending}
                        aria-label={i18n._(msg`Enabled`)}
                      />
                    </span>
                  </TableCell>
                  <TableCell>
                    {formatDateTime(i18n.locale, policy.created_at)}
                  </TableCell>
                  <TableCell>
                    <span className="flex items-center justify-center">
                      <RowAction
                        icon={Eye}
                        label={i18n._(msg`View`)}
                        onClick={() => openView(policy)}
                      />
                      <RowAction
                        icon={CopyPlus}
                        label={i18n._(msg`Clone`)}
                        loading={
                          cloneMutation.isPending &&
                          cloneMutation.variables === policy.id
                        }
                        disabled={cloneMutation.isPending}
                        onClick={() => cloneMutation.mutate(policy.id)}
                      />
                      <RowAction
                        icon={Pencil}
                        label={i18n._(msg`Edit`)}
                        onClick={() => openEdit(policy)}
                      />
                      <RowAction
                        icon={Trash2}
                        label={i18n._(msg`Delete`)}
                        destructive
                        onClick={() => openDelete(policy)}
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

      <CreateRouterPolicyDialog
        key={createVersion}
        open={createOpen}
        onOpenChange={setCreateOpen}
        initialDraft={cloneSource ? cloneDraft(cloneSource) : undefined}
        onSuccess={handleCreated}
      />

      {viewTarget && (
        <ViewRouterPolicyDialog
          open={viewOpen}
          onOpenChange={setViewOpen}
          policy={viewTarget}
        />
      )}

      {editTarget && (
        <EditRouterPolicyDialog
          key={editVersion}
          open={editOpen}
          onOpenChange={setEditOpen}
          policy={editTarget}
          onSuccess={updateRow}
        />
      )}

      {deleteTarget && (
        <DeleteRouterPolicyDialog
          open={deleteOpen}
          onOpenChange={setDeleteOpen}
          policy={deleteTarget}
          onSuccess={handleDeleted}
        />
      )}

      {disableTarget && (
        <ConfirmDialog
          open={disableOpen}
          onOpenChange={setDisableOpen}
          title={i18n._(msg`Disable router policy`)}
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

      <BatchDeleteRouterPoliciesDialog
        open={batchDeleteOpen}
        onOpenChange={setBatchDeleteOpen}
        ids={batchIds}
        onSuccess={handleBatchDeleted}
      />
    </div>
  )
}

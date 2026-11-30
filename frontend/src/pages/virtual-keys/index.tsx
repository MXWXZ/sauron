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
  ArrowRight,
  Eye,
  Pencil,
  Plus,
  RefreshCw,
  RotateCcw,
  Route,
  Search,
  Trash2,
  Wrench,
} from "lucide-react"
import { useEffect, useState } from "react"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import { CopyButton } from "@/components/copy-button.tsx"
import { EnabledFilter } from "@/components/enabled-filter.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import { KeyValue } from "@/components/key-value.tsx"
import { PaginationControl } from "@/components/pagination-control.tsx"
import { QuotaUsageBars } from "@/components/quota-usage.tsx"
import { RowAction } from "@/components/row-action.tsx"
import { SortableHead } from "@/components/sortable-head.tsx"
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
  getVirtualKeys,
  resetVirtualKeyUsage,
  updateVirtualKey,
  virtualKeyQueryKey,
  virtualKeysQueryKey,
  virtualKeysQueryRoot,
  type VirtualKeyData,
  type VirtualKeyPageData,
  type VirtualKeySort,
} from "./api.ts"
import { BatchDeleteVirtualKeysDialog } from "./batch-delete-dialog.tsx"
import { CreateVirtualKeyDialog } from "./create-dialog.tsx"
import { DeleteVirtualKeyDialog } from "./delete-dialog.tsx"
import { EditVirtualKeyDialog } from "./edit-dialog.tsx"
import { VirtualKeyMcpToolsDialog } from "./mcp-tools-dialog.tsx"
import { VirtualKeyPoliciesDialog } from "./policies-dialog.tsx"
import { ViewVirtualKeyDialog } from "./view-dialog.tsx"
import { useBillingCurrency } from "../settings/api.ts"

const COLS = 8

export function VirtualKeysPage() {
  const { i18n } = useLingui()
  const currency = useBillingCurrency()
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(10)
  const [search, setSearch] = useState("")
  // Debounced search term actually sent to the backend.
  const [q, setQ] = useState("")
  const [sort, setSort] = useState<VirtualKeySort | null>(null)
  // Selected enable states; empty means both (no filter).
  const [enableFilter, setEnableFilter] = useState<boolean[]>([])
  const [selected, setSelected] = useState<Set<string>>(new Set())
  // Snapshot of the selection taken when the batch-delete dialog opens, so
  // the confirmation keeps showing the count while it animates out.
  const [batchIds, setBatchIds] = useState<string[]>([])
  const [batchDeleteOpen, setBatchDeleteOpen] = useState(false)
  const [createOpen, setCreateOpen] = useState(false)
  // Bumped on every open so the dialog remounts with empty fields.
  const [createVersion, setCreateVersion] = useState(0)
  // Targets survive closing so the exit animation still has content.
  const [viewTarget, setViewTarget] = useState<VirtualKeyData | null>(null)
  const [viewOpen, setViewOpen] = useState(false)
  const [policiesTarget, setPoliciesTarget] = useState<VirtualKeyData | null>(
    null
  )
  const [policiesOpen, setPoliciesOpen] = useState(false)
  // Bumped on every open so the dialog remounts with a fresh search/page.
  const [policiesVersion, setPoliciesVersion] = useState(0)
  const [mcpToolsTarget, setMcpToolsTarget] = useState<VirtualKeyData | null>(
    null
  )
  const [mcpToolsOpen, setMcpToolsOpen] = useState(false)
  // Bumped on every open so the dialog starts from a clean state.
  const [mcpToolsVersion, setMcpToolsVersion] = useState(0)
  const [editTarget, setEditTarget] = useState<VirtualKeyData | null>(null)
  const [editOpen, setEditOpen] = useState(false)
  // Bumped on every open so the edit dialog remounts with a fresh draft.
  const [editVersion, setEditVersion] = useState(0)
  const [deleteTarget, setDeleteTarget] = useState<VirtualKeyData | null>(null)
  const [deleteOpen, setDeleteOpen] = useState(false)
  const [disableTarget, setDisableTarget] = useState<VirtualKeyData | null>(
    null
  )
  const [disableOpen, setDisableOpen] = useState(false)
  const [resetTarget, setResetTarget] = useState<VirtualKeyData | null>(null)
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

  const queryKey = virtualKeysQueryKey(page, size, q, sort, enableFilter)
  const query = useQuery({
    queryKey,
    queryFn: async () =>
      (await getVirtualKeys(page, size, q, sort, enableFilter)).data,
    placeholderData: keepPreviousData,
  })

  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0
  const pageIds = rows.map((vk) => vk.id)
  // Selection is page-scoped; deriving it from the rows also drops ids that
  // disappeared after an individual delete or a refetch.
  const selectedIds = pageIds.filter((id) => selected.has(id))
  const selectedCount = selectedIds.length
  const allSelected = rows.length > 0 && selectedCount === pageIds.length
  const partiallySelected = !allSelected && selectedCount > 0

  const queryClient = useQueryClient()

  /** A selection only applies to the current list query; drop it whenever
   *  the page, page size, search term, filter or sort order changes. */
  function clearSelection() {
    setSelected(new Set())
  }

  /** Write one updated row into the caches; the PATCH response carries the
   *  full row, so neither the list page nor the detail view needs a refetch. */
  function updateRow(updated: VirtualKeyData) {
    queryClient.setQueryData<VirtualKeyPageData>(queryKey, (old) =>
      old
        ? {
            ...old,
            data: old.data.map((row) =>
              row.id === updated.id ? updated : row
            ),
          }
        : old
    )
    queryClient.setQueryData<VirtualKeyData>(
      virtualKeyQueryKey(updated.id),
      updated
    )
  }

  function handleCreated() {
    if (page === 1) {
      handleDeleted()
      return
    }
    // New keys sort first (created_at DESC), so jump to page 1.
    clearSelection()
    leaveList(1)
  }

  /** Refresh every cached page after a create or delete. */
  function handleDeleted() {
    queryClient.invalidateQueries({ queryKey: virtualKeysQueryRoot })
  }

  /** Mark every cached page stale without refetching the page being left
   *  (its observer is still active); the target page refetches on mount. */
  function leaveList(nextPage: number) {
    queryClient.invalidateQueries({
      queryKey: virtualKeysQueryRoot,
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
      updateVirtualKey(vars.id, { enable: vars.enable }),
    onSuccess: ({ data }, vars) => {
      toast.add({
        title: vars.enable
          ? i18n._(msg`Virtual key enabled`)
          : i18n._(msg`Virtual key disabled`),
        type: "success",
      })
      setDisableOpen(false)
      updateRow(data)
    },
  })

  const resetUsageMutation = useMutation({
    mutationFn: (id: string) => resetVirtualKeyUsage(id),
    onSuccess: ({ data }) => {
      toast.add({
        title: i18n._(msg`Usage reset`),
        type: "success",
      })
      setResetOpen(false)
      updateRow(data)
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
  function handleToggle(vk: VirtualKeyData, enable: boolean) {
    if (enable) {
      toggleMutation.mutate({ id: vk.id, enable: true })
    } else {
      setDisableTarget(vk)
      setDisableOpen(true)
    }
  }

  function openView(vk: VirtualKeyData) {
    setViewTarget(vk)
    setViewOpen(true)
  }

  function openPolicies(vk: VirtualKeyData) {
    setPoliciesTarget(vk)
    setPoliciesVersion((v) => v + 1)
    setPoliciesOpen(true)
  }

  function openMcpTools(vk: VirtualKeyData) {
    setMcpToolsTarget(vk)
    setMcpToolsVersion((v) => v + 1)
    setMcpToolsOpen(true)
  }

  function openEdit(vk: VirtualKeyData) {
    setEditTarget(vk)
    setEditVersion((v) => v + 1)
    setEditOpen(true)
  }

  function openDelete(vk: VirtualKeyData) {
    setDeleteTarget(vk)
    setDeleteOpen(true)
  }

  function openResetUsage(vk: VirtualKeyData) {
    setResetTarget(vk)
    setResetOpen(true)
  }

  /** Any filter change restarts from page 1 and drops the page-scoped
   *  selection. */
  function changeEnableFilter(values: boolean[]) {
    setEnableFilter(values)
    setPage(1)
    clearSelection()
  }

  /** Cycle one column's sorting: none → ascending → descending → none. With
   *  no explicit sort the backend orders by created_at descending. */
  function cycleSort(column: "priority" | "created_at") {
    setSort(
      sort === column ? `-${column}` : sort === `-${column}` ? null : column
    )
    setPage(1)
    clearSelection()
  }

  return (
    <div className="flex flex-1 flex-col gap-4 p-4">
      {/* Toolbar — search + filter left, actions right; both wrap on
          narrow screens. */}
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
        <Table>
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
              <TableHead>
                <Trans>Name</Trans>
              </TableHead>
              <SortableHead
                column="priority"
                label={<Trans>Priority</Trans>}
                sortLabel={i18n._(msg`Sort by Priority`)}
                className="w-24"
                sort={sort}
                onSort={() => cycleSort("priority")}
              />
              <TableHead>
                <Trans>Key</Trans>
              </TableHead>
              <TableHead className="w-32">
                <Trans>Quota</Trans>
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
                onSort={() => cycleSort("created_at")}
              />
              <TableHead className="w-44">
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
                <Trans>Failed to load virtual keys.</Trans>{" "}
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
              rows.map((vk) => (
                <TableRow
                  key={vk.id}
                  data-state={selected.has(vk.id) ? "selected" : undefined}
                  className="cursor-pointer"
                  onClick={(event) => {
                    if (!isInteractiveTarget(event.target)) {
                      toggleRow(vk.id, !selected.has(vk.id))
                    }
                  }}
                >
                  <TableCell>
                    <Checkbox
                      className="mx-auto"
                      checked={selected.has(vk.id)}
                      onCheckedChange={(checked) => toggleRow(vk.id, checked)}
                      aria-label={i18n._(msg`Select ${vk.name}`)}
                    />
                  </TableCell>
                  <TableCell>
                    <TruncatedTooltip text={vk.name} />
                  </TableCell>
                  <TableCell>
                    <span className="inline-flex items-center gap-1 font-mono">
                      {vk.priority}
                      {vk.quota.over_limit === "degrade" &&
                        vk.quota.degraded_priority !== null && (
                          <>
                            <ArrowRight
                              className="size-3 text-muted-foreground"
                              aria-hidden
                            />
                            {vk.quota.degraded_priority}
                          </>
                        )}
                    </span>
                  </TableCell>
                  <TableCell>
                    <span className="flex items-center justify-center gap-1">
                      <KeyValue value={vk.key} />
                      <CopyButton text={vk.key} label={i18n._(msg`Copy key`)} />
                    </span>
                  </TableCell>
                  <TableCell>
                    <span className="flex justify-center">
                      <QuotaUsageBars quota={vk.quota} currency={currency} />
                    </span>
                  </TableCell>
                  <TableCell>
                    {/* Block wrapper so the inline-flex switch centers like
                        the other cells instead of sitting on the baseline. */}
                    <span className="flex items-center justify-center">
                      <Switch
                        checked={vk.enable}
                        onCheckedChange={(checked) => handleToggle(vk, checked)}
                        disabled={toggleMutation.isPending}
                        aria-label={i18n._(msg`Enabled`)}
                      />
                    </span>
                  </TableCell>
                  <TableCell>
                    {formatDateTime(i18n.locale, vk.created_at)}
                  </TableCell>
                  <TableCell>
                    <span className="flex items-center justify-center">
                      <RowAction
                        icon={Eye}
                        label={i18n._(msg`View`)}
                        onClick={() => openView(vk)}
                      />
                      <RowAction
                        icon={Pencil}
                        label={i18n._(msg`Edit`)}
                        onClick={() => openEdit(vk)}
                      />
                      <RowAction
                        icon={Route}
                        label={i18n._(msg`Router policies`)}
                        onClick={() => openPolicies(vk)}
                      />
                      <RowAction
                        icon={Wrench}
                        label={i18n._(msg`MCP tools`)}
                        onClick={() => openMcpTools(vk)}
                      />
                      <RowAction
                        icon={RotateCcw}
                        label={i18n._(msg`Reset usage`)}
                        onClick={() => openResetUsage(vk)}
                      />
                      <RowAction
                        icon={Trash2}
                        label={i18n._(msg`Delete`)}
                        destructive
                        onClick={() => openDelete(vk)}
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

      <CreateVirtualKeyDialog
        key={`create-${createVersion}`}
        open={createOpen}
        onOpenChange={setCreateOpen}
        onSuccess={handleCreated}
      />

      {viewTarget && (
        <ViewVirtualKeyDialog
          open={viewOpen}
          onOpenChange={setViewOpen}
          vkId={viewTarget.id}
          placeholder={viewTarget}
        />
      )}

      {policiesTarget && (
        <VirtualKeyPoliciesDialog
          key={`policies-${policiesVersion}`}
          open={policiesOpen}
          onOpenChange={setPoliciesOpen}
          vk={policiesTarget}
        />
      )}

      {mcpToolsTarget && (
        <VirtualKeyMcpToolsDialog
          key={`mcp-tools-${mcpToolsVersion}`}
          open={mcpToolsOpen}
          onOpenChange={setMcpToolsOpen}
          vk={mcpToolsTarget}
        />
      )}

      {editTarget && (
        <EditVirtualKeyDialog
          key={`edit-${editVersion}`}
          open={editOpen}
          onOpenChange={setEditOpen}
          vk={editTarget}
          onSuccess={updateRow}
        />
      )}

      {deleteTarget && (
        <DeleteVirtualKeyDialog
          open={deleteOpen}
          onOpenChange={setDeleteOpen}
          vk={deleteTarget}
          onSuccess={handleDeleted}
        />
      )}

      {disableTarget && (
        <ConfirmDialog
          open={disableOpen}
          onOpenChange={setDisableOpen}
          title={i18n._(msg`Disable virtual key`)}
          description={i18n._(
            msg`Disabling "${disableTarget.name}" takes effect immediately: the key stops authenticating and callers using it will be interrupted.`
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
            msg`Reset the daily and monthly usage of "${resetTarget.name}" to zero? This cannot be undone.`
          )}
          confirmLabel={i18n._(msg`Reset`)}
          loading={resetUsageMutation.isPending}
          onConfirm={() => resetUsageMutation.mutate(resetTarget.id)}
        />
      )}

      <BatchDeleteVirtualKeysDialog
        open={batchDeleteOpen}
        onOpenChange={setBatchDeleteOpen}
        ids={batchIds}
        onSuccess={handleBatchDeleted}
      />
    </div>
  )
}

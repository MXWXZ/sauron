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
  Eye,
  Pencil,
  Plus,
  RefreshCw,
  Search,
  Trash2,
} from "lucide-react"
import { useEffect, useState, type ReactNode } from "react"

import { Button } from "@/components/ui/button"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
} from "@/components/ui/input-group"
import { Switch } from "@/components/ui/switch"
import { toast } from "@/components/ui/toast"
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table"
import {
  getVirtualKeys,
  updateVirtualKey,
  virtualKeyQueryKey,
  virtualKeysQueryKey,
  virtualKeysQueryRoot,
  type VirtualKeyData,
  type VirtualKeyPageData,
  type VirtualKeySort,
} from "./api.ts"
import { ConfirmDialog } from "./confirm-dialog.tsx"
import { CopyButton } from "./copy-button.tsx"
import { CreateVirtualKeyDialog } from "./create-dialog.tsx"
import { DeleteVirtualKeyDialog } from "./delete-dialog.tsx"
import { EditVirtualKeyDialog } from "./edit-dialog.tsx"
import { formatDateTime } from "./format.ts"
import { KeyValue } from "./key-value.tsx"
import { PaginationControl } from "./pagination.tsx"
import { RowAction } from "./row-action.tsx"
import { ViewVirtualKeyDialog } from "./view-dialog.tsx"

const COLS = 5

export function VirtualKeysPage() {
  const { i18n } = useLingui()
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(10)
  const [search, setSearch] = useState("")
  // Debounced search term actually sent to the backend.
  const [q, setQ] = useState("")
  const [sort, setSort] = useState<VirtualKeySort | null>(null)
  const [createOpen, setCreateOpen] = useState(false)
  // Bumped on every open so the dialog remounts with empty fields.
  const [createVersion, setCreateVersion] = useState(0)
  // Each dialog's target survives closing (only `open` flips) so the exit
  // animation plays and the dialog keeps rendering its content while
  // animating out.
  const [viewTarget, setViewTarget] = useState<VirtualKeyData | null>(null)
  const [viewOpen, setViewOpen] = useState(false)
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

  // Debounce the search box; a changed term always restarts from page 1.
  useEffect(() => {
    const next = search.trim()
    if (next === q) {
      return
    }
    const timer = setTimeout(() => {
      setQ(next)
      setPage(1)
    }, 300)
    return () => clearTimeout(timer)
  }, [search, q])

  const queryKey = virtualKeysQueryKey(page, size, q, sort)
  const query = useQuery({
    queryKey,
    queryFn: async () => (await getVirtualKeys(page, size, q, sort)).data,
    placeholderData: keepPreviousData,
  })

  const queryClient = useQueryClient()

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
      queryClient.invalidateQueries({ queryKey: virtualKeysQueryRoot })
      return
    }
    // New keys sort first (created_at DESC), so jump to page 1. Mark every
    // cached page stale without refetching the page being left (its observer
    // is still active); page 1 refetches on mount.
    queryClient.invalidateQueries({
      queryKey: virtualKeysQueryRoot,
      refetchType: "none",
    })
    setPage(1)
  }

  function handleDeleted() {
    queryClient.invalidateQueries({ queryKey: virtualKeysQueryRoot })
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

  function openEdit(vk: VirtualKeyData) {
    setEditTarget(vk)
    setEditVersion((v) => v + 1)
    setEditOpen(true)
  }

  function openDelete(vk: VirtualKeyData) {
    setDeleteTarget(vk)
    setDeleteOpen(true)
  }

  /** Cycle created_at sorting: none → ascending → descending → none. */
  function cycleSort() {
    setSort(
      sort === null
        ? "created_at"
        : sort === "created_at"
          ? "-created_at"
          : null
    )
    setPage(1)
  }

  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0

  return (
    <div className="flex flex-1 flex-col gap-4 p-4">
      {/* Toolbar — search sits left, actions right */}
      <div className="flex items-center justify-between gap-2">
        <InputGroup className="max-w-xs">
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
        <div className="flex items-center gap-2">
          <Button
            variant="outline"
            size="icon"
            aria-label={i18n._(msg`Refresh`)}
            onClick={() => query.refetch()}
          >
            <RefreshCw />
          </Button>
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
              <TableHead>
                <Trans>Name</Trans>
              </TableHead>
              <TableHead>
                <Trans>Key</Trans>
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
                    onClick={cycleSort}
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
              <TableHead className="w-28">
                <Trans>Actions</Trans>
              </TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {query.isPending ? (
              <StatusRow>
                <Trans>Loading...</Trans>
              </StatusRow>
            ) : query.isError && !query.data ? (
              <StatusRow>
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
              <StatusRow>
                <Trans>No data</Trans>
              </StatusRow>
            ) : (
              rows.map((vk) => (
                <TableRow key={vk.id}>
                  <TableCell>
                    <TruncatedTooltip text={vk.name} />
                  </TableCell>
                  <TableCell>
                    <span className="flex items-center justify-center gap-1">
                      <KeyValue value={vk.key} />
                      <CopyButton text={vk.key} label={i18n._(msg`Copy key`)} />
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
        onPageChange={setPage}
        onSizeChange={(next) => {
          setSize(next)
          setPage(1)
        }}
      />

      <CreateVirtualKeyDialog
        key={createVersion}
        open={createOpen}
        onOpenChange={setCreateOpen}
        onSuccess={handleCreated}
      />

      {viewTarget && (
        <ViewVirtualKeyDialog
          open={viewOpen}
          onOpenChange={setViewOpen}
          vk={viewTarget}
        />
      )}

      {editTarget && (
        <EditVirtualKeyDialog
          key={editVersion}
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
    </div>
  )
}

/** Full-width centered table cell for the loading/error/empty states. */
function StatusRow({ children }: { children: ReactNode }) {
  return (
    <TableRow>
      <TableCell
        colSpan={COLS}
        className="h-24 text-center text-muted-foreground"
      >
        {children}
      </TableCell>
    </TableRow>
  )
}

/** Text truncated to one line; the full value shows in a tooltip. */
function TruncatedTooltip({ text }: { text: string }) {
  return (
    <Tooltip>
      <TooltipTrigger render={<span className="block truncate" />}>
        {text}
      </TooltipTrigger>
      <TooltipContent className="max-w-md">
        <span className="break-all">{text}</span>
      </TooltipContent>
    </Tooltip>
  )
}

import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query"
import { Plus, Search, Trash2, X } from "lucide-react"
import { useMemo, useState } from "react"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import {
  DIALOG_PAGE_SIZE,
  PaginationControl,
} from "@/components/pagination-control.tsx"
import { RowAction } from "@/components/row-action.tsx"
import { StatusCell } from "@/components/status-cell.tsx"
import { StatusRow } from "@/components/status-row.tsx"
import { TruncatedTooltip } from "@/components/truncated-tooltip.tsx"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Checkbox } from "@/components/ui/checkbox"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
} from "@/components/ui/input-group"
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
import { useSelectionSet } from "@/lib/use-selection-set.ts"
import {
  allUpstreamMcpsQueryKey,
  getAllUpstreamMcps,
  type UpstreamMcpListItem,
} from "../upstream-mcp/api.ts"
import { AddVirtualKeyMcpToolsDialog } from "./add-mcp-tools-dialog.tsx"
import {
  deleteVirtualKeyMcpTools,
  getVirtualKeyMcpTools,
  virtualKeyMcpToolsQueryKey,
  type VirtualKeyData,
  type VirtualKeyMcpToolGrant,
  type VirtualKeyMcpToolGroup,
  type VirtualKeyMcpToolList,
} from "./api.ts"

const COLS = 6

/** Group selected upstreams into the backend's grant payload. */
function toGrants(groups: VirtualKeyMcpToolGroup[]): VirtualKeyMcpToolGrant[] {
  return groups.map((group) => ({
    upstream_mcp_id: group.upstream_mcp_id,
    tools: group.tools,
  }))
}

/**
 * MCP tools authorized to one virtual key: searchable, paginated table with
 * per-tool, per-upstream and batch removal plus the add picker, mirroring the
 * router-policy list.
 */
export function VirtualKeyMcpToolsDialog({
  open,
  onOpenChange,
  vk,
}: {
  open: boolean
  onOpenChange: (open: boolean) => void
  vk: VirtualKeyData
}) {
  const { i18n, t } = useLingui()
  const [page, setPage] = useState(1)
  const [search, setSearch] = useState("")
  const [addOpen, setAddOpen] = useState(false)
  // Snapshots taken when a removal dialog opens, so the confirmation keeps
  // showing the rows while the dialog animates out.
  const [batchRows, setBatchRows] = useState<VirtualKeyMcpToolGroup[]>([])
  const [batchOpen, setBatchOpen] = useState(false)
  const [removeTarget, setRemoveTarget] =
    useState<VirtualKeyMcpToolGroup | null>(null)
  const [removeOpen, setRemoveOpen] = useState(false)

  const query = useQuery({
    queryKey: virtualKeyMcpToolsQueryKey(vk.id),
    queryFn: async () => (await getVirtualKeyMcpTools(vk.id)).data,
    enabled: open,
    staleTime: 60_000,
  })
  const upstreamQuery = useQuery({
    queryKey: allUpstreamMcpsQueryKey,
    queryFn: getAllUpstreamMcps,
    enabled: open,
    staleTime: 60_000,
  })
  const upstreams = useMemo(
    () =>
      new Map<string, UpstreamMcpListItem>(
        (upstreamQuery.data ?? []).map((mcp) => [mcp.id, mcp])
      ),
    [upstreamQuery.data]
  )
  const groups = useMemo(() => query.data?.items ?? [], [query.data])
  const searchIndex = useMemo(
    () =>
      groups.map((group) => ({
        group,
        name: group.upstream_mcp_name.toLowerCase(),
        tools: group.tools.map((tool) => tool.toLowerCase()),
      })),
    [groups]
  )
  const q = search.trim().toLowerCase()
  const filtered = useMemo(
    () =>
      searchIndex
        .filter(
          (entry) =>
            entry.name.includes(q) ||
            entry.tools.some((tool) => tool.includes(q))
        )
        .map((entry) => entry.group),
    [q, searchIndex]
  )
  const pageCount = Math.max(1, Math.ceil(filtered.length / DIALOG_PAGE_SIZE))
  const currentPage = Math.min(page, pageCount)
  const pageRows = filtered.slice(
    (currentPage - 1) * DIALOG_PAGE_SIZE,
    currentPage * DIALOG_PAGE_SIZE
  )
  const pageIds = pageRows.map((group) => group.upstream_mcp_id)
  const {
    selected,
    allSelected,
    someSelected,
    setSelection,
    clear: clearSelection,
  } = useSelectionSet(pageIds, [])
  const selectedRows = pageRows.filter((group) =>
    selected.has(group.upstream_mcp_id)
  )
  const selectedCount = selectedRows.length

  const queryClient = useQueryClient()
  const mutation = useMutation({
    mutationFn: (items: VirtualKeyMcpToolGrant[]) =>
      deleteVirtualKeyMcpTools(vk.id, items),
    onSuccess: (_data, items) => {
      // The delete response has no body; drop the removed tools from the
      // cached grant list instead of refetching it.
      queryClient.setQueryData<VirtualKeyMcpToolList>(
        virtualKeyMcpToolsQueryKey(vk.id),
        (old) => {
          if (!old) {
            return old
          }
          const removed = new Map<string, Set<string>>()
          for (const item of items) {
            const tools = removed.get(item.upstream_mcp_id) ?? new Set<string>()
            for (const tool of item.tools) {
              tools.add(tool)
            }
            removed.set(item.upstream_mcp_id, tools)
          }
          const nextItems = old.items
            .map((group) => {
              const tools = removed.get(group.upstream_mcp_id)
              if (!tools) {
                return group
              }
              return {
                ...group,
                tools: group.tools.filter((tool) => !tools.has(tool)),
              }
            })
            .filter((group) => group.tools.length > 0)
          return { ...old, items: nextItems }
        }
      )
      toast.add({
        title: i18n._(msg`MCP tools removed from this virtual key`),
        type: "success",
      })
      clearSelection()
      setRemoveOpen(false)
      setBatchOpen(false)
    },
  })

  /** Revoke one tool without opening the group removal confirmation. */
  function removeTool(group: VirtualKeyMcpToolGroup, tool: string) {
    mutation.mutate([{ upstream_mcp_id: group.upstream_mcp_id, tools: [tool] }])
  }

  function openRemove(group: VirtualKeyMcpToolGroup) {
    setRemoveTarget(group)
    setRemoveOpen(true)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle>
            <Trans>MCP tools of "{vk.name}"</Trans>
          </DialogTitle>
        </DialogHeader>

        <div className="flex flex-wrap items-center justify-between gap-2">
          <InputGroup className="w-64">
            <InputGroupAddon>
              <Search />
            </InputGroupAddon>
            <InputGroupInput
              value={search}
              onChange={(event) => {
                setSearch(event.target.value)
                setPage(1)
                clearSelection()
              }}
              placeholder={t`search`}
              aria-label={t`Search by name`}
            />
          </InputGroup>
          <div className="flex items-center gap-2">
            {selectedCount > 0 && (
              <Button
                variant="destructive"
                size="sm"
                onClick={() => {
                  setBatchRows(selectedRows)
                  setBatchOpen(true)
                }}
              >
                <Trash2 data-icon="inline-start" />
                <Trans>Remove ({selectedCount})</Trans>
              </Button>
            )}
            <Button size="sm" onClick={() => setAddOpen(true)}>
              <Plus data-icon="inline-start" />
              <Trans>Add</Trans>
            </Button>
          </div>
        </div>

        <div className="rounded-lg border">
          <Table className="table-fixed">
            <TableHeader>
              <TableRow>
                <TableHead className="w-10">
                  <Checkbox
                    className="mx-auto"
                    checked={allSelected}
                    indeterminate={someSelected}
                    disabled={pageRows.length === 0}
                    onCheckedChange={(checked) =>
                      setSelection(pageIds, checked)
                    }
                    aria-label={t`Select all`}
                  />
                </TableHead>
                <TableHead className="w-40">
                  <Trans>Name</Trans>
                </TableHead>
                <TableHead>
                  <Trans>Tools</Trans>
                </TableHead>
                <TableHead className="w-16">
                  <Trans>Status</Trans>
                </TableHead>
                <TableHead className="w-20">
                  <Trans>Enabled</Trans>
                </TableHead>
                <TableHead className="w-12">
                  <span className="sr-only">
                    <Trans>Remove</Trans>
                  </span>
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
                  <Trans>Failed to load MCP tools.</Trans>{" "}
                  <Button
                    variant="outline"
                    size="sm"
                    onClick={() => query.refetch()}
                  >
                    <Trans>Retry</Trans>
                  </Button>
                </StatusRow>
              ) : pageRows.length === 0 ? (
                <StatusRow colSpan={COLS}>
                  {filtered.length === 0 && q !== "" ? (
                    <Trans>No matches</Trans>
                  ) : (
                    <Trans>No MCP tools authorized.</Trans>
                  )}
                </StatusRow>
              ) : (
                pageRows.map((group) => {
                  const upstream = upstreams.get(group.upstream_mcp_id)
                  return (
                    <TableRow
                      key={group.upstream_mcp_id}
                      data-state={
                        selected.has(group.upstream_mcp_id)
                          ? "selected"
                          : undefined
                      }
                      className="cursor-pointer"
                      onClick={(event) => {
                        if (!isInteractiveTarget(event.target)) {
                          setSelection(
                            [group.upstream_mcp_id],
                            !selected.has(group.upstream_mcp_id)
                          )
                        }
                      }}
                    >
                      <TableCell>
                        <Checkbox
                          className="mx-auto"
                          checked={selected.has(group.upstream_mcp_id)}
                          onCheckedChange={(checked) =>
                            setSelection([group.upstream_mcp_id], checked)
                          }
                          aria-label={t`Select ${group.upstream_mcp_name}`}
                        />
                      </TableCell>
                      <TableCell>
                        <TruncatedTooltip text={group.upstream_mcp_name} />
                      </TableCell>
                      <TableCell>
                        <span className="flex flex-wrap items-center justify-center gap-1">
                          {group.tools.map((tool) => (
                            <Badge
                              key={tool}
                              variant="secondary"
                              className="max-w-40 gap-1 pr-1 font-mono"
                            >
                              <span className="min-w-0 truncate">{tool}</span>
                              <button
                                type="button"
                                className="rounded-full p-0.5 hover:bg-foreground/10"
                                aria-label={`${t`Remove`} ${tool}`}
                                disabled={mutation.isPending}
                                onClick={(event) => {
                                  event.stopPropagation()
                                  removeTool(group, tool)
                                }}
                              >
                                <X className="size-3" />
                              </button>
                            </Badge>
                          ))}
                        </span>
                      </TableCell>
                      <TableCell>
                        <span className="flex items-center justify-center">
                          {upstream ? (
                            <StatusCell lastError={upstream.last_error} />
                          ) : (
                            "—"
                          )}
                        </span>
                      </TableCell>
                      <TableCell>
                        {upstream ? (
                          <Badge variant={upstream.enable ? "green" : "gray"}>
                            {upstream.enable ? t`Enabled` : t`Disabled`}
                          </Badge>
                        ) : (
                          "—"
                        )}
                      </TableCell>
                      <TableCell>
                        <RowAction
                          icon={Trash2}
                          label={t`Remove`}
                          destructive
                          onClick={() => openRemove(group)}
                        />
                      </TableCell>
                    </TableRow>
                  )
                })
              )}
            </TableBody>
          </Table>
        </div>

        <PaginationControl
          page={currentPage}
          size={DIALOG_PAGE_SIZE}
          total={filtered.length}
          compact
          onPageChange={(next) => {
            clearSelection()
            setPage(next)
          }}
        />

        {addOpen && (
          <AddVirtualKeyMcpToolsDialog
            vkId={vk.id}
            authorized={groups}
            onClose={() => setAddOpen(false)}
          />
        )}

        {removeTarget && (
          <ConfirmDialog
            open={removeOpen}
            onOpenChange={setRemoveOpen}
            title={t`Remove MCP tools`}
            description={t`This virtual key will no longer be authorized to use "${removeTarget.upstream_mcp_name}".`}
            confirmLabel={t`Remove`}
            loading={mutation.isPending}
            onConfirm={() => mutation.mutate(toGrants([removeTarget]))}
          />
        )}

        <ConfirmDialog
          open={batchOpen}
          onOpenChange={setBatchOpen}
          title={t`Remove selected MCP tools`}
          description={t`This virtual key will no longer be authorized to use the tools of ${batchRows.length} upstream MCPs.`}
          confirmLabel={t`Remove`}
          loading={mutation.isPending}
          onConfirm={() => mutation.mutate(toGrants(batchRows))}
        />
      </DialogContent>
    </Dialog>
  )
}

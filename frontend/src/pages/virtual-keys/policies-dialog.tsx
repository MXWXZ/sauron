import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import {
  keepPreviousData,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query"
import { Plus, Search, Trash2 } from "lucide-react"
import { useEffect, useState } from "react"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import { ModelBadgeCell } from "@/components/model-schema/model-badge-cell.tsx"
import { PaginationControl } from "@/components/pagination-control.tsx"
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
import type { RouterPolicyListItem } from "../router-policy/api.ts"
import { AddVirtualKeyPoliciesDialog } from "./add-policies-dialog.tsx"
import {
  MAX_PAGE_SIZE,
  deleteVirtualKeyRouterPolicies,
  deleteVirtualKeyRouterPolicy,
  getVirtualKeyRouterPolicies,
  virtualKeyRouterPoliciesQueryKey,
  virtualKeyRouterPoliciesQueryScope,
  type VirtualKeyData,
} from "./api.ts"

const COLS = 7

/**
 * Router policies authorized to one virtual key: a searchable, paginated table
 * with per-row removal and batch removal (both confirmed), plus the add dialog
 * that authorizes more policies.
 */
export function VirtualKeyPoliciesDialog({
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
  const [size, setSize] = useState(10)
  const [search, setSearch] = useState("")
  // Debounced search term actually sent to the backend.
  const [q, setQ] = useState("")
  const [addOpen, setAddOpen] = useState(false)
  // Snapshot of the selection taken when the batch-remove dialog opens, so
  // the confirmation keeps showing the count while it animates out.
  const [batchIds, setBatchIds] = useState<string[]>([])
  const [batchOpen, setBatchOpen] = useState(false)
  const [removeTarget, setRemoveTarget] = useState<RouterPolicyListItem | null>(
    null
  )
  const [removeOpen, setRemoveOpen] = useState(false)

  const queryKey = virtualKeyRouterPoliciesQueryKey(vk.id, page, size, q)
  const query = useQuery({
    queryKey,
    queryFn: async () =>
      (await getVirtualKeyRouterPolicies(vk.id, page, size, q)).data,
    enabled: open,
    placeholderData: keepPreviousData,
  })

  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0
  const pageIds = rows.map((policy) => policy.id)
  const {
    selected,
    allSelected,
    someSelected,
    setSelection,
    clear: clearSelection,
  } = useSelectionSet(pageIds, [])
  // Selection is page-scoped; deriving it from the rows also drops ids that
  // disappeared after a removal or a refetch.
  const selectedIds = pageIds.filter((id) => selected.has(id))
  const selectedCount = selectedIds.length
  const policiesQueryScope = virtualKeyRouterPoliciesQueryScope(vk.id)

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
  }, [search, q, clearSelection])

  const queryClient = useQueryClient()

  /** Mark every cached page stale (and refetch the visible one) after a
   *  removal; the last page falls back when its rows are gone. */
  function afterRemove(removedIds: string[]) {
    clearSelection()
    const lastPage = Math.max(1, Math.ceil((total - removedIds.length) / size))
    const clamp = page > lastPage
    if (clamp) {
      setPage(lastPage)
    }
    queryClient.invalidateQueries({
      queryKey: policiesQueryScope,
      refetchType: clamp ? "none" : "active",
    })
  }

  const removeMutation = useMutation({
    mutationFn: (policyId: string) =>
      deleteVirtualKeyRouterPolicy(vk.id, policyId),
    onSuccess: (_data, policyId) => {
      toast.add({
        title: i18n._(msg`Router policy removed from this virtual key`),
        type: "success",
      })
      setRemoveOpen(false)
      afterRemove([policyId])
    },
  })

  const batchRemoveMutation = useMutation({
    mutationFn: (ids: string[]) => deleteVirtualKeyRouterPolicies(vk.id, ids),
    onSuccess: (_data, ids) => {
      toast.add({
        title: i18n._(msg`Router policies removed from this virtual key`),
        type: "success",
      })
      setBatchOpen(false)
      afterRemove(ids)
    },
  })

  function openRemove(policy: RouterPolicyListItem) {
    setRemoveTarget(policy)
    setRemoveOpen(true)
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange} disablePointerDismissal>
      <DialogContent className="sm:max-w-3xl">
        <DialogHeader>
          <DialogTitle>
            <Trans>Router policies of "{vk.name}"</Trans>
          </DialogTitle>
        </DialogHeader>

        <div className="flex flex-wrap items-center justify-between gap-2">
          <InputGroup className="w-64">
            <InputGroupAddon>
              <Search />
            </InputGroupAddon>
            <InputGroupInput
              value={search}
              onChange={(event) => setSearch(event.target.value)}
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
                  setBatchIds(selectedIds)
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
                    disabled={rows.length === 0}
                    onCheckedChange={(checked) =>
                      setSelection(pageIds, checked)
                    }
                    aria-label={t`Select all`}
                  />
                </TableHead>
                <TableHead className="w-40">
                  <Trans>Name</Trans>
                </TableHead>
                <TableHead className="w-20">
                  <Trans>Priority</Trans>
                </TableHead>
                <TableHead>
                  <Trans>Model</Trans>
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
                  <Trans>No router policies authorized.</Trans>
                </StatusRow>
              ) : (
                rows.map((policy) => (
                  <TableRow
                    key={policy.id}
                    data-state={
                      selected.has(policy.id) ? "selected" : undefined
                    }
                    className="cursor-pointer"
                    onClick={(event) => {
                      if (!isInteractiveTarget(event.target)) {
                        setSelection([policy.id], !selected.has(policy.id))
                      }
                    }}
                  >
                    <TableCell>
                      <Checkbox
                        className="mx-auto"
                        checked={selected.has(policy.id)}
                        onCheckedChange={(checked) =>
                          setSelection([policy.id], checked)
                        }
                        aria-label={t`Select ${policy.name}`}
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
                      <Badge variant={policy.enable ? "green" : "gray"}>
                        {policy.enable ? t`Enabled` : t`Disabled`}
                      </Badge>
                    </TableCell>
                    <TableCell>
                      <RowAction
                        icon={Trash2}
                        label={t`Remove`}
                        destructive
                        onClick={() => openRemove(policy)}
                      />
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

        {addOpen && (
          <AddVirtualKeyPoliciesDialog
            vkId={vk.id}
            onClose={() => setAddOpen(false)}
          />
        )}

        {removeTarget && (
          <ConfirmDialog
            open={removeOpen}
            onOpenChange={setRemoveOpen}
            title={t`Remove router policy`}
            description={t`This virtual key will no longer be authorized to use "${removeTarget.name}".`}
            confirmLabel={t`Remove`}
            loading={removeMutation.isPending}
            onConfirm={() => removeMutation.mutate(removeTarget.id)}
          />
        )}

        <ConfirmDialog
          open={batchOpen}
          onOpenChange={setBatchOpen}
          title={t`Remove selected router policies`}
          description={t`This virtual key will no longer be authorized to use ${batchIds.length} router policies.`}
          confirmLabel={t`Remove`}
          loading={batchRemoveMutation.isPending}
          onConfirm={() => batchRemoveMutation.mutate(batchIds)}
        />
      </DialogContent>
    </Dialog>
  )
}

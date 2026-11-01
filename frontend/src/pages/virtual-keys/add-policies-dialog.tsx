import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import {
  keepPreviousData,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query"
import { Search } from "lucide-react"
import { useEffect, useState } from "react"

import { CheckRow } from "@/components/check-row.tsx"
import { PaginationControl } from "@/components/pagination-control.tsx"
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
import { useSelectionSet } from "@/lib/use-selection-set.ts"
import {
  getRouterPolicies,
  routerPoliciesQueryKey,
} from "../router-policy/api.ts"
import {
  MAX_PAGE_SIZE,
  addVirtualKeyRouterPolicies,
  getVirtualKeyRouterPolicyIds,
  virtualKeyRouterPoliciesQueryScope,
  virtualKeyRouterPolicyIdsQueryKey,
} from "./api.ts"

const EMPTY_SET: ReadonlySet<string> = new Set()

/**
 * Policy picker opened by the virtual-key policies dialog: a searchable,
 * paginated list of every router policy, with the ones already authorized
 * shown checked and disabled. The selection survives page and search changes;
 * only the newly checked ids are submitted.
 */
export function AddVirtualKeyPoliciesDialog({
  vkId,
  onClose,
}: {
  vkId: string
  onClose: () => void
}) {
  const { i18n, t } = useLingui()
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(10)
  const [search, setSearch] = useState("")
  // Debounced search term actually sent to the backend.
  const [q, setQ] = useState("")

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

  const authorizedQuery = useQuery({
    queryKey: virtualKeyRouterPolicyIdsQueryKey(vkId),
    queryFn: async () => new Set(await getVirtualKeyRouterPolicyIds(vkId)),
    // The id walk spans several pages; a short stale window keeps reopening
    // the picker from repeating it.
    staleTime: 60_000,
  })

  const query = useQuery({
    queryKey: routerPoliciesQueryKey(page, size, q, null, []),
    queryFn: async () => (await getRouterPolicies(page, size, q)).data,
    placeholderData: keepPreviousData,
  })

  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0
  const authorized = authorizedQuery.data ?? EMPTY_SET
  const selectableIds = rows
    .filter((policy) => !authorized.has(policy.id))
    .map((policy) => policy.id)
  const { selected, allSelected, someSelected, setSelection } = useSelectionSet(
    selectableIds,
    []
  )
  // Block the list only while the id walk can still mark rows; when it fails
  // the picker stays usable (the backend ignores duplicate authorizations).
  const loading =
    query.isPending || (authorizedQuery.isPending && !authorizedQuery.isError)
  const failed = query.isError && !query.data

  const queryClient = useQueryClient()
  const mutation = useMutation({
    mutationFn: (ids: string[]) => addVirtualKeyRouterPolicies(vkId, ids),
    onSuccess: () => {
      toast.add({
        title: i18n._(msg`Router policies added`),
        type: "success",
      })
      queryClient.invalidateQueries({
        queryKey: virtualKeyRouterPoliciesQueryScope(vkId),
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
            <Trans>Add router policies</Trans>
          </DialogTitle>
        </DialogHeader>
        <div className="flex flex-col gap-3 py-2">
          <InputGroup>
            <InputGroupAddon>
              <Search />
            </InputGroupAddon>
            <InputGroupInput
              placeholder={t`Search router policies`}
              aria-label={t`Search router policies`}
              autoFocus
              value={search}
              onChange={(event) => setSearch(event.target.value)}
            />
          </InputGroup>
          <div className="max-h-64 overflow-y-auto rounded-md border">
            {loading ? (
              <p className="p-4 text-center text-sm text-muted-foreground">
                <Trans>Loading...</Trans>
              </p>
            ) : failed ? (
              <div className="flex flex-col items-center gap-2 p-4 text-sm text-muted-foreground">
                <Trans>Failed to load router policies.</Trans>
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
                <Trans>No router policies found</Trans>
              </p>
            ) : (
              <ul className="divide-y">
                <CheckRow
                  ariaLabel={t`Select all`}
                  checked={allSelected}
                  indeterminate={someSelected}
                  disabled={selectableIds.length === 0}
                  onToggle={(checked) => setSelection(selectableIds, checked)}
                >
                  <span className="flex-1 text-sm font-medium">
                    <Trans>Select all</Trans>
                  </span>
                  <span className="w-16 text-right text-xs font-medium text-muted-foreground">
                    <Trans>Priority</Trans>
                  </span>
                  <span className="w-16 text-right text-xs font-medium text-muted-foreground">
                    <Trans>Enabled</Trans>
                  </span>
                  <span className="w-20" aria-hidden />
                </CheckRow>
                {rows.map((policy) => {
                  const isAuthorized = authorized.has(policy.id)
                  return (
                    <CheckRow
                      key={policy.id}
                      ariaLabel={policy.name}
                      checked={isAuthorized || selected.has(policy.id)}
                      disabled={isAuthorized}
                      onToggle={(checked) => setSelection([policy.id], checked)}
                    >
                      <span
                        className="min-w-0 flex-1 truncate"
                        title={policy.name}
                      >
                        {policy.name}
                      </span>
                      <span className="w-16 text-right font-mono text-xs text-muted-foreground">
                        {policy.priority}
                      </span>
                      <span className="w-16 text-right text-xs text-muted-foreground">
                        {policy.enable ? t`Enabled` : t`Disabled`}
                      </span>
                      <span className="w-20 text-right text-xs text-muted-foreground">
                        {isAuthorized && <Trans>Authorized</Trans>}
                      </span>
                    </CheckRow>
                  )
                })}
              </ul>
            )}
          </div>
          <PaginationControl
            page={page}
            size={size}
            total={total}
            maxPageSize={MAX_PAGE_SIZE}
            onPageChange={setPage}
            onSizeChange={(next) => {
              setSize(next)
              setPage(1)
            }}
          />
        </div>
        <DialogFooter>
          <Button variant="outline" onClick={onClose}>
            <Trans>Cancel</Trans>
          </Button>
          <Button
            disabled={selected.size === 0 || mutation.isPending}
            onClick={() => mutation.mutate([...selected])}
          >
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            <Trans>Add selected</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

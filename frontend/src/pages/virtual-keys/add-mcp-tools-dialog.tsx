import { msg } from "@lingui/core/macro"
import { Plural, Trans, useLingui } from "@lingui/react/macro"
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query"
import { Check, Search } from "lucide-react"
import { useMemo, useState } from "react"

import {
  ExpandableChecklist,
  type ChecklistGroup,
} from "@/components/expandable-checklist.tsx"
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
import { cn } from "@/lib/utils"
import {
  allUpstreamMcpsQueryKey,
  getAllUpstreamMcps,
  upstreamMcpDetailQuery,
} from "../upstream-mcp/api.ts"
import {
  addVirtualKeyMcpTools,
  virtualKeyMcpToolsQueryKey,
  type VirtualKeyMcpToolGrant,
  type VirtualKeyMcpToolGroup,
} from "./api.ts"

/** Expanded tools of one upstream MCP, with descriptions from its detail. */
function ToolRows({
  mcpId,
  tools,
  selectedTools,
  onToggle,
}: {
  mcpId: string
  tools: string[]
  selectedTools: string[]
  onToggle: (tool: string) => void
}) {
  const { data } = useQuery(upstreamMcpDetailQuery(mcpId))
  return (
    <ul className="border-t bg-muted/30">
      {tools.map((tool) => {
        const description = data?.tools[tool]?.description
        const selected = selectedTools.includes(tool)
        return (
          <li key={tool}>
            <button
              type="button"
              className={cn(
                "grid w-full min-w-0 items-center gap-2 overflow-hidden py-1.5 pr-3 pl-12 text-left text-xs",
                description
                  ? "grid-cols-[minmax(0,1fr)_minmax(0,2fr)_auto]"
                  : "grid-cols-[minmax(0,1fr)_auto]",
                selected ? "bg-muted" : "hover:bg-muted/60"
              )}
              aria-pressed={selected}
              onClick={() => onToggle(tool)}
            >
              <span className="min-w-0 truncate font-mono">{tool}</span>
              {description && (
                <span className="min-w-0 overflow-hidden text-muted-foreground">
                  <TruncatedTooltip text={description} />
                </span>
              )}
              <Check
                className={
                  selected ? "size-4 shrink-0" : "size-4 shrink-0 opacity-0"
                }
              />
            </button>
          </li>
        )
      })}
    </ul>
  )
}

/**
 * Tool picker over enabled upstream MCPs, modeled on the model-schema import
 * window: rows expand into tools, selection accumulates across pages, and
 * already-authorized tools are skipped.
 */
export function AddVirtualKeyMcpToolsDialog({
  vkId,
  authorized,
  onClose,
}: {
  vkId: string
  authorized: VirtualKeyMcpToolGroup[]
  onClose: () => void
}) {
  const { i18n, t } = useLingui()
  const [page, setPage] = useState(1)
  const [search, setSearch] = useState("")
  const [expandedId, setExpandedId] = useState<string | null>(null)
  const { selected, toggleItem, toggleGroup, selectedCount } =
    useGroupedSelection()

  const upstreamQuery = useQuery({
    queryKey: allUpstreamMcpsQueryKey,
    queryFn: getAllUpstreamMcps,
    staleTime: 60_000,
  })

  const authorizedMap = useMemo(() => {
    const map = new Map<string, Set<string>>()
    for (const group of authorized) {
      map.set(group.upstream_mcp_id, new Set(group.tools))
    }
    return map
  }, [authorized])

  // Enabled upstreams with at least one tool not authorized yet.
  const groups = useMemo(
    () =>
      (upstreamQuery.data ?? [])
        .filter((mcp) => mcp.enable)
        .map((mcp) => ({
          id: mcp.id,
          name: mcp.name,
          tools: mcp.tools.filter(
            (tool) => !authorizedMap.get(mcp.id)?.has(tool)
          ),
        }))
        .filter((group) => group.tools.length > 0),
    [authorizedMap, upstreamQuery.data]
  )
  const searchIndex = useMemo(
    () =>
      groups.map((group) => ({
        group,
        id: group.id.toLowerCase(),
        name: group.name.toLowerCase(),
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
            entry.id.includes(q) ||
            entry.tools.some((tool) => tool.includes(q))
        )
        .map((entry) => entry.group),
    [q, searchIndex]
  )
  const pageCount = Math.max(1, Math.ceil(filtered.length / DIALOG_PAGE_SIZE))
  const currentPage = Math.min(page, pageCount)
  const pageGroups = filtered.slice(
    (currentPage - 1) * DIALOG_PAGE_SIZE,
    currentPage * DIALOG_PAGE_SIZE
  )
  const checklistGroups: ChecklistGroup[] = pageGroups.map((group) => ({
    id: group.id,
    title: <TruncatedTooltip text={group.name} />,
    count: <Plural value={group.tools.length} one="# tool" other="# tools" />,
    items: group.tools,
    expandedContent: (
      <ToolRows
        mcpId={group.id}
        tools={group.tools}
        selectedTools={selected[group.id] ?? []}
        onToggle={(tool) => toggleItem(group.id, tool)}
      />
    ),
  }))

  const queryClient = useQueryClient()
  const mutation = useMutation({
    mutationFn: (items: VirtualKeyMcpToolGrant[]) =>
      addVirtualKeyMcpTools(vkId, items),
    onSuccess: ({ data }) => {
      queryClient.setQueryData(virtualKeyMcpToolsQueryKey(vkId), data)
      toast.add({ title: i18n._(msg`MCP tools added`), type: "success" })
      onClose()
    },
  })

  const failed = upstreamQuery.isError && !upstreamQuery.data
  const noEnabled = (upstreamQuery.data ?? []).every((mcp) => !mcp.enable)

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
      <DialogContent className="overflow-x-hidden sm:max-w-lg">
        <DialogHeader>
          <DialogTitle>
            <Trans>Add MCP tools</Trans>
          </DialogTitle>
        </DialogHeader>
        <div className="flex min-w-0 flex-col gap-3 py-2">
          <InputGroup>
            <InputGroupAddon>
              <Search />
            </InputGroupAddon>
            <InputGroupInput
              placeholder={t`Search upstream MCPs`}
              aria-label={t`Search upstream MCPs`}
              autoFocus
              value={search}
              onChange={(event) => {
                setSearch(event.target.value)
                setPage(1)
                setExpandedId(null)
              }}
            />
          </InputGroup>
          <div className="max-h-64 min-w-0 overflow-x-hidden overflow-y-auto rounded-md border">
            {upstreamQuery.isPending ? (
              <p className="p-4 text-center text-sm text-muted-foreground">
                <Trans>Loading...</Trans>
              </p>
            ) : failed ? (
              <div className="flex flex-col items-center gap-2 p-4 text-sm text-muted-foreground">
                <Trans>Failed to load upstream MCPs.</Trans>
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => upstreamQuery.refetch()}
                >
                  <Trans>Retry</Trans>
                </Button>
              </div>
            ) : checklistGroups.length === 0 ? (
              <p className="p-4 text-center text-sm text-muted-foreground">
                {noEnabled ? (
                  <Trans>No upstream MCPs found</Trans>
                ) : q !== "" ? (
                  <Trans>No matches</Trans>
                ) : (
                  <Trans>No tools available</Trans>
                )}
              </p>
            ) : (
              <ExpandableChecklist
                groups={checklistGroups}
                expandedId={expandedId}
                onExpandedChange={setExpandedId}
                selected={selected}
                onToggleGroup={toggleGroup}
                onToggleItem={toggleItem}
              />
            )}
          </div>
          <PaginationControl
            page={currentPage}
            size={DIALOG_PAGE_SIZE}
            total={filtered.length}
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
            onClick={() =>
              mutation.mutate(
                Object.entries(selected).map(([upstream_mcp_id, tools]) => ({
                  upstream_mcp_id,
                  tools,
                }))
              )
            }
          >
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            <Trans>Add selected</Trans>
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

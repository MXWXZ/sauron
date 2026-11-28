import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { keepPreviousData, useQuery } from "@tanstack/react-query"
import { RotateCcw } from "lucide-react"
import { memo, useEffect, useMemo, useState } from "react"

import {
  AUTO_REFRESH_MS,
  AutoRefreshControls,
} from "@/components/auto-refresh.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import { RelativeTime } from "@/components/relative-time.tsx"
import {
  MultiSelectFilter,
  type MultiSelectFilterOption,
} from "@/components/multi-select-filter.tsx"
import {
  DIALOG_PAGE_SIZE,
  PaginationControl,
} from "@/components/pagination-control.tsx"
import { SortableHead, nextSort } from "@/components/sortable-head.tsx"
import { StatusRow } from "@/components/status-row.tsx"
import { TimeRangeFilter } from "@/components/time-range-picker.tsx"
import { TruncatedTooltip } from "@/components/truncated-tooltip.tsx"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table"
import { formatDateTimeSeconds, formatLatency } from "@/lib/format.ts"
import { useDebouncedValue } from "@/lib/use-debounced-value.ts"
import { refreshNow } from "@/lib/use-now.ts"
import { cn } from "@/lib/utils"
import {
  MAX_PAGE_SIZE,
  emptyMcpLogFilters,
  getMcpLogs,
  getToolFilterOptions,
  mcpLogsQueryKey,
  toolFilterOptionsQueryKey,
  type McpLogData,
  type McpLogFilters,
  type McpLogQuery,
  type McpLogSort,
} from "./api.ts"
import {
  EntityFilter,
  EntitySelectDialog,
  SearchableMultiSelect,
} from "../request-logs/filters.tsx"
import {
  getUpstreamMcps,
  upstreamMcpsQueryKey,
  type UpstreamMcpListItem,
} from "../upstream-mcp/api.ts"
import {
  getVirtualKeys,
  virtualKeysQueryKey,
  type VirtualKeyData,
} from "../virtual-keys/api.ts"
import { McpLogDetailDialog } from "./detail-dialog.tsx"

const COLS = 6

/** Row accent: the backend's strict success definition. */
type LogTone = "success" | "error"

const TONE_BARS: Record<LogTone, string> = {
  success: "bg-green-500",
  error: "bg-red-500",
}

/** Which single-select entity filter dialog is open. */
type EntityPicker = "upstream" | "virtualKey"

/**
 * A call succeeds only with a 2xx HTTP status, no JSON-RPC error, no
 * transport/storage error and a tool result that is not marked `isError`;
 * mirroring the backend filter.
 */
function logTone(log: McpLogData): LogTone {
  const success =
    log.http_code !== null &&
    log.http_code >= 200 &&
    log.http_code <= 299 &&
    log.jsonrpc_code === null &&
    log.tool_is_error !== true &&
    log.error === null
  return success ? "success" : "error"
}

/** One MCP log row. */
const McpLogTableRow = memo(function McpLogTableRow({
  log,
  locale,
  onOpen,
}: {
  log: McpLogData
  locale: string
  onOpen: (id: string) => void
}) {
  return (
    <TableRow className="cursor-pointer" onClick={() => onOpen(log.id)}>
      <TableCell className="relative w-52">
        <span
          aria-hidden
          className={cn(
            "absolute inset-y-1.5 left-0.5 w-1 rounded-full",
            TONE_BARS[logTone(log)]
          )}
        />
        <div className="flex items-center justify-center">
          <span className="flex flex-col items-start">
            <span>{formatDateTimeSeconds(locale, log.created_at)}</span>
            <span className="text-xs text-muted-foreground">
              <RelativeTime locale={locale} value={log.created_at} />
            </span>
          </span>
        </div>
      </TableCell>
      <TableCell className="w-40">
        <TruncatedTooltip text={log.upstream_mcp_name} />
      </TableCell>
      <TableCell className="w-40">
        <TruncatedTooltip text={log.virtual_key_name} />
      </TableCell>
      <TableCell className="w-64">
        <span className="font-mono">
          <TruncatedTooltip text={log.tool_name} />
        </span>
      </TableCell>
      <TableCell>
        {log.error === null ? (
          <span className="text-muted-foreground">—</span>
        ) : (
          <TruncatedTooltip text={log.error} />
        )}
      </TableCell>
      <TableCell className="w-28">
        {log.duration_ms === null
          ? "—"
          : formatLatency(locale, log.duration_ms)}
      </TableCell>
    </TableRow>
  )
})

export function McpLogsPage() {
  const { i18n } = useLingui()
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(10)
  const [autoRefresh, setAutoRefresh] = useState(false)
  const [filters, setFilters] = useState<McpLogFilters>(emptyMcpLogFilters)
  const [sort, setSort] = useState<McpLogSort | null>(null)
  // Exact-match text filters: typing is debounced, clearing applies at once.
  const [sessionDraft, setSessionDraft] = useState("")
  const [clientIpDraft, setClientIpDraft] = useState("")
  const sessionId = useDebouncedValue(sessionDraft.trim())
  const clientIp = useDebouncedValue(clientIpDraft.trim())
  const [picker, setPicker] = useState<EntityPicker | null>(null)
  const [detailId, setDetailId] = useState<string | null>(null)

  const queryFilters = useMemo<McpLogQuery>(
    () => ({
      ...filters,
      sessionId: sessionDraft.trim() === "" ? "" : sessionId,
      clientIp: clientIpDraft.trim() === "" ? "" : clientIp,
    }),
    [filters, sessionDraft, clientIpDraft, sessionId, clientIp]
  )

  const query = useQuery({
    queryKey: mcpLogsQueryKey(page, size, queryFilters, sort),
    queryFn: async () =>
      (await getMcpLogs(page, size, queryFilters, sort)).data,
    placeholderData: keepPreviousData,
    // Pause the poll while a log detail is open.
    refetchInterval: autoRefresh && detailId === null ? AUTO_REFRESH_MS : false,
  })

  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0

  // Every list refresh also refreshes the relative-time labels.
  useEffect(() => {
    refreshNow()
  }, [query.dataUpdatedAt])

  const filtersActive = Object.values(queryFilters).some((value) =>
    Array.isArray(value) ? value.length > 0 : value !== null && value !== ""
  )

  const errorOptions: MultiSelectFilterOption<"true" | "false">[] = useMemo(
    () => [
      {
        value: "true",
        label: i18n._(msg`Error`),
        badgeVariant: "destructive",
      },
      { value: "false", label: i18n._(msg`No error`), badgeVariant: "gray" },
    ],
    [i18n]
  )

  function updateFilters(patch: Partial<McpLogFilters>) {
    setFilters((prev) => ({ ...prev, ...patch }))
    setPage(1)
  }

  function resetFilters() {
    setFilters(emptyMcpLogFilters())
    setSessionDraft("")
    setClientIpDraft("")
    setPage(1)
  }

  /** Cycle one column: default (newest first) → ascending → descending. */
  function cycleSort(column: "created_at" | "duration_ms") {
    setSort(nextSort(sort, column))
    setPage(1)
  }

  return (
    <div className="flex flex-1 flex-col gap-4 p-4">
      <div className="flex flex-col gap-2">
        <div className="flex flex-wrap items-center gap-2">
          <TimeRangeFilter
            from={filters.from}
            to={filters.to}
            onChange={(from, to) => updateFilters({ from, to })}
          />
          <MultiSelectFilter
            label={i18n._(msg`Error`)}
            options={errorOptions}
            selected={filters.error.map((value) => (value ? "true" : "false"))}
            onChange={(values) =>
              updateFilters({ error: values.map((value) => value === "true") })
            }
          />
          <SearchableMultiSelect
            label={i18n._(msg`Tool`)}
            selected={filters.tool}
            onChange={(values) => updateFilters({ tool: values })}
            queryKey={toolFilterOptionsQueryKey}
            search={getToolFilterOptions}
            searchPlaceholder={i18n._(msg`Search tools`)}
          />
          <EntityFilter
            label={i18n._(msg`Upstream MCP`)}
            value={filters.upstream}
            onOpen={() => setPicker("upstream")}
            onClear={() => updateFilters({ upstream: null })}
          />
          <EntityFilter
            label={i18n._(msg`Virtual Key`)}
            value={filters.virtualKey}
            onOpen={() => setPicker("virtualKey")}
            onClear={() => updateFilters({ virtualKey: null })}
          />
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <Input
            className="w-44"
            value={sessionDraft}
            onChange={(event) => {
              setSessionDraft(event.target.value)
              setPage(1)
            }}
            placeholder={i18n._(msg`Session ID`)}
            aria-label={i18n._(msg`Session ID`)}
          />
          <Input
            className="w-40"
            value={clientIpDraft}
            onChange={(event) => {
              setClientIpDraft(event.target.value)
              setPage(1)
            }}
            placeholder={i18n._(msg`Client IP`)}
            aria-label={i18n._(msg`Client IP`)}
          />
          <div className="ml-auto flex items-center gap-2">
            {filtersActive && (
              <IconButton
                icon={RotateCcw}
                label={i18n._(msg`Reset filters`)}
                onClick={resetFilters}
                variant="ghost"
              />
            )}
            <AutoRefreshControls
              autoRefresh={autoRefresh}
              onAutoRefreshChange={setAutoRefresh}
              onRefresh={() => query.refetch()}
            />
          </div>
        </div>
      </div>

      <div className="rounded-lg border">
        <Table className="table-fixed">
          <TableHeader>
            <TableRow>
              <SortableHead
                column="created_at"
                label={<Trans>Time</Trans>}
                sortLabel={i18n._(msg`Sort by Time`)}
                className="w-52"
                sort={sort}
                onSort={() => cycleSort("created_at")}
              />
              <TableHead className="w-40">
                <Trans>Upstream MCP</Trans>
              </TableHead>
              <TableHead className="w-40">
                <Trans>Virtual Key</Trans>
              </TableHead>
              <TableHead className="w-64">
                <Trans>Tool</Trans>
              </TableHead>
              <TableHead>
                <Trans>Error</Trans>
              </TableHead>
              <SortableHead
                column="duration_ms"
                label={<Trans>Latency</Trans>}
                sortLabel={i18n._(msg`Sort by Latency`)}
                className="w-28"
                sort={sort}
                onSort={() => cycleSort("duration_ms")}
              />
            </TableRow>
          </TableHeader>
          <TableBody>
            {query.isPending ? (
              <StatusRow colSpan={COLS}>
                <Trans>Loading...</Trans>
              </StatusRow>
            ) : query.isError && !query.data ? (
              <StatusRow colSpan={COLS}>
                <Trans>Failed to load MCP logs.</Trans>{" "}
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
              rows.map((log) => (
                <McpLogTableRow
                  key={log.id}
                  log={log}
                  locale={i18n.locale}
                  onOpen={setDetailId}
                />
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
        onPageChange={setPage}
        onSizeChange={(next) => {
          setSize(next)
          setPage(1)
        }}
      />

      {picker === "upstream" && (
        <EntitySelectDialog<UpstreamMcpListItem>
          title={i18n._(msg`Select upstream MCP`)}
          searchPlaceholder={i18n._(msg`Search upstream MCPs`)}
          selectedId={filters.upstream?.id ?? null}
          metaLabel={i18n._(msg`Tools`)}
          metaValue={(row) => (
            <span className="font-mono">{row.tools.length}</span>
          )}
          onClose={() => setPicker(null)}
          onSelect={(row) => {
            updateFilters({ upstream: { id: row.id, name: row.name } })
            setPicker(null)
          }}
          queryKey={(dialogPage, q) =>
            upstreamMcpsQueryKey(dialogPage, DIALOG_PAGE_SIZE, q, null, [])
          }
          fetchPage={(dialogPage, q) =>
            getUpstreamMcps(dialogPage, DIALOG_PAGE_SIZE, q).then(
              (response) => response.data
            )
          }
        />
      )}

      {picker === "virtualKey" && (
        <EntitySelectDialog<VirtualKeyData>
          title={i18n._(msg`Select virtual key`)}
          searchPlaceholder={i18n._(msg`Search virtual keys`)}
          selectedId={filters.virtualKey?.id ?? null}
          metaLabel={i18n._(msg`Priority`)}
          metaValue={(row) => <span className="font-mono">{row.priority}</span>}
          onClose={() => setPicker(null)}
          onSelect={(row) => {
            updateFilters({ virtualKey: { id: row.id, name: row.name } })
            setPicker(null)
          }}
          queryKey={(dialogPage, q) =>
            virtualKeysQueryKey(dialogPage, DIALOG_PAGE_SIZE, q, null, [])
          }
          fetchPage={(dialogPage, q) =>
            getVirtualKeys(dialogPage, DIALOG_PAGE_SIZE, q).then(
              (response) => response.data
            )
          }
        />
      )}

      {detailId !== null && (
        <McpLogDetailDialog id={detailId} onClose={() => setDetailId(null)} />
      )}
    </div>
  )
}

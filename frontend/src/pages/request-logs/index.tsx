import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react"
import { Trans } from "@lingui/react/macro"
import { keepPreviousData, useQuery } from "@tanstack/react-query"
import { CornerDownRight, RefreshCw, RotateCcw } from "lucide-react"
import { Fragment, memo, useMemo, useState } from "react"

import { IconButton } from "@/components/icon-button.tsx"
import {
  MultiSelectFilter,
  type MultiSelectFilterOption,
} from "@/components/multi-select-filter.tsx"
import {
  DIALOG_PAGE_SIZE,
  PaginationControl,
} from "@/components/pagination-control.tsx"
import { SortableHead } from "@/components/sortable-head.tsx"
import { StatusRow } from "@/components/status-row.tsx"
import { TruncatedTooltip } from "@/components/truncated-tooltip.tsx"
import { Badge, type BadgeVariant } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import {
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeader,
  TableRow,
} from "@/components/ui/table"
import {
  formatDateTimeSeconds,
  formatInteger,
  formatLatency,
  formatRelativeTime,
  formatTokenCount,
  formatTokensPerSecond,
} from "@/lib/format.ts"
import { useDebouncedValue } from "@/lib/use-debounced-value.ts"
import { useNow } from "@/lib/use-now.ts"
import { cn } from "@/lib/utils"
import {
  MAX_PAGE_SIZE,
  REQUEST_LOG_STATUSES,
  emptyRequestLogFilters,
  getModelFilterOptions,
  getRequestLogs,
  modelFilterOptionsQueryKey,
  requestLogsQueryKey,
  type RequestLogData,
  type RequestLogFilters,
  type RequestLogQuery,
  type RequestLogSort,
  type RequestLogStatus,
} from "./api.ts"
import {
  CreatableMultiSelect,
  EntityFilter,
  EntitySelectDialog,
  SearchableMultiSelect,
  TimeRangeFilter,
} from "./filters.tsx"
import {
  getRouterPolicies,
  routerPoliciesQueryKey,
  type RouterPolicyListItem,
} from "../router-policy/api.ts"
import {
  PROVIDERS,
  getUpstreamLlms,
  upstreamLlmsQueryKey,
  type UpstreamLlmListItem,
  type UpstreamLlmProvider,
} from "../upstream-llm/api.ts"
import { PROVIDER_BADGE_VARIANTS } from "../upstream-llm/provider-badge.tsx"
import {
  getVirtualKeys,
  virtualKeysQueryKey,
  type VirtualKeyData,
} from "../virtual-keys/api.ts"

const AUTO_REFRESH_MS = 5000
const COLS = 8

/** Common status codes offered in the filter; any 3-digit code can be typed. */
const STATUS_CODE_OPTIONS = [
  "200",
  "201",
  "202",
  "204",
  "400",
  "401",
  "403",
  "404",
  "408",
  "409",
  "413",
  "422",
  "429",
  "500",
  "502",
  "503",
  "504",
] as const

/** Row accent: success, failed, or still in flight. */
type LogTone = "success" | "error" | "pending"

/** Which single-select entity filter dialog is open. */
type EntityPicker = "virtualKey" | "upstream" | "policy"

const TONE_BARS: Record<LogTone, string> = {
  success: "bg-green-500",
  error: "bg-red-500",
  pending: "bg-orange-500",
}

/** Badge color of each lifecycle state. */
const STATUS_TONES: Record<RequestLogStatus, BadgeVariant> = {
  created: "gray",
  queued: "orange",
  awaked: "amber",
  sent: "blue",
  outputting: "violet",
  completed: "green",
}

/** Status filter options, in pipeline order. */
const STATUS_OPTIONS: MultiSelectFilterOption<RequestLogStatus>[] =
  REQUEST_LOG_STATUSES.map((status) => ({
    value: status,
    label: status,
    badgeVariant: STATUS_TONES[status],
  }))

/** Provider filter options; labels stay the raw lowercase values. */
const PROVIDER_OPTIONS: MultiSelectFilterOption<UpstreamLlmProvider>[] =
  PROVIDERS.map((provider) => ({
    value: provider,
    label: provider,
    badgeVariant: PROVIDER_BADGE_VARIANTS[provider],
  }))

/** Status code tag color by class: 2xx green, 3xx blue, 4xx orange, 5xx red. */
const STATUS_CODE_TONES: Record<number, BadgeVariant> = {
  2: "green",
  3: "blue",
  4: "orange",
  5: "destructive",
}

function statusCodeVariant(code: number): BadgeVariant {
  return STATUS_CODE_TONES[Math.floor(code / 100)] ?? "gray"
}

/** Every status before `completed` is still in flight. */
function logTone(log: RequestLogData): LogTone {
  if (log.status !== "completed") {
    return "pending"
  }
  if (
    log.error !== null ||
    (log.status_code !== null && log.status_code >= 400)
  ) {
    return "error"
  }
  return "success"
}

/** Provider color derived from a path segment, falling back to gray. */
function providerTone(provider: string): BadgeVariant {
  return PROVIDER_BADGE_VARIANTS[provider as UpstreamLlmProvider] ?? "gray"
}

/** Token split colors, shared by the progress bar and the breakdown numbers. */
const TOKEN_BARS = {
  input: "bg-blue-500",
  cached: "bg-orange-500",
  output: "bg-violet-500",
} as const

const TOKEN_TEXTS = {
  input: "text-blue-600 dark:text-blue-400",
  cached: "text-orange-600 dark:text-orange-400",
  output: "text-violet-600 dark:text-violet-400",
} as const

/**
 * Provider and endpoint badges derived from the gateway path, e.g.
 * `/anthropic/v1/messages` → anthropic + messages.
 */
function PathTags({ path }: { path: string }) {
  const segments = path.split("/").filter(Boolean)
  const provider = segments[0]
  const endpoint =
    segments.length > 1 ? segments[segments.length - 1] : undefined
  return (
    <span className="flex flex-col items-center gap-1">
      {provider && <Badge variant={providerTone(provider)}>{provider}</Badge>}
      {endpoint && <Badge variant="secondary">{endpoint}</Badge>}
    </span>
  )
}

/** Status code tag colored by class: 2xx green, 3xx blue, 4xx orange, 5xx red. */
function StatusCodeBadge({ code }: { code: number | null }) {
  if (code === null) {
    return <span className="text-muted-foreground">—</span>
  }
  return <Badge variant={statusCodeVariant(code)}>{code}</Badge>
}

/**
 * Total token count with the input/cache/output split bar on the same line,
 * then the numeric breakdown below it; the segment values are disjoint token
 * counts (cache is reported separately from the uncached input).
 */
function TokenUsage({
  locale,
  total,
  input,
  cached,
  output,
}: {
  locale: string
  /** Backend `total_tokens`; null renders a dash. */
  total: number | null
  input: number
  cached: number
  output: number
}) {
  const sum = input + cached + output
  const segments = [
    {
      key: "input",
      value: input,
      bar: TOKEN_BARS.input,
      text: TOKEN_TEXTS.input,
    },
    {
      key: "cached",
      value: cached,
      bar: TOKEN_BARS.cached,
      text: TOKEN_TEXTS.cached,
    },
    {
      key: "output",
      value: output,
      bar: TOKEN_BARS.output,
      text: TOKEN_TEXTS.output,
    },
  ] as const
  return (
    <span className="flex w-full flex-col items-center gap-1">
      <span className="flex w-full items-center justify-center gap-2">
        <span className="shrink-0">
          {total === null ? "—" : formatTokenCount(locale, total)}
        </span>
        <span
          aria-hidden
          className="flex h-1.5 w-20 shrink-0 overflow-hidden rounded-full bg-muted"
        >
          {segments.map(({ key, value, bar }) =>
            value > 0 ? (
              <span
                key={key}
                className={bar}
                style={{ width: `${(value / sum) * 100}%` }}
              />
            ) : null
          )}
        </span>
      </span>
      <span className="text-xs">
        {segments.map(({ key, value, text }, index) => (
          <Fragment key={key}>
            {index > 0 && <span className="text-muted-foreground"> / </span>}
            <span className={text}>{formatInteger(locale, value)}</span>
          </Fragment>
        ))}
      </span>
    </span>
  )
}

/**
 * Relative label; only this leaf re-renders when the shared clock ticks, so
 * the surrounding rows stay memoized.
 */
const RelativeTime = memo(function RelativeTime({
  locale,
  value,
}: {
  locale: string
  value: string
}) {
  const now = useNow()
  return <>{formatRelativeTime(locale, value, now)}</>
})

/** One log row; retries are rendered nested under their root. */
const RequestLogTableRow = memo(function RequestLogTableRow({
  log,
  nested = false,
  locale,
}: {
  log: RequestLogData
  nested?: boolean
  locale: string
}) {
  const tone = logTone(log)
  const tokensPerSecond =
    log.output_tokens !== null && log.output_ms !== null && log.output_ms > 0
      ? formatTokensPerSecond(locale, log.output_tokens, log.output_ms)
      : null
  const hasUsage =
    log.input_tokens !== null ||
    log.cached_tokens !== null ||
    log.output_tokens !== null ||
    log.total_tokens !== null
  return (
    <TableRow className={cn(nested && "bg-muted/30")}>
      <TableCell className="relative w-52">
        <span
          aria-hidden
          className={cn(
            "absolute inset-y-1.5 left-0.5 w-1 rounded-full",
            TONE_BARS[tone]
          )}
        />
        <div className="flex items-center justify-center gap-1.5">
          {nested && (
            <CornerDownRight
              aria-hidden
              className="size-3 shrink-0 text-muted-foreground"
            />
          )}
          <span className="flex flex-col items-start">
            <span>{formatDateTimeSeconds(locale, log.created_at)}</span>
            <span className="text-xs text-muted-foreground">
              <RelativeTime locale={locale} value={log.created_at} />
            </span>
          </span>
        </div>
      </TableCell>
      <TableCell className="w-24">
        <StatusCodeBadge code={log.status_code} />
      </TableCell>
      <TableCell className="w-28">
        <Badge variant={STATUS_TONES[log.status]}>{log.status}</Badge>
      </TableCell>
      <TableCell className="w-32">
        <PathTags path={log.path} />
      </TableCell>
      <TableCell>
        <span className="flex w-full flex-col">
          <TruncatedTooltip text={log.model ?? "—"} />
          {log.upstream_llm_name && (
            <span className="text-xs text-muted-foreground">
              <TruncatedTooltip text={log.upstream_llm_name} />
            </span>
          )}
        </span>
      </TableCell>
      <TableCell>
        {log.error === null ? (
          <span className="text-muted-foreground">—</span>
        ) : (
          <TruncatedTooltip text={log.error} />
        )}
      </TableCell>
      <TableCell className="w-32">
        <span className="flex flex-col items-center">
          <span>{tokensPerSecond ?? "—"}</span>
          <span className="text-xs text-muted-foreground">
            {log.total_ms === null ? "—" : formatLatency(locale, log.total_ms)}
            <span className="text-muted-foreground"> / </span>
            {log.ttft_ms === null ? "—" : formatLatency(locale, log.ttft_ms)}
          </span>
        </span>
      </TableCell>
      <TableCell className="w-40">
        {hasUsage ? (
          <TokenUsage
            locale={locale}
            total={log.total_tokens}
            input={log.input_tokens ?? 0}
            cached={log.cached_tokens ?? 0}
            output={log.output_tokens ?? 0}
          />
        ) : (
          "—"
        )}
      </TableCell>
    </TableRow>
  )
})

export function RequestLogsPage() {
  const { i18n } = useLingui()
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(10)
  const [autoRefresh, setAutoRefresh] = useState(false)
  const [filters, setFilters] = useState<RequestLogFilters>(
    emptyRequestLogFilters
  )
  const [sort, setSort] = useState<RequestLogSort | null>(null)
  // Exact-match text filters: typing is debounced, clearing applies at once.
  const [sessionDraft, setSessionDraft] = useState("")
  const [clientIpDraft, setClientIpDraft] = useState("")
  const sessionId = useDebouncedValue(sessionDraft.trim())
  const clientIp = useDebouncedValue(clientIpDraft.trim())
  const [picker, setPicker] = useState<EntityPicker | null>(null)

  const queryFilters = useMemo<RequestLogQuery>(
    () => ({
      ...filters,
      sessionId: sessionDraft.trim() === "" ? "" : sessionId,
      clientIp: clientIpDraft.trim() === "" ? "" : clientIp,
    }),
    [filters, sessionDraft, clientIpDraft, sessionId, clientIp]
  )

  const query = useQuery({
    queryKey: requestLogsQueryKey(page, size, queryFilters, sort),
    queryFn: async () =>
      (await getRequestLogs(page, size, queryFilters, sort)).data,
    placeholderData: keepPreviousData,
    refetchInterval: autoRefresh ? AUTO_REFRESH_MS : false,
  })

  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0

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

  /** Priority and Enabled cells of the virtual-key / router-policy pickers. */
  function priorityMeta(row: { priority: number; enable: boolean }) {
    return (
      <>
        <span className="w-20 text-right font-mono text-xs text-muted-foreground">
          {row.priority}
        </span>
        <span className="w-16 text-right text-xs text-muted-foreground">
          {row.enable ? i18n._(msg`Enabled`) : i18n._(msg`Disabled`)}
        </span>
      </>
    )
  }

  /** Provider and Enabled cells of the upstream picker. */
  function providerMeta(row: { provider: string; enable: boolean }) {
    return (
      <>
        <span className="w-20 text-right text-xs text-muted-foreground">
          {row.provider}
        </span>
        <span className="w-16 text-right text-xs text-muted-foreground">
          {row.enable ? i18n._(msg`Enabled`) : i18n._(msg`Disabled`)}
        </span>
      </>
    )
  }

  function updateFilters(patch: Partial<RequestLogFilters>) {
    setFilters((prev) => ({ ...prev, ...patch }))
    setPage(1)
  }

  function resetFilters() {
    setFilters(emptyRequestLogFilters())
    setSessionDraft("")
    setClientIpDraft("")
    setPage(1)
  }

  /** Cycle created_at: default (newest first) → ascending → descending. */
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
            label={i18n._(msg`Status`)}
            options={STATUS_OPTIONS}
            selected={filters.status}
            onChange={(values) => updateFilters({ status: values })}
          />
          <MultiSelectFilter
            label={i18n._(msg`Error`)}
            options={errorOptions}
            selected={filters.error.map((value) => (value ? "true" : "false"))}
            onChange={(values) =>
              updateFilters({ error: values.map((value) => value === "true") })
            }
          />
          <MultiSelectFilter
            label={i18n._(msg`Provider`)}
            options={PROVIDER_OPTIONS}
            selected={filters.provider}
            onChange={(values) => updateFilters({ provider: values })}
          />
          <CreatableMultiSelect
            label={i18n._(msg`Status Code`)}
            options={STATUS_CODE_OPTIONS}
            selected={filters.statusCode.map(String)}
            onChange={(values) =>
              updateFilters({
                statusCode: values.map(Number).filter(Number.isInteger),
              })
            }
            allowValue={(value) => /^[1-5]\d{2}$/.test(value)}
            badgeVariant={(value) => statusCodeVariant(Number(value))}
          />
          <SearchableMultiSelect
            label={i18n._(msg`Model`)}
            selected={filters.model}
            onChange={(values) => updateFilters({ model: values })}
            queryKey={modelFilterOptionsQueryKey}
            search={getModelFilterOptions}
          />
          <EntityFilter
            label={i18n._(msg`Virtual Key`)}
            value={filters.virtualKey}
            onOpen={() => setPicker("virtualKey")}
            onClear={() => updateFilters({ virtualKey: null })}
          />
          <EntityFilter
            label={i18n._(msg`Upstream LLM`)}
            value={filters.upstream}
            onOpen={() => setPicker("upstream")}
            onClear={() => updateFilters({ upstream: null })}
          />
          <EntityFilter
            label={i18n._(msg`Router Policy`)}
            value={filters.policy}
            onOpen={() => setPicker("policy")}
            onClear={() => updateFilters({ policy: null })}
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
            <Switch
              id="request-logs-auto-refresh"
              checked={autoRefresh}
              onCheckedChange={setAutoRefresh}
            />
            <label
              htmlFor="request-logs-auto-refresh"
              className="text-sm text-muted-foreground"
            >
              <Trans>Auto refresh (5s)</Trans>
            </label>
            <IconButton
              icon={RefreshCw}
              label={i18n._(msg`Refresh`)}
              onClick={() => query.refetch()}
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
                onSort={cycleSort}
              />
              <TableHead className="w-24">
                <Trans>Status Code</Trans>
              </TableHead>
              <TableHead className="w-28">
                <Trans>Status</Trans>
              </TableHead>
              <TableHead className="w-32">
                <Trans>Endpoint</Trans>
              </TableHead>
              <TableHead className="w-44">
                <Trans>Model</Trans>
              </TableHead>
              <TableHead>
                <Trans>Error</Trans>
              </TableHead>
              <TableHead className="w-32">
                <Trans>Latency</Trans>
              </TableHead>
              <TableHead className="w-40">
                <Trans>Tokens</Trans>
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
                <Trans>Failed to load request logs.</Trans>{" "}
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
              rows.map((row) => (
                <Fragment key={row.id}>
                  <RequestLogTableRow log={row} locale={i18n.locale} />
                  {row.chain.map((child) => (
                    <RequestLogTableRow
                      key={child.id}
                      log={child}
                      nested
                      locale={i18n.locale}
                    />
                  ))}
                </Fragment>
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

      {picker === "virtualKey" && (
        <EntitySelectDialog<VirtualKeyData>
          title={i18n._(msg`Select virtual key`)}
          searchPlaceholder={i18n._(msg`Search virtual keys`)}
          selectedId={filters.virtualKey?.id ?? null}
          metaLabel={i18n._(msg`Priority`)}
          meta={priorityMeta}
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

      {picker === "upstream" && (
        <EntitySelectDialog<UpstreamLlmListItem>
          title={i18n._(msg`Select upstream LLM`)}
          searchPlaceholder={i18n._(msg`Search upstream LLMs`)}
          selectedId={filters.upstream?.id ?? null}
          metaLabel={i18n._(msg`Provider`)}
          meta={providerMeta}
          onClose={() => setPicker(null)}
          onSelect={(row) => {
            updateFilters({ upstream: { id: row.id, name: row.name } })
            setPicker(null)
          }}
          queryKey={(dialogPage, q) =>
            upstreamLlmsQueryKey(dialogPage, DIALOG_PAGE_SIZE, q, null, [], [])
          }
          fetchPage={(dialogPage, q) =>
            getUpstreamLlms(dialogPage, DIALOG_PAGE_SIZE, q).then(
              (response) => response.data
            )
          }
        />
      )}

      {picker === "policy" && (
        <EntitySelectDialog<RouterPolicyListItem>
          title={i18n._(msg`Select router policy`)}
          searchPlaceholder={i18n._(msg`Search router policies`)}
          selectedId={filters.policy?.id ?? null}
          metaLabel={i18n._(msg`Priority`)}
          meta={priorityMeta}
          onClose={() => setPicker(null)}
          onSelect={(row) => {
            updateFilters({ policy: { id: row.id, name: row.name } })
            setPicker(null)
          }}
          queryKey={(dialogPage, q) =>
            routerPoliciesQueryKey(dialogPage, DIALOG_PAGE_SIZE, q, null, [])
          }
          fetchPage={(dialogPage, q) =>
            getRouterPolicies(dialogPage, DIALOG_PAGE_SIZE, q).then(
              (response) => response.data
            )
          }
        />
      )}
    </div>
  )
}

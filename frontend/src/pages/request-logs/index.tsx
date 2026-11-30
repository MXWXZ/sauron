import { msg } from "@lingui/core/macro"
import { useLingui } from "@lingui/react"
import { Trans } from "@lingui/react/macro"
import { keepPreviousData, useQuery } from "@tanstack/react-query"
import { CornerDownRight, RotateCcw } from "lucide-react"
import {
  Fragment,
  memo,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react"

import {
  AUTO_REFRESH_MS,
  AutoRefreshControls,
} from "@/components/auto-refresh.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import { RelativeTime } from "@/components/relative-time.tsx"
import { StatusCodeBadge } from "@/components/status-code-badge.tsx"
import { MoneyValue } from "@/components/money-value.tsx"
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
import { TokenValue } from "@/components/token-value.tsx"
import { Badge } from "@/components/ui/badge"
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
import {
  formatDateTimeSeconds,
  formatLatency,
  formatTpsOrDash,
} from "@/lib/format.ts"
import { useDebouncedValue } from "@/lib/use-debounced-value.ts"
import { refreshNow } from "@/lib/use-now.ts"
import { statusCodeVariant } from "@/lib/status-code.ts"
import { cn } from "@/lib/utils"
import {
  MAX_PAGE_SIZE,
  REQUEST_LOG_STATUSES,
  defaultRequestLogFilters,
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
} from "./filters.tsx"
import { RequestLogDetailDialog } from "./detail-dialog.tsx"
import { ConversionIndicator, isConverted } from "./indicators.tsx"
import {
  getRouterPolicies,
  routerPoliciesQueryKey,
  type RouterPolicyListItem,
} from "../router-policy/api.ts"
import {
  getUpstreamLlms,
  upstreamLlmsQueryKey,
  type UpstreamLlmListItem,
} from "../upstream-llm/api.ts"
import {
  ENDPOINT_FILTER_OPTIONS,
  EndpointBadge,
  ProviderBadges,
} from "../upstream-llm/provider-badge.tsx"
import {
  getVirtualKeys,
  virtualKeysQueryKey,
  type VirtualKeyData,
} from "../virtual-keys/api.ts"
import { useBillingCurrency } from "../settings/api.ts"
import { STATUS_TONES, TOKEN_BARS, TOKEN_TEXTS } from "./tones.ts"

const COLS = 9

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

/** Status filter options, in pipeline order. */
const STATUS_OPTIONS: MultiSelectFilterOption<RequestLogStatus>[] =
  REQUEST_LOG_STATUSES.map((status) => ({
    value: status,
    label: status,
    badgeVariant: STATUS_TONES[status],
  }))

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

/**
 * Total tokens with the input/cache/output split bar, then the numeric
 * breakdown; cache is reported separately from the uncached input.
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
          <TokenValue locale={locale} value={total} />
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
            <span className={text}>
              <TokenValue locale={locale} value={value} />
            </span>
          </Fragment>
        ))}
      </span>
    </span>
  )
}

/** One log row; retries are rendered nested under their root. */
const RequestLogTableRow = memo(function RequestLogTableRow({
  log,
  nested = false,
  locale,
  currency,
  onOpen,
}: {
  log: RequestLogData
  nested?: boolean
  locale: string
  currency: string
  onOpen: (id: string) => void
}) {
  const tone = logTone(log)
  const hasUsage =
    log.input_tokens !== null ||
    log.cached_tokens !== null ||
    log.output_tokens !== null ||
    log.total_tokens !== null
  return (
    <TableRow
      className={cn("cursor-pointer", nested && "bg-muted/30")}
      onClick={() => onOpen(log.id)}
    >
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
        <span className="inline-flex items-center gap-1.5">
          <EndpointBadge endpoint={log.request_endpoint} />
          {isConverted(log) && <ConversionIndicator />}
        </span>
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
          <span>{formatTpsOrDash(locale, log.output_tps)}</span>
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
      <TableCell className="w-28">
        <MoneyValue
          amount={log.cost}
          currency={currency}
          showCurrency={false}
        />
      </TableCell>
    </TableRow>
  )
})

export function RequestLogsPage() {
  const { i18n } = useLingui()
  const currency = useBillingCurrency()
  const [page, setPage] = useState(1)
  const [size, setSize] = useState(50)
  const [autoRefresh, setAutoRefresh] = useState(false)
  const [filters, setFilters] = useState<RequestLogFilters>(
    defaultRequestLogFilters
  )
  const [sort, setSort] = useState<RequestLogSort | null>(null)
  // Exact-match text filters: typing is debounced, clearing applies at once.
  const [sessionDraft, setSessionDraft] = useState("")
  const [clientIpDraft, setClientIpDraft] = useState("")
  const sessionId = useDebouncedValue(sessionDraft.trim())
  const clientIp = useDebouncedValue(clientIpDraft.trim())
  const [picker, setPicker] = useState<EntityPicker | null>(null)
  const [detailId, setDetailId] = useState<string | null>(null)
  const closeDetail = useCallback(() => setDetailId(null), [])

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
    // Pause the poll while a log detail is open.
    refetchInterval: autoRefresh && detailId === null ? AUTO_REFRESH_MS : false,
  })

  const rows = query.data?.data ?? []
  const total = query.data?.total ?? 0

  // Every list refresh also refreshes the relative-time labels.
  useEffect(() => {
    refreshNow()
  }, [query.dataUpdatedAt])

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

  const conversionOptions: MultiSelectFilterOption<"true" | "false">[] =
    useMemo(
      () => [
        {
          value: "true",
          label: i18n._(msg`Converted`),
          badgeVariant: "blue",
        },
        {
          value: "false",
          label: i18n._(msg`Not converted`),
          badgeVariant: "gray",
        },
      ],
      [i18n]
    )

  const lossOptions: MultiSelectFilterOption<"true" | "false">[] = useMemo(
    () => [
      {
        value: "true",
        label: i18n._(msg`With losses`),
        badgeVariant: "amber",
      },
      { value: "false", label: i18n._(msg`No losses`), badgeVariant: "gray" },
    ],
    [i18n]
  )

  function updateFilters(patch: Partial<RequestLogFilters>) {
    setFilters((prev) => ({ ...prev, ...patch }))
    setPage(1)
  }

  function resetFilters() {
    setFilters(defaultRequestLogFilters())
    setSessionDraft("")
    setClientIpDraft("")
    setPage(1)
  }

  /** Cycle one column: default (newest first) → ascending → descending. */
  function cycleSort(column: "created_at" | "total_ms") {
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
            label={i18n._(msg`Conversion`)}
            options={conversionOptions}
            selected={filters.converted.map((value) =>
              value ? "true" : "false"
            )}
            onChange={(values) =>
              updateFilters({
                converted: values.map((value) => value === "true"),
              })
            }
          />
          <MultiSelectFilter
            label={i18n._(msg`Losses`)}
            options={lossOptions}
            selected={filters.losses.map((value) => (value ? "true" : "false"))}
            onChange={(values) =>
              updateFilters({ losses: values.map((value) => value === "true") })
            }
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
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <MultiSelectFilter
            label={i18n._(msg`Request Endpoint`)}
            options={ENDPOINT_FILTER_OPTIONS}
            selected={filters.requestEndpoint}
            onChange={(values) => updateFilters({ requestEndpoint: values })}
          />
          <MultiSelectFilter
            label={i18n._(msg`Upstream Endpoint`)}
            options={ENDPOINT_FILTER_OPTIONS}
            selected={filters.upstreamEndpoint}
            onChange={(values) => updateFilters({ upstreamEndpoint: values })}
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
            <IconButton
              icon={RotateCcw}
              label={i18n._(msg`Reset filters`)}
              onClick={resetFilters}
              variant="ghost"
            />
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
              <SortableHead
                column="total_ms"
                label={<Trans>Latency</Trans>}
                sortLabel={i18n._(msg`Sort by Latency`)}
                className="w-32"
                sort={sort}
                onSort={() => cycleSort("total_ms")}
              />
              <TableHead className="w-40">
                <Trans>Tokens</Trans>
              </TableHead>
              <TableHead className="w-28">
                <Trans>Cost</Trans>
                <span className="text-muted-foreground"> ({currency})</span>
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
                  <RequestLogTableRow
                    log={row}
                    locale={i18n.locale}
                    currency={currency}
                    onOpen={setDetailId}
                  />
                  {row.chain.map((child) => (
                    <RequestLogTableRow
                      key={child.id}
                      log={child}
                      nested
                      locale={i18n.locale}
                      currency={currency}
                      onOpen={setDetailId}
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

      {picker === "upstream" && (
        <EntitySelectDialog<UpstreamLlmListItem>
          title={i18n._(msg`Select upstream LLM`)}
          searchPlaceholder={i18n._(msg`Search upstream LLMs`)}
          selectedId={filters.upstream?.id ?? null}
          metaLabel={i18n._(msg`Provider`)}
          metaValue={(row) => (
            <ProviderBadges endpoints={row.endpoints} className="justify-end" />
          )}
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
          metaValue={(row) => <span className="font-mono">{row.priority}</span>}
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

      {detailId !== null && (
        <RequestLogDetailDialog id={detailId} onClose={closeDetail} />
      )}
    </div>
  )
}

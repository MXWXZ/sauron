import { Trans, useLingui } from "@lingui/react/macro"
import { useQuery } from "@tanstack/react-query"
import ClaudeCode from "@thesvg/react/claude-code"
import Codex from "@thesvg/react/codex"
import Opencode from "@thesvg/react/opencode"
import {
  memo,
  Suspense,
  useMemo,
  useState,
  type ComponentType,
  type ReactNode,
  type SVGProps,
} from "react"

import { CopyButton } from "@/components/copy-button.tsx"
import { DetailField } from "@/components/detail-field.tsx"
import { DetailSection } from "@/components/detail-section.tsx"
import { MoneyValue } from "@/components/money-value.tsx"
import { LazyJsonEditor } from "@/components/model-schema/lazy-json-editor.tsx"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog"
import { Spinner } from "@/components/ui/spinner"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import {
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@/components/ui/tooltip"
import {
  formatDateTimeSeconds,
  formatInteger,
  formatLatency,
} from "@/lib/format.ts"
import { cn } from "@/lib/utils"
import { useBillingCurrency } from "../settings/api.ts"
import { ViewRouterPolicyDialog } from "../router-policy/view-dialog.tsx"
import { ViewUpstreamLlmDialog } from "../upstream-llm/view-dialog.tsx"
import { EndpointBadge } from "../upstream-llm/provider-badge.tsx"
import { ViewVirtualKeyDialog } from "../virtual-keys/view-dialog.tsx"
import {
  getRequestLog,
  requestLogDetailQueryKey,
  type RequestLogDetail,
} from "./api.ts"
import { PATH_MAX_CHARS, truncateText } from "./path.ts"
import {
  ConversionIndicator,
  LossesIndicator,
  isConverted,
} from "./indicators.tsx"
import {
  STATUS_TONES,
  TOKEN_BARS,
  methodTone,
  statusCodeVariant,
} from "./tones.ts"

/** Display a possibly-missing value. */
function text(value: string | number | null | undefined) {
  return value === null || value === undefined || value === "" ? "—" : value
}

/** Recognized coding agents, shown with an icon in the user-agent field. */
const USER_AGENT_MATCHES: {
  match: string
  label: string
  icon: ComponentType<SVGProps<SVGSVGElement>>
}[] = [
  { match: "claude", label: "Claude Code", icon: ClaudeCode },
  { match: "codex", label: "Codex", icon: Codex },
  { match: "opencode", label: "OpenCode", icon: Opencode },
]

/**
 * Known agents show an icon plus their name; others show the first token.
 * The full user agent is always in the tooltip.
 */
function UserAgent({ value }: { value: string | null }) {
  const trimmed = value?.trim() ?? ""
  if (trimmed === "") {
    return <span className="text-muted-foreground">—</span>
  }
  const lower = trimmed.toLowerCase()
  const known = USER_AGENT_MATCHES.find((item) => lower.includes(item.match))
  const Icon = known?.icon
  const label = known?.label ?? trimmed.split(/\s+/)[0]
  return (
    <Tooltip>
      <TooltipTrigger
        render={<span className="inline-flex items-center gap-1.5" />}
      >
        {Icon && <Icon aria-hidden className="size-3.5" />}
        {label}
      </TooltipTrigger>
      <TooltipContent className="max-w-md break-all">{trimmed}</TooltipContent>
    </Tooltip>
  )
}

/** Hyperlink-styled button opening a related entity's detail dialog. */
function NameLink({
  onClick,
  children,
}: {
  onClick: () => void
  children: ReactNode
}) {
  return (
    <button
      type="button"
      className="text-left text-blue-600 underline-offset-4 hover:underline dark:text-blue-400"
      onClick={onClick}
    >
      {children}
    </button>
  )
}

/** Entity name link, or a dash when the log has no related id. */
function EntityNameLink({
  id,
  name,
  onOpen,
}: {
  id: string | null
  name: string | null
  onOpen: () => void
}) {
  if (!id) {
    return <>—</>
  }
  return <NameLink onClick={onOpen}>{text(name)}</NameLink>
}

/** Pretty-print a captured body when it is valid JSON. */
function prettyBody(body: string) {
  try {
    return JSON.stringify(JSON.parse(body), null, 2)
  } catch {
    return body
  }
}

/** Highlighted read-only viewer for one captured body. */
function BodyView({ label, body }: { label: string; body: string | null }) {
  const formatted = useMemo(
    () => (body === null ? null : prettyBody(body)),
    [body]
  )
  if (formatted === null) {
    return (
      <p className="p-4 text-sm text-muted-foreground">
        <Trans>Body not captured (request data logging is disabled).</Trans>
      </p>
    )
  }
  return (
    <Suspense fallback={<div className="h-80 rounded-lg border" />}>
      <LazyJsonEditor
        ariaLabel={label}
        value={formatted}
        onChange={() => {}}
        invalid={false}
        readOnly
        wrap
      />
    </Suspense>
  )
}

/** One colored segment of a stacked proportion bar. */
type BarItem = {
  key: string
  label: string
  /** Null renders a dash in the legend; it adds nothing to the bar. */
  value: number | null
  bar: string
}

/** Stacked proportion bar shared by the timing and usage sections. */
function StackedBar({
  items,
  total,
  formatValue,
}: {
  items: BarItem[]
  total: number | null
  formatValue: (value: number) => string
}) {
  const { t } = useLingui()
  const sum = items.reduce((acc, item) => acc + (item.value ?? 0), 0)
  if (sum === 0) {
    return <p className="text-sm text-muted-foreground">—</p>
  }
  return (
    <div className="flex flex-col gap-2">
      <div className="flex h-2 w-full overflow-hidden rounded-full bg-muted">
        {items.map((item) =>
          item.value !== null && item.value > 0 ? (
            <span
              key={item.key}
              className={item.bar}
              style={{ width: `${(item.value / sum) * 100}%` }}
            />
          ) : null
        )}
      </div>
      <div className="flex flex-wrap gap-x-4 gap-y-1 text-xs">
        {items.map((item) => (
          <span key={item.key} className="flex items-center gap-1.5">
            <span className={cn("size-2 rounded-full", item.bar)} />
            <span className="text-muted-foreground">{item.label}</span>
            <span>{item.value === null ? "—" : formatValue(item.value)}</span>
          </span>
        ))}
        <span className="flex items-center gap-1.5 font-medium">
          <span className="text-muted-foreground">{t`Total`}</span>
          <span>{total === null ? "—" : formatValue(total)}</span>
        </span>
      </div>
    </div>
  )
}

/** Stage durations shown as a stacked bar plus the exact values. */
function TimingBar({ log }: { log: RequestLogDetail }) {
  const { i18n, t } = useLingui()
  const items = [
    { key: "parse", label: t`Parse`, value: log.parse_ms, bar: "bg-sky-500" },
    { key: "queue", label: t`Queue`, value: log.queue_ms, bar: "bg-amber-500" },
    { key: "send", label: t`Send`, value: log.send_ms, bar: "bg-blue-500" },
    { key: "ttft", label: t`TTFT`, value: log.ttft_ms, bar: "bg-violet-500" },
    {
      key: "output",
      label: t`Output`,
      value: log.output_ms,
      bar: "bg-green-500",
    },
  ]
  const sum = items.reduce((acc, item) => acc + (item.value ?? 0), 0)
  return (
    <StackedBar
      items={items}
      total={log.total_ms ?? sum}
      formatValue={(ms) => formatLatency(i18n.locale, ms)}
    />
  )
}

/** Token usage shown as the same stacked bar plus the exact counts. */
function UsageBar({ log }: { log: RequestLogDetail }) {
  const { i18n, t } = useLingui()
  const items = [
    {
      key: "input",
      label: t`Input Tokens`,
      value: log.input_tokens,
      bar: TOKEN_BARS.input,
    },
    {
      key: "cached",
      label: t`Cached Tokens`,
      value: log.cached_tokens,
      bar: TOKEN_BARS.cached,
    },
    {
      key: "output",
      label: t`Output Tokens`,
      value: log.output_tokens,
      bar: TOKEN_BARS.output,
    },
  ]
  return (
    <StackedBar
      items={items}
      total={log.total_tokens}
      formatValue={(value) => formatInteger(i18n.locale, value)}
    />
  )
}

/** Full request-log detail: every field, timing stages and captured bodies. */
export const RequestLogDetailDialog = memo(function RequestLogDetailDialog({
  id,
  onClose,
}: {
  id: string
  onClose: () => void
}) {
  const { i18n, t } = useLingui()
  const currency = useBillingCurrency()
  const [vkOpen, setVkOpen] = useState(false)
  const [upstreamOpen, setUpstreamOpen] = useState(false)
  const [policyOpen, setPolicyOpen] = useState(false)
  const query = useQuery({
    queryKey: requestLogDetailQueryKey(id),
    queryFn: async () => (await getRequestLog(id)).data,
    // In-flight logs keep changing, so only reuse the response briefly.
    staleTime: 10_000,
    // Captured bodies can be large; drop them soon after the dialog closes.
    gcTime: 30_000,
  })
  const log = query.data

  const bodyTabs = log
    ? [
        { value: "request", label: t`Request body`, body: log.request_body },
        { value: "response", label: t`Response body`, body: log.response_body },
      ]
    : []

  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) {
          onClose()
        }
      }}
    >
      <DialogContent className="sm:max-w-[min(48rem,calc(100%_-_2rem))]">
        <DialogHeader>
          <DialogTitle>
            <Trans>Request log</Trans>
          </DialogTitle>
        </DialogHeader>
        {query.isPending ? (
          <div className="flex h-40 items-center justify-center">
            <Spinner className="size-6" />
          </div>
        ) : query.isError && !log ? (
          <div className="flex flex-col items-center gap-2 py-8 text-sm text-muted-foreground">
            <Trans>Failed to load request log.</Trans>
            <Button variant="outline" size="sm" onClick={() => query.refetch()}>
              <Trans>Retry</Trans>
            </Button>
          </div>
        ) : log ? (
          <Tabs defaultValue="basic" className="pb-2">
            <TabsList variant="line">
              <TabsTrigger value="basic">
                <Trans>Basic info</Trans>
              </TabsTrigger>
              <TabsTrigger value="params">
                <Trans>Parameters</Trans>
              </TabsTrigger>
              {bodyTabs.map((tab) => (
                <TabsTrigger key={tab.value} value={tab.value}>
                  {tab.label}
                </TabsTrigger>
              ))}
            </TabsList>
            <TabsContent value="basic" className="py-2">
              <div className="flex flex-col gap-5">
                <div className="flex flex-wrap items-center gap-2">
                  <Badge variant={STATUS_TONES[log.status]}>{log.status}</Badge>
                  {log.status_code !== null && (
                    <Badge variant={statusCodeVariant(log.status_code)}>
                      {log.status_code}
                    </Badge>
                  )}
                  <Badge variant={methodTone(log.method)}>{log.method}</Badge>
                  <Tooltip>
                    <TooltipTrigger render={<Badge variant="secondary" />}>
                      {truncateText(log.path, PATH_MAX_CHARS)}
                    </TooltipTrigger>
                    <TooltipContent className="max-w-md break-all">
                      {log.path}
                    </TooltipContent>
                  </Tooltip>
                  <Badge variant={log.stream ? "blue" : "gray"}>
                    {log.stream ? t`Streaming` : t`Non-streaming`}
                  </Badge>
                  {isConverted(log) && <ConversionIndicator />}
                  {log.losses !== null && log.losses.length > 0 && (
                    <LossesIndicator count={log.losses.length} />
                  )}
                  <span className="ml-auto text-xs text-muted-foreground">
                    {formatDateTimeSeconds(i18n.locale, log.created_at)}
                  </span>
                </div>

                <DetailSection title={t`Request`}>
                  <div className="grid gap-x-6 gap-y-2 sm:grid-cols-2">
                    <DetailField label={t`ID`}>
                      <span className="inline-flex items-center gap-1">
                        <span className="font-mono text-xs break-all">
                          {log.id}
                        </span>
                        <CopyButton text={log.id} label={t`Copy ID`} />
                      </span>
                    </DetailField>
                    <DetailField label={t`Virtual Key`}>
                      <EntityNameLink
                        id={log.virtual_key_id}
                        name={log.virtual_key_name}
                        onOpen={() => setVkOpen(true)}
                      />
                    </DetailField>
                    <DetailField label={t`Session ID`}>
                      {log.session_id ? (
                        <span className="inline-flex items-center gap-1">
                          <span className="font-mono text-xs break-all">
                            {log.session_id}
                          </span>
                          <CopyButton
                            text={log.session_id}
                            label={t`Copy session ID`}
                          />
                        </span>
                      ) : (
                        "—"
                      )}
                    </DetailField>
                    <DetailField label={t`Client IP`}>
                      {text(log.client_ip)}
                    </DetailField>
                    <DetailField label={t`User Agent`}>
                      <UserAgent value={log.user_agent} />
                    </DetailField>
                  </div>
                </DetailSection>

                <DetailSection title={t`Timing`}>
                  <TimingBar log={log} />
                </DetailSection>

                <DetailSection title={t`Routing`}>
                  <div className="grid gap-x-6 gap-y-2 sm:grid-cols-2">
                    <DetailField label={t`Model`}>
                      {text(log.model)}
                    </DetailField>
                    <DetailField label={t`Upstream Model`}>
                      {text(log.upstream_model)}
                    </DetailField>
                    <DetailField label={t`Request Endpoint`}>
                      <EndpointBadge endpoint={log.request_endpoint} />
                    </DetailField>
                    <DetailField label={t`Upstream Endpoint`}>
                      <EndpointBadge endpoint={log.upstream_endpoint} />
                    </DetailField>
                    <DetailField label={t`Upstream LLM`}>
                      <EntityNameLink
                        id={log.upstream_llm_id}
                        name={log.upstream_llm_name}
                        onOpen={() => setUpstreamOpen(true)}
                      />
                    </DetailField>
                    <DetailField label={t`Router Policy`}>
                      <EntityNameLink
                        id={log.router_policy_id}
                        name={log.router_policy_name}
                        onOpen={() => setPolicyOpen(true)}
                      />
                    </DetailField>
                    <DetailField label={t`Stop Reason`}>
                      {text(log.stop_reason)}
                    </DetailField>
                  </div>
                </DetailSection>

                <DetailSection title={t`Usage`}>
                  <UsageBar log={log} />
                  <DetailField label={t`Cost`}>
                    <MoneyValue amount={log.cost} currency={currency} />
                  </DetailField>
                </DetailSection>

                {log.losses !== null && log.losses.length > 0 && (
                  <DetailSection title={t`Losses`}>
                    <ul className="flex flex-col gap-2 text-sm">
                      {log.losses.map((loss, index) => (
                        <li
                          key={`${loss.kind}:${loss.path}:${index}`}
                          className="text-sm"
                        >
                          <Badge
                            variant="secondary"
                            className="mr-2 align-middle"
                          >
                            {loss.kind}
                          </Badge>
                          <span className="mr-2 font-mono text-xs break-all">
                            {loss.path}
                          </span>
                          <span className="text-muted-foreground">
                            {loss.description}
                          </span>
                        </li>
                      ))}
                    </ul>
                  </DetailSection>
                )}

                {log.error !== null && (
                  <DetailSection title={t`Error`}>
                    <pre className="overflow-x-auto rounded-md border border-destructive/40 bg-destructive/5 p-3 text-xs break-all whitespace-pre-wrap text-destructive">
                      {log.error}
                    </pre>
                  </DetailSection>
                )}
              </div>
            </TabsContent>
            <TabsContent value="params" className="py-2">
              {log.request_params ? (
                <pre className="overflow-x-auto rounded-md border bg-muted/30 p-3 text-xs">
                  {JSON.stringify(log.request_params, null, 2)}
                </pre>
              ) : (
                <p className="p-4 text-sm text-muted-foreground">
                  <Trans>No data</Trans>
                </p>
              )}
            </TabsContent>
            {bodyTabs.map((tab) => (
              <TabsContent key={tab.value} value={tab.value} className="py-2">
                <BodyView label={tab.label} body={tab.body} />
              </TabsContent>
            ))}
          </Tabs>
        ) : null}
        {log && (
          <ViewVirtualKeyDialog
            open={vkOpen}
            onOpenChange={setVkOpen}
            vkId={log.virtual_key_id}
          />
        )}
        {log?.upstream_llm_id && (
          <ViewUpstreamLlmDialog
            open={upstreamOpen}
            onOpenChange={setUpstreamOpen}
            llmId={log.upstream_llm_id}
          />
        )}
        {log?.router_policy_id && (
          <ViewRouterPolicyDialog
            open={policyOpen}
            onOpenChange={setPolicyOpen}
            policyId={log.router_policy_id}
          />
        )}
      </DialogContent>
    </Dialog>
  )
})

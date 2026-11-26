import { Trans, useLingui } from "@lingui/react/macro"
import { useId, useMemo } from "react"

import { FormRow } from "@/components/form-row.tsx"
import { NumberField } from "@/components/number-field.tsx"
import { FieldGroup } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import { MAX_INT32, parsePositiveInt } from "@/lib/parse-int.ts"
import type {
  McpTools,
  UpstreamMcpCreateInput,
  UpstreamMcpData,
  UpstreamMcpUpdateInput,
} from "./api.ts"
import { MAX_NAME_LENGTH, MAX_URL_LENGTH } from "./api.ts"
import {
  HeadersField,
  headerRowsFromApi,
  headerRowsValid,
  headersFromRows,
  sameHeaders,
  type HeaderDraft,
} from "./headers-field.tsx"
import { ToolsField } from "./tools-field.tsx"

/** Form draft shared by the create and edit dialogs (numbers as strings). */
export type McpDraft = {
  name: string
  url: string
  headers: HeaderDraft[]
  /** Idle timeout, in seconds, as entered. */
  idleTimeout: string
  /** Total timeout, in seconds, as entered. */
  timeout: string
  tools: McpTools
  /** Tools may be saved: loaded with the entry or fetched in this dialog. */
  toolsReady: boolean
  /** Tools were fetched or toggled since the form was seeded. */
  toolsDirty: boolean
}

/** Create-form defaults for the two timeouts, in seconds. */
export const DEFAULT_IDLE_TIMEOUT = 300
export const DEFAULT_TIMEOUT = 900
/** Shared content sizing for the create and edit dialogs. */
export const UPSTREAM_MCP_DIALOG_CLASS =
  "sm:max-w-xl [--form-row-label-width:9rem]"

/** Parse a duration in seconds; a positive signed 32-bit integer, or `null`. */
function parseSeconds(value: string) {
  return parsePositiveInt(value, MAX_INT32)
}

/** Parsed and validated draft values shared by both payload builders. */
function parseDraft(draft: McpDraft) {
  const idleTimeout = parseSeconds(draft.idleTimeout)
  const timeout = parseSeconds(draft.timeout)
  if (
    draft.name === "" ||
    draft.url.trim() === "" ||
    !headerRowsValid(draft.headers) ||
    !draft.toolsReady ||
    idleTimeout === null ||
    timeout === null
  ) {
    return null
  }
  return { idleTimeout, timeout }
}

/** Clone draft: copy every value except the name, which must be unique. */
export function cloneDraft(mcp: UpstreamMcpData): McpDraft {
  return {
    name: "",
    url: mcp.url,
    headers: headerRowsFromApi(mcp.headers),
    idleTimeout: String(mcp.idle_timeout),
    timeout: String(mcp.timeout),
    tools: mcp.tools,
    toolsReady: true,
    // A create payload always carries the tools; the flag only gates PATCH.
    toolsDirty: false,
  }
}

/**
 * Build the create payload from the draft, or `null` while required fields
 * are missing or the tool list has not been fetched.
 */
export function draftToCreateInput(
  draft: McpDraft
): UpstreamMcpCreateInput | null {
  const parsed = parseDraft(draft)
  if (parsed === null) {
    return null
  }
  return {
    name: draft.name,
    url: draft.url,
    headers: headersFromRows(draft.headers),
    tools: draft.tools,
    idle_timeout: parsed.idleTimeout,
    timeout: parsed.timeout,
  }
}

/**
 * Build the PATCH payload with only the changed fields, or `null` when the
 * form is invalid or nothing changed. `tools` is sent when it was refetched or
 * toggled.
 */
export function draftToUpdateInput(
  draft: McpDraft,
  mcp: UpstreamMcpData
): UpstreamMcpUpdateInput | null {
  const parsed = parseDraft(draft)
  if (parsed === null) {
    return null
  }
  const headers = headersFromRows(draft.headers)
  const input: UpstreamMcpUpdateInput = {}
  if (draft.name !== mcp.name) {
    input.name = draft.name
  }
  if (draft.url !== mcp.url) {
    input.url = draft.url
  }
  if (!sameHeaders(headers, mcp.headers)) {
    input.headers = headers
  }
  if (parsed.idleTimeout !== mcp.idle_timeout) {
    input.idle_timeout = parsed.idleTimeout
  }
  if (parsed.timeout !== mcp.timeout) {
    input.timeout = parsed.timeout
  }
  if (draft.toolsDirty) {
    input.tools = draft.tools
  }
  return Object.keys(input).length === 0 ? null : input
}

/** The shared field set of the create and edit dialogs. */
export function McpFields({
  draft,
  onChange,
}: {
  draft: McpDraft
  onChange: (patch: Partial<McpDraft>) => void
}) {
  const { t } = useLingui()
  const id = useId()
  const headersValid = useMemo(
    () => headerRowsValid(draft.headers),
    [draft.headers]
  )
  const headers = useMemo(() => headersFromRows(draft.headers), [draft.headers])
  const headersKey = useMemo(() => JSON.stringify(headers), [headers])

  /**
   * A URL or header change makes the fetched tool list stale; clear it so a
   * refetch is required before saving.
   */
  function change(patch: Partial<McpDraft>) {
    if (patch.url !== undefined || patch.headers !== undefined) {
      onChange({
        ...patch,
        tools: {},
        toolsReady: false,
        toolsDirty: false,
      })
      return
    }
    onChange(patch)
  }

  return (
    <FieldGroup className="gap-4">
      <FormRow htmlFor={`${id}-name`} label={<Trans>Name</Trans>} required>
        <Input
          id={`${id}-name`}
          maxLength={MAX_NAME_LENGTH}
          aria-required
          value={draft.name}
          onChange={(event) => change({ name: event.target.value })}
        />
      </FormRow>
      <FormRow
        htmlFor={`${id}-url`}
        label={<Trans>URL</Trans>}
        required
        hint={{
          label: t`URL`,
          content: (
            <Trans>The Streamable HTTP endpoint of the MCP server.</Trans>
          ),
        }}
      >
        <Input
          id={`${id}-url`}
          maxLength={MAX_URL_LENGTH}
          placeholder="https://mcp.example/mcp"
          aria-required
          value={draft.url}
          onChange={(event) => change({ url: event.target.value })}
        />
      </FormRow>
      <HeadersField
        rows={draft.headers}
        onChange={(headers) => change({ headers })}
      />
      <ToolsField
        // The fetched tools belong to one URL + header set; remount to abort
        // an in-flight fetch and reset its state when either changes.
        key={`${draft.url}\u0000${headersKey}`}
        url={draft.url}
        headers={headers}
        headersValid={headersValid}
        tools={draft.tools}
        ready={draft.toolsReady}
        onChange={(patch) => onChange(patch)}
      />
      <div className="grid grid-cols-2 gap-x-6 gap-y-4">
        <NumberField
          id={`${id}-idle-timeout`}
          title={<Trans>Idle timeout</Trans>}
          hintLabel={t`Idle timeout`}
          hint={
            <Trans>
              Maximum time to wait for new data before closing the request.
            </Trans>
          }
          value={draft.idleTimeout}
          unit={<Trans>seconds</Trans>}
          onChange={(idleTimeout) => change({ idleTimeout })}
        />
        <NumberField
          id={`${id}-timeout`}
          title={<Trans>Total timeout</Trans>}
          hintLabel={t`Total timeout`}
          hint={
            <Trans>Total time limit for one request to the upstream.</Trans>
          }
          value={draft.timeout}
          unit={<Trans>seconds</Trans>}
          onChange={(timeout) => change({ timeout })}
        />
      </div>
    </FieldGroup>
  )
}

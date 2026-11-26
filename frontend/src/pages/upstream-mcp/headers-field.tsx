import { Trans, useLingui } from "@lingui/react/macro"
import { EyeIcon, EyeOffIcon, Plus, X } from "lucide-react"
import { useState } from "react"

import { FormRow } from "@/components/form-row.tsx"
import { IconButton } from "@/components/icon-button.tsx"
import { Button } from "@/components/ui/button"
import { FieldError } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/components/ui/input-group"

/** One editable header row; fully empty rows are ignored on submit. */
export type HeaderDraft = {
  /** Stable row id used as the React key; never sent to the API. */
  id: number
  name: string
  value: string
}

let nextHeaderRowId = 0

/** Create a draft row with a stable id. */
function createHeaderRow(name = "", value = ""): HeaderDraft {
  nextHeaderRowId += 1
  return { id: nextHeaderRowId, name, value }
}

/** Convert the API header map into editable rows. */
export function headerRowsFromApi(
  headers: Record<string, string>
): HeaderDraft[] {
  return Object.entries(headers).map(([name, value]) =>
    createHeaderRow(name, value)
  )
}

/**
 * Build the header map from the draft rows: names are trimmed and rows
 * without a name (and without a value) are skipped; values are kept as-is.
 */
export function headersFromRows(rows: HeaderDraft[]): Record<string, string> {
  const headers: Record<string, string> = {}
  for (const row of rows) {
    const name = row.name.trim()
    if (name === "") {
      continue
    }
    headers[name] = row.value
  }
  return headers
}

/** Whether every row has a usable name and no two rows share one. */
export function headerRowsValid(rows: HeaderDraft[]) {
  const names = new Set<string>()
  for (const row of rows) {
    const name = row.name.trim()
    if (name === "") {
      // A value without a name cannot be sent.
      if (row.value !== "") {
        return false
      }
      continue
    }
    // Header names are case-insensitive.
    const key = name.toLowerCase()
    if (names.has(key)) {
      return false
    }
    names.add(key)
  }
  return true
}

/** Whether two header maps contain the same entries. */
export function sameHeaders(
  left: Record<string, string>,
  right: Record<string, string>
) {
  const leftEntries = Object.entries(left)
  return (
    leftEntries.length === Object.keys(right).length &&
    leftEntries.every(([name, value]) => right[name] === value)
  )
}

/** Password-style header value input with a reveal toggle in the field. */
function HeaderValueInput({
  value,
  onChange,
}: {
  value: string
  onChange: (value: string) => void
}) {
  const { t } = useLingui()
  const [revealed, setRevealed] = useState(false)

  return (
    <InputGroup>
      <InputGroupInput
        className="font-mono text-xs"
        type={revealed ? "text" : "password"}
        autoComplete="off"
        aria-label={t`Header value`}
        value={value}
        onChange={(event) => onChange(event.target.value)}
      />
      <InputGroupAddon align="inline-end">
        <InputGroupButton
          size="icon-xs"
          aria-label={revealed ? t`Hide value` : t`Show value`}
          onClick={() => setRevealed((current) => !current)}
        >
          {revealed ? <EyeOffIcon /> : <EyeIcon />}
        </InputGroupButton>
      </InputGroupAddon>
    </InputGroup>
  )
}

/** Editable header rows; values are masked like password inputs. */
export function HeadersField({
  rows,
  onChange,
}: {
  rows: HeaderDraft[]
  onChange: (rows: HeaderDraft[]) => void
}) {
  const { t } = useLingui()
  const valid = headerRowsValid(rows)

  function updateRow(index: number, patch: Partial<HeaderDraft>) {
    onChange(rows.map((row, i) => (i === index ? { ...row, ...patch } : row)))
  }

  return (
    <FormRow label={<Trans>Headers</Trans>}>
      <div className="flex flex-col gap-2">
        {rows.length === 0 ? (
          <p className="text-sm text-muted-foreground">
            <Trans>No headers.</Trans>
          </p>
        ) : (
          rows.map((row, index) => (
            <div
              key={row.id}
              className="grid grid-cols-[minmax(0,2fr)_minmax(0,3fr)_auto] items-center gap-2"
            >
              <Input
                className="font-mono text-xs"
                placeholder="Authorization"
                aria-label={t`Header name`}
                value={row.name}
                onChange={(event) =>
                  updateRow(index, { name: event.target.value })
                }
              />
              <HeaderValueInput
                value={row.value}
                onChange={(value) => updateRow(index, { value })}
              />
              <IconButton
                icon={X}
                label={t`Remove header`}
                variant="ghost"
                size="icon-xs"
                onClick={() => onChange(rows.filter((_, i) => i !== index))}
              />
            </div>
          ))
        )}
        <div>
          <Button
            variant="outline"
            size="sm"
            onClick={() => onChange([...rows, createHeaderRow()])}
          >
            <Plus data-icon="inline-start" />
            <Trans>Add header</Trans>
          </Button>
        </div>
        {!valid && (
          <FieldError>
            <Trans>Header names must be unique and non-empty.</Trans>
          </FieldError>
        )}
      </div>
    </FormRow>
  )
}

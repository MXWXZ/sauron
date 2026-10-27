import { Autocomplete } from "@base-ui/react/autocomplete"
import { Combobox } from "@base-ui/react/combobox"
import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { keepPreviousData, useQuery } from "@tanstack/react-query"
import { Check, CircleCheck, CircleX, Plus, Search, X } from "lucide-react"
import { useEffect, useMemo, useState } from "react"

import { badgeVariants } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
  InputGroupText,
} from "@/components/ui/input-group"
import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select"
import { cn } from "@/lib/utils"
import { getUpstreamLlmOptions, upstreamLlmOptionsQueryKey } from "./api.ts"

type OperationId =
  | "eq"
  | "neq"
  | "in"
  | "notIn"
  | "contains"
  | "startsWith"
  | "endsWith"
  | "matches"

type ValueMode = "single" | "multi" | "text" | "regex"

type Operation = {
  id: OperationId
  /** CEL-ish display label; not translated because it mirrors the syntax. */
  label: string
  mode: ValueMode
}

type VariableId = "model"

type VariableConfig = {
  id: VariableId
  label: string
  operations: readonly Operation[]
}

const OPERATIONS: readonly Operation[] = [
  { id: "eq", label: "=", mode: "single" },
  { id: "neq", label: "!=", mode: "single" },
  { id: "in", label: "in", mode: "multi" },
  { id: "notIn", label: "not in", mode: "multi" },
  { id: "contains", label: "contains", mode: "text" },
  { id: "startsWith", label: "starts with", mode: "text" },
  { id: "endsWith", label: "ends with", mode: "text" },
  { id: "matches", label: "matches", mode: "regex" },
]

const OPERATION_LABELS = Object.fromEntries(
  OPERATIONS.map((operation) => [operation.id, operation.label])
) as Record<OperationId, string>

const VARIABLES: readonly VariableConfig[] = [
  { id: "model", label: "model", operations: OPERATIONS },
]

const DEFAULT_VARIABLE = VARIABLES[0]

const VARIABLE_LABELS = Object.fromEntries(
  VARIABLES.map((variable) => [variable.id, variable.label])
) as Record<VariableId, string>

const POPUP_CLASS =
  "max-h-(--available-height) w-(--anchor-width) min-w-36 origin-(--transform-origin) overflow-x-hidden overflow-y-auto rounded-lg bg-popover p-1 text-popover-foreground shadow-md ring-1 ring-foreground/10 duration-100 data-empty:hidden data-[side=bottom]:slide-in-from-top-2 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95"

const AUTOCOMPLETE_ITEM_CLASS =
  "cursor-default truncate rounded-md px-2 py-1.5 text-sm outline-hidden select-none data-highlighted:bg-accent data-highlighted:text-accent-foreground"

const COMBOBOX_ITEM_CLASS =
  "relative flex w-full cursor-default items-center gap-1.5 rounded-md py-1 pr-8 pl-1.5 text-sm outline-hidden select-none data-highlighted:bg-accent data-highlighted:text-accent-foreground"

/** Stable empty result so the options query keeps one array identity. */
const EMPTY_NAMES: string[] = []

/** Debounce a value; used for the server-side model-name search. */
function useDebouncedValue<T>(value: T, delay = 300) {
  const [debounced, setDebounced] = useState(value)

  useEffect(() => {
    const timer = setTimeout(() => setDebounced(value), delay)
    return () => clearTimeout(timer)
  }, [value, delay])

  return debounced
}

/** Enabled upstream LLM names for the current search term, at most ten. */
function useUpstreamLlmOptions(query: string, enabled: boolean) {
  const debounced = useDebouncedValue(query)
  const { data } = useQuery({
    queryKey: upstreamLlmOptionsQueryKey(debounced),
    queryFn: () => getUpstreamLlmOptions(debounced),
    enabled,
    // Upstream mutations invalidate the shared root; reopening the popup does
    // not need to refetch an unchanged list.
    staleTime: 60_000,
    placeholderData: keepPreviousData,
  })

  return {
    names: data?.names ?? EMPTY_NAMES,
    hasMore: data !== undefined && data.total > data.names.length,
  }
}

/** Non-interactive note appended when the server holds more matches. */
function MoreRow() {
  return (
    <div className="px-2 py-1.5 text-xs text-muted-foreground">
      <Trans>More not shown</Trans>
    </div>
  )
}

/** Free-text model-name combobox backed by the server search. */
function ModelNameAutocomplete({
  value,
  onChange,
}: {
  value: string
  onChange: (value: string) => void
}) {
  const { i18n } = useLingui()
  const [open, setOpen] = useState(false)
  const { names, hasMore } = useUpstreamLlmOptions(value, open)

  return (
    <Autocomplete.Root
      items={names}
      // The server already filtered; never filter the returned window again.
      mode="none"
      value={value}
      onValueChange={onChange}
      open={open}
      onOpenChange={setOpen}
      openOnInputClick
      autoHighlight
    >
      <InputGroup className="h-7 min-w-40 flex-1">
        <InputGroupAddon>
          <Search />
        </InputGroupAddon>
        <Autocomplete.Input
          render={<InputGroupInput className="h-full" />}
          placeholder={i18n._(msg`Search models`)}
          aria-label={i18n._(msg`Model name`)}
        />
      </InputGroup>
      {open && names.length > 0 && (
        <Autocomplete.Portal>
          <Autocomplete.Positioner
            side="bottom"
            sideOffset={4}
            align="start"
            // Keep the list below the input instead of flipping upward.
            collisionAvoidance={{ side: "shift", fallbackAxisSide: "none" }}
            className="isolate z-50"
          >
            <Autocomplete.Popup className={POPUP_CLASS}>
              <Autocomplete.List>
                {(name: string) => (
                  <Autocomplete.Item
                    key={name}
                    value={name}
                    className={AUTOCOMPLETE_ITEM_CLASS}
                  >
                    {name}
                  </Autocomplete.Item>
                )}
              </Autocomplete.List>
              {hasMore && <MoreRow />}
            </Autocomplete.Popup>
          </Autocomplete.Positioner>
        </Autocomplete.Portal>
      )}
    </Autocomplete.Root>
  )
}

/** Multi-select model-name combobox; selected names render as chips. */
function ModelNameMultiSelect({
  value,
  onChange,
}: {
  value: string[]
  onChange: (value: string[]) => void
}) {
  const { i18n, t } = useLingui()
  const [open, setOpen] = useState(false)
  const [query, setQuery] = useState("")
  const { names, hasMore } = useUpstreamLlmOptions(query, open)
  // Allow values outside the server window: the typed text becomes an extra
  // selectable item, placed first so Enter adds it while auto-highlighted.
  const customValue = query.trim()
  const canAddCustom =
    customValue !== "" &&
    !value.includes(customValue) &&
    !names.includes(customValue)
  const items = useMemo(
    () => (canAddCustom ? [customValue, ...names] : names),
    [canAddCustom, customValue, names]
  )

  return (
    <Combobox.Root
      multiple
      items={items}
      autoHighlight={canAddCustom}
      // The server already filtered; never filter the returned window again.
      filter={null}
      value={value}
      onValueChange={onChange}
      inputValue={query}
      onInputValueChange={setQuery}
      open={open}
      onOpenChange={setOpen}
      openOnInputClick
    >
      <Combobox.Chips
        aria-label={i18n._(msg`Model names`)}
        render={
          <InputGroup className="h-auto min-h-7 min-w-40 flex-1 flex-wrap gap-1 px-2 py-0" />
        }
      >
        <Search className="size-4 shrink-0 text-muted-foreground" />
        <Combobox.Value>
          {(selected: string[]) => (
            <>
              {selected.map((name) => (
                <Combobox.Chip
                  key={name}
                  className={cn(
                    badgeVariants({ variant: "secondary" }),
                    "max-w-full gap-1 pr-1"
                  )}
                >
                  <span className="min-w-0 truncate">{name}</span>
                  <Combobox.ChipRemove
                    type="button"
                    className="rounded-full p-0.5 hover:bg-foreground/10"
                    aria-label={t`Remove ${name}`}
                  >
                    <X className="size-3" />
                  </Combobox.ChipRemove>
                </Combobox.Chip>
              ))}
              <Combobox.Input
                render={
                  <InputGroupInput className="h-6 min-w-20 flex-1 px-1 text-sm" />
                }
                placeholder={i18n._(msg`Search models`)}
                aria-label={i18n._(msg`Model name`)}
              />
            </>
          )}
        </Combobox.Value>
      </Combobox.Chips>
      {open && items.length > 0 && (
        <Combobox.Portal>
          <Combobox.Positioner
            side="bottom"
            sideOffset={4}
            align="start"
            // Keep the list below the input instead of flipping upward.
            collisionAvoidance={{ side: "shift", fallbackAxisSide: "none" }}
            className="isolate z-50"
          >
            <Combobox.Popup className={POPUP_CLASS}>
              <Combobox.List>
                {(name: string) => (
                  <Combobox.Item
                    key={name}
                    value={name}
                    className={COMBOBOX_ITEM_CLASS}
                  >
                    {canAddCustom && name === customValue ? (
                      <span className="flex min-w-0 flex-1 items-center gap-1.5">
                        <Plus className="size-3.5 shrink-0 text-muted-foreground" />
                        <span className="truncate">{t`Add "${name}"`}</span>
                      </span>
                    ) : (
                      <span className="min-w-0 flex-1 truncate">{name}</span>
                    )}
                    <Combobox.ItemIndicator
                      render={
                        <span className="pointer-events-none absolute right-2 flex size-4 items-center justify-center" />
                      }
                    >
                      <Check className="size-3.5" />
                    </Combobox.ItemIndicator>
                  </Combobox.Item>
                )}
              </Combobox.List>
              {hasMore && <MoreRow />}
            </Combobox.Popup>
          </Combobox.Positioner>
        </Combobox.Portal>
      )}
    </Combobox.Root>
  )
}

/** Plain input for the string operators. */
function TextValueInput({
  value,
  onChange,
}: {
  value: string
  onChange: (value: string) => void
}) {
  const { i18n } = useLingui()

  return (
    <Input
      className="h-7 min-w-40 flex-1"
      value={value}
      placeholder={i18n._(msg`Text`)}
      aria-label={i18n._(msg`Value`)}
      onChange={(event) => onChange(event.target.value)}
    />
  )
}

/** Regex input with an inline validity indicator. */
function RegexValueInput({
  value,
  valid,
  onChange,
}: {
  value: string
  /** Whether the non-empty pattern compiles as a RegExp. */
  valid: boolean
  onChange: (value: string) => void
}) {
  const { i18n } = useLingui()
  const invalid = value !== "" && !valid

  return (
    <InputGroup className="h-7 min-w-40 flex-1">
      <InputGroupInput
        className="h-full"
        value={value}
        placeholder={i18n._(msg`Regex expression`)}
        aria-label={i18n._(msg`Regular expression`)}
        aria-invalid={invalid}
        onChange={(event) => onChange(event.target.value)}
      />
      {value !== "" && (
        <InputGroupAddon align="inline-end">
          <InputGroupText>
            {valid ? (
              <CircleCheck className="text-success" />
            ) : (
              <CircleX className="text-destructive" />
            )}
          </InputGroupText>
        </InputGroupAddon>
      )}
    </InputGroup>
  )
}

/** Build the CEL statement for the current selection, or `null` if invalid. */
function buildExpression(
  variable: string,
  operation: Operation,
  text: string,
  selected: string[],
  regexValid: boolean
): string | null {
  // Validate once per mode; the switch below only formats.
  if (operation.mode === "multi") {
    if (selected.length === 0) {
      return null
    }
  } else if (text === "") {
    return null
  }
  if (operation.id === "matches" && !regexValid) {
    return null
  }

  const literal = (input: string) => JSON.stringify(input)

  switch (operation.id) {
    case "eq":
      return `${variable} == ${literal(text)}`
    case "neq":
      return `${variable} != ${literal(text)}`
    case "in":
    case "notIn": {
      const list = selected.map((item) => literal(item)).join(", ")
      const membership = `${variable} in [${list}]`
      return operation.id === "in" ? membership : `!(${membership})`
    }
    case "contains":
      return `${variable}.contains(${literal(text)})`
    case "startsWith":
      return `${variable}.startsWith(${literal(text)})`
    case "endsWith":
      return `${variable}.endsWith(${literal(text)})`
    case "matches":
      return `${variable}.matches(${literal(text)})`
  }
}

function isValidRegex(value: string) {
  try {
    new RegExp(value)
    return true
  } catch {
    return false
  }
}

/**
 * Statement builder shared by the CEL fields: pick a variable/operator/value
 * and insert the generated expression at the textarea caret.
 */
export function CelQuickAdd({
  onInsert,
}: {
  onInsert: (expression: string) => void
}) {
  const { i18n } = useLingui()
  const [variableId, setVariableId] = useState<VariableId>(DEFAULT_VARIABLE.id)
  const [operationId, setOperationId] = useState<OperationId>("eq")
  const [value, setValue] = useState<string | string[]>("")

  const variable =
    VARIABLES.find((item) => item.id === variableId) ?? DEFAULT_VARIABLE
  const operation =
    variable.operations.find((item) => item.id === operationId) ??
    variable.operations[0]
  const text = typeof value === "string" ? value : ""
  const selected = Array.isArray(value) ? value : []
  const regexValid =
    operation.id !== "matches" || text === "" || isValidRegex(text)
  const expression = buildExpression(
    variable.id,
    operation,
    text,
    selected,
    regexValid
  )

  function changeVariable(nextId: string) {
    const next = VARIABLES.find((item) => item.id === nextId)
    if (!next || next.id === variableId) {
      return
    }
    const firstOperation = next.operations[0]
    setVariableId(next.id)
    setOperationId(firstOperation.id)
    setValue(firstOperation.mode === "multi" ? [] : "")
  }

  function changeOperation(nextId: string) {
    const next = variable.operations.find((item) => item.id === nextId)
    if (!next) {
      return
    }
    // Keep the value when only the operator changes within the same control
    // kind; reset it when switching between a single value and a list.
    const wasMulti = operation.mode === "multi"
    const nextMulti = next.mode === "multi"
    if (wasMulti !== nextMulti) {
      setValue(nextMulti ? [] : "")
    }
    setOperationId(next.id)
  }

  return (
    <div className="flex flex-wrap items-center gap-2">
      <Select
        value={variable.id}
        items={VARIABLE_LABELS}
        onValueChange={(next) => {
          if (next !== null) {
            changeVariable(next)
          }
        }}
      >
        <SelectTrigger size="sm" aria-label={i18n._(msg`Field`)}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {VARIABLES.map((item) => (
            <SelectItem key={item.id} value={item.id}>
              {item.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      <Select
        value={operation.id}
        items={OPERATION_LABELS}
        onValueChange={(next) => {
          if (next !== null) {
            changeOperation(next)
          }
        }}
      >
        <SelectTrigger size="sm" aria-label={i18n._(msg`Operator`)}>
          <SelectValue />
        </SelectTrigger>
        <SelectContent>
          {variable.operations.map((item) => (
            <SelectItem key={item.id} value={item.id}>
              {item.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {/* Keep the value control and Insert on one line; the whole group may
          wrap below the selects on narrow widths. */}
      <div className="flex min-w-0 flex-1 flex-nowrap items-center gap-2">
        {operation.mode === "single" && (
          <ModelNameAutocomplete value={text} onChange={setValue} />
        )}
        {operation.mode === "multi" && (
          <ModelNameMultiSelect value={selected} onChange={setValue} />
        )}
        {operation.mode === "text" && (
          <TextValueInput value={text} onChange={setValue} />
        )}
        {operation.mode === "regex" && (
          <RegexValueInput
            value={text}
            valid={regexValid}
            onChange={setValue}
          />
        )}
        <Button
          type="button"
          variant="outline"
          size="sm"
          className="shrink-0"
          disabled={expression === null}
          onClick={() => {
            if (expression !== null) {
              onInsert(expression)
            }
          }}
        >
          <Plus data-icon="inline-start" />
          <Trans>Insert</Trans>
        </Button>
      </div>
    </div>
  )
}

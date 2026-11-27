import { Autocomplete } from "@base-ui/react/autocomplete"
import { Combobox } from "@base-ui/react/combobox"
import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { keepPreviousData, useQuery } from "@tanstack/react-query"
import { CircleCheck, CircleX, Plus, Search } from "lucide-react"
import { useMemo, useState } from "react"

import { Button } from "@/components/ui/button"
import { Checkbox } from "@/components/ui/checkbox"
import { Input } from "@/components/ui/input"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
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
import { useDebouncedValue } from "@/lib/use-debounced-value.ts"
import { getUpstreamLlmOptions, upstreamLlmOptionsQueryKey } from "./api.ts"
import { literal } from "./cel.ts"
import { OptionPickerDialog } from "./option-picker-dialog.tsx"
import { parseWeight, pruneWeights, weightOf } from "./weight.ts"

type OperationId =
  | "eq"
  | "neq"
  | "in"
  | "notIn"
  | "contains"
  | "startsWith"
  | "endsWith"
  | "matches"
  | "isNull"
  | "isNotNull"

type ValueMode = "single" | "multi" | "text" | "regex" | "none"

type Operation = {
  id: OperationId
  mode: ValueMode
}

/** CEL-ish operation labels; not translated because they mirror the syntax. */
const OPERATION_LABELS: Record<OperationId, string> = {
  eq: "=",
  neq: "!=",
  in: "in",
  notIn: "not in",
  contains: "contains",
  startsWith: "starts with",
  endsWith: "ends with",
  matches: "matches",
  isNull: "is null",
  isNotNull: "is not null",
}

type VariableId = "model" | "headers"

type VariableConfig = {
  label: string
  operations: readonly Operation[]
}

const MODEL_OPERATIONS: readonly Operation[] = [
  { id: "eq", mode: "single" },
  { id: "neq", mode: "single" },
  { id: "in", mode: "multi" },
  { id: "notIn", mode: "multi" },
  { id: "contains", mode: "text" },
  { id: "startsWith", mode: "text" },
  { id: "endsWith", mode: "text" },
  { id: "matches", mode: "regex" },
]

const HEADER_OPERATIONS: readonly Operation[] = [
  { id: "eq", mode: "text" },
  { id: "neq", mode: "text" },
  { id: "contains", mode: "text" },
  { id: "startsWith", mode: "text" },
  { id: "endsWith", mode: "text" },
  { id: "matches", mode: "regex" },
  { id: "isNull", mode: "none" },
  { id: "isNotNull", mode: "none" },
]

const VARIABLES: Record<VariableId, VariableConfig> = {
  model: { label: "model", operations: MODEL_OPERATIONS },
  headers: { label: "headers", operations: HEADER_OPERATIONS },
}

const VARIABLE_LABELS = Object.fromEntries(
  Object.entries(VARIABLES).map(([id, variable]) => [id, variable.label])
) as Record<VariableId, string>

const DEFAULT_VARIABLE_ID: VariableId = "model"

type PolicyVariableId =
  "reject" | "continue" | "upstream" | "random" | "optimize"

/** Policy values are CEL keywords; not translated. */
const POLICY_VARIABLES: Record<PolicyVariableId, string> = {
  reject: "reject",
  continue: "continue",
  upstream: "upstream",
  random: "random",
  optimize: "optimize",
}

/** Operations offered after the `upstream` policy variable. */
const UPSTREAM_POLICY_OPERATIONS: readonly Operation[] =
  MODEL_OPERATIONS.filter(
    (operation) => operation.id === "eq" || operation.id === "in"
  )

const POPUP_CLASS =
  "max-h-(--available-height) w-(--anchor-width) min-w-36 origin-(--transform-origin) overflow-x-hidden overflow-y-auto rounded-lg bg-popover p-1 text-popover-foreground shadow-md ring-1 ring-foreground/10 duration-100 data-empty:hidden data-[side=bottom]:slide-in-from-top-2 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95"

const AUTOCOMPLETE_ITEM_CLASS =
  "cursor-default truncate rounded-md px-2 py-1.5 text-sm outline-hidden select-none data-highlighted:bg-accent data-highlighted:text-accent-foreground"

const COMBOBOX_ITEM_CLASS =
  "relative flex w-full cursor-default items-center gap-1.5 rounded-md py-1 pr-2 pl-1.5 text-sm outline-hidden select-none data-highlighted:bg-accent data-highlighted:text-accent-foreground"

/** Stable empty result so the options query keeps one array identity. */
const EMPTY_OPTIONS: string[] = []

/** Which list the model controls suggest. */
type OptionKind = "model" | "target"

/** Options matching the search term across the enabled upstreams. */
function useUpstreamLlmOptions(
  query: string,
  enabled: boolean,
  kind: OptionKind
) {
  // Debounce the search term like the list-page search boxes; the backend
  // matches the upstream name or a model id.
  const term = useDebouncedValue(query).trim()
  const target = kind === "target"
  const { data } = useQuery({
    queryKey: upstreamLlmOptionsQueryKey(term, target),
    queryFn: () => getUpstreamLlmOptions(term, target),
    enabled,
    // Keep the old suggestions visible while the next page loads.
    placeholderData: keepPreviousData,
    // Upstream mutations invalidate the shared root; reopening the popup does
    // not need to refetch an unchanged lookup.
    staleTime: 60_000,
  })
  return {
    options: (kind === "model" ? data?.models : data?.targets) ?? EMPTY_OPTIONS,
    hasMore: data?.hasMore ?? false,
  }
}

/** Non-interactive note appended when more upstreams exist beyond the scan. */
function MoreRow() {
  return (
    <div className="px-2 py-1.5 text-xs text-muted-foreground">
      <Trans>More not shown</Trans>
    </div>
  )
}

/** Free-text model/target combobox backed by the shared lookup. */
function ModelNameAutocomplete({
  value,
  onChange,
  kind = "model",
}: {
  value: string
  onChange: (value: string) => void
  /** Suggest plain model ids or routing targets (bare `<upstream name>` or
   *  `<name>.<model>`). */
  kind?: OptionKind
}) {
  const { i18n } = useLingui()
  const [open, setOpen] = useState(false)
  const { options, hasMore } = useUpstreamLlmOptions(value, open, kind)

  return (
    <Autocomplete.Root
      items={options}
      // The lookup already filters server-side; never filter the list again.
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
      {open && options.length > 0 && (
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
                {(option: string) => (
                  <Autocomplete.Item
                    key={option}
                    value={option}
                    className={AUTOCOMPLETE_ITEM_CLASS}
                  >
                    {option}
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

/** Multi-select model/target combobox with a selection count in the input. */
function ModelNameMultiSelect({
  value,
  onChange,
  kind = "model",
  weights,
}: {
  value: string[]
  onChange: (value: string[], weights?: Record<string, string>) => void
  /** Suggest plain model ids or routing targets (bare `<upstream name>` or
   *  `<name>.<model>`). */
  kind?: OptionKind
  /** Optional per-option weights; enables weight editing in the picker. */
  weights?: Record<string, string>
}) {
  const { i18n, t } = useLingui()
  const [open, setOpen] = useState(false)
  const [pickerOpen, setPickerOpen] = useState(false)
  const [query, setQuery] = useState("")
  const { options, hasMore } = useUpstreamLlmOptions(query, open, kind)
  const selectedSet = useMemo(() => new Set(value), [value])
  // Allow values outside the lookup window: the typed text becomes an extra
  // selectable item, placed first so Enter adds it while auto-highlighted.
  const customValue = query.trim()
  const canAddCustom =
    customValue !== "" &&
    !selectedSet.has(customValue) &&
    !options.includes(customValue)
  const items = useMemo(
    () => (canAddCustom ? [customValue, ...options] : options),
    [canAddCustom, customValue, options]
  )
  const selectedCount = value.length

  return (
    <>
      <Combobox.Root
        multiple
        items={items}
        autoHighlight={canAddCustom}
        // The lookup already filters server-side; never filter the list again.
        filter={null}
        value={value}
        // Only the selection comes from the combobox; weights are edited in
        // the picker, which passes them as the second argument.
        onValueChange={(next) => onChange(next)}
        inputValue={query}
        onInputValueChange={setQuery}
        open={open}
        onOpenChange={(nextOpen, eventDetails) => {
          // Keep the typed filter and popup open so several matches can be
          // selected without reopening the combobox each time.
          if (!nextOpen && eventDetails.reason === "item-press") {
            eventDetails.cancel()
            return
          }
          setOpen(nextOpen)
        }}
        openOnInputClick
      >
        <InputGroup className="h-7 min-w-0 flex-1">
          <InputGroupAddon>
            <Search />
          </InputGroupAddon>
          <Combobox.Input
            render={<InputGroupInput className="h-full" />}
            placeholder={i18n._(msg`Search models`)}
            aria-label={i18n._(msg`Model name`)}
          />
          {selectedCount > 0 && (
            <InputGroupAddon align="inline-end">
              <InputGroupButton
                className="text-muted-foreground"
                onClick={(event) => {
                  event.stopPropagation()
                  setOpen(false)
                  setPickerOpen(true)
                }}
              >
                {t`${selectedCount} selected`}
              </InputGroupButton>
            </InputGroupAddon>
          )}
        </InputGroup>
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
                  {(option: string) => (
                    <Combobox.Item
                      key={option}
                      value={option}
                      className={COMBOBOX_ITEM_CLASS}
                    >
                      {canAddCustom && option === customValue ? (
                        <span className="flex min-w-0 flex-1 items-center gap-1.5">
                          <Plus className="size-3.5 shrink-0 text-muted-foreground" />
                          <span className="truncate">{t`Add "${option}"`}</span>
                        </span>
                      ) : (
                        <>
                          <Checkbox
                            checked={selectedSet.has(option)}
                            aria-hidden
                            tabIndex={-1}
                            className="pointer-events-none"
                          />
                          <span className="min-w-0 flex-1 truncate">
                            {option}
                          </span>
                        </>
                      )}
                    </Combobox.Item>
                  )}
                </Combobox.List>
                {hasMore && <MoreRow />}
              </Combobox.Popup>
            </Combobox.Positioner>
          </Combobox.Portal>
        )}
      </Combobox.Root>
      {pickerOpen && (
        <OptionPickerDialog
          value={value}
          onSave={onChange}
          weights={weights}
          onClose={() => setPickerOpen(false)}
        />
      )}
    </>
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
      className="h-7 min-w-0 flex-1"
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
    <InputGroup className="h-7 min-w-0 flex-1">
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

/**
 * Left-hand side of the CEL statement: `model`, or the header map entry for
 * the typed key. `null` while a header key is still empty.
 */
function leftOperand(variable: VariableId, headerKey: string): string | null {
  if (variable === "headers") {
    const key = headerKey.trim()
    return key === "" ? null : `headers[${literal(key)}]`
  }
  return "model"
}

/** Build the CEL statement for the current selection, or `null` if invalid. */
function buildExpression(
  variable: VariableId,
  headerKey: string,
  operation: Operation,
  text: string,
  selected: string[],
  regexValid: boolean
): string | null {
  const left = leftOperand(variable, headerKey)
  if (left === null) {
    return null
  }
  // Validate once per mode; the switch below only formats.
  if (operation.mode === "multi") {
    if (selected.length === 0) {
      return null
    }
  } else if (operation.mode !== "none" && text === "") {
    return null
  }
  if (operation.id === "matches" && !regexValid) {
    return null
  }

  switch (operation.id) {
    case "eq":
      return `${left} == ${literal(text)}`
    case "neq":
      return `${left} != ${literal(text)}`
    case "in":
    case "notIn": {
      const list = selected.map((item) => literal(item)).join(", ")
      const membership = `${left} in [${list}]`
      return operation.id === "in" ? membership : `!(${membership})`
    }
    case "contains":
      return `${left}.contains(${literal(text)})`
    case "startsWith":
      return `${left}.startsWith(${literal(text)})`
    case "endsWith":
      return `${left}.endsWith(${literal(text)})`
    case "matches":
      return `${left}.matches(${literal(text)})`
    case "isNull":
      return `!(${literal(headerKey.trim())} in headers)`
    case "isNotNull":
      return `${literal(headerKey.trim())} in headers`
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

/** Operator select shared by both statement builders. */
function OperationSelect({
  operations,
  value,
  onChange,
}: {
  operations: readonly Operation[]
  value: OperationId
  onChange: (id: string) => void
}) {
  const { i18n } = useLingui()
  return (
    <Select
      value={value}
      items={OPERATION_LABELS}
      onValueChange={(next) => {
        if (next !== null) {
          onChange(next)
        }
      }}
    >
      <SelectTrigger size="sm" aria-label={i18n._(msg`Operator`)}>
        <SelectValue />
      </SelectTrigger>
      <SelectContent>
        {operations.map((item) => (
          <SelectItem key={item.id} value={item.id}>
            {OPERATION_LABELS[item.id]}
          </SelectItem>
        ))}
      </SelectContent>
    </Select>
  )
}

/** Insert button shared by both statement builders. */
function InsertButton({
  expression,
  onInsert,
}: {
  expression: string | null
  onInsert: (expression: string) => void
}) {
  return (
    <Button
      type="button"
      variant="outline"
      size="sm"
      className="ml-auto shrink-0"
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
  )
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
  const [variableId, setVariableId] = useState<VariableId>(DEFAULT_VARIABLE_ID)
  const [operationId, setOperationId] = useState<OperationId>("eq")
  const [value, setValue] = useState<string | string[]>("")
  // Header name used by the `headers` variable; unused for `model`.
  const [headerKey, setHeaderKey] = useState("")

  const variable = VARIABLES[variableId]
  const operation =
    variable.operations.find((item) => item.id === operationId) ??
    variable.operations[0]
  const text = typeof value === "string" ? value : ""
  const selected = Array.isArray(value) ? value : []
  const regexValid =
    operation.id !== "matches" || text === "" || isValidRegex(text)
  const expression = buildExpression(
    variableId,
    headerKey,
    operation,
    text,
    selected,
    regexValid
  )

  function changeVariable(nextId: string) {
    if (!(nextId in VARIABLES) || nextId === variableId) {
      return
    }
    const next = VARIABLES[nextId as VariableId]
    const firstOperation = next.operations[0]
    setVariableId(nextId as VariableId)
    setOperationId(firstOperation.id)
    setValue(firstOperation.mode === "multi" ? [] : "")
    setHeaderKey("")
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
        value={variableId}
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
          {Object.entries(VARIABLES).map(([id, item]) => (
            <SelectItem key={id} value={id}>
              {item.label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {variableId === "headers" && (
        <Input
          className="h-7 min-w-0 flex-1"
          value={headerKey}
          placeholder={i18n._(msg`key`)}
          aria-label={i18n._(msg`Header key`)}
          onChange={(event) => setHeaderKey(event.target.value)}
        />
      )}
      <OperationSelect
        operations={variable.operations}
        value={operation.id}
        onChange={changeOperation}
      />
      {/* The key and value controls share the remaining width evenly; Insert
          stays pinned to the right edge, also when the operation takes no
          value. */}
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
        <RegexValueInput value={text} valid={regexValid} onChange={setValue} />
      )}
      <InsertButton expression={expression} onInsert={onInsert} />
    </div>
  )
}

/**
 * Build the policy CEL statement for the current selection, or `null` if
 * invalid. `reject` and `continue` insert the quoted keyword; `upstream`
 * inserts the quoted target (bare `<upstream name>` or `<name>.<model>`), or a
 * list of targets for `in`.
 */
function buildPolicyExpression(
  variable: Exclude<PolicyVariableId, "random" | "optimize">,
  operation: Operation | null,
  text: string,
  selected: string[]
): string | null {
  if (variable === "reject" || variable === "continue") {
    return literal(variable)
  }
  if (operation?.id === "in") {
    if (selected.length === 0) {
      return null
    }
    return `[${selected.map((target) => literal(target)).join(", ")}]`
  }
  return text === "" ? null : literal(text)
}

/**
 * Build the `random` policy call from the weighted choices, or `null` while
 * there are none or a weight is invalid.
 */
function buildRandomExpression(
  targets: string[],
  weights: Record<string, string>
): string | null {
  if (targets.length === 0) {
    return null
  }
  const pairs: string[] = []
  for (const target of targets) {
    const weight = parseWeight(weightOf(weights, target))
    if (weight === null) {
      return null
    }
    pairs.push(`[${literal(target)}, ${weight}]`)
  }
  return `random([${pairs.join(", ")}])`
}

/**
 * Build the `optimize` policy call from the selected targets, or `null` while
 * none are selected. The backend reorders the list by current upstream load.
 */
function buildOptimizeExpression(targets: string[]): string | null {
  if (targets.length === 0) {
    return null
  }
  return `optimize([${targets.map((target) => literal(target)).join(", ")}])`
}

/** Policy statement builder: decision keywords, targets, random and optimize. */
export function PolicyQuickAdd({
  onInsert,
}: {
  onInsert: (expression: string) => void
}) {
  const { i18n } = useLingui()
  const [variableId, setVariableId] = useState<PolicyVariableId>("reject")
  const [operationId, setOperationId] = useState<OperationId>("eq")
  const [value, setValue] = useState<string | string[]>("")
  const [randomWeights, setRandomWeights] = useState<Record<string, string>>({})

  const isUpstream = variableId === "upstream"
  const operation = isUpstream
    ? (UPSTREAM_POLICY_OPERATIONS.find((item) => item.id === operationId) ??
      UPSTREAM_POLICY_OPERATIONS[0])
    : null
  const text = typeof value === "string" ? value : ""
  const selected = Array.isArray(value) ? value : []
  const expression =
    variableId === "random"
      ? buildRandomExpression(selected, randomWeights)
      : variableId === "optimize"
        ? buildOptimizeExpression(selected)
        : buildPolicyExpression(variableId, operation, text, selected)

  /** Apply a new random selection; the picker passes its pruned weights. */
  function changeRandomTargets(
    targets: string[],
    weights?: Record<string, string>
  ) {
    setValue(targets)
    setRandomWeights((prev) => weights ?? pruneWeights(prev, targets))
  }

  function changeVariable(next: string) {
    if (!(next in POLICY_VARIABLES) || next === variableId) {
      return
    }
    const wasRandom = variableId === "random"
    setVariableId(next as PolicyVariableId)
    setOperationId("eq")
    setValue("")
    if (wasRandom) {
      setRandomWeights({})
    }
  }

  function changeOperation(next: string) {
    const found = UPSTREAM_POLICY_OPERATIONS.find((item) => item.id === next)
    if (!found) {
      return
    }
    const wasMulti = operation?.mode === "multi"
    const nextMulti = found.mode === "multi"
    if (wasMulti !== nextMulti) {
      setValue(nextMulti ? [] : "")
    }
    setOperationId(found.id)
  }

  return (
    <div className="flex flex-wrap items-center gap-2">
      <Select
        value={variableId}
        items={POLICY_VARIABLES}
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
          {Object.entries(POLICY_VARIABLES).map(([id, label]) => (
            <SelectItem key={id} value={id}>
              {label}
            </SelectItem>
          ))}
        </SelectContent>
      </Select>
      {variableId === "random" && (
        <ModelNameMultiSelect
          value={selected}
          onChange={changeRandomTargets}
          kind="target"
          weights={randomWeights}
        />
      )}
      {variableId === "optimize" && (
        <ModelNameMultiSelect
          value={selected}
          onChange={setValue}
          kind="target"
        />
      )}
      {operation !== null && (
        <OperationSelect
          operations={UPSTREAM_POLICY_OPERATIONS}
          value={operation.id}
          onChange={changeOperation}
        />
      )}
      {operation?.mode === "single" && (
        <ModelNameAutocomplete value={text} onChange={setValue} kind="target" />
      )}
      {operation?.mode === "multi" && (
        <ModelNameMultiSelect
          value={selected}
          onChange={setValue}
          kind="target"
        />
      )}
      <InsertButton expression={expression} onInsert={onInsert} />
    </div>
  )
}

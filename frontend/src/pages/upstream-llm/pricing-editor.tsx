import { Trans, useLingui } from "@lingui/react/macro"
import { ArrowDown, ArrowUp, Plus, Trash2 } from "lucide-react"
import { useId } from "react"

import {
  MoneyInput,
  TimeInput,
  ZoneLabel,
} from "@/components/billing-input.tsx"
import { FormRow } from "@/components/form-row.tsx"
import { RowAction } from "@/components/row-action.tsx"
import { Button } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import { FieldError } from "@/components/ui/field"
import { getUserUtcOffsetLabel } from "@/lib/format.ts"
import { isValidEndTime, isValidTime } from "@/lib/money.ts"
import { useBillingCurrency } from "../settings/api.ts"
import { DAYS, type DayId } from "./api.ts"
import type { ModelPricingDraft, PeriodDraft, PricingDraft } from "./pricing.ts"
import { isEveryDay } from "./pricing.ts"

function newPeriod(): PeriodDraft {
  return {
    days: [],
    start: "",
    end: "",
    input: "",
    output: "",
    cachedInput: "",
  }
}

/** One ordered peak/off-peak period of a priced model. */
function PeriodCard({
  period,
  index,
  count,
  onChange,
  onMove,
  onRemove,
}: {
  period: PeriodDraft
  index: number
  count: number
  onChange: (patch: Partial<PeriodDraft>) => void
  onMove: (delta: number) => void
  onRemove: () => void
}) {
  const { t } = useLingui()
  const id = useId()
  const zone = getUserUtcOffsetLabel()
  const startValid = isValidTime(period.start)
  const endValid = isValidEndTime(period.end)
  const crossesMidnight = startValid && endValid && period.start > period.end
  const equal = period.start !== "" && period.start === period.end
  // An empty day list means every day; show all days selected in that state.
  const everyDay = isEveryDay(period.days)
  const selectedDays: readonly DayId[] = everyDay ? DAYS : period.days

  function toggleDay(day: DayId) {
    // Start from all days when the period currently applies to every day, so
    // the first click excludes one day instead of adding one.
    const days = new Set(everyDay ? DAYS : period.days)
    if (days.has(day)) {
      days.delete(day)
    } else {
      days.add(day)
    }
    const next = DAYS.filter((item) => days.has(item))
    // Selecting all seven days is the same as "every day"; keep the canonical
    // empty list so the editor and the detail summary agree.
    onChange({ days: next.length === DAYS.length ? [] : next })
  }

  return (
    <div className="flex flex-col gap-3 rounded-md border bg-muted/20 p-2.5">
      <div className="flex flex-wrap items-center gap-1">
        {DAYS.map((day) => (
          <Button
            key={day}
            type="button"
            size="sm"
            variant={selectedDays.includes(day) ? "default" : "outline"}
            className="h-6 px-1.5 text-[10px]"
            aria-pressed={selectedDays.includes(day)}
            onClick={() => toggleDay(day)}
          >
            {day}
          </Button>
        ))}
        {everyDay && (
          <span className="text-[10px] text-muted-foreground">
            <Trans>Every day</Trans>
          </span>
        )}
        <div className="ml-auto flex items-center gap-0.5">
          <RowAction
            icon={ArrowUp}
            label={t`Move period up`}
            disabled={index === 0}
            onClick={() => onMove(-1)}
          />
          <RowAction
            icon={ArrowDown}
            label={t`Move period down`}
            disabled={index === count - 1}
            onClick={() => onMove(1)}
          />
          <RowAction
            icon={Trash2}
            label={t`Remove period`}
            destructive
            onClick={onRemove}
          />
        </div>
      </div>
      <FormRow label={<ZoneLabel label={<Trans>Time</Trans>} zone={zone} />}>
        <div className="grid grid-cols-2 gap-2">
          <TimeInput
            compact
            id={`${id}-start`}
            label={<Trans>Start</Trans>}
            value={period.start}
            required
            onChange={(start) => onChange({ start })}
          />
          <TimeInput
            compact
            id={`${id}-end`}
            label={<Trans>End</Trans>}
            value={period.end}
            required
            endOfDay
            onChange={(end) => onChange({ end })}
          />
        </div>
      </FormRow>
      {equal && (
        <FieldError className="text-[10px]">
          <Trans>Start and end must differ.</Trans>
        </FieldError>
      )}
      {crossesMidnight && (
        <p className="text-[10px] text-muted-foreground">
          <Trans>Crosses midnight; weekdays refer to the start day.</Trans>
        </p>
      )}
      <FormRow label={<Trans>Overrides</Trans>}>
        <div className="grid grid-cols-3 gap-2">
          <MoneyInput
            compact
            id={`${id}-input`}
            label={<Trans>Input</Trans>}
            value={period.input}
            onChange={(input) => onChange({ input })}
          />
          <MoneyInput
            compact
            id={`${id}-output`}
            label={<Trans>Output</Trans>}
            value={period.output}
            onChange={(output) => onChange({ output })}
          />
          <MoneyInput
            compact
            id={`${id}-cached`}
            label={<Trans>Cached</Trans>}
            value={period.cachedInput}
            placeholder={period.input || "0"}
            onChange={(cachedInput) => onChange({ cachedInput })}
          />
        </div>
      </FormRow>
    </div>
  )
}

/** One priced model: base prices plus its ordered time periods. */
function ModelPricingCard({
  model,
  entry,
  onChange,
  onRemove,
}: {
  model: string
  entry: ModelPricingDraft
  onChange: (patch: Partial<ModelPricingDraft>) => void
  onRemove: () => void
}) {
  const { t } = useLingui()
  const id = useId()

  function updatePeriod(index: number, patch: Partial<PeriodDraft>) {
    onChange({
      periods: entry.periods.map((period, itemIndex) =>
        itemIndex === index ? { ...period, ...patch } : period
      ),
    })
  }

  function movePeriod(index: number, delta: number) {
    const periods = [...entry.periods]
    const [period] = periods.splice(index, 1)
    periods.splice(index + delta, 0, period)
    onChange({ periods })
  }

  return (
    <div className="flex flex-col gap-3 rounded-lg border p-3">
      <div className="flex items-center justify-between gap-2">
        <span className="min-w-0 font-mono text-xs break-all">{model}</span>
        <RowAction
          icon={Trash2}
          label={t`Remove model pricing`}
          destructive
          onClick={onRemove}
        />
      </div>
      <FormRow label={<Trans>Prices</Trans>}>
        <div className="grid grid-cols-3 gap-2">
          <MoneyInput
            compact
            id={`${id}-input`}
            label={<Trans>Input</Trans>}
            value={entry.input}
            required
            onChange={(input) => onChange({ input })}
          />
          <MoneyInput
            compact
            id={`${id}-output`}
            label={<Trans>Output</Trans>}
            value={entry.output}
            required
            onChange={(output) => onChange({ output })}
          />
          <MoneyInput
            compact
            id={`${id}-cached`}
            label={<Trans>Cached</Trans>}
            value={entry.cachedInput}
            placeholder={entry.input || "0"}
            onChange={(cachedInput) => onChange({ cachedInput })}
          />
        </div>
      </FormRow>
      <div className="flex flex-col gap-2">
        <div className="flex items-center justify-between gap-2">
          <span className="text-sm font-medium">
            <Trans>Time periods</Trans>
          </span>
          <Button
            type="button"
            variant="outline"
            size="sm"
            onClick={() =>
              onChange({ periods: [...entry.periods, newPeriod()] })
            }
          >
            <Plus data-icon="inline-start" />
            <Trans>Add period</Trans>
          </Button>
        </div>
        {entry.periods.length === 0 ? (
          <p className="text-xs text-muted-foreground">
            <Trans>No time periods; the base prices apply all day.</Trans>
          </p>
        ) : (
          entry.periods.map((period, index) => (
            <PeriodCard
              key={index}
              period={period}
              index={index}
              count={entry.periods.length}
              onChange={(patch) => updatePeriod(index, patch)}
              onMove={(delta) => movePeriod(index, delta)}
              onRemove={() =>
                onChange({
                  periods: entry.periods.filter(
                    (_, itemIndex) => itemIndex !== index
                  ),
                })
              }
            />
          ))
        )}
      </div>
    </div>
  )
}

/**
 * Pricing tab: per-model base prices and ordered peak/off-peak periods. Models
 * are picked from the upstream schema to avoid typos; an empty map means no
 * pricing (unpriced models are billed at 0).
 */
export function PricingEditor({
  draft,
  modelIds,
  onChange,
}: {
  draft: PricingDraft
  /** Model ids available from the upstream schema. */
  modelIds: string[]
  onChange: (draft: PricingDraft) => void
}) {
  const currency = useBillingCurrency()
  const priced = Object.keys(draft)
  const available = modelIds.filter((model) => !(model in draft))

  function updateModel(model: string, patch: Partial<ModelPricingDraft>) {
    onChange({ ...draft, [model]: { ...draft[model], ...patch } })
  }

  return (
    <div className="flex flex-col gap-4 pt-4">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-col gap-1">
          <p className="text-xs text-muted-foreground">
            <Trans>
              Prices are in {currency} per 1M tokens. Unpriced models are billed
              at 0.
            </Trans>
          </p>
        </div>
        <DropdownMenu>
          <DropdownMenuTrigger
            render={
              <Button
                type="button"
                variant="outline"
                size="sm"
                disabled={available.length === 0}
              />
            }
          >
            <Plus data-icon="inline-start" />
            <Trans>Add model</Trans>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="max-h-64 overflow-y-auto">
            {available.map((model) => (
              <DropdownMenuItem
                key={model}
                onClick={() =>
                  onChange({
                    ...draft,
                    [model]: {
                      input: "",
                      output: "",
                      cachedInput: "",
                      periods: [],
                    },
                  })
                }
              >
                <span
                  className="min-w-0 flex-1 truncate font-mono text-xs"
                  title={model}
                >
                  {model}
                </span>
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
      {modelIds.length === 0 && (
        <p className="text-xs text-muted-foreground">
          <Trans>Add models in Basic info before configuring prices.</Trans>
        </p>
      )}
      {priced.length === 0 ? (
        <p className="rounded-lg border border-dashed p-6 text-center text-sm text-muted-foreground">
          <Trans>No pricing configured; all models are billed at 0.</Trans>
        </p>
      ) : (
        priced.map((model) => (
          <ModelPricingCard
            key={model}
            model={model}
            entry={draft[model]}
            onChange={(patch) => updateModel(model, patch)}
            onRemove={() => {
              const next = { ...draft }
              delete next[model]
              onChange(next)
            }}
          />
        ))
      )}
    </div>
  )
}

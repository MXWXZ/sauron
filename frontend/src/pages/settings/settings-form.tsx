import type { MessageDescriptor } from "@lingui/core"
import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { useMutation, useQueryClient } from "@tanstack/react-query"
import { Trash2 } from "lucide-react"
import { useMemo, useState, type ReactNode } from "react"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import { Button } from "@/components/ui/button"
import { FieldError } from "@/components/ui/field"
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
import { Spinner } from "@/components/ui/spinner"
import { Switch } from "@/components/ui/switch"
import { toast } from "@/components/ui/toast"
import { clearAuth } from "@/lib/api"
import { routes } from "@/lib/routes"
import {
  MIN_MAX_CEL_ITEMS,
  MIN_MAX_REQUEST_BODY_BUFFER,
  MIN_SESSION_TTL,
  MIN_TOKEN_TTL,
  flushCache,
  isValidCurrency,
  isValidMaxCelItems,
  isValidMaxRequestBodyBuffer,
  isValidSessionTtl,
  isValidTokenTtl,
  settingsQueryKey,
  updateSettings,
  type SettingsData,
  type SettingsUpdateInput,
} from "./api.ts"

/** Duration units, smallest first; the initial unit is the largest exact one. */
const DURATION_UNITS = [
  { value: "second", factor: 1, label: msg`seconds` },
  { value: "minute", factor: 60, label: msg`minutes` },
  { value: "hour", factor: 3600, label: msg`hours` },
  { value: "day", factor: 86400, label: msg`days` },
] as const

/** Binary size units, smallest first; the initial unit is the largest exact one. */
const BYTE_UNITS = [
  { value: "byte", factor: 1, label: msg`bytes` },
  { value: "kib", factor: 1024, label: msg`KiB` },
  { value: "mib", factor: 1024 ** 2, label: msg`MiB` },
  { value: "gib", factor: 1024 ** 3, label: msg`GiB` },
] as const

type UnitOption = {
  value: string
  /** Base units per unit: seconds for durations, bytes for sizes. */
  factor: number
  label: MessageDescriptor
}

/** Largest unit that divides `value` evenly, defaulting to the smallest one. */
function initialUnitFor(value: number, units: readonly UnitOption[]) {
  for (let index = units.length - 1; index >= 0; index--) {
    if (value % units[index].factor === 0) {
      return units[index]
    }
  }
  return units[0]
}

/** Humanize a duration in seconds: 604800 → "≈ 7 days". */
function TtlHint({ seconds }: { seconds: number }) {
  // Re-render when the locale changes; Intl formats for the active one.
  // Memoized: the form re-renders on every keystroke and each formatter
  // build is an Intl lookup.
  const { i18n } = useLingui()
  const text = useMemo(() => {
    if (!Number.isInteger(seconds) || seconds <= 0) {
      return null
    }
    const parts: string[] = []
    const add = (value: number, unit: "day" | "hour" | "minute" | "second") => {
      if (value > 0) {
        parts.push(
          new Intl.NumberFormat(i18n.locale, {
            style: "unit",
            unit,
            unitDisplay: "long",
          }).format(value)
        )
      }
    }
    add(Math.floor(seconds / 86400), "day")
    add(Math.floor(seconds / 3600) % 24, "hour")
    add(Math.floor(seconds / 60) % 60, "minute")
    add(seconds % 60, "second")
    return parts.join(" ")
  }, [seconds, i18n.locale])
  if (text === null) {
    return null
  }
  return <span>≈ {text}</span>
}

/** Humanize a byte count: 16777216 → "≈ 16 MiB". */
function SizeHint({ bytes }: { bytes: number }) {
  // Re-render when the locale changes; labels and numbers follow it.
  const { i18n } = useLingui()
  const number = useMemo(
    () => new Intl.NumberFormat(i18n.locale),
    [i18n.locale]
  )
  const text = useMemo(() => {
    if (!Number.isInteger(bytes) || bytes <= 0) {
      return null
    }
    const parts: string[] = []
    let rest = bytes
    for (let index = BYTE_UNITS.length - 1; index >= 0; index--) {
      const unit = BYTE_UNITS[index]
      const value = Math.floor(rest / unit.factor)
      if (value > 0) {
        parts.push(`${number.format(value)} ${i18n._(unit.label)}`)
        rest %= unit.factor
      }
    }
    return parts.join(" ")
  }, [bytes, i18n, number])
  if (text === null) {
    return null
  }
  return <span>≈ {text}</span>
}

/**
 * Update the settings and refresh the cache; the response carries the full
 * set, so every row's diff baseline stays in sync.
 */
function useUpdateSettings() {
  const queryClient = useQueryClient()
  return useMutation({
    mutationFn: updateSettings,
    onSuccess: ({ message, data }) => {
      queryClient.setQueryData<SettingsData>(settingsQueryKey, data)
      toast.add({ title: message, type: "success" })
    },
  })
}

/**
 * Shared shell of the value rows: name and description on the left, the
 * control plus Save on the right, with an optional hint and error.
 */
function SettingRowFrame({
  id,
  title,
  description,
  canSave,
  pending,
  error,
  hint,
  onSubmit,
  children,
}: {
  id: string
  title: ReactNode
  description: ReactNode
  canSave: boolean
  pending: boolean
  error?: ReactNode
  hint?: ReactNode
  onSubmit: () => void
  children: ReactNode
}) {
  return (
    <div className="flex flex-col gap-3 p-4 sm:flex-row sm:items-start sm:justify-between sm:gap-6">
      <div className="flex flex-col gap-1">
        <label htmlFor={id} className="font-medium">
          {title}
        </label>
        <p className="text-sm text-muted-foreground">{description}</p>
      </div>
      <form
        className="flex flex-col gap-1.5 sm:shrink-0 sm:items-end"
        onSubmit={(event) => {
          event.preventDefault()
          if (canSave) {
            onSubmit()
          }
        }}
      >
        <div className="flex items-center gap-2">
          {children}
          <Button type="submit" disabled={!canSave || pending}>
            {pending && <Spinner data-icon="inline-start" />}
            <Trans>Save</Trans>
          </Button>
        </div>
        {hint && <p className="text-xs text-muted-foreground">{hint}</p>}
        {error && <FieldError className="text-xs">{error}</FieldError>}
      </form>
    </div>
  )
}

/**
 * One numeric setting row: name and description stacked on the left, the input
 * and Save button on the right. The draft is parsed on every keystroke and
 * validated client-side against the backend bound; Save submits only this
 * setting (omitted fields keep their current value). When `units` is set, the
 * draft is shown in the selected unit (the largest one that divides the saved
 * value) and converted back to base units on save; changing the unit keeps the
 * number, so the hint always shows the exact value being entered.
 */
function NumberSettingRow({
  id,
  title,
  description,
  unit,
  units,
  value,
  min,
  isValid,
  errorMessage,
  hint,
  payload,
}: {
  id: string
  title: ReactNode
  description: ReactNode
  /** Static unit suffix for non-scaled rows. */
  unit?: ReactNode
  /** Scaled units; renders a unit Select and converts the draft to base units. */
  units?: readonly UnitOption[]
  /** Current saved value, used as the diff baseline. */
  value: number
  min: number
  isValid: (value: number) => boolean
  errorMessage: ReactNode
  /** Hint under the input, recomputed from the draft. */
  hint?: (value: number) => ReactNode
  payload: (value: number) => SettingsUpdateInput
}) {
  const mutation = useUpdateSettings()
  const { i18n } = useLingui()
  const initialUnit = units ? initialUnitFor(value, units) : null
  const [unitValue, setUnitValue] = useState(initialUnit?.value ?? "")
  const [draft, setDraft] = useState(
    String(initialUnit ? value / initialUnit.factor : value)
  )
  const selectedUnit =
    units?.find((item) => item.value === unitValue) ?? initialUnit
  const factor = selectedUnit?.factor ?? 1
  const parsed = Number(draft) * factor
  const invalid = draft !== "" && !isValid(parsed)
  const canSave = !invalid && draft !== "" && parsed !== value
  const unitItems = units?.map((item) => ({
    value: item.value,
    label: i18n._(item.label),
  }))

  return (
    <SettingRowFrame
      id={id}
      title={title}
      description={description}
      canSave={canSave}
      pending={mutation.isPending}
      error={invalid ? errorMessage : undefined}
      hint={hint ? hint(parsed) : undefined}
      onSubmit={() => mutation.mutate(payload(parsed))}
    >
      <InputGroup className="w-40">
        <InputGroupInput
          id={id}
          type="number"
          min={Math.ceil(min / factor)}
          step={units ? "any" : 1}
          required
          value={draft}
          aria-invalid={invalid}
          onChange={(event) => setDraft(event.target.value)}
        />
        <InputGroupAddon align="inline-end">
          {unitItems ? (
            <Select
              items={unitItems}
              value={unitValue}
              onValueChange={(next) => {
                if (next !== null) {
                  setUnitValue(next)
                }
              }}
            >
              <SelectTrigger
                size="sm"
                aria-label={i18n._(msg`Unit`)}
                className="h-6 border-0 bg-transparent px-1.5 focus-visible:ring-0 dark:bg-transparent"
              >
                <SelectValue />
              </SelectTrigger>
              <SelectContent>
                {unitItems.map((item) => (
                  <SelectItem key={item.value} value={item.value}>
                    {item.label}
                  </SelectItem>
                ))}
              </SelectContent>
            </Select>
          ) : (
            <InputGroupText>{unit}</InputGroupText>
          )}
        </InputGroupAddon>
      </InputGroup>
    </SettingRowFrame>
  )
}

/** Billing currency label; changing it only relabels amounts. */
function CurrencySettingRow({ value }: { value: string }) {
  const mutation = useUpdateSettings()
  const [draft, setDraft] = useState(value)
  const trimmed = draft.trim()
  const invalid = draft !== "" && !isValidCurrency(draft)
  const canSave = !invalid && trimmed !== "" && trimmed !== value
  return (
    <SettingRowFrame
      id="billing-currency"
      title={<Trans>Currency</Trans>}
      description={
        <Trans>
          Unit label for prices and quotas; existing amounts are not converted.
        </Trans>
      }
      canSave={canSave}
      pending={mutation.isPending}
      error={invalid ? <Trans>Enter 1 to 16 characters.</Trans> : undefined}
      onSubmit={() => mutation.mutate({ billing: { currency: trimmed } })}
    >
      <Input
        id="billing-currency"
        className="w-40"
        maxLength={16}
        value={draft}
        aria-invalid={invalid}
        onChange={(event) => setDraft(event.target.value)}
      />
    </SettingRowFrame>
  )
}

/**
 * One boolean setting row: name and description on the left, a switch on the
 * right. Toggling saves immediately; the switch keeps showing the saved value
 * until the response updates the cache. A failed request leaves it unchanged.
 */
function SwitchSettingRow({
  id,
  title,
  description,
  checked,
  payload,
}: {
  id: string
  title: ReactNode
  description: ReactNode
  checked: boolean
  payload: (checked: boolean) => SettingsUpdateInput
}) {
  const mutation = useUpdateSettings()
  return (
    <div className="flex flex-col gap-3 p-4 sm:flex-row sm:items-center sm:justify-between sm:gap-6">
      <div className="flex flex-col gap-1">
        <label htmlFor={id} className="font-medium">
          {title}
        </label>
        <p className="text-sm text-muted-foreground">{description}</p>
      </div>
      <Switch
        id={id}
        checked={checked}
        disabled={mutation.isPending}
        onCheckedChange={(value) => mutation.mutate(payload(value))}
      />
    </div>
  )
}

/**
 * Danger section: flushing every cache also invalidates all login tokens, so
 * the current session ends right after the request succeeds. The red box and
 * the confirmation step keep the destructive action deliberate.
 */
function DangerZone() {
  const { i18n, t } = useLingui()
  const [confirmOpen, setConfirmOpen] = useState(false)
  const mutation = useMutation({
    mutationFn: flushCache,
    onSuccess: () => {
      setConfirmOpen(false)
      toast.add({
        title: i18n._(msg`Cache cleared`),
        description: i18n._(msg`All users have been signed out.`),
        type: "success",
      })
      clearAuth()
      // Same delay as the 401 flow: let the toast render before the reload.
      setTimeout(() => window.location.replace(routes.login), 1000)
    },
  })

  return (
    <section className="flex flex-col gap-3">
      <h2 className="text-2xl font-semibold tracking-tight">
        <Trans>Danger zone</Trans>
      </h2>
      <div className="divide-y divide-destructive/40 rounded-lg border border-destructive">
        <div className="flex flex-col gap-3 p-4 sm:flex-row sm:items-center sm:justify-between sm:gap-6">
          <div className="flex flex-col gap-1">
            <span className="font-medium">
              <Trans>Clear cache</Trans>
            </span>
            <p className="text-sm text-muted-foreground">
              <Trans>
                Invalidate every cached value, including all login tokens.
              </Trans>
            </p>
          </div>
          <Button
            type="button"
            variant="destructive"
            className="sm:shrink-0"
            onClick={() => setConfirmOpen(true)}
          >
            <Trash2 data-icon="inline-start" />
            <Trans>Clear cache</Trans>
          </Button>
        </div>
      </div>
      <ConfirmDialog
        open={confirmOpen}
        onOpenChange={setConfirmOpen}
        title={t`Clear all caches?`}
        description={t`This clears every cached value, including login tokens. All users, including you, will be signed out immediately.`}
        confirmLabel={t`Clear cache`}
        loading={mutation.isPending}
        onConfirm={() => mutation.mutate()}
      />
    </section>
  )
}

/** Settings sections; the page stacks them in one column. */
export function SettingsForm({ settings }: { settings: SettingsData }) {
  return (
    <>
      <section className="flex flex-col gap-3">
        <h2 className="text-2xl font-semibold tracking-tight">
          <Trans>Parameter settings</Trans>
        </h2>
        <div className="divide-y rounded-lg border">
          <NumberSettingRow
            id="token-ttl"
            title={<Trans>Login token TTL</Trans>}
            description={<Trans>How long a login token stays valid.</Trans>}
            units={DURATION_UNITS}
            value={settings.auth.token_ttl}
            min={MIN_TOKEN_TTL}
            isValid={isValidTokenTtl}
            errorMessage={
              <Trans>
                Enter a whole number of at least {MIN_TOKEN_TTL} seconds.
              </Trans>
            }
            hint={(seconds) => <TtlHint seconds={seconds} />}
            payload={(token_ttl) => ({ auth: { token_ttl } })}
          />
          <NumberSettingRow
            id="max-cel-items"
            title={<Trans>CEL cache size</Trans>}
            description={
              <Trans>
                How many compiled CEL programs are kept in the cache.
              </Trans>
            }
            unit={<Trans>items</Trans>}
            value={settings.cache.max_cel_items}
            min={MIN_MAX_CEL_ITEMS}
            isValid={isValidMaxCelItems}
            errorMessage={
              <Trans>
                Enter a whole number of at least {MIN_MAX_CEL_ITEMS}.
              </Trans>
            }
            payload={(max_cel_items) => ({ cache: { max_cel_items } })}
          />
          <NumberSettingRow
            id="max-request-buffer"
            title={<Trans>Request data buffer</Trans>}
            description={
              <Trans>
                Request log records are buffered and written to the database
                once this size is reached.
              </Trans>
            }
            units={BYTE_UNITS}
            value={settings.cache.max_request_body_buffer}
            min={MIN_MAX_REQUEST_BODY_BUFFER}
            isValid={isValidMaxRequestBodyBuffer}
            errorMessage={
              <Trans>
                Enter a whole number of at least {MIN_MAX_REQUEST_BODY_BUFFER}{" "}
                bytes.
              </Trans>
            }
            hint={(bytes) => <SizeHint bytes={bytes} />}
            payload={(max_request_body_buffer) => ({
              cache: { max_request_body_buffer },
            })}
          />
          <SwitchSettingRow
            id="log-data"
            title={<Trans>Log request data</Trans>}
            description={
              <Trans>Keep the raw request content in the request logs.</Trans>
            }
            checked={settings.request.log_data}
            payload={(log_data) => ({ request: { log_data } })}
          />
          <NumberSettingRow
            id="session-ttl"
            title={<Trans>Session TTL</Trans>}
            description={
              <Trans>
                How long an upstream route stays sticky for a session.
              </Trans>
            }
            units={DURATION_UNITS}
            value={settings.request.session_ttl}
            min={MIN_SESSION_TTL}
            isValid={isValidSessionTtl}
            errorMessage={
              <Trans>
                Enter a whole number of at least {MIN_SESSION_TTL} seconds.
              </Trans>
            }
            hint={(seconds) => <TtlHint seconds={seconds} />}
            payload={(session_ttl) => ({ request: { session_ttl } })}
          />
          <CurrencySettingRow value={settings.billing.currency} />
        </div>
      </section>
      <DangerZone />
    </>
  )
}

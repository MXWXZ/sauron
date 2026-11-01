import { msg } from "@lingui/core/macro"
import { Trans, useLingui } from "@lingui/react/macro"
import { useMutation, useQueryClient } from "@tanstack/react-query"
import { Trash2 } from "lucide-react"
import { useMemo, useState, type ReactNode } from "react"

import { ConfirmDialog } from "@/components/confirm-dialog.tsx"
import { Button } from "@/components/ui/button"
import { FieldError } from "@/components/ui/field"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
  InputGroupText,
} from "@/components/ui/input-group"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import { clearAuth } from "@/lib/api"
import { routes } from "@/lib/routes"
import {
  MIN_MAX_CEL_ITEMS,
  MIN_TOKEN_TTL,
  flushCache,
  isValidMaxCelItems,
  isValidTokenTtl,
  settingsQueryKey,
  updateSettings,
  type SettingsData,
} from "./api.ts"

/** Humanize a duration in seconds: 604800 → "≈ 7 days". */
function TtlHint({ seconds }: { seconds: number }) {
  // Re-render when the locale changes; Intl formats for the active one.
  // Memoized: the form re-renders on every keystroke and each formatter
  // build is an Intl lookup.
  const { i18n } = useLingui()
  const text = useMemo(() => {
    if (!isValidTokenTtl(seconds)) {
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
 * One setting row: name and description stacked on the left, the input and
 * Save button on the right. The draft is parsed on every keystroke and
 * validated client-side against the backend bound; Save submits only this
 * setting (omitted fields keep their current value).
 */
function NumberSettingRow({
  id,
  title,
  description,
  unit,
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
  unit: ReactNode
  /** Current saved value, used as the diff baseline. */
  value: number
  min: number
  isValid: (value: number) => boolean
  errorMessage: ReactNode
  /** Hint under the input, recomputed from the draft. */
  hint?: (value: number) => ReactNode
  payload: (value: number) => Partial<SettingsData>
}) {
  const mutation = useUpdateSettings()
  const [draft, setDraft] = useState(String(value))
  const parsed = Number(draft)
  const invalid = draft !== "" && !isValid(parsed)
  const canSave = !invalid && draft !== "" && parsed !== value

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
            mutation.mutate(payload(parsed))
          }
        }}
      >
        <div className="flex items-center gap-2">
          <InputGroup className="w-40">
            <InputGroupInput
              id={id}
              type="number"
              min={min}
              step={1}
              required
              value={draft}
              aria-invalid={invalid}
              onChange={(event) => setDraft(event.target.value)}
            />
            <InputGroupAddon align="inline-end">
              <InputGroupText>{unit}</InputGroupText>
            </InputGroupAddon>
          </InputGroup>
          <Button type="submit" disabled={!canSave || mutation.isPending}>
            {mutation.isPending && <Spinner data-icon="inline-start" />}
            <Trans>Save</Trans>
          </Button>
        </div>
        {hint && (
          <p className="text-xs text-muted-foreground">{hint(parsed)}</p>
        )}
        {invalid && <FieldError className="text-xs">{errorMessage}</FieldError>}
      </form>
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
        <h2 className="border-b pb-3 text-2xl font-semibold tracking-tight">
          <Trans>Parameter settings</Trans>
        </h2>
        <div className="divide-y rounded-lg border">
          <NumberSettingRow
            id="token-ttl"
            title={<Trans>Login token TTL</Trans>}
            description={<Trans>How long a login token stays valid.</Trans>}
            unit={<Trans>seconds</Trans>}
            value={settings.token_ttl}
            min={MIN_TOKEN_TTL}
            isValid={isValidTokenTtl}
            errorMessage={
              <Trans>
                Enter a whole number of at least {MIN_TOKEN_TTL} seconds.
              </Trans>
            }
            hint={(seconds) => <TtlHint seconds={seconds} />}
            payload={(token_ttl) => ({ token_ttl })}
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
            value={settings.max_cel_items}
            min={MIN_MAX_CEL_ITEMS}
            isValid={isValidMaxCelItems}
            errorMessage={
              <Trans>
                Enter a whole number of at least {MIN_MAX_CEL_ITEMS}.
              </Trans>
            }
            payload={(max_cel_items) => ({ max_cel_items })}
          />
        </div>
      </section>
      <DangerZone />
    </>
  )
}

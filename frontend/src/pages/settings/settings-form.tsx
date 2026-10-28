import { Trans } from "@lingui/react/macro"
import { useLingui } from "@lingui/react"
import { useMemo, useState } from "react"
import { useMutation, useQueryClient } from "@tanstack/react-query"

import { Button } from "@/components/ui/button"
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card"
import {
  Field,
  FieldDescription,
  FieldError,
  FieldGroup,
  FieldLabel,
} from "@/components/ui/field"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupInput,
  InputGroupText,
} from "@/components/ui/input-group"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import {
  MIN_TOKEN_TTL,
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

export function SettingsForm({ settings }: { settings: SettingsData }) {
  const queryClient = useQueryClient()
  const [tokenTtl, setTokenTtl] = useState(String(settings.token_ttl))

  const mutation = useMutation({
    mutationFn: updateSettings,
    onSuccess: ({ message, data }) => {
      // The response carries the latest values: refresh the cache so the
      // diff baseline stays in sync.
      queryClient.setQueryData<SettingsData>(settingsQueryKey, data)
      toast.add({ title: message, type: "success" })
    },
  })

  const parsed = Number(tokenTtl)
  const invalid = tokenTtl !== "" && !isValidTokenTtl(parsed)

  // Only changed values are submitted (omitted fields keep their current
  // value on the backend); an invalid draft cannot be saved.
  const canSave = !invalid && tokenTtl !== "" && parsed !== settings.token_ttl

  return (
    <Card>
      <CardHeader>
        <CardTitle>
          <Trans>Login token</Trans>
        </CardTitle>
        <CardDescription>
          <Trans>How long a login token stays valid.</Trans>
        </CardDescription>
      </CardHeader>
      <CardContent>
        <form
          onSubmit={(event) => {
            event.preventDefault()
            if (canSave) {
              mutation.mutate({ token_ttl: parsed })
            }
          }}
        >
          <FieldGroup>
            <Field data-invalid={invalid}>
              <FieldLabel htmlFor="token-ttl" required>
                <Trans>TTL</Trans>
              </FieldLabel>
              <InputGroup>
                <InputGroupInput
                  id="token-ttl"
                  type="number"
                  min={MIN_TOKEN_TTL}
                  step={1}
                  required
                  value={tokenTtl}
                  aria-invalid={invalid}
                  onChange={(event) => setTokenTtl(event.target.value)}
                />
                <InputGroupAddon align="inline-end">
                  <InputGroupText>
                    <Trans>seconds</Trans>
                  </InputGroupText>
                </InputGroupAddon>
              </InputGroup>
              <FieldDescription>
                <TtlHint seconds={parsed} />
              </FieldDescription>
              {invalid && (
                <FieldError>
                  <Trans>
                    Enter a whole number of at least {MIN_TOKEN_TTL} seconds.
                  </Trans>
                </FieldError>
              )}
            </Field>
            <Field>
              <Button type="submit" disabled={!canSave || mutation.isPending}>
                {mutation.isPending && <Spinner data-icon="inline-start" />}
                <Trans>Save</Trans>
              </Button>
            </Field>
          </FieldGroup>
        </form>
      </CardContent>
    </Card>
  )
}

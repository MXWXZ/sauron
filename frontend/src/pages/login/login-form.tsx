import { Trans, useLingui } from "@lingui/react/macro"
import { useState } from "react"
import { useMutation } from "@tanstack/react-query"
import { EyeIcon, EyeOffIcon } from "lucide-react"
import { useNavigate } from "react-router"

import { Button } from "@/components/ui/button"
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card"
import { Field, FieldGroup, FieldLabel } from "@/components/ui/field"
import { Input } from "@/components/ui/input"
import {
  InputGroup,
  InputGroupAddon,
  InputGroupButton,
  InputGroupInput,
} from "@/components/ui/input-group"
import { Spinner } from "@/components/ui/spinner"
import { toast } from "@/components/ui/toast"
import { apiRequest, setAuth } from "@/lib/api"
import { routes } from "@/lib/routes"
import { cn } from "@/lib/utils"

type SigninData = {
  username: string
  password: string
}

type SigninResp = {
  token: string
  expired_at: string
}

function signin(credentials: SigninData) {
  return apiRequest<SigninResp>("/signin", {
    method: "POST",
    json: credentials,
  })
}

export function LoginForm({ className }: { className?: string }) {
  const navigate = useNavigate()
  const { t } = useLingui()
  const [showPassword, setShowPassword] = useState(false)

  const mutation = useMutation({
    mutationFn: signin,
    onSuccess: ({ message, data }) => {
      setAuth(data.token, data.expired_at)
      toast.add({ title: message, type: "success" })
      navigate(routes.dashboard)
    },
  })

  return (
    <div className={cn("flex flex-col gap-6", className)}>
      <Card>
        <CardHeader className="text-center">
          <CardTitle className="text-xl">Sauron</CardTitle>
          {/* The Ring verse is deliberately kept untranslated. */}
          <CardDescription>
            Ash nazg durbatulûk, ash nazg gimbatul, ash nazg thrakatulûk, agh
            burzum-ishi krimpatul.
          </CardDescription>
        </CardHeader>
        <CardContent>
          <form
            onSubmit={(event) => {
              event.preventDefault()
              const data = new FormData(event.currentTarget)
              mutation.mutate({
                username: String(data.get("username") ?? ""),
                password: String(data.get("password") ?? ""),
              })
            }}
          >
            <FieldGroup>
              <Field>
                <FieldLabel htmlFor="username" required>
                  <Trans>Username</Trans>
                </FieldLabel>
                <Input
                  id="username"
                  name="username"
                  type="text"
                  autoComplete="username"
                  maxLength={32}
                  required
                />
              </Field>
              <Field>
                <FieldLabel htmlFor="password" required>
                  <Trans>Password</Trans>
                </FieldLabel>
                <InputGroup>
                  <InputGroupInput
                    id="password"
                    name="password"
                    type={showPassword ? "text" : "password"}
                    autoComplete="current-password"
                    required
                  />
                  <InputGroupAddon align="inline-end">
                    <InputGroupButton
                      size="icon-xs"
                      aria-label={
                        showPassword ? t`Hide password` : t`Show password`
                      }
                      onClick={() => setShowPassword((v) => !v)}
                    >
                      {showPassword ? <EyeOffIcon /> : <EyeIcon />}
                    </InputGroupButton>
                  </InputGroupAddon>
                </InputGroup>
              </Field>
              <Button
                type="submit"
                className="w-full"
                disabled={mutation.isPending}
              >
                {mutation.isPending && <Spinner data-icon="inline-start" />}
                <Trans>Login</Trans>
              </Button>
            </FieldGroup>
          </form>
        </CardContent>
      </Card>
    </div>
  )
}

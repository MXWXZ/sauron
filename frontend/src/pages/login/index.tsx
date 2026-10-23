import { LocaleSwitcher } from "@/components/locale-switcher.tsx"
import { LoginForm } from "./login-form.tsx"

export function LoginPage() {
  return (
    <div className="relative flex min-h-svh flex-col items-center justify-center gap-6 bg-muted p-6 md:p-10">
      <LocaleSwitcher className="absolute top-4 right-4" />
      <LoginForm className="w-full max-w-sm" />
    </div>
  )
}

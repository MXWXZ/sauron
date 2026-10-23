import { useLingui } from "@lingui/react"
import { LanguagesIcon } from "lucide-react"

import { Button } from "@/components/ui/button"
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu"
import {
  getLocale,
  localeConfig,
  locales,
  setLocale,
  type Locale,
} from "@/lib/i18n.ts"

export function LocaleSwitcher({ className }: { className?: string }) {
  // Re-render when the locale changes; getLocale reads the active value.
  useLingui()
  const current = getLocale()

  return (
    <DropdownMenu>
      <DropdownMenuTrigger
        render={<Button variant="ghost" size="sm" className={className} />}
      >
        <LanguagesIcon data-icon="inline-start" />
        {localeConfig[current].label}
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuRadioGroup
          value={current}
          onValueChange={(value) => setLocale(value as Locale)}
        >
          {locales.map((locale) => (
            <DropdownMenuRadioItem key={locale} value={locale} closeOnClick>
              {localeConfig[locale].flag} {localeConfig[locale].label}
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuContent>
    </DropdownMenu>
  )
}

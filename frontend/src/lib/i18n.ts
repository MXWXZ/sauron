import { i18n, type Messages } from "@lingui/core"

import { messages as enUS } from "../locales/en-US/messages.po"
import { messages as zhCN } from "../locales/zh-CN/messages.po"

// Re-export the configured singleton so consumers share one instance.
export { i18n }

// Locale tags double as backend catalog names (../sauron/locales/<tag>.yml),
// the `lang` query parameter value, and the document lang attribute.
export const locales = ["en-US", "zh-CN"] as const

export type Locale = (typeof locales)[number]

export const localeConfig: Record<
  Locale,
  { label: string; flag: string; messages: Messages }
> = {
  "en-US": { label: "English", flag: "🇺🇸", messages: enUS },
  "zh-CN": { label: "简体中文", flag: "🇨🇳", messages: zhCN },
}

const DEFAULT_LOCALE: Locale = "en-US"
const STORAGE_KEY = "locale"

function isLocale(value: string | null): value is Locale {
  return value !== null && (locales as readonly string[]).includes(value)
}

// Exact tag first, then primary subtag ("zh-TW" → "zh-CN").
function matchLocale(language: string): Locale | undefined {
  const primary = language.split("-")[0]
  return (
    locales.find((locale) => locale === language) ??
    locales.find((locale) => locale.split("-")[0] === primary)
  )
}

function detectLocale(): Locale {
  const stored = localStorage.getItem(STORAGE_KEY)
  if (isLocale(stored)) {
    return stored
  }
  return matchLocale(navigator.language) ?? DEFAULT_LOCALE
}

function activate(locale: Locale) {
  document.documentElement.lang = locale
  i18n.loadAndActivate({ locale, messages: localeConfig[locale].messages })
}

export function setLocale(locale: Locale) {
  // Re-selecting the active locale would re-activate and re-render the tree.
  if (locale === i18n.locale) {
    return
  }
  localStorage.setItem(STORAGE_KEY, locale)
  activate(locale)
}

// i18n.locale is typed as string, but activate() is its only writer and
// always sets a configured locale — this asserts that invariant once.
export function getLocale(): Locale {
  return i18n.locale as Locale
}

activate(detectLocale())

import i18n from "i18next"
import { initReactI18next } from "react-i18next"

import enActivities from "@/locales/en/activities.json"
import enAuth from "@/locales/en/auth.json"
import enBilling from "@/locales/en/billing.json"
import enCalendar from "@/locales/en/calendar.json"
import enCommon from "@/locales/en/common.json"
import enCompanies from "@/locales/en/companies.json"
import enContacts from "@/locales/en/contacts.json"
import enImports from "@/locales/en/imports.json"
import enNav from "@/locales/en/nav.json"
import enNextActions from "@/locales/en/next-actions.json"
import enOffers from "@/locales/en/offers.json"
import enSettings from "@/locales/en/settings.json"
import enUsers from "@/locales/en/users.json"
import esActivities from "@/locales/es/activities.json"
import esAuth from "@/locales/es/auth.json"
import esBilling from "@/locales/es/billing.json"
import esCalendar from "@/locales/es/calendar.json"
import esCommon from "@/locales/es/common.json"
import esCompanies from "@/locales/es/companies.json"
import esContacts from "@/locales/es/contacts.json"
import esImports from "@/locales/es/imports.json"
import esNav from "@/locales/es/nav.json"
import esNextActions from "@/locales/es/next-actions.json"
import esOffers from "@/locales/es/offers.json"
import esSettings from "@/locales/es/settings.json"
import esUsers from "@/locales/es/users.json"

export const SUPPORTED_LANGUAGES = ["en", "es"] as const
export type Language = (typeof SUPPORTED_LANGUAGES)[number]
export const LANGUAGE_STORAGE_KEY = "crm.locale"

export const resources = {
  en: {
    common: enCommon,
    nav: enNav,
    auth: enAuth,
    billing: enBilling,
    calendar: enCalendar,
    companies: enCompanies,
    contacts: enContacts,
    activities: enActivities,
    "next-actions": enNextActions,
    settings: enSettings,
    users: enUsers,
    imports: enImports,
    offers: enOffers,
  },
  es: {
    common: esCommon,
    nav: esNav,
    auth: esAuth,
    billing: esBilling,
    calendar: esCalendar,
    companies: esCompanies,
    contacts: esContacts,
    activities: esActivities,
    "next-actions": esNextActions,
    settings: esSettings,
    users: esUsers,
    imports: esImports,
    offers: esOffers,
  },
} as const

function normalizeLanguage(value: string | null | undefined): Language | null {
  if (!value) return null
  const base = value.toLowerCase().split(/[-_]/)[0]
  return base === "es" ? "es" : base === "en" ? "en" : null
}

function storedLanguage(): Language | null {
  try {
    return normalizeLanguage(window.localStorage.getItem(LANGUAGE_STORAGE_KEY))
  } catch {
    return null
  }
}

/**
 * Detection order: an explicit choice saved by the language switcher first
 * (otherwise the switcher would never survive a reload), then
 * navigator.language, then `en`. Everything is constrained to supportedLngs.
 */
export function detectLanguage(): Language {
  const explicit = storedLanguage()
  if (explicit) return explicit

  const navigatorLanguages = [
    ...(window.navigator.languages ?? []),
    window.navigator.language,
  ]
  for (const candidate of navigatorLanguages) {
    const match = normalizeLanguage(candidate)
    if (match) return match
  }
  return "en"
}

export function rememberLanguage(language: Language) {
  try {
    window.localStorage.setItem(LANGUAGE_STORAGE_KEY, language)
  } catch {
    // Non-fatal: the language still applies for this session.
  }
}

void i18n.use(initReactI18next).init({
  resources,
  lng: detectLanguage(),
  fallbackLng: "en",
  supportedLngs: [...SUPPORTED_LANGUAGES],
  defaultNS: "common",
  ns: [
    "common",
    "nav",
    "auth",
    "billing",
    "calendar",
    "companies",
    "contacts",
    "activities",
    "next-actions",
    "settings",
    "users",
    "imports",
    "offers",
  ],
  interpolation: { escapeValue: false },
  returnNull: false,
})

document.documentElement.lang = i18n.resolvedLanguage ?? "en"

i18n.on("languageChanged", (language) => {
  const next = normalizeLanguage(language) ?? "en"
  document.documentElement.lang = next
})

export default i18n

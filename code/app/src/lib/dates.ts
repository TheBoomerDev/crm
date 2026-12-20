import { format, parseISO } from "date-fns"
import { enUS, es } from "date-fns/locale"

/**
 * Dates travel as ISO-8601 UTC (`2026-11-27T09:00:00Z`) and are shown in the
 * user's locale. UI_UX §9 fixes the list format to `dd MMM yyyy`.
 */
export function formatDay(iso: string | null | undefined, language: string) {
  if (!iso) return null
  const date = parseISO(iso)
  if (Number.isNaN(date.getTime())) return null
  return format(date, "dd MMM yyyy", { locale: language.startsWith("es") ? es : enUS })
}

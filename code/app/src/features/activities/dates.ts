/**
 * Conversión entre el ISO-8601 UTC que habla la API y el valor local que pinta
 * un `<input type="datetime-local">`.
 *
 * El input no lleva zona: `2026-11-26T09:00` significa «las nueve en el reloj
 * del usuario». Por eso no se usa `toISOString()` a pelo al leer (devolvería la
 * hora UTC) ni `new Date("2026-11-26T09:00")` a secas (depende del motor):
 * ambas direcciones se hacen con los getters locales, que es lo que el usuario
 * ve en la rejilla.
 */

function pad(value: number) {
  return String(value).padStart(2, "0")
}

/** `yyyy-MM-ddTHH:mm` local a partir de un ISO-8601 (o `null` si no se puede). */
export function toDateTimeInput(value: string | null | undefined): string {
  if (!value) return ""
  const date = new Date(value)
  if (Number.isNaN(date.getTime())) return ""
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(
    date.getHours()
  )}:${pad(date.getMinutes())}`
}

/** Lee un `datetime-local` como fecha **local**. `null` si está vacío o roto. */
export function fromDateTimeInput(value: string): Date | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})/.exec(value.trim())
  if (!match) return null
  const date = new Date(
    Number(match[1]),
    Number(match[2]) - 1,
    Number(match[3]),
    Number(match[4]),
    Number(match[5])
  )
  return Number.isNaN(date.getTime()) ? null : date
}

/** `datetime-local` → ISO-8601 UTC, que es lo que acepta la API. */
export function isoFromDateTimeInput(value: string): string | null {
  const date = fromDateTimeInput(value)
  return date ? date.toISOString() : null
}

/** Valor por defecto de un alta sobre un día: ese día a las 09:00 locales. */
export function defaultDateTimeInput(dayKey: string): string {
  return `${dayKey}T09:00`
}

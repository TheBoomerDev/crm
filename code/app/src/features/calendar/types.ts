/**
 * Contrato de `GET /api/calendar?month=YYYY-MM` (docs/API.md §Calendario y
 * próximas acciones). Los enums se declaran como tuplas para poder recorrerlos
 * al construir los textos localizados sin duplicar la lista en cada componente.
 */

export const EVENT_KINDS = ["task", "interaction"] as const
export type CalendarEventKind = (typeof EVENT_KINDS)[number]

export const EVENT_TYPES = [
  "call",
  "email",
  "meeting",
  "visit",
  "whatsapp",
  "note",
  "other",
] as const
export type CalendarEventType = (typeof EVENT_TYPES)[number]

export const EVENT_STATUSES = ["open", "done", "cancelled"] as const
export type CalendarEventStatus = (typeof EVENT_STATUSES)[number]

export const EVENT_PRIORITIES = ["low", "normal", "high"] as const
export type CalendarEventPriority = (typeof EVENT_PRIORITIES)[number]

/** Empresa resumida tal y como la manda el endpoint: `{id, name}`. */
export type CalendarCompany = {
  id: string
  name: string
}

/**
 * Un evento de la rejilla. `at` es la fecha efectiva en ISO-8601 **UTC**:
 * `due_at` en tareas y `occurred_at` en interacciones. Es la única fuente para
 * la hora que se pinta; la clave del mapa `days` es solo la agrupación que hizo
 * el servidor.
 */
export type CalendarEvent = {
  id: string
  kind: CalendarEventKind
  type: CalendarEventType
  title: string
  at: string
  status: CalendarEventStatus
  priority: CalendarEventPriority
  /** `null` si la actividad no tiene empresa o la empresa está archivada. */
  company: CalendarCompany | null
}

export type CalendarRange = {
  /** `YYYY-MM-DD` (día UTC). */
  from: string
  /** `YYYY-MM-DD` (día UTC). */
  to: string
}

export type CalendarCounters = {
  open: number
  overdue: number
  done_this_month: number
}

export type CalendarResponse = {
  range: CalendarRange
  /** `YYYY-MM-DD` (UTC) → eventos. Los días vacíos no viajan. */
  days: Record<string, CalendarEvent[]>
  counters: CalendarCounters
}

/** Mes elegido en la URL: `month` va de 1 a 12, no de 0 a 11. */
export type CalendarMonth = {
  year: number
  month: number
}

/** Lunes en ES, domingo en EN (UI_UX §4). Es el `weekStartsOn` de date-fns. */
export type WeekStartsOn = 0 | 1

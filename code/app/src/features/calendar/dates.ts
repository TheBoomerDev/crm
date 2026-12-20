import {
  addDays,
  addMonths,
  endOfMonth,
  endOfWeek,
  format,
  startOfMonth,
  startOfWeek,
} from "date-fns"

import type { CalendarEvent, CalendarMonth, WeekStartsOn } from "@/features/calendar/types"

/**
 * Utilidades de fecha del calendario.
 *
 * Decisión de zona horaria (UI_UX §4 y `calendar.rs`): el backend agrupa por
 * **día UTC** y devuelve `days: { "YYYY-MM-DD": [...] }`, pero la rejilla se
 * pinta en la zona del navegador. Por eso la agrupación del servidor se usa
 * solo como sobre de datos: cada evento se recoloca por el **día local** que
 * sale de su `at`. Un evento de las 23:30 UTC del día 26 se ve el 27 si el
 * navegador está en Madrid, y ese 27 es la celda correcta.
 */

/** Un evento con su fecha ya interpretada, para no repetir `new Date` en cada celda. */
export type CalendarEventWithTime = {
  event: CalendarEvent
  at: Date
}

const MONTH_KEY = /^(\d{4})-(\d{2})$/
const DAY_KEY = /^(\d{4})-(\d{2})-(\d{2})$/

function pad(value: number, size = 2) {
  return String(value).padStart(size, "0")
}

/** `YYYY-MM` de un mes de calendario (1-12). */
export function monthKey(month: CalendarMonth): string {
  return `${pad(month.year, 4)}-${pad(month.month)}`
}

/** Lee un `?month=` estricto: `2026-11` sí, `2026-1` o `2026-13` no. */
export function parseMonthKey(raw: string | null | undefined): CalendarMonth | null {
  if (!raw) return null
  const match = MONTH_KEY.exec(raw.trim())
  if (!match) return null
  const year = Number(match[1])
  const month = Number(match[2])
  if (month < 1 || month > 12) return null
  return { year, month }
}

export function monthOf(date: Date): CalendarMonth {
  return { year: date.getFullYear(), month: date.getMonth() + 1 }
}

export function currentMonth(now: Date = new Date()): CalendarMonth {
  return monthOf(now)
}

export function isSameMonth(month: CalendarMonth, other: CalendarMonth): boolean {
  return month.year === other.year && month.month === other.month
}

/** Suma meses sin desbordar el año a mano: `2026-01 - 1 = 2025-12`. */
export function shiftMonth(month: CalendarMonth, delta: number): CalendarMonth {
  return monthOf(addMonths(new Date(month.year, month.month - 1, 1), delta))
}

export function monthStart(month: CalendarMonth): Date {
  return startOfMonth(new Date(month.year, month.month - 1, 1))
}

/** Lunes en ES; domingo en EN (UI_UX §4). */
export function weekStartsOnFor(language: string): WeekStartsOn {
  return language.toLowerCase().startsWith("es") ? 1 : 0
}

/**
 * Semanas completas del mes, con los días de los meses vecinos que hacen falta
 * para cerrar la primera y la última semana. Mínimo 5 filas: la rejilla no
 * cambia de alto entre un mes de 4 semanas exactas y el resto (UI_UX §4).
 */
export function buildMonthWeeks(
  month: CalendarMonth,
  weekStartsOn: WeekStartsOn
): Date[][] {
  const first = monthStart(month)
  const gridStart = startOfWeek(first, { weekStartsOn })
  const gridEnd = endOfWeek(endOfMonth(first), { weekStartsOn })

  const weeks: Date[][] = []
  let cursor = gridStart
  while (cursor <= gridEnd) {
    const week: Date[] = []
    for (let index = 0; index < 7; index += 1) {
      week.push(cursor)
      cursor = addDays(cursor, 1)
    }
    weeks.push(week)
  }

  while (weeks.length < 5) {
    const lastWeek = weeks[weeks.length - 1]
    const nextWeek = lastWeek.map((day) => addDays(day, 7))
    weeks.push(nextWeek)
  }

  return weeks
}

/** Clave de día **local** (`yyyy-MM-dd`), la que usan celdas y selección. */
export function localDayKey(date: Date): string {
  return format(date, "yyyy-MM-dd")
}

/** Clave de día **UTC**, la que usa el backend para sus contadores y `overdue`. */
export function utcDayKey(value: string | Date): string | null {
  const date = value instanceof Date ? value : new Date(value)
  if (Number.isNaN(date.getTime())) return null
  return `${pad(date.getUTCFullYear(), 4)}-${pad(date.getUTCMonth() + 1)}-${pad(
    date.getUTCDate()
  )}`
}

/** Inverso de `localDayKey` para las claves que llegan en la URL o en el mapa. */
export function parseDayKey(key: string): Date | null {
  const match = DAY_KEY.exec(key)
  if (!match) return null
  const date = new Date(Number(match[1]), Number(match[2]) - 1, Number(match[3]))
  return Number.isNaN(date.getTime()) ? null : date
}

export function isDateInMonth(date: Date, month: CalendarMonth): boolean {
  return date.getFullYear() === month.year && date.getMonth() === month.month - 1
}

/** Un día vacío lo sigue siendo aunque no aparezca en `days`. */
const EMPTY_EVENTS: CalendarEvent[] = []

/**
 * Recoloca los eventos del servidor (agrupados en UTC) por día local usando
 * `at`. Se descartan `at` imposibles en vez de inventar una celda, y cada día
 * queda ordenado por hora ascendente.
 */
export function groupEventsByLocalDay(
  days: Record<string, CalendarEvent[]>
): Map<string, CalendarEventWithTime[]> {
  const grouped = new Map<string, CalendarEventWithTime[]>()

  for (const bucket of Object.values(days)) {
    for (const event of bucket ?? EMPTY_EVENTS) {
      const at = new Date(event.at)
      if (Number.isNaN(at.getTime())) continue
      const key = localDayKey(at)
      const list = grouped.get(key)
      if (list) list.push({ event, at })
      else grouped.set(key, [{ event, at }])
    }
  }

  for (const list of grouped.values()) {
    list.sort((left, right) => left.at.getTime() - right.at.getTime())
  }

  return grouped
}

/**
 * Vencida con la misma granularidad de día que el backend (`calendar.rs`):
 * tarea abierta cuya fecha UTC ya pasó. Una tarea que vence hoy a las 09:00 no
 * está vencida, está «para hoy».
 */
export function isOverdueEvent(event: CalendarEvent, now: Date = new Date()): boolean {
  if (event.kind !== "task" || event.status !== "open") return false
  const day = utcDayKey(event.at)
  const today = utcDayKey(now)
  return day !== null && today !== null && day < today
}

function capitalise(value: string) {
  return value.charAt(0).toUpperCase() + value.slice(1)
}

export function formatEventTime(at: Date, language: string): string {
  return new Intl.DateTimeFormat(language, {
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  }).format(at)
}

/** Tooltip de UI_UX §4: la hora que ve el usuario es local, la UTC va en hover. */
export function formatUtcTime(at: Date): string {
  return new Intl.DateTimeFormat("en-GB", {
    timeZone: "UTC",
    hour: "2-digit",
    minute: "2-digit",
    hourCycle: "h23",
  }).format(at)
}

export function formatDayLabel(date: Date, language: string): string {
  return capitalise(
    new Intl.DateTimeFormat(language, {
      weekday: "long",
      day: "numeric",
      month: "long",
    }).format(date)
  )
}

export function formatMonthYear(month: CalendarMonth, language: string): string {
  return capitalise(
    new Intl.DateTimeFormat(language, { month: "long", year: "numeric" }).format(
      new Date(month.year, month.month - 1, 1)
    )
  )
}

export function formatMonthName(month: number, language: string): string {
  return capitalise(
    new Intl.DateTimeFormat(language, { month: "long" }).format(new Date(2024, month - 1, 1))
  )
}

/**
 * Cabecera de la rejilla: iniciales del día de la semana en el orden del
 * locale. Se calcula con `Intl`, sin tabla de traducciones que se desincronice.
 */
export function formatWeekdayLabels(
  language: string,
  weekStartsOn: WeekStartsOn
): string[] {
  const formatter = new Intl.DateTimeFormat(language, { weekday: "short" })
  // 2024-01-01 fue lunes, así que sirve de referencia para cualquier inicio.
  const reference = new Date(2024, 0, 1)

  return Array.from({ length: 7 }, (_, index) => {
    const offset = weekStartsOn === 1 ? index : (index + 6) % 7
    const day = addDays(reference, offset)
    return capitalise(formatter.format(day).replace(/\.$/, ""))
  })
}

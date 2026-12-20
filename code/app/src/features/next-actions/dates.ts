import { addDays, format, parseISO } from "date-fns"
import { enUS, es } from "date-fns/locale"

import type { NextAction, NextActionBucket } from "@/features/next-actions/types"
import { formatDay } from "@/lib/dates"

/**
 * Fechas de las próximas acciones.
 *
 * El backend calcula `bucket` y `overdue_days` contra el **día UTC** de hoy
 * (ver `bucket_for` en `code/api/src/domain/activities/calendar.rs`). Aquí se
 * replica esa regla solo para las mutaciones optimistas: al reprogramar sin
 * esperar al servidor hay que mover la fila de sección en el acto, y para eso
 * hace falta el mismo corte de día. El render no recalcula el bucket de lo que
 * llega del endpoint: usa el del servidor.
 */

const DAY_MS = 86_400_000

function parseOrNull(iso: string): Date | null {
  const date = parseISO(iso)
  return Number.isNaN(date.getTime()) ? null : date
}

/** `YYYY-MM-DD` del instante en UTC. */
export function utcDayKey(date: Date): string {
  return date.toISOString().slice(0, 10)
}

function utcDayNumber(date: Date): number {
  return Math.floor(
    Date.UTC(date.getUTCFullYear(), date.getUTCMonth(), date.getUTCDate()) / DAY_MS
  )
}

/** Diferencia en días UTC (`due` − `today`), sin horas ni zonas. */
function utcDayDiff(due: Date, today: Date): number {
  return utcDayNumber(due) - utcDayNumber(today)
}

/** Domingo de la semana ISO (lunes-domingo) que contiene `today`. */
function daysUntilSunday(today: Date): number {
  return (7 - today.getUTCDay()) % 7
}

/** Sección de urgencia de una fecha ISO, con el mismo corte que la API. */
export function bucketForDue(iso: string, now: Date = new Date()): NextActionBucket {
  const due = parseOrNull(iso)
  if (!due) return "later"

  const diff = utcDayDiff(due, now)
  if (diff < 0) return "overdue"
  if (diff === 0) return "today"
  if (diff === 1) return "tomorrow"
  if (diff <= daysUntilSunday(now)) return "this_week"
  return "later"
}

/** Días completos de retraso contra el día UTC de hoy; `0` si no está vencida. */
export function overdueDaysFor(iso: string, now: Date = new Date()): number {
  const due = parseOrNull(iso)
  if (!due) return 0
  return Math.max(0, -utcDayDiff(due, now))
}

/**
 * Fecha y hora locales de la fila: `26 Nov 2026` + `09:00` (UI_UX §9).
 * Devuelve `null` si el ISO no se puede interpretar, para que la fila omita el
 * bloque en vez de pintar «Invalid Date».
 */
export function formatDueParts(
  iso: string,
  language: string
): { day: string; time: string } | null {
  const date = parseOrNull(iso)
  if (!date) return null
  const day = formatDay(iso, language)
  if (!day) return null
  return {
    day,
    time: format(date, "HH:mm", { locale: language.startsWith("es") ? es : enUS }),
  }
}

/**
 * Nueva fecha conservando la **hora local** de la original: «mañana a las 9»
 * sigue siendo a las 9, no las 9 UTC desplazadas por el huso.
 */
export function shiftDue(iso: string, days: number): string {
  const date = parseOrNull(iso)
  if (!date) return iso
  return addDays(date, days).toISOString()
}

const PRIORITY_RANK: Record<NextAction["priority"], number> = {
  low: 0,
  normal: 1,
  high: 2,
}

/**
 * Orden de la lista: `due_at` ascendente y prioridad como desempate (alta
 * primero), igual que el endpoint. Se aplica tras una reprogramación optimista
 * porque la fila cambia de fecha dentro de la sección.
 */
export function sortNextActions(rows: NextAction[]): NextAction[] {
  return [...rows].sort((left, right) => {
    if (left.due_at !== right.due_at) return left.due_at < right.due_at ? -1 : 1
    return PRIORITY_RANK[right.priority] - PRIORITY_RANK[left.priority]
  })
}

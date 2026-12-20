import { api } from "@/lib/api"

import type { CalendarResponse } from "@/features/calendar/types"

/**
 * `GET /api/calendar?month=YYYY-MM` (API.md §Calendario y próximas acciones).
 *
 * `include_cancelled=true` es deliberado: una acción cancelada no puede
 * desaparecer del mes sin dejar rastro. Vuelve en `days` con
 * `status: "cancelled"` y la rejilla la pinta tachada; los `counters` del
 * backend nunca la cuentan, así que el contador sigue siendo honesto aunque la
 * celda muestre el evento.
 */
export function fetchCalendar(month: string, signal?: AbortSignal) {
  const query = new URLSearchParams({
    month,
    include_cancelled: "true",
  }).toString()
  return api.get<CalendarResponse>(`/api/calendar?${query}`, { signal })
}

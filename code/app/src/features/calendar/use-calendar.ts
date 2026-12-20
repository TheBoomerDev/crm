import { useQuery } from "@tanstack/react-query"

import { fetchCalendar } from "@/features/calendar/api"
import type { CalendarResponse } from "@/features/calendar/types"
import { ApiError } from "@/lib/api"

/**
 * Clave canónica de la caché del mes. `month` es la clave `YYYY-MM`, así que
 * volver a un mes ya visitado no vuelve a pedirlo (UI_UX §12).
 */
export function calendarQueryKey(month: string) {
  return ["calendar", month] as const
}

/**
 * Estado de servidor del calendario. Sin `placeholderData`: al cambiar de mes
 * los eventos del mes anterior no deben aparecer bajo las fechas del nuevo,
 * porque la agrupación local movería items a celdas que no les tocan. El
 * skeleton conserva la altura de la rejilla mientras llega el mes pedido.
 *
 * El 401 lo gestiona `api.ts` avisando a la sesión; aquí solo se expone para
 * que la pantalla muestre el mensaje correcto en vez de un error genérico.
 */
export function useCalendar(month: string) {
  const query = useQuery<CalendarResponse>({
    queryKey: calendarQueryKey(month),
    queryFn: ({ signal }) => fetchCalendar(month, signal),
  })

  const unauthorized = query.error instanceof ApiError && query.error.isUnauthorized

  return { ...query, unauthorized }
}

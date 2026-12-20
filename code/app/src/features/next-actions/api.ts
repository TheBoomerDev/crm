import type { NextActionList } from "@/features/next-actions/types"
import { api } from "@/lib/api"

/**
 * Llamadas de las próximas acciones.
 *
 * Lectura: `GET /api/next-actions?horizon_days&limit` (API.md §Calendario y
 * próximas acciones). `include_overdue` se manda explícito: una acción vencida
 * no puede desaparecer del horizonte por un cambio de default en el servidor.
 *
 * Escritura: las dos mutaciones viven en `/api/activities/:id` porque la acción
 * **es** una actividad; el endpoint de completar devuelve `{activity, next}` y
 * el de reprogramar la fila actualizada. La lista no usa la respuesta: aplica
 * el cambio en la caché y revalida al terminar.
 */

export const NEXT_ACTIONS_DEFAULT_LIMIT = 50
export const NEXT_ACTIONS_MAX_LIMIT = 200
export const NEXT_ACTIONS_DEFAULT_HORIZON_DAYS = 30

export type NextActionsParams = {
  /** Ventana en días hacia delante; por defecto la del endpoint (30). */
  horizonDays?: number
  /** Filas máximas; la API rechaza por encima de 200. */
  limit?: number
}

export function fetchNextActions(
  {
    horizonDays = NEXT_ACTIONS_DEFAULT_HORIZON_DAYS,
    limit = NEXT_ACTIONS_DEFAULT_LIMIT,
  }: NextActionsParams = {},
  signal?: AbortSignal
) {
  const query = new URLSearchParams({
    horizon_days: String(horizonDays),
    limit: String(limit),
    include_overdue: "true",
  }).toString()

  return api.get<NextActionList>(`/api/next-actions?${query}`, { signal })
}

/**
 * `POST /api/activities/:id/complete`. El cuerpo va como `{}` —no `undefined`—
 * porque el handler deserializa `{outcome?, next_action?}` y un POST sin cuerpo
 * es un 400 de validación, no un «completar sin resultado».
 */
export function completeNextAction(id: string) {
  return api.post<unknown>(`/api/activities/${encodeURIComponent(id)}/complete`, {})
}

/** `POST /api/activities/:id/reschedule` — `{due_at}` en ISO-8601 UTC. */
export function rescheduleNextAction(id: string, dueAt: string) {
  return api.post<unknown>(`/api/activities/${encodeURIComponent(id)}/reschedule`, {
    due_at: dueAt,
  })
}

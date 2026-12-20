import { api } from "@/lib/api"

import type {
  ActivityDetail,
  ActivitySummary,
  CompleteActivityInput,
  CompletedActivity,
  CreateActivityInput,
  RescheduleActivityInput,
  UpdateActivityInput,
} from "@/features/activities/types"

/**
 * Cliente del agregado `activities` (docs/API.md §Actividades).
 *
 * Todos los verbos devuelven lo que la API devuelve de verdad: el alta y el
 * `PATCH` devuelven la fila de lista (`ActivitySummary`), `complete` devuelve
 * `{activity, next}` y el detalle añade empresa, contactos y eventos. No se
 * inventa ninguna forma intermedia: lo que se pinta sale de aquí.
 *
 * `DELETE` es soft delete (`204` sin cuerpo) y solo lo acepta el backend para
 * interacciones o acciones canceladas; el panel no lo ofrece como botón suelto.
 */

const BASE = "/api/activities"

function idPath(id: string) {
  return `${BASE}/${encodeURIComponent(id)}`
}

/** `POST /api/activities` → `201` + fila de lista (`Location` con el detalle). */
export function createActivity(input: CreateActivityInput) {
  return api.post<ActivitySummary>(BASE, input)
}

/** `GET /api/activities/:id` — ficha con empresa, contactos y últimos 20 eventos. */
export function fetchActivity(id: string, signal?: AbortSignal) {
  return api.get<ActivityDetail>(idPath(id), { signal })
}

/** `PATCH /api/activities/:id` — parcial; `kind` no se puede cambiar. */
export function updateActivity(id: string, input: UpdateActivityInput) {
  return api.patch<ActivitySummary>(idPath(id), input)
}

/** `POST /api/activities/:id/complete` — `{outcome?, next_action?}`. */
export function completeActivity(id: string, input: CompleteActivityInput = {}) {
  return api.post<CompletedActivity>(`${idPath(id)}/complete`, input)
}

/** `POST /api/activities/:id/reschedule` — suma a `rescheduled_count`. */
export function rescheduleActivity(id: string, input: RescheduleActivityInput) {
  return api.post<ActivitySummary>(`${idPath(id)}/reschedule`, input)
}

/** `POST /api/activities/:id/cancel` — `reason` obligatorio y no vacío. */
export function cancelActivity(id: string, reason: string) {
  return api.post<ActivitySummary>(`${idPath(id)}/cancel`, { reason })
}

/** `DELETE /api/activities/:id` — soft delete (`204`), no borra en Mongo. */
export function archiveActivity(id: string) {
  return api.delete<void>(idPath(id))
}

/** `POST /api/activities/:id/restore` — revierte el soft delete. */
export function restoreActivity(id: string) {
  return api.post<ActivitySummary>(`${idPath(id)}/restore`)
}

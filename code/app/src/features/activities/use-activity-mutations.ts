import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query"
import * as React from "react"

import {
  archiveActivity,
  cancelActivity,
  completeActivity,
  createActivity,
  fetchActivity,
  rescheduleActivity,
  restoreActivity,
  updateActivity,
} from "@/features/activities/api"
import type {
  ActivityDetail,
  ActivitySummary,
  ActivityStatus,
  CompleteActivityInput,
  CompletedActivity,
  CreateActivityInput,
  RescheduleActivityInput,
  UpdateActivityInput,
} from "@/features/activities/types"

/**
 * Estado de servidor de las actividades.
 *
 * Una sola regla manda aquí: **toda** mutación invalida los tres agregados que
 * pintan actividades —`calendar` (la rejilla y el panel del día),
 * `next-actions` (la lista de pendientes) y `activities` (histórico y ficha)—.
 * Invalidar solo el que tocó la pantalla deja los otros dos mintiendo hasta que
 * alguien recarga, y completar una acción cambia los tres a la vez: sale del
 * calendario, sale de pendientes y entra en el histórico.
 *
 * La ficha vive bajo la misma raíz (`["activities", "detail", id]`), así que
 * editar desde el panel refresca también lo que el diálogo tiene abierto.
 */

/** Raíces de caché que dependen de una actividad (prefijo, no clave exacta). */
const AFFECTED_ROOTS = [["calendar"], ["next-actions"], ["activities"]] as const

export function activityDetailQueryKey(id: string) {
  return ["activities", "detail", id] as const
}

/**
 * Invalida todo lo que una actividad puede haber cambiado. Se expone porque el
 * panel del día también la usa al cerrar un formulario en línea, y así no hay
 * dos listas de claves que se desincronicen.
 */
export function useInvalidateActivityCaches() {
  const queryClient = useQueryClient()

  return React.useCallback(async () => {
    await Promise.all(
      AFFECTED_ROOTS.map((queryKey) => queryClient.invalidateQueries({ queryKey }))
    )
  }, [queryClient])
}

/**
 * Ficha de la actividad. Solo se pide con el diálogo abierto en modo edición:
 * la fila del calendario no trae ni contactos ni resumen completo, y precargar
 * el formulario con lo que no se tiene sería inventar datos.
 */
export function useActivityDetail(id: string | null, enabled = true) {
  return useQuery<ActivityDetail>({
    queryKey: activityDetailQueryKey(id ?? "none"),
    queryFn: ({ signal }) => fetchActivity(id as string, signal),
    enabled: Boolean(id) && enabled,
  })
}

export function useCreateActivity() {
  const invalidate = useInvalidateActivityCaches()
  return useMutation<ActivitySummary, Error, CreateActivityInput>({
    mutationFn: createActivity,
    onSuccess: invalidate,
  })
}

export function useUpdateActivity(id: string) {
  const invalidate = useInvalidateActivityCaches()
  return useMutation<ActivitySummary, Error, UpdateActivityInput>({
    mutationFn: (input) => updateActivity(id, input),
    onSuccess: invalidate,
  })
}

/** Cambia el estado desde una lista sin crear una mutación distinta por fila. */
export function useSetActivityStatus() {
  const invalidate = useInvalidateActivityCaches()
  return useMutation<ActivitySummary, Error, { id: string; status: ActivityStatus }>({
    mutationFn: ({ id, status }) => updateActivity(id, { status }),
    onSuccess: invalidate,
  })
}

export function useCompleteActivity() {
  const invalidate = useInvalidateActivityCaches()
  return useMutation<CompletedActivity, Error, { id: string; input?: CompleteActivityInput }>({
    mutationFn: ({ id, input }) => completeActivity(id, input),
    onSuccess: invalidate,
  })
}

export function useRescheduleActivity() {
  const invalidate = useInvalidateActivityCaches()
  return useMutation<ActivitySummary, Error, { id: string; input: RescheduleActivityInput }>({
    mutationFn: ({ id, input }) => rescheduleActivity(id, input),
    onSuccess: invalidate,
  })
}

export function useCancelActivity() {
  const invalidate = useInvalidateActivityCaches()
  return useMutation<ActivitySummary, Error, { id: string; reason: string }>({
    mutationFn: ({ id, reason }) => cancelActivity(id, reason),
    onSuccess: invalidate,
  })
}

export function useArchiveActivity() {
  const invalidate = useInvalidateActivityCaches()
  return useMutation<void, Error, string>({
    mutationFn: archiveActivity,
    onSuccess: invalidate,
  })
}

export function useRestoreActivity() {
  const invalidate = useInvalidateActivityCaches()
  return useMutation<ActivitySummary, Error, string>({
    mutationFn: restoreActivity,
    onSuccess: invalidate,
  })
}

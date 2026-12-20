import {
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
  type QueryKey,
} from "@tanstack/react-query"
import { useTranslation } from "react-i18next"

import {
  completeNextAction,
  fetchNextActions,
  rescheduleNextAction,
  type NextActionsParams,
} from "@/features/next-actions/api"
import { bucketForDue, overdueDaysFor, sortNextActions } from "@/features/next-actions/dates"
import {
  NEXT_ACTIONS_QUERY_ROOT,
  type NextAction,
  type NextActionList,
} from "@/features/next-actions/types"
import { toast } from "@/hooks/use-toast"
import { ApiError } from "@/lib/api"

/**
 * Estado de servidor de las próximas acciones.
 *
 * La clave incluye la ventana pedida (`horizon_days`) y el tope de filas: dos
 * pantallas con horizontes distintos no comparten caché, pero todas cuelgan de
 * la misma raíz (`next-actions`), que es lo que las mutaciones optimistas
 * recorren para mover o quitar una fila en cualquier lista ya cargada.
 */

const ROOT_KEY: QueryKey = [NEXT_ACTIONS_QUERY_ROOT]

export function nextActionsQueryKey({
  horizonDays = 30,
  limit = 50,
}: NextActionsParams): QueryKey {
  return [NEXT_ACTIONS_QUERY_ROOT, horizonDays, limit]
}

export function useNextActions({ horizonDays, limit }: NextActionsParams = {}) {
  const query = useQuery<NextActionList>({
    queryKey: nextActionsQueryKey({ horizonDays, limit }),
    queryFn: ({ signal }) => fetchNextActions({ horizonDays, limit }, signal),
  })

  const unauthorized = query.error instanceof ApiError && query.error.isUnauthorized

  return { ...query, unauthorized }
}

type OptimisticContext = {
  /** Copia de cada lista tocada, para restaurarla si el servidor falla. */
  previous: Array<[QueryKey, NextActionList | undefined]>
}

function snapshot(queryClient: QueryClient): OptimisticContext {
  return { previous: queryClient.getQueriesData<NextActionList>({ queryKey: ROOT_KEY }) }
}

function rollback(queryClient: QueryClient, context: OptimisticContext | undefined) {
  for (const [key, rows] of context?.previous ?? []) {
    queryClient.setQueryData(key, rows)
  }
}

/**
 * Completar: la fila desaparece **al pulsar**, no cuando responde el servidor.
 * `cancelQueries` antes de tocar la caché evita que un refetch en vuelo vuelva
 * a escribir la lista vieja por encima del cambio optimista. Si la mutación
 * falla se restaura la copia, la fila reaparece y se avisa con un toast; al
 * terminar (bien o mal) se revalida para quedar alineados con el servidor.
 */
export function useCompleteNextAction() {
  const queryClient = useQueryClient()
  const { t } = useTranslation()

  return useMutation<void, unknown, string, OptimisticContext>({
    mutationFn: async (id) => {
      await completeNextAction(id)
    },
    onMutate: async (id) => {
      await queryClient.cancelQueries({ queryKey: ROOT_KEY })
      const context = snapshot(queryClient)

      queryClient.setQueriesData<NextActionList>({ queryKey: ROOT_KEY }, (rows) =>
        rows ? rows.filter((row) => row.id !== id) : rows
      )

      return context
    },
    onError: (_error, _id, context) => {
      rollback(queryClient, context)
      toast({
        variant: "destructive",
        title: t("next-actions:complete.errorTitle"),
        description: t("next-actions:complete.errorDescription"),
      })
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ROOT_KEY })
    },
  })
}

export type RescheduleVariables = {
  id: string
  /** Nueva fecha ISO-8601 UTC. */
  dueAt: string
}

/**
 * Reprogramar: la fila se recoloca en su sección al instante. El `bucket` y
 * los días de retraso se recalculan con la misma regla que el servidor (día
 * UTC), porque la sección la decide el `bucket` recibido, no la fecha pintada.
 */
export function useRescheduleNextAction() {
  const queryClient = useQueryClient()
  const { t } = useTranslation()

  return useMutation<void, unknown, RescheduleVariables, OptimisticContext>({
    mutationFn: async ({ id, dueAt }) => {
      await rescheduleNextAction(id, dueAt)
    },
    onMutate: async ({ id, dueAt }) => {
      await queryClient.cancelQueries({ queryKey: ROOT_KEY })
      const context = snapshot(queryClient)
      const now = new Date()

      queryClient.setQueriesData<NextActionList>({ queryKey: ROOT_KEY }, (rows) => {
        if (!rows) return rows
        return sortNextActions(
          rows.map((row): NextAction => {
            if (row.id !== id) return row
            return {
              ...row,
              due_at: dueAt,
              bucket: bucketForDue(dueAt, now),
              overdue_days: overdueDaysFor(dueAt, now),
            }
          })
        )
      })

      return context
    },
    onError: (_error, _variables, context) => {
      rollback(queryClient, context)
      toast({
        variant: "destructive",
        title: t("next-actions:reschedule.errorTitle"),
        description: t("next-actions:reschedule.errorDescription"),
      })
    },
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ROOT_KEY })
    },
  })
}

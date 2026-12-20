import type { QueryClient, QueryKey } from "@tanstack/react-query"

/**
 * Actualización optimista de los listados paginados.
 *
 * Todas las listas del CRM comparten forma (`items`, `total`, `next_cursor`) y
 * todas cuelgan de una clave con prefijo propio (`["contacts","list",…]`,
 * `["companies","list",…]`). Estos tres ayudantes permiten que una acción de
 * fila se sienta instantánea sin reescribir la misma lógica en cada feature:
 *
 * ```ts
 * onMutate: async ({ id }) => {
 *   const previous = snapshotLists(queryClient, ["contacts", "list"])
 *   removeFromLists<ContactSummary>(queryClient, ["contacts", "list"], id)
 *   return { previous }
 * },
 * onError: (_e, _v, context) => restoreLists(queryClient, context?.previous),
 * ```
 *
 * La copia se toma de **todas** las páginas cacheadas, así que volver atrás en
 * la paginación no resucita la fila ya archivada.
 */
export type ListPage<T> = { items: T[]; total?: number; next_cursor?: string | null }
export type Snapshot = Array<[QueryKey, unknown]>

export function snapshotLists(queryClient: QueryClient, prefix: QueryKey): Snapshot {
  return queryClient.getQueriesData({ queryKey: prefix }) as Snapshot
}

export function patchLists<T extends { id: string }>(
  queryClient: QueryClient,
  prefix: QueryKey,
  update: (row: T) => T
) {
  queryClient.setQueriesData<ListPage<T>>({ queryKey: prefix }, (data) =>
    data ? { ...data, items: data.items.map(update) } : data
  )
}

export function removeFromLists<T extends { id: string }>(
  queryClient: QueryClient,
  prefix: QueryKey,
  id: string
) {
  queryClient.setQueriesData<ListPage<T>>({ queryKey: prefix }, (data) => {
    if (!data) return data
    const items = data.items.filter((row) => row.id !== id)
    if (items.length === data.items.length) return data
    return { ...data, items, total: data.total === undefined ? undefined : Math.max(0, data.total - 1) }
  })
}

export function restoreLists(queryClient: QueryClient, snapshot: Snapshot | undefined) {
  if (!snapshot) return
  for (const [key, data] of snapshot) queryClient.setQueryData(key, data)
}

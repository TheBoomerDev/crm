import { useQuery } from "@tanstack/react-query"

import { api } from "@/lib/api"

/**
 * Propietario de una actividad: `owner_id` existe en el dominio y el backend lo
 * acepta al crear (`CreateActivity.owner_id`) y al editar (`UpdateActivity`
 * `owner_id: Option<Option<String>>`). La lista sale de `GET /api/users`, que ya
 * existe; no se inventa un directorio ni se escribe un id a mano.
 *
 * Se pide **solo cuando la pestaña que lo pinta está abierta** (`enabled`): un
 * alta que nunca pasa por «Planificación» no gasta la petición.
 *
 * Si el usuario no puede listar usuarios (`403`), el selector se sustituye por
 * el id en crudo o por «sin asignar»; nunca por un control roto.
 */

export type ActivityOwner = {
  id: string
  name: string
  email?: string
  active?: boolean
}

type UsersPage = {
  items?: ActivityOwner[]
  next_cursor?: string | null
  total?: number
}

/** Tope defensivo: un CRM de barrio no tiene cientos de usuarios activos. */
const USERS_LIMIT = 100

export function useActivityOwners(enabled: boolean) {
  const query = useQuery<ActivityOwner[]>({
    queryKey: ["activities", "owners"],
    enabled,
    staleTime: 5 * 60 * 1000,
    queryFn: async ({ signal }) => {
      const page = await api.get<UsersPage>(`/api/users?limit=${USERS_LIMIT}`, { signal })
      const rows = page.items ?? []
      return rows
        .filter((row) => row.active !== false)
        .map((row) => ({ id: row.id, name: row.name, email: row.email, active: row.active }))
    },
  })

  return {
    owners: query.data ?? [],
    isLoading: query.isPending && enabled,
    isError: query.isError,
  }
}

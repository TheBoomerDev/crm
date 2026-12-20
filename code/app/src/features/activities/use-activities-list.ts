import { useInfiniteQuery, useQuery } from "@tanstack/react-query"

import { api } from "@/lib/api"

import type { ActivitySummary } from "@/features/activities/types"

/**
 * Listado global de actividades (`GET /api/activities`).
 *
 * La fila de lista trae `company_id` y `contact_ids`, no nombres; se resuelven
 * con un directorio cacheado (igual que hace la lista de contactos) en lugar de
 * pedir el detalle de cada fila, que sería un N+1.
 *
 * Orden: `-created_at`. Es el histórico de lo que se ha ido registrando, así que
 * lo último apuntado sale arriba aunque la acción sea para dentro de un mes; el
 * calendario y «próximas acciones» ya ordenan por vencimiento.
 */

export type ActivityListFilters = {
  kind?: string
  status?: string
  type?: string
  from?: string
  to?: string
}

export type ActivityListPage = {
  items: ActivitySummary[]
  next_cursor: string | null
  total: number
}

const PAGE_SIZE = 50

function listQuery(filters: ActivityListFilters, cursor: string | null) {
  const params = new URLSearchParams({ limit: String(PAGE_SIZE), sort: "-created_at" })
  for (const [key, value] of Object.entries(filters)) {
    if (value) params.set(key, value)
  }
  if (cursor) params.set("cursor", cursor)
  return params.toString()
}

export function activitiesListKey(filters: ActivityListFilters) {
  return ["activities", "list", filters] as const
}

export function useActivityList(filters: ActivityListFilters) {
  return useInfiniteQuery({
    queryKey: activitiesListKey(filters),
    initialPageParam: null as string | null,
    queryFn: ({ pageParam, signal }) =>
      api.get<ActivityListPage>(`/api/activities?${listQuery(filters, pageParam)}`, { signal }),
    getNextPageParam: (last) => last.next_cursor,
  })
}

// ── Directorio de nombres ──────────────────────────────────────────────────

/** Hasta `DIRECTORY_PAGES` páginas de 200: suficiente para un equipo y sin N+1. */
const DIRECTORY_PAGES = 3

async function fetchNames(
  path: string,
  pick: (row: Record<string, unknown>) => [string, string] | null,
  signal?: AbortSignal,
): Promise<Map<string, string>> {
  const names = new Map<string, string>()
  let cursor: string | null = null

  for (let page = 0; page < DIRECTORY_PAGES; page += 1) {
    const params = new URLSearchParams({ limit: "200" })
    if (cursor) params.set("cursor", cursor)
    const response = await api.get<{ items: Record<string, unknown>[]; next_cursor?: string | null }>(
      `${path}?${params.toString()}`,
      { signal },
    )
    for (const row of response.items) {
      const picked = pick(row)
      if (picked) names.set(picked[0], picked[1])
    }
    if (!response.next_cursor) break
    cursor = response.next_cursor
  }

  return names
}

/** `id → nombre` de empresas y contactos, para pintar la tabla sin N+1. */
export function useActivityDirectory() {
  const companies = useQuery({
    queryKey: ["activities", "directory", "companies"],
    queryFn: ({ signal }) =>
      fetchNames(
        "/api/companies",
        (row) =>
          typeof row.id === "string" && typeof row.name === "string" ? [row.id, row.name] : null,
        signal,
      ),
    staleTime: 5 * 60 * 1000,
  })

  const contacts = useQuery({
    queryKey: ["activities", "directory", "contacts"],
    queryFn: ({ signal }) =>
      fetchNames(
        "/api/contacts",
        (row) =>
          typeof row.id === "string" && typeof row.full_name === "string"
            ? [row.id, row.full_name]
            : null,
        signal,
      ),
    staleTime: 5 * 60 * 1000,
  })

  return {
    companyName: (id?: string) => (id ? companies.data?.get(id) ?? null : null),
    contactName: (id: string) => contacts.data?.get(id) ?? null,
    isLoading: companies.isLoading || contacts.isLoading,
  }
}

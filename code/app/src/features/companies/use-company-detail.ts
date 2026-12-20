import { useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query"
import type { QueryClient } from "@tanstack/react-query"

import {
  archiveCompany,
  fetchCompany,
  fetchCompanyContacts,
  fetchCompanyTimeline,
  mergeCompanies,
  restoreCompany,
  updateCompany,
  type MergeCompaniesInput,
  type UpdateCompanyInput,
} from "@/features/companies/api"
import type {
  CompanyContactsResponse,
  CompanyDetail,
  CompanyTimeline,
  MergeResult,
} from "@/features/companies/detail-types"
import { ApiError } from "@/lib/api"

/**
 * Toda clave de la ficha cuelga de `["companies"]` para que una mutación de
 * empresa (crear, editar, archivar) invalide lista **y** detalle de una vez.
 */
export function companyDetailKey(id: string | undefined) {
  return ["companies", "detail", id ?? "missing"] as const
}

export function companyContactsKey(id: string | undefined) {
  return ["companies", "detail", id ?? "missing", "contacts"] as const
}

export function companyTimelineKey(id: string | undefined) {
  return ["companies", "detail", id ?? "missing", "timeline"] as const
}

/**
 * La ficha distingue tres fallos que se pintan distinto: `404` (la empresa no
 * existe o se archivó), `401` (sesión caducada, sin reintento) y el resto
 * (error con reintento). Traducirlos aquí evita que cada componente los olvide.
 */
export function useCompanyDetail(id: string | undefined) {
  const query = useQuery<CompanyDetail>({
    queryKey: companyDetailKey(id),
    queryFn: ({ signal }) => fetchCompany(id as string, signal),
    enabled: Boolean(id),
  })

  return {
    ...query,
    notFound: query.error instanceof ApiError && query.error.status === 404,
    unauthorized: query.error instanceof ApiError && query.error.isUnauthorized,
  }
}

export function useCompanyContacts(id: string | undefined) {
  return useQuery<CompanyContactsResponse>({
    queryKey: companyContactsKey(id),
    queryFn: ({ signal }) => fetchCompanyContacts(id as string, signal),
    enabled: Boolean(id),
  })
}

/**
 * Timeline de la empresa por cursor: la primera página y las siguientes salen
 * del mismo `next_cursor` opaco que devuelve el backend, sin reinterpretarlo.
 */
export function useCompanyTimeline(id: string | undefined) {
  return useInfiniteQuery<CompanyTimeline>({
    queryKey: companyTimelineKey(id),
    initialPageParam: null as string | null,
    queryFn: ({ pageParam, signal }) =>
      fetchCompanyTimeline(id as string, pageParam as string | null, signal),
    getNextPageParam: (last) => last.next_cursor,
    enabled: Boolean(id),
  })
}

/**
 * `GET /api/companies/:id` responde `404` para una empresa archivada (el
 * servicio solo devuelve empresas vivas). Invalidar la ficha tras archivar
 * mandaría al usuario al 404 justo cuando acaba de archivarla y perdería el
 * botón de restaurar, así que la respuesta de la mutación —la ficha archivada—
 * se escribe en caché y solo se refrescan las listas.
 */
function invalidateCompanyLists(queryClient: QueryClient) {
  return queryClient.invalidateQueries({
    queryKey: ["companies"],
    predicate: (query) => query.queryKey[1] !== "detail",
  })
}

export function useUpdateCompany(id: string) {
  const queryClient = useQueryClient()

  return useMutation<CompanyDetail, unknown, UpdateCompanyInput>({
    mutationFn: (input) => updateCompany(id, input),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ["companies"] }),
  })
}

/** `DELETE /api/companies/:id`: responde la ficha ya archivada. */
export function useArchiveCompany(id: string) {
  const queryClient = useQueryClient()

  return useMutation<CompanyDetail, unknown, void>({
    mutationFn: () => archiveCompany(id),
    onSuccess: (archived) => {
      queryClient.setQueryData(companyDetailKey(id), archived)
      void invalidateCompanyLists(queryClient)
    },
  })
}

/** `POST /api/companies/:id/restore`. */
export function useRestoreCompany(id: string) {
  const queryClient = useQueryClient()

  return useMutation<CompanyDetail, unknown, void>({
    mutationFn: () => restoreCompany(id),
    onSuccess: (restored) => {
      queryClient.setQueryData(companyDetailKey(id), restored)
      void invalidateCompanyLists(queryClient)
    },
  })
}

/**
 * El merge devuelve la ficha del ganador: se escribe en caché antes de
 * invalidar para que la cabecera refleje los contadores nuevos sin parpadeo.
 * El ganador lo fija la ficha abierta, así que la mutación no lo acepta: no hay
 * forma de fusionar contra una empresa que no sea la que se está viendo.
 */
export function useMergeCompany(winnerId: string) {
  const queryClient = useQueryClient()

  return useMutation<MergeResult, unknown, Omit<MergeCompaniesInput, "winner_id">>({
    mutationFn: (input) => mergeCompanies({ ...input, winner_id: winnerId }),
    onSuccess: (result) => {
      queryClient.setQueryData(companyDetailKey(winnerId), result.winner)
      void queryClient.invalidateQueries({ queryKey: ["companies"] })
    },
  })
}

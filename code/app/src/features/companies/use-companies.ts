import { keepPreviousData, useMutation, useQuery, useQueryClient } from "@tanstack/react-query"

import {
  archiveCompany,
  createCompany,
  fetchCompanies,
  updateCompany,
  type CreateCompanyInput,
} from "@/features/companies/api"
import {
  COMPANIES_PAGE_SIZE,
  type CompanyListResponse,
  type CompanySummary,
  type Relationship,
} from "@/features/companies/types"
import { ApiError } from "@/lib/api"
import { patchLists, removeFromLists, restoreLists, snapshotLists, type Snapshot } from "@/lib/optimistic"
import { toast } from "@/hooks/use-toast"
import { useTranslation } from "react-i18next"

export type CompaniesFilters = {
  q: string
  relationship: Relationship | ""
  tag: string
  cursor?: string
  sort?: string
}

export function companiesQueryKey(filters: CompaniesFilters) {
  return ["companies", filters] as const
}

/**
 * Server state for the list. The query key carries the filters, so returning to
 * a previous filter set hits the cache instead of the network; `keepPreviousData`
 * keeps the current rows visible while the next page loads (UI_UX §12).
 */
export function useCompanies(filters: CompaniesFilters) {
  const query = useQuery<CompanyListResponse>({
    queryKey: companiesQueryKey(filters),
    queryFn: ({ signal }) =>
      fetchCompanies(
        {
          q: filters.q || undefined,
          relationship: filters.relationship || undefined,
          tag: filters.tag || undefined,
          cursor: filters.cursor,
          sort: filters.sort,
          limit: COMPANIES_PAGE_SIZE,
        },
        signal
      ),
    placeholderData: keepPreviousData,
  })

  const unauthorized = query.error instanceof ApiError && query.error.isUnauthorized

  return { ...query, unauthorized }
}

/** `POST /api/companies`, then invalidate every cached page of the list. */
export function useCreateCompany() {
  const queryClient = useQueryClient()

  return useMutation({
    mutationFn: (input: CreateCompanyInput) => createCompany(input),
    onSuccess: () => queryClient.invalidateQueries({ queryKey: ["companies"] }),
  })
}

/**
 * Acciones de fila del listado de empresas: cambiar el estado relacional y
 * archivar. Optimistas por la misma razón que en contactos — el badge cambia o
 * la fila desaparece al instante, y se revierte si la API dice que no.
 *
 * La clave de la lista es `["companies", filtros]`, así que el prefijo es
 * `["companies"]`; las fichas (`["companies","detail",…]`) se invalidan aparte.
 */
export function useUpdateCompanyRow() {
  const queryClient = useQueryClient()
  const { t } = useTranslation()

  return useMutation<
    Awaited<ReturnType<typeof updateCompany>>,
    unknown,
    { id: string; relationship: Relationship },
    { previous: Snapshot }
  >({
    mutationFn: ({ id, relationship }) => updateCompany(id, { relationship }),
    onMutate: async ({ id, relationship }) => {
      const previous = snapshotLists(queryClient, ["companies"])
      patchLists<CompanySummary>(queryClient, ["companies"], (row) =>
        row.id === id ? { ...row, relationship, updated_at: new Date().toISOString() } : row
      )
      return { previous }
    },
    onError: (_error, _variables, context) => restoreLists(queryClient, context?.previous),
    onSuccess: () => {
      toast({ title: t("companies:row.statusUpdated") })
      queryClient.invalidateQueries({ queryKey: ["companies"] })
    },
  })
}

export function useArchiveCompanyRow() {
  const queryClient = useQueryClient()
  const { t } = useTranslation()

  return useMutation<
    Awaited<ReturnType<typeof archiveCompany>>,
    unknown,
    { id: string },
    { previous: Snapshot }
  >({
    mutationFn: ({ id }) => archiveCompany(id),
    onMutate: async ({ id }) => {
      const previous = snapshotLists(queryClient, ["companies"])
      removeFromLists<CompanySummary>(queryClient, ["companies"], id)
      return { previous }
    },
    onError: (_error, _variables, context) => restoreLists(queryClient, context?.previous),
    onSuccess: () => {
      toast({ title: t("companies:row.archived") })
      queryClient.invalidateQueries({ queryKey: ["companies"] })
    },
  })
}

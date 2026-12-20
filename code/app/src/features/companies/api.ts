import { normalizeTimelinePage } from "@/features/timeline/timeline-panel"
import { api } from "@/lib/api"

import {
  COMPANIES_PAGE_SIZE,
  type CompanyListParams,
  type CompanyListResponse,
  type CompanySummary,
  type Relationship,
} from "@/features/companies/types"
import type {
  CompanyContactsResponse,
  CompanyDetail,
  CompanyTimeline,
  MergeResult,
} from "@/features/companies/detail-types"

export type CreateCompanyInput = {
  name: string
  domain?: string
  relationship?: Relationship
}

/**
 * `PATCH /api/companies/:id` (API.md §Empresas). `domain: null` borra el
 * dominio; omitirlo lo deja intacto — el backend distingue ambos casos.
 */
export type UpdateCompanyInput = {
  name?: string
  legal_name?: string | null
  domain?: string | null
  website?: string | null
  industry?: string | null
  size?: string | null
  country?: string | null
  city?: string | null
  address?: string | null
  postal_code?: string | null
  phone?: string | null
  relationship?: Relationship
  owner_id?: string | null
  source?: string | null
  tags?: string[]
  notes?: string | null
}

export type MergeCompaniesInput = {
  winner_id: string
  loser_id: string
  keep_notes?: boolean
}

const CONTACTS_PAGE_SIZE = 50

function companyPath(id: string) {
  return `/api/companies/${encodeURIComponent(id)}`
}

/**
 * `GET /api/companies` with the filters API.md documents. Empty filters are
 * omitted instead of sent as `q=`: the API treats that as no filter, but the URL
 * stays readable and the query key stays canonical.
 */
export function fetchCompanies(params: CompanyListParams, signal?: AbortSignal) {
  const entries: Array<[string, string]> = []
  if (params.q) entries.push(["q", params.q])
  if (params.relationship) entries.push(["relationship", params.relationship])
  if (params.tag) entries.push(["tag", params.tag])
  if (params.sort) entries.push(["sort", params.sort])
  if (params.cursor) entries.push(["cursor", params.cursor])
  entries.push(["limit", String(params.limit ?? COMPANIES_PAGE_SIZE)])

  const query = new URLSearchParams(entries).toString()
  return api.get<CompanyListResponse>(`/api/companies${query ? `?${query}` : ""}`, { signal })
}

/** `POST /api/companies` — only `name` is required (API.md §Empresas). */
export function createCompany(input: CreateCompanyInput) {
  return api.post<CompanySummary>("/api/companies", input)
}

/** `GET /api/companies/:id` — ficha con `counts` y `next_action`. */
export function fetchCompany(id: string, signal?: AbortSignal) {
  return api.get<CompanyDetail>(companyPath(id), { signal })
}

/** `PATCH /api/companies/:id` — parcial; el backend renormaliza el dominio. */
export function updateCompany(id: string, input: UpdateCompanyInput) {
  return api.patch<CompanyDetail>(companyPath(id), input)
}

/** `DELETE /api/companies/:id` — borrado lógico; responde la ficha archivada. */
export function archiveCompany(id: string) {
  return api.delete<CompanyDetail>(companyPath(id))
}

/** `POST /api/companies/:id/restore` — deshace el borrado lógico. */
export function restoreCompany(id: string) {
  return api.post<CompanyDetail>(`${companyPath(id)}/restore`)
}

/**
 * `GET /api/companies/:id/timeline` — descendente y paginada por cursor.
 *
 * `cursor` es el `next_cursor` opaco de la página anterior; sin él, la primera.
 */
export function fetchCompanyTimeline(
  id: string,
  cursor: string | null = null,
  signal?: AbortSignal
) {
  const query = cursor ? `?${new URLSearchParams({ cursor }).toString()}` : ""
  return api
    .get<CompanyTimeline>(`${companyPath(id)}/timeline${query}`, { signal })
    .then(normalizeTimelinePage)
}

/** `GET /api/contacts?company_id=<id>` — la pestaña Contactos de la ficha. */
export function fetchCompanyContacts(id: string, signal?: AbortSignal) {
  const query = new URLSearchParams({
    company_id: id,
    limit: String(CONTACTS_PAGE_SIZE),
  }).toString()
  return api.get<CompanyContactsResponse>(`/api/contacts?${query}`, { signal })
}

/** `POST /api/companies/merge` — mueve hijos, archiva el perdedor. */
export function mergeCompanies(input: MergeCompaniesInput) {
  return api.post<MergeResult>("/api/companies/merge", input)
}

/**
 * El diálogo de fusión acepta id **o** dominio: con un dominio se busca por
 * `q` y se exige coincidencia exacta del dominio normalizado. Nunca se adivina
 * la empresa a fusionar a partir del primer resultado de una búsqueda difusa.
 */
export async function resolveCompanyId(term: string, signal?: AbortSignal) {
  const value = term.trim().toLowerCase()
  const page = await fetchCompanies({ q: term.trim(), limit: 25 }, signal)
  const match = page.items.find(
    (item) => item.id.toLowerCase() === value || item.domain?.toLowerCase() === value
  )
  return match ?? null
}


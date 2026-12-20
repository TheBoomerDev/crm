import { normalizeTimelinePage } from "@/features/timeline/timeline-panel"
import { api } from "@/lib/api"

import {
  CONTACTS_PAGE_SIZE,
  type ContactCompany,
  type ContactDetail,
  type ContactListParams,
  type ContactListResponse,
  type ContactStatus,
  type ContactTimeline,
  type RoleInCompany,
} from "@/features/contacts/types"

/**
 * Cuerpo de `POST /api/contacts` (API.md §Contactos). `first_name` y
 * `last_name` son obligatorios; `full_name` y `email_raw` los deriva el
 * servidor. `deny_unknown_fields` en el backend convierte un typo en `400`.
 */
export type CreateContactInput = {
  first_name: string
  last_name: string
  email: string
  phone?: string
  mobile?: string
  emails_secondary?: string[]
  job_title?: string
  company_id?: string
  role_in_company?: RoleInCompany
  status?: ContactStatus
  linkedin?: string
}

/**
 * `PATCH /api/contacts/:id`: parcial, con `null` para limpiar un opcional
 * (el backend distingue "ausente" de "null").
 */
export type UpdateContactInput = {
  first_name?: string
  last_name?: string
  email?: string | null
  phone?: string | null
  mobile?: string | null
  emails_secondary?: string[]
  notes?: string | null
  job_title?: string | null
  company_id?: string | null
  role_in_company?: RoleInCompany | null
  status?: ContactStatus
  linkedin?: string | null
}

/** Cuántas empresas se piden por página al resolver nombres de la lista. */
const DIRECTORY_PAGE_SIZE = 200
/** Tope de páginas: la lista solo necesita nombres, no un volcado del CRM. */
const DIRECTORY_MAX_PAGES = 3

function contactPath(id: string) {
  return `/api/contacts/${encodeURIComponent(id)}`
}

/**
 * `GET /api/contacts` con los filtros que documenta API.md. Los filtros vacíos
 * se omiten en vez de viajar como `q=`: la API los trata igual, pero la URL del
 * request queda canónica y la clave de caché no se duplica.
 */
export function fetchContacts(params: ContactListParams, signal?: AbortSignal) {
  const entries: Array<[string, string]> = []
  if (params.q) entries.push(["q", params.q])
  if (params.company_id) entries.push(["company_id", params.company_id])
  if (params.status) entries.push(["status", params.status])
  if (params.role_in_company) entries.push(["role_in_company", params.role_in_company])
  if (params.include_archived) entries.push(["include_archived", "true"])
  if (params.cursor) entries.push(["cursor", params.cursor])
  if (params.sort) entries.push(["sort", params.sort])
  entries.push(["limit", String(params.limit ?? CONTACTS_PAGE_SIZE)])

  const query = new URLSearchParams(entries).toString()
  return api.get<ContactListResponse>(`/api/contacts?${query}`, { signal })
}

/** `POST /api/contacts` — responde `201` con la ficha ya normalizada. */
export function createContact(input: CreateContactInput) {
  return api.post<ContactDetail>("/api/contacts", input)
}

/** `GET /api/contacts/:id` — incluye la empresa resumida si tiene `company_id`. */
export function fetchContact(id: string, signal?: AbortSignal) {
  return api
    .get<ContactDetail>(contactPath(id), { signal })
    .then(normalizeContactDetail)
}

/**
 * El backend omite las listas vacías, así que `emails_secondary` y `tags` no
 * vienen siempre. Se normalizan en la frontera: un contacto sin emails
 * secundarios reventaba la ficha entera con `undefined.length`.
 */
function normalizeContactDetail(contact: ContactDetail): ContactDetail {
  return {
    ...contact,
    emails_secondary: contact.emails_secondary ?? [],
    tags: contact.tags ?? [],
    company: contact.company ?? null,
  }
}

/** `PATCH /api/contacts/:id` — parcial; normaliza el email en el servidor. */
export function updateContact(id: string, input: UpdateContactInput) {
  return api.patch<ContactDetail>(contactPath(id), input).then(normalizeContactDetail)
}

/** `DELETE /api/contacts/:id` — borrado lógico; responde la ficha archivada. */
export function archiveContact(id: string) {
  return api.delete<ContactDetail>(contactPath(id))
}

/** `POST /api/contacts/:id/restore` — deshace el borrado lógico. */
export function restoreContact(id: string) {
  return api.post<ContactDetail>(`${contactPath(id)}/restore`)
}

/**
 * `GET /api/contacts/:id/timeline` — descendente y paginada por cursor.
 *
 * `cursor` es el `next_cursor` opaco de la página anterior; sin él, la primera.
 */
export function fetchContactTimeline(
  id: string,
  cursor: string | null = null,
  signal?: AbortSignal
) {
  const query = cursor ? `?${new URLSearchParams({ cursor }).toString()}` : ""
  return api
    .get<ContactTimeline>(`${contactPath(id)}/timeline${query}`, { signal })
    .then(normalizeTimelinePage)
}

type CompanySearchRow = {
  id: string
  name: string
  domain?: string
  relationship?: string
  city?: string
  country?: string
}

type CompanyListPage = {
  items: CompanySearchRow[]
  next_cursor: string | null
  total: number
}

function toCompany(row: CompanySearchRow): ContactCompany {
  return {
    id: row.id,
    name: row.name,
    domain: row.domain,
    relationship: row.relationship,
    city: row.city,
    country: row.country,
  }
}

/**
 * Directorio de empresas para poner nombre a `company_id` en la lista: la fila
 * de contacto solo trae el id, así que se resuelve con una consulta cacheada
 * (pocas páginas) en vez de un `GET` por fila. Devuelve un `Map` id → empresa.
 */
export async function fetchCompanyDirectory(signal?: AbortSignal) {
  const directory = new Map<string, ContactCompany>()
  let cursor: string | undefined

  for (let page = 0; page < DIRECTORY_MAX_PAGES; page += 1) {
    const entries: Array<[string, string]> = [["limit", String(DIRECTORY_PAGE_SIZE)]]
    if (cursor) entries.push(["cursor", cursor])
    const query = new URLSearchParams(entries).toString()
    const data = await api.get<CompanyListPage>(`/api/companies?${query}`, { signal })

    for (const row of data.items) directory.set(row.id, toCompany(row))

    if (!data.next_cursor) break
    cursor = data.next_cursor
  }

  return directory
}

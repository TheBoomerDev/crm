import type { TimelinePage } from "@/features/timeline/timeline-panel"

/**
 * Contrato de contactos (docs/API.md §Contactos, MODELO_DATOS §2).
 *
 * El backend define exactamente tres estados: `active`, `left` y
 * `do_not_contact`. No hay sinónimos: un valor inventado es `400` en
 * `POST/PATCH` y en los filtros, así que el union es cerrado.
 */
export const CONTACT_STATUSES = ["active", "left", "do_not_contact"] as const

export type ContactStatus = (typeof CONTACT_STATUSES)[number]

export const CONTACT_ROLES = [
  "decision_maker",
  "champion",
  "influencer",
  "gatekeeper",
  "user",
  "other",
] as const

export type RoleInCompany = (typeof CONTACT_ROLES)[number]

/** `limit` por defecto de la API para listas (API.md §Convenciones). */
export const CONTACTS_PAGE_SIZE = 50

/**
 * Fila de `GET /api/contacts`: el resumen que sirve la API (`ContactSummary`),
 * con fechas ISO-8601 y sin los campos que solo existen en la ficha.
 *
 * `company_name` / `company_domain` son opcionales a propósito: la lista los
 * trae para pintar la empresa sin pedir el directorio, pero un backend anterior
 * a ese campo sigue siendo válido y la pantalla cae al respaldo.
 */
export type ContactSummary = {
  id: string
  first_name: string
  last_name: string
  full_name: string
  email?: string
  email_raw?: string
  phone?: string
  mobile?: string
  job_title?: string
  company_id?: string
  company_name?: string | null
  company_domain?: string | null
  role_in_company?: RoleInCompany
  is_primary: boolean
  status: ContactStatus
  owner_id?: string
  tags: string[]
  updated_at: string
  created_at: string
  deleted_at: string | null
}

export type ContactListResponse = {
  items: ContactSummary[]
  next_cursor: string | null
  total: number
}

export type ContactListParams = {
  q?: string
  company_id?: string
  status?: ContactStatus
  role_in_company?: RoleInCompany
  include_archived?: boolean
  cursor?: string
  sort?: string
  limit?: number
}

/**
 * Empresa resumida: la que viaja dentro de la ficha (`ContactDetail.company`) y
 * la que se usa para nombrar las filas de la lista. `relationship` se deja como
 * `string` porque es el enum de `companies` y aquí solo se pinta.
 */
export type ContactCompany = {
  id: string
  name: string
  domain?: string
  relationship?: string
  city?: string
  country?: string
}

/** `GET /api/contacts/:id`: el resumen aplanado más la ficha. */
export type ContactDetail = ContactSummary & {
  emails_secondary: string[]
  linkedin?: string
  locale?: string
  notes?: string
  source?: string
  external_ids?: Record<string, string>
  created_by?: string
  updated_by?: string
  company: ContactCompany | null
}

/**
 * `GET /api/contacts/:id/timeline`: misma forma que la timeline de empresas
 * (la resuelve el mismo módulo del backend). El tipo vive en el componente
 * compartido para que las dos fichas pinten exactamente lo mismo.
 */
export type ContactTimeline = TimelinePage

export function isContactStatus(value: string | null | undefined): value is ContactStatus {
  return value != null && (CONTACT_STATUSES as readonly string[]).includes(value)
}

export function isRoleInCompany(value: string | null | undefined): value is RoleInCompany {
  return value != null && (CONTACT_ROLES as readonly string[]).includes(value)
}

/** Tono semántico de cada estado: verde, gris y rojo (UI_UX §7). */
export const CONTACT_STATUS_TONE: Record<ContactStatus, "positive" | "muted" | "danger"> = {
  active: "positive",
  left: "muted",
  do_not_contact: "danger",
}

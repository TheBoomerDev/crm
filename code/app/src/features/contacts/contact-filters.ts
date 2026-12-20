import {
  isContactStatus,
  isRoleInCompany,
  type ContactStatus,
  type RoleInCompany,
} from "@/features/contacts/types"

/**
 * Filtros de `/contacts` en la URL (UI_UX §7): una lista filtrada se puede
 * compartir y recargar sin perder el estado.
 *
 * `company` viaja como id y `company_name` como etiqueta legible: la lista no
 * trae el nombre de la empresa en cada fila, así que el chip lo recuerda desde
 * que se eligió en el buscador.
 */
export type ContactFilters = {
  q: string
  status: ContactStatus | ""
  role: RoleInCompany | ""
  companyId: string
  companyName: string
  sort: string
}

export const EMPTY_CONTACT_FILTERS: ContactFilters = {
  q: "",
  status: "",
  role: "",
  companyId: "",
  companyName: "",
  sort: "-updated_at",
}

const Q = "q"
const STATUS = "status"
const ROLE = "role"
const COMPANY = "company"
const COMPANY_NAME = "company_name"
const SORT = "sort"

/**
 * Los cursores son opacos y solo avanzan: para que "anterior" funcione, la ruta
 * recorrida vive en `?cursors=<base64 json>`, igual que en empresas.
 */
export const CONTACT_CURSORS = "cursors"

export function readContactFilters(params: URLSearchParams): ContactFilters {
  const status = params.get(STATUS)
  const role = params.get(ROLE)
  const companyId = params.get(COMPANY)?.trim() ?? ""

  return {
    q: params.get(Q)?.trim() ?? "",
    status: isContactStatus(status) ? status : "",
    role: isRoleInCompany(role) ? role : "",
    companyId,
    companyName: companyId ? (params.get(COMPANY_NAME)?.trim() ?? "") : "",
    sort: params.get(SORT) ?? "-updated_at",
  }
}

export function countActiveContactFilters(filters: ContactFilters) {
  return [filters.q, filters.status, filters.role, filters.companyId].filter(Boolean).length
}

/** Escribe los filtros y reinicia la paginación: un filtro nuevo es página 1. */
export function applyContactFilters(
  params: URLSearchParams,
  filters: ContactFilters,
  cursors: string[] = []
): URLSearchParams {
  const next = new URLSearchParams(params)

  for (const key of [Q, STATUS, ROLE, COMPANY, COMPANY_NAME, SORT]) next.delete(key)
  if (filters.q) next.set(Q, filters.q)
  if (filters.status) next.set(STATUS, filters.status)
  if (filters.role) next.set(ROLE, filters.role)
  if (filters.companyId) {
    next.set(COMPANY, filters.companyId)
    if (filters.companyName) next.set(COMPANY_NAME, filters.companyName)
  }
  if (filters.sort && filters.sort !== "-updated_at") next.set(SORT, filters.sort)

  next.delete(CONTACT_CURSORS)
  const encoded = encodeContactCursors(cursors)
  if (encoded) next.set(CONTACT_CURSORS, encoded)

  return next
}

export function encodeContactCursors(cursors: string[]): string | null {
  if (cursors.length === 0) return null
  try {
    return btoa(encodeURIComponent(JSON.stringify(cursors)))
  } catch {
    return null
  }
}

export function decodeContactCursors(raw: string | null): string[] {
  if (!raw) return []
  try {
    const parsed: unknown = JSON.parse(decodeURIComponent(atob(raw)))
    if (!Array.isArray(parsed)) return []
    return parsed.filter((value): value is string => typeof value === "string" && value.length > 0)
  } catch {
    return []
  }
}

export function readContactCursors(params: URLSearchParams): string[] {
  return decodeContactCursors(params.get(CONTACT_CURSORS))
}

/** El cursor que se envía a la API: el último recorrido, o `undefined` en la 1. */
export function currentContactCursor(cursors: string[]): string | undefined {
  return cursors.length > 0 ? cursors[cursors.length - 1] : undefined
}

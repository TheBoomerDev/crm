import type { CompanySummary } from "@/features/companies/types"
import type { TimelinePage } from "@/features/timeline/timeline-panel"

/**
 * Ficha 360 (`GET /api/companies/:id`, docs/API.md §Empresas).
 *
 * El detalle es la fila de lista más los campos que solo tienen sentido en la
 * ficha, los contadores derivados y la próxima acción. `next_action` viaja como
 * `null` mientras el dominio de actividades no exista: la UI lo trata como
 * "sin seguimiento", nunca como si hubiera una acción invisible.
 */
export type CompanyCounts = {
  contacts: number
  deals: number
  open_deals: number
  open_tasks: number
}

/**
 * Forma laxa a propósito: el backend lo declara como `serde_json::Value` y
 * todavía no hay contrato de actividades (F4). Solo se leen las claves que la
 * UI sabe pintar; si mañana llegan más, no rompen la ficha.
 */
export type CompanyNextAction = {
  id?: string
  title?: string
  due_at?: string
  kind?: string
  priority?: string
  type?: string
}

export type CompanyDetail = CompanySummary & {
  website?: string
  size?: string
  address?: string
  postal_code?: string
  phone?: string
  source?: string
  notes?: string
  external_ids?: Record<string, string>
  merged_into?: string | null
  created_by?: string
  updated_by?: string
  counts: CompanyCounts
  next_action: CompanyNextAction | null
}

/** Fila de `GET /api/contacts?company_id=<id>` (API.md §Contactos). */
export type CompanyContact = {
  id: string
  first_name: string
  last_name: string
  full_name: string
  email?: string
  job_title?: string
  role_in_company?: string
  is_primary?: boolean
  status?: string
}

export type CompanyContactsResponse = {
  items: CompanyContact[]
  next_cursor: string | null
  total: number
}

/**
 * `GET /api/companies/:id/timeline`: la forma la fija el dominio de actividades
 * (interacciones y acciones de la empresa). Los tipos viven en el componente
 * compartido para que la ficha de contacto pinte exactamente lo mismo.
 */
export type CompanyTimeline = TimelinePage

export type MergeMoved = {
  contacts: number
  activities: number
  deals: number
}

export type MergeResult = {
  winner_id: string
  loser_id: string
  moved: MergeMoved
  already_merged: boolean
  winner: CompanyDetail
}

/** UUID v7 como el que genera Mongo: basta para distinguir id de dominio. */
export function looksLikeCompanyId(value: string) {
  return /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(
    value.trim()
  )
}

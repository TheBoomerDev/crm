import { api } from "@/lib/api"

import type {
  BusinessLineList,
  CreateDealInput,
  DealDetail,
  DealSummary,
  PipelineResponse,
  UpdateDealInput,
} from "@/features/deals/types"

/**
 * Cliente del pipeline (docs/API.md §Oportunidades y pipeline).
 *
 * Todos los verbos devuelven exactamente lo que la API documenta: el tablero
 * recibe columnas ya sumadas, el alta y el `PATCH` devuelven la fila
 * `DealSummary` y la ficha añade actividades e historial. No se inventan
 * envoltorios ni se piden endpoints que no existan.
 */

const PIPELINE_PATH = "/api/pipeline"
const DEALS_PATH = "/api/deals"
const BUSINESS_LINES_PATH = "/api/business-lines"

function dealPath(id: string) {
  return `${DEALS_PATH}/${encodeURIComponent(id)}`
}

export type PipelineFilters = {
  business_line_id?: string
  owner_id?: string
}

/**
 * `GET /api/pipeline` — `?business_line_id=&owner_id=` opcionales. Los filtros
 * vacíos se omiten del query string: el servidor los trata como «sin filtro»,
 * pero la URL y la clave de caché quedan canónicas.
 */
export function fetchPipeline(filters: PipelineFilters = {}, signal?: AbortSignal) {
  const entries: Array<[string, string]> = []
  if (filters.business_line_id) entries.push(["business_line_id", filters.business_line_id])
  if (filters.owner_id) entries.push(["owner_id", filters.owner_id])

  const query = new URLSearchParams(entries).toString()
  return api.get<PipelineResponse>(`${PIPELINE_PATH}${query ? `?${query}` : ""}`, { signal })
}

/** `GET /api/deals/:id` — `{deal, activities, stage_history}`. */
export function fetchDeal(id: string, signal?: AbortSignal) {
  return api.get<DealDetail>(dealPath(id), { signal })
}

/** `POST /api/deals` — `title`, `company_id` y `business_line_id` obligatorios. */
export function createDeal(input: CreateDealInput) {
  return api.post<DealSummary>(DEALS_PATH, input)
}

/**
 * `PATCH /api/deals/:id` — parcial. Cambiar a `lost` exige `lost_reason`; el
 * backend responde `422 rule_violation` si falta o viene en blanco.
 */
export function updateDeal(id: string, input: UpdateDealInput) {
  return api.patch<DealSummary>(dealPath(id), input)
}

/** `GET /api/business-lines` — catálogo vivo (`{items, total}`). */
export function fetchBusinessLines(signal?: AbortSignal) {
  return api.get<BusinessLineList>(BUSINESS_LINES_PATH, { signal })
}

/**
 * Contrato del pipeline (docs/API.md §Oportunidades y pipeline, F5).
 *
 * `GET /api/pipeline` devuelve las seis columnas ya calculadas por el backend:
 * `count` y `value_by_currency` son la verdad de la suma (no se recalcula en el
 * cliente, salvo en la vista optimista de un movimiento), e `items` trae la
 * fila `DealSummary` que pinta la tarjeta. Aquí no hay un tipo «a medias»: el
 * mismo `DealSummary` es la fila del tablero y el `deal` de la ficha.
 *
 * Reglas del dominio que la UI no puede inventarse (MODELO_DATOS §4):
 * - `value` viaja como **string decimal** (`"14500.00"`) para no perder
 *   céntimos; nunca se convierte a `number` para enviarlo.
 * - `lost_reason` es obligatorio al entrar en `lost` y `closed_at` lo fija el
 *   backend al cerrar (`won`/`lost`), no el formulario.
 */

import type { ActivitySummary } from "@/features/activities/types"

export const DEAL_STAGES = [
  "new",
  "contacted",
  "qualified",
  "proposal",
  "won",
  "lost",
] as const

export type DealStage = (typeof DEAL_STAGES)[number]

/**
 * Orden de recorrido del tablero. `lost` queda al final y **no** forma parte
 * del avance por teclado (Alt+←/→): una oportunidad no «avanza» a perdida.
 */
export const ACTIVE_DEAL_STAGES = [
  "new",
  "contacted",
  "qualified",
  "proposal",
  "won",
] as const

/** Monedas ofrecidas en el alta; el contrato acepta cualquier ISO-4217. */
export const DEAL_CURRENCIES = ["EUR", "USD", "GBP", "CHF"] as const
export type DealCurrency = (typeof DEAL_CURRENCIES)[number]

export function isDealStage(value: string | null | undefined): value is DealStage {
  return value != null && (DEAL_STAGES as readonly string[]).includes(value)
}

/** Empresa y línea que la fila trae resueltas (nunca el documento crudo). */
export type DealCompanyRef = { id: string; name: string }

export type DealBusinessLineRef = {
  id: string
  name: string
  /** Hex (`#0ea5e9`) con el que se pinta el punto de la línea. */
  color: string
}

export type DealNextActionRef = {
  id: string
  title: string
  /** ISO-8601 UTC; puede faltar si la tarea no tiene vencimiento. */
  due_at: string | null
}

/**
 * Fila de `GET /api/pipeline` y `deal` de `GET /api/deals/:id`.
 *
 * Los campos opcionales del documento llegan como `null` (no se omiten) en la
 * proyección del backend; se modelan así para que la UI tenga que decidir qué
 * pinta cuando faltan, en vez de romper con `undefined`.
 */
export type DealSummary = {
  id: string
  title: string
  company_id: string
  business_line_id: string
  stage: DealStage
  /** String decimal (`"14500.00"`); `null` si la oportunidad no tiene importe. */
  value: string | null
  currency: string
  probability: number | null
  /** Fecha civil `YYYY-MM-DD`, no un instante. */
  expected_close_date: string | null
  owner_id: string | null
  primary_contact_id: string | null
  source: string | null
  lost_reason: string | null
  closed_at: string | null
  notes: string | null
  created_at: string
  updated_at: string
  /**
   * Referencias resueltas por `GET /api/pipeline`. La ficha
   * (`GET /api/deals/:id`) devuelve solo el `DealSummary` del documento, así
   * que pueden faltar; la UI no debe asumir que vienen.
   */
  company?: DealCompanyRef | null
  business_line?: DealBusinessLineRef | null
  /** Última acción abierta del deal; `null`/ausente si no hay ninguna. */
  next_action?: DealNextActionRef | null
}

export type PipelineColumn = {
  stage: DealStage
  count: number
  /** `{ EUR: "14500.00", USD: "2000.00" }` — strings, nunca floats. */
  value_by_currency: Record<string, string>
  items: DealSummary[]
}

export type PipelineResponse = {
  columns: PipelineColumn[]
}

/** Evento de `events` que el backend usa para el historial de etapas. */
export type DealStageEvent = {
  id: string
  action: string
  from: string | null
  to: string | null
  actor_id: string | null
  actor_kind: string
  meta?: unknown
  at: string
}

export type DealDetail = {
  deal: DealSummary
  activities: ActivitySummary[]
  stage_history: DealStageEvent[]
}

/** Cuerpo de `POST /api/deals` (solo los tres primeros son obligatorios). */
export type CreateDealInput = {
  title: string
  company_id: string
  business_line_id: string
  stage?: DealStage
  /** String decimal: el backend lo guarda en Decimal128. */
  value?: string
  currency?: string
  probability?: number
  expected_close_date?: string
  owner_id?: string
  primary_contact_id?: string
  source?: string
  notes?: string
}

/**
 * Cuerpo de `PATCH /api/deals/:id`. Cambiar `stage` a `lost` exige
 * `lost_reason`; el backend responde `422 rule_violation` si falta. No se
 * envía `closed_at`: lo fija el servidor.
 */
export type UpdateDealInput = {
  title?: string
  stage?: DealStage
  value?: string | null
  currency?: string
  probability?: number | null
  expected_close_date?: string | null
  owner_id?: string | null
  primary_contact_id?: string | null
  source?: string | null
  notes?: string | null
  lost_reason?: string
}

/** Línea de negocio (`GET /api/business-lines` → `{items, total}`, F5). */
export type BusinessLine = {
  id: string
  name: string
  slug: string
  color: string
  position: number
  active: boolean
  description?: string
  created_at: string
  updated_at: string
  deleted_at: string | null
}

export type BusinessLineList = {
  items: BusinessLine[]
  total: number
}

export const PIPELINE_QUERY_KEY = ["pipeline"] as const
export const DEAL_QUERY_ROOT = "deal"
export const BUSINESS_LINES_QUERY_KEY = ["business-lines"] as const

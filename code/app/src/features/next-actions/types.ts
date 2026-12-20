/**
 * Contrato de `GET /api/next-actions` (docs/API.md §Calendario y próximas
 * acciones). El endpoint devuelve una fila por acción abierta, ya ordenada por
 * `due_at` con la prioridad como desempate, y añade lo que la lista necesita
 * para pintarse sin un segundo request: empresa, primer contacto, días de
 * retraso y el `bucket` de urgencia.
 *
 * Los enums viajan como tuplas para poder recorrerlos (orden de las secciones,
 * textos localizados) sin repetir la lista en cada componente.
 */

/** Orden de las secciones en pantalla (UI_UX §4). */
export const NEXT_ACTION_BUCKETS = [
  "overdue",
  "today",
  "tomorrow",
  "this_week",
  "later",
] as const
export type NextActionBucket = (typeof NEXT_ACTION_BUCKETS)[number]

export const NEXT_ACTION_PRIORITIES = ["low", "normal", "high"] as const
export type NextActionPriority = (typeof NEXT_ACTION_PRIORITIES)[number]

export const NEXT_ACTION_TYPES = [
  "call",
  "email",
  "meeting",
  "visit",
  "whatsapp",
  "note",
  "other",
] as const
export type NextActionType = (typeof NEXT_ACTION_TYPES)[number]

export const NEXT_ACTION_STATUSES = ["open", "done", "cancelled"] as const
export type NextActionStatus = (typeof NEXT_ACTION_STATUSES)[number]

/** Empresa resumida tal y como la manda el endpoint: `{id, name}`. */
export type NextActionCompany = {
  id: string
  name: string
}

/** Primer contacto de la acción: `{id, full_name}`. */
export type NextActionContact = {
  id: string
  full_name: string
}

/**
 * Una fila de la lista. `due_at` es ISO-8601 UTC: es la única fuente para la
 * fecha y la hora que se pintan (en hora local) y para reprogramar.
 */
export type NextAction = {
  id: string
  kind: "task" | "interaction"
  type: NextActionType
  title: string
  due_at: string
  status: NextActionStatus
  priority: NextActionPriority
  /** `null` si la acción no tiene empresa o la empresa está archivada. */
  company: NextActionCompany | null
  /** `null` si la acción no tiene contacto asignado. */
  contact: NextActionContact | null
  /** Días completos de retraso contra el día UTC de hoy; `0` si no vence. */
  overdue_days: number
  bucket: NextActionBucket
}

export type NextActionList = NextAction[]

/** Prefijo de la clave de caché: una sola familia para todas las ventanas. */
export const NEXT_ACTIONS_QUERY_ROOT = "next-actions"

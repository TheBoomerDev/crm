/**
 * Contrato del agregado `activities` (docs/API.md §Actividades).
 *
 * Es el espejo de `features/calendar/types.ts`, que solo modela lo que necesita
 * la rejilla (`/api/calendar`). Aquí viven los enums completos del documento y
 * los cuerpos de `POST` / `PATCH`: los tuplas se declaran `as const` para poder
 * recorrerlas al construir los `<select>` sin repetir la lista en cada
 * componente, y para que un valor fuera del contrato no compile.
 *
 * Dos reglas del backend que la UI no puede inventarse:
 *
 * - `kind` **no** se edita (`PATCH` lo rechaza con `400`): para cambiar de
 *   naturaleza se cancela la actividad y se crea otra.
 * - Una interacción exige `occurred_at` y prohíbe `due_at`; una tarea al revés.
 *   El formulario lo valida antes de enviar y el servidor lo repite con `422
 *   rule_violation`.
 */

export const ACTIVITY_KINDS = ["interaction", "task"] as const
export type ActivityKind = (typeof ACTIVITY_KINDS)[number]

export const ACTIVITY_TYPES = [
  "call",
  "email",
  "meeting",
  "visit",
  "whatsapp",
  "note",
  "other",
] as const
export type ActivityType = (typeof ACTIVITY_TYPES)[number]

export const ACTIVITY_STATUSES = ["open", "done", "cancelled"] as const
export type ActivityStatus = (typeof ACTIVITY_STATUSES)[number]

export const ACTIVITY_PRIORITIES = ["low", "normal", "high"] as const
export type ActivityPriority = (typeof ACTIVITY_PRIORITIES)[number]

export const INTERACTION_OUTCOMES = [
  "positive",
  "neutral",
  "negative",
  "no_answer",
] as const
export type InteractionOutcome = (typeof INTERACTION_OUTCOMES)[number]

/**
 * Fila de `GET /api/activities` (y respuesta de `create`, `patch`, `complete`…).
 * Los campos opcionales son los que el backend omite cuando están vacíos
 * (`skip_serializing_if`); `occurred_at`, `due_at`, `completed_at` y
 * `deleted_at` viajan siempre, con `null` cuando no aplican.
 */
export type ActivitySummary = {
  id: string
  kind: ActivityKind
  type: ActivityType
  title: string
  summary?: string
  status: ActivityStatus
  priority: ActivityPriority
  outcome?: InteractionOutcome
  occurred_at: string | null
  due_at: string | null
  company_id?: string
  contact_ids: string[]
  deal_id?: string
  owner_id?: string
  rescheduled_count: number
  completed_at: string | null
  updated_at: string
  created_at: string
  deleted_at: string | null
}

/** Empresa viva de la ficha; `null` si no hay o está archivada. */
export type ActivityCompanyRef = {
  id: string
  name: string
  domain?: string | null
}

/** Contacto vivo de la ficha; los archivados no viajan. */
export type ActivityContactRef = {
  id: string
  full_name: string
  email?: string | null
  company_id?: string | null
}

/**
 * Evento de auditoría de la ficha (`events`, últimos 20, más reciente primero).
 * `action` es una cadena abierta a propósito: el backend añade acciones nuevas
 * sin romper a los clientes viejos.
 */
export type ActivityEvent = {
  id: string
  action: string
  from: string | null
  to: string | null
  actor_id: string | null
  actor_kind: string
  meta?: unknown
  at: string
}

/**
 * `GET /api/activities/:id`: el resumen aplanado más lo que solo tiene sentido
 * en el detalle (duración, enlaces, motivo de cancelación) y las referencias
 * resueltas. El formulario de edición se precarga de aquí porque la fila de la
 * lista no trae ni contactos ni resumen completo.
 */
export type ActivityDetail = ActivitySummary & {
  business_line_id?: string
  duration_min?: number
  links: ActivityLink[]
  remind_at?: string
  previous_due_at?: string
  completion_outcome?: string
  cancellation_reason?: string
  created_by?: string
  updated_by?: string
  external_ids?: Record<string, string>
  company: ActivityCompanyRef | null
  contacts: ActivityContactRef[]
  events: ActivityEvent[]
}

export type ActivityLink = { label: string; url: string }

/** Cuerpo de `POST /api/activities` (campos desconocidos → `400`). */
export type CreateActivityInput = {
  kind: ActivityKind
  type: ActivityType
  title: string
  summary?: string
  outcome?: InteractionOutcome
  /** Obligatorio en interacciones; prohibido en tareas. */
  occurred_at?: string
  /** Obligatorio en tareas; prohibido en interacciones. */
  due_at?: string
  priority?: ActivityPriority
  company_id?: string
  contact_ids?: string[]
  deal_id?: string
  duration_min?: number
  remind_at?: string
  /** Lo acepta el backend (`CreateActivity.owner_id`); por defecto sin dueño. */
  owner_id?: string
  /** Enlaces externos (`LinkInput`: `label` + `url`). */
  links?: ActivityLink[]
}

/**
 * Cuerpo de `PATCH /api/activities/:id`: parcial y con `null` para **limpiar**
 * (el backend distingue «ausente» de «null»). `kind` no aparece: no se edita.
 */
export type UpdateActivityInput = {
  type?: ActivityType
  status?: ActivityStatus
  title?: string
  summary?: string | null
  outcome?: InteractionOutcome | null
  occurred_at?: string | null
  due_at?: string | null
  priority?: ActivityPriority
  company_id?: string | null
  contact_ids?: string[]
  duration_min?: number | null
  remind_at?: string | null
  owner_id?: string | null
  /** Se reemplaza la lista entera: el backend no hace merge de enlaces. */
  links?: ActivityLink[]
}

/** `POST /:id/complete` — el campo es `outcome`, no `completion_outcome`. */
export type CompleteActivityInput = {
  outcome?: string
  next_action?: {
    title: string
    type: ActivityType
    due_at: string
    summary?: string
    priority?: ActivityPriority
  }
}

/** `POST /:id/complete` responde `{activity, next}`; `next` es `null` sin cadena. */
export type CompletedActivity = {
  activity: ActivitySummary
  next: ActivitySummary | null
}

/** `POST /:id/reschedule`; `reason` va al `meta` del evento, no al documento. */
export type RescheduleActivityInput = {
  due_at: string
  reason?: string
}

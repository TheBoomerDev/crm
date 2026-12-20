/**
 * Contrato temporal de la importación desde Twenty (docs/IMPORTACION.md §4).
 *
 * El backend todavía no expone estas rutas: los tipos reflejan el contrato
 * acordado —`GET /api/imports/twenty/status`, `POST /api/imports/twenty/preview`,
 * `POST /api/imports/twenty/run` y `GET /api/imports/jobs/:id`— y el informe de
 * `import_jobs` (`code/api/src/domain/imports/model.rs`). No se inventa ningún
 * campo que no esté en ese modelo: si el servidor tarda en añadir uno, la UI lo
 * pinta como ausente en vez de romperse, por eso los opcionales lo son de
 * verdad.
 */

/** Entidades importables. En Twenty, `contacts` son `people`. */
export const IMPORT_ENTITIES = ["companies", "contacts", "deals"] as const
export type ImportEntity = (typeof IMPORT_ENTITIES)[number]

/** Políticas de conflicto (docs/IMPORTACION.md §2). `skip` por defecto. */
export const IMPORT_POLICIES = ["skip", "update_empty", "overwrite"] as const
export type ImportPolicy = (typeof IMPORT_POLICIES)[number]

export const IMPORT_JOB_STATUSES = ["running", "completed", "failed"] as const
export type ImportJobStatus = (typeof IMPORT_JOB_STATUSES)[number]

/** Contadores del job; `total` lo calcula el cliente para no fiarse del orden. */
export type ImportStats = {
  created: number
  updated: number
  skipped: number
  failed: number
}

/** Una fila que no entró, con el motivo ya saneado por el servidor. */
export type ImportIssue = {
  entity: string
  external_id?: string | null
  code: string
  message: string
}

/** Documento `import_jobs` tal y como lo serializa la API (`_id` → `id`). */
export type ImportJob = {
  id: string
  source: string
  status: ImportJobStatus
  dry_run: boolean
  entities: string[]
  policy: ImportPolicy
  stats: ImportStats
  issues: ImportIssue[]
  created_ids?: string[]
  base_url: string
  limit_per_entity?: number | null
  started_at: string
  finished_at?: string | null
  created_by: string
  error?: string | null
}

/**
 * `GET /api/imports/twenty/status`. Todo es opcional a propósito: un backend a
 * medio desplegar puede contestar solo `{configured:false}` y la tarjeta debe
 * seguir explicando el estado sin lanzar un TypeError.
 */
export type TwentyStatus = {
  configured?: boolean
  connected?: boolean
  base_url?: string | null
  error?: string | null
  last_job?: ImportJobSummary | null
}

/** Resumen de un job para la tarjeta de estado (no se piden ids ni issues). */
export type ImportJobSummary = {
  id: string
  status: ImportJobStatus
  dry_run?: boolean
  started_at?: string | null
  finished_at?: string | null
  stats?: Partial<ImportStats> | null
}

/** Cuerpo compartido por `preview` y `run` (mismo contrato, distinto efecto). */
export type TwentyImportRequest = {
  entities: ImportEntity[]
  policy: ImportPolicy
  limit_per_entity?: number
}

export function isImportEntity(value: unknown): value is ImportEntity {
  return typeof value === "string" && (IMPORT_ENTITIES as readonly string[]).includes(value)
}

export function isImportPolicy(value: unknown): value is ImportPolicy {
  return typeof value === "string" && (IMPORT_POLICIES as readonly string[]).includes(value)
}

export function isImportJobStatus(value: unknown): value is ImportJobStatus {
  return typeof value === "string" && (IMPORT_JOB_STATUSES as readonly string[]).includes(value)
}

/** Suma de contadores; el informe nunca debe mostrar un total inventado. */
export function statsTotal(stats: ImportStats | null | undefined): number {
  if (!stats) return 0
  return (stats.created ?? 0) + (stats.updated ?? 0) + (stats.skipped ?? 0) + (stats.failed ?? 0)
}

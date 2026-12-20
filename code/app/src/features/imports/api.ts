import { api } from "@/lib/api"

import type {
  ImportEntity,
  ImportJob,
  ImportPolicy,
  TwentyImportRequest,
  TwentyStatus,
} from "@/features/imports/types"

/**
 * Cliente de la importación desde Twenty (docs/IMPORTACION.md §4).
 *
 * Solo se usan las cuatro rutas acordadas con backend:
 *
 *   GET  /api/imports/twenty/status        → `TwentyStatus`
 *   POST /api/imports/twenty/preview       → `ImportJob` (`dry_run: true`)
 *   POST /api/imports/twenty/run           → `ImportJob`
 *   GET  /api/imports/jobs/:id             → `ImportJob`
 *
 * El token de Twenty no viaja desde el navegador: vive en la configuración del
 * servidor. Esta pantalla nunca pide credenciales ni las guarda.
 */

const STATUS_PATH = "/api/imports/twenty/status"
const PREVIEW_PATH = "/api/imports/twenty/preview"
const RUN_PATH = "/api/imports/twenty/run"

function jobPath(id: string) {
  return `/api/imports/jobs/${encodeURIComponent(id)}`
}

/**
 * Cuerpo canónico. `limit_per_entity` se omite cuando no hay tope: mandar
 * `null` o `0` haría que el lector se detuviera en la primera fila, y el
 * contrato dice «_?number_ opcional», así que la ausencia significa «todas».
 * Las entidades viajan en el orden declarado (`companies`, `contacts`, `deals`)
 * para que la petición sea comparable entre dos ejecuciones y en los tests.
 */
export function buildImportRequest(input: {
  entities: readonly ImportEntity[]
  policy: ImportPolicy
  limit?: number | null
}): TwentyImportRequest {
  const ordered: ImportEntity[] = []
  for (const entity of ["companies", "contacts", "deals"] as const) {
    if (input.entities.includes(entity)) ordered.push(entity)
  }

  const body: TwentyImportRequest = { entities: ordered, policy: input.policy }
  if (typeof input.limit === "number" && Number.isFinite(input.limit) && input.limit > 0) {
    body.limit_per_entity = Math.trunc(input.limit)
  }
  return body
}

/** `GET /api/imports/twenty/status` — credenciales, host y último job. */
export function fetchTwentyStatus(signal?: AbortSignal) {
  return api.get<TwentyStatus>(STATUS_PATH, { signal })
}

/** `POST /api/imports/twenty/preview` — mismo cuerpo que `run`, no escribe. */
export function previewTwentyImport(body: TwentyImportRequest) {
  return api.post<ImportJob>(PREVIEW_PATH, body)
}

/** `POST /api/imports/twenty/run` — escribe según la política elegida. */
export function runTwentyImport(body: TwentyImportRequest) {
  return api.post<ImportJob>(RUN_PATH, body)
}

/** `GET /api/imports/jobs/:id` — el job mientras corre y cuando termina. */
export function fetchImportJob(id: string, signal?: AbortSignal) {
  return api.get<ImportJob>(jobPath(id), { signal })
}

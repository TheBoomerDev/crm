import { sortNextActions } from "@/features/next-actions/dates"
import {
  NEXT_ACTION_BUCKETS,
  type NextAction,
  type NextActionBucket,
} from "@/features/next-actions/types"

/**
 * Agrupación de las próximas acciones por sección de urgencia (UI_UX §4).
 *
 * El `bucket` viene del servidor: aquí no se reinterpreta la fecha, solo se
 * reparte en el orden canónico y se ordena dentro de cada sección. Las
 * secciones vacías no se devuelven, así que la pantalla no pinta cabeceras
 * huérfanas.
 */

export type NextActionGroup = {
  bucket: NextActionBucket
  actions: NextAction[]
}

export function groupNextActions(actions: NextAction[]): NextActionGroup[] {
  const byBucket = new Map<NextActionBucket, NextAction[]>()
  for (const bucket of NEXT_ACTION_BUCKETS) byBucket.set(bucket, [])

  for (const action of actions) {
    const bucket = byBucket.get(action.bucket)
    if (!bucket) continue
    bucket.push(action)
  }

  return NEXT_ACTION_BUCKETS.flatMap((bucket) => {
    const rows = byBucket.get(bucket) ?? []
    return rows.length === 0
      ? []
      : [{ bucket, actions: sortNextActions(rows) }]
  })
}

/** Contadores por sección, incluidos los ceros (cabecera de `/next`). */
export function countBuckets(actions: NextAction[]): Record<NextActionBucket, number> {
  const counts = {
    overdue: 0,
    today: 0,
    tomorrow: 0,
    this_week: 0,
    later: 0,
  } satisfies Record<NextActionBucket, number>

  for (const action of actions) counts[action.bucket] += 1
  return counts
}

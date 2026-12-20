/**
 * Reglas puras del formulario de importación, separadas del componente para
 * poder probarlas sin montar React y para que la URL y el cuerpo de la petición
 * se puedan razonar sin leer JSX.
 */

/** Tope máximo por entidad. Coincide con el del lector de Twenty (12 000 filas). */
export const MAX_LIMIT_PER_ENTITY = 10_000

export type LimitState = { value: number | null; valid: boolean }

/**
 * `""` significa «todas» y se omite del cuerpo. Un valor no entero, `0` o por
 * encima del tope se marca inválido en vez de recortarse en silencio: recortar
 * un `1000000` a 10 000 haría una importación distinta de la pedida.
 */
export function parseLimit(raw: string): LimitState {
  const trimmed = raw.trim()
  if (!trimmed) return { value: null, valid: true }
  if (!/^\d+$/.test(trimmed)) return { value: null, valid: false }

  const value = Number(trimmed)
  if (!Number.isFinite(value) || value < 1 || value > MAX_LIMIT_PER_ENTITY) {
    return { value: null, valid: false }
  }
  return { value, valid: true }
}

/**
 * Host sin esquema ni ruta: la pantalla no necesita enseñar la URL interna
 * completa del Twenty self-hosted, solo lo justo para reconocerlo.
 */
export function hostFromUrl(raw: string | null | undefined): string | null {
  if (!raw) return null
  const trimmed = raw.trim()
  if (!trimmed) return null
  try {
    return new URL(trimmed).host || null
  } catch {
    const withoutScheme = trimmed.replace(/^[a-z]+:\/\//i, "")
    const host = withoutScheme.split("/")[0]
    return host || null
  }
}

const DAY_MS = 24 * 60 * 60 * 1000

/** `true` si el ISO cae en las últimas 24 h (aviso de reimportación del plan). */
export function isRecent(iso: string | null | undefined, now: number = Date.now()): boolean {
  if (!iso) return false
  const time = Date.parse(iso)
  if (Number.isNaN(time)) return false
  return now - time < DAY_MS && time <= now
}

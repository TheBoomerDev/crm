import { ApiError } from "@/lib/api"

/**
 * Mensaje de una mutación de usuarios.
 *
 * Regla de negocio (`422 rule_violation`, p. ej. tocar al último admin),
 * duplicado (`409`) y validación (`400`) se muestran **con el texto del
 * servidor**: es el único sitio que conoce la causa exacta. Un `403` se
 * traduce a "no tienes permiso" porque el backend no explica qué rol falta.
 */
export function apiErrorMessage(
  error: unknown,
  options: { fallback: string; forbidden: string }
) {
  if (error instanceof ApiError) {
    if (error.status === 422 || error.status === 409 || error.status === 400) {
      return error.message || options.fallback
    }
    if (error.status === 403) return options.forbidden
  }
  return options.fallback
}

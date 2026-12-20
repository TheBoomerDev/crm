import * as React from "react"
import { useSearchParams } from "react-router-dom"

/**
 * `?activity=<id>` — el detalle de una acción vive en la **URL**.
 *
 * Mandar el detalle a la URL (en vez de a un `useState`) cuesta un parámetro y
 * devuelve dos cosas que el estado local no puede dar: el enlace se comparte
 * (y se abre en otra pestaña) y recargar en frío vuelve a abrir la misma ficha.
 * El parámetro se monta sobre la ruta actual, así que funciona igual en `/`
 * (`/?month=2026-11&activity=…`) que en `/next` (`/next?horizon=30&activity=…`)
 * sin inventar una ruta nueva ni tocar el router.
 *
 * Abrir empuja una entrada al historial (es una navegación de verdad: el botón
 * «atrás» vuelve a la lista); cerrar la **reemplaza**, para que cerrar el
 * diálogo no deje una parada muerta en el historial.
 */
export const ACTIVITY_PARAM = "activity"

/** Enlace a la ruta actual con el detalle de `id` abierto. */
export function activityHref(search: string, id: string) {
  const params = new URLSearchParams(search)
  params.set(ACTIVITY_PARAM, id)
  return `?${params.toString()}`
}

export type ActivityParam = {
  /** Id abierto, o `null` si la URL no pide ningún detalle. */
  activityId: string | null
  openActivity: (id: string) => void
  closeActivity: () => void
}

export function useActivityParam(): ActivityParam {
  const [searchParams, setSearchParams] = useSearchParams()
  const activityId = searchParams.get(ACTIVITY_PARAM)

  const openActivity = React.useCallback(
    (id: string) => {
      setSearchParams(
        (current) => {
          const next = new URLSearchParams(current)
          next.set(ACTIVITY_PARAM, id)
          return next
        },
        { replace: false }
      )
    },
    [setSearchParams]
  )

  const closeActivity = React.useCallback(() => {
    setSearchParams(
      (current) => {
        const next = new URLSearchParams(current)
        next.delete(ACTIVITY_PARAM)
        return next
      },
      { replace: true }
    )
  }, [setSearchParams])

  return { activityId, openActivity, closeActivity }
}

import { useIsFetching } from "@tanstack/react-query"

import { useDeferredPending } from "@/lib/pending"
import { cn } from "@/lib/utils"

/**
 * Barra fina en el borde superior mientras hay peticiones en vuelo
 * (docs/UI_UX §12).
 *
 * Para qué: refrescar una lista no debe vaciar la pantalla ni tapar los datos
 * con un spinner. La barra dice «estoy pidiendo» sin mover nada de sitio; el
 * `PageHeader` sigue teniendo su icono de refresco con estado propio, y el
 * esqueleto sólo aparece en la primera carga.
 *
 * Reglas que cumple:
 * - Aparece a los 150 ms y dura al menos 300 ms (`useDeferredPending`), así que
 *   un refetch instantáneo no produce un destello.
 * - Sólo anima `transform` (`scaleX`) y `opacity`: va en el compositor.
 * - Es decorativa (`aria-hidden`): el estado real se anuncia en `aria-busy` de
 *   los controles que lo provocan.
 */
export function RefreshBar() {
  const fetching = useIsFetching()
  const active = useDeferredPending(fetching > 0, { delay: 150, minVisible: 300 })

  return (
    <div className="pointer-events-none fixed inset-x-0 top-0 z-50 h-0.5" aria-hidden="true">
      <div
        className={cn(
          "h-full origin-left bg-primary transition-opacity duration-150",
          active ? "animate-refresh-bar opacity-100" : "opacity-0"
        )}
      />
    </div>
  )
}

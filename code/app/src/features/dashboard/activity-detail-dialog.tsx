import * as React from "react"

import { ActivityDialog } from "@/features/activities/activity-dialog"
import { useActivityParam } from "@/features/dashboard/activity-param"

/**
 * Diálogo de detalle/edición montado **sobre la URL** (`?activity=<id>`).
 *
 * Se monta una sola vez por pantalla —la página que posee la ruta— y se
 * alimenta del parámetro: cualquier superficie que escriba `?activity=` abre
 * esta misma ficha (la celda del calendario, la agenda, el panel del día o la
 * lista de próximas acciones), y un enlace pegado en otra pestaña también.
 *
 * Si el id no existe el `GET /api/activities/:id` responde `404`; el diálogo
 * existente ya pinta `activities:errors.detailFailed` dentro de sí mismo, así
 * que un enlace roto se ve como un error explicado y no como una pantalla en
 * blanco. Aquí no se valida el id: duplicar esa regla solo añadiría un estado
 * de error distinto al del diálogo.
 */
export function ActivityDetailDialog() {
  const { activityId, closeActivity } = useActivityParam()

  const handleOpenChange = React.useCallback(
    (next: boolean) => {
      if (!next) closeActivity()
    },
    [closeActivity]
  )

  return (
    <ActivityDialog
      open={activityId !== null}
      activityId={activityId}
      onOpenChange={handleOpenChange}
    />
  )
}

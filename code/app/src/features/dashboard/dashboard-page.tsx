import { PlusIcon } from "lucide-react"
import { useCallback, useState } from "react"
import { useTranslation } from "react-i18next"
import { Link } from "react-router-dom"

import { PageHeader } from "@/components/page-header"
import { Button } from "@/components/ui/button"
import { ActivityDialog } from "@/features/activities/activity-dialog"
import { CalendarView } from "@/features/calendar/calendar-view"
import { ActivityDetailDialog } from "@/features/dashboard/activity-detail-dialog"
import { useActivityParam } from "@/features/dashboard/activity-param"
import { NextActionsList } from "@/features/next-actions/next-actions-list"

/**
 * `/` — pantalla raíz (UI_UX §3): el calendario del mes con contadores y, a su
 * derecha, las próximas acciones por urgencia.
 *
 * Layout:
 *
 * - **Una columna por debajo de 1280 px** (`xl`): a 390 px el calendario es la
 *   agenda y las acciones van debajo, en el orden natural de lectura.
 * - **Dos columnas desde 1280 px**: el calendario se queda con todo el ancho
 *   sobrante (`minmax(0, 1fr)`, sin poder desbordar) y las acciones en una
 *   columna lateral de 20 rem con su propio scroll. La lista completa vive en
 *   `/next`; aquí es un panel de trabajo que no debe estirar la página.
 *
 * El detalle de una acción **no** se abre desde el estado de este componente:
 * vive en `?activity=<id>` (`ActivityDetailDialog`), y cualquier superficie que
 * escriba el parámetro —celda del calendario, agenda, panel del día o fila de
 * la lista— lo abre aquí. Un solo diálogo por pantalla.
 */
export default function DashboardPage() {
  const { t } = useTranslation()
  const { activityId, closeActivity } = useActivityParam()
  const [dialogOpen, setDialogOpen] = useState(false)

  /**
   * Alta limpia `?activity=`: con el detalle abierto en la URL, el diálogo de
   * alta y el de detalle se apilarían en el mismo sitio.
   */
  const openCreate = useCallback(() => {
    if (activityId !== null) closeActivity()
    setDialogOpen(true)
  }, [activityId, closeActivity])

  return (
    <div className="space-y-6">
      <PageHeader
        title={t("calendar:title")}
        description={t("calendar:description")}
        actions={
          <Button type="button" size="sm" onClick={openCreate}>
            <PlusIcon className="size-4" aria-hidden="true" />
            {t("calendar:empty.action")}
          </Button>
        }
      />

      <div className="grid grid-cols-1 items-start gap-6 xl:grid-cols-[minmax(0,1fr)_20rem]">
        <div className="min-w-0">
          <CalendarView onCreateAction={openCreate} />
        </div>

        <aside
          aria-label={t("next-actions:listLabel")}
          data-testid="dashboard-next-actions"
          className="min-w-0"
        >
          <div className="flex items-baseline justify-between gap-2 pb-2">
            <h2 className="text-sm font-semibold">{t("next-actions:title")}</h2>
            <Link
              to="/next"
              className="rounded-sm text-xs text-muted-foreground underline-offset-2 outline-none hover:text-foreground hover:underline focus-visible:ring-2 focus-visible:ring-ring"
            >
              {t("next-actions:viewAll")}
            </Link>
          </div>

          {/*
            Scroll propio solo en la columna lateral: en una sola columna la
            lista es contenido de la página y encajarla en un alto fijo
            escondería filas sin motivo.
          */}
          <NextActionsList
            limit={50}
            className="xl:max-h-[calc(100dvh-13rem)] xl:overflow-y-auto xl:pr-1"
          />
        </aside>
      </div>

      <ActivityDialog open={dialogOpen} onOpenChange={setDialogOpen} />
      <ActivityDetailDialog />
    </div>
  )
}

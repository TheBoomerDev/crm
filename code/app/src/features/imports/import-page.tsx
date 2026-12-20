/**
 * Registro del namespace `imports` antes de que la pantalla lo use. Es un
 * import de efecto por diseño: ver `i18n-resources.ts` (integración pendiente
 * en `@/lib/i18n`, fuera del alcance de esta tarea).
 */
import "@/features/imports/i18n-resources"

import { useTranslation } from "react-i18next"

import { PageHeader } from "@/components/page-header"
import { TwentyImportPanel } from "@/features/imports/twenty-import-panel"
import { AdminOnly } from "@/features/users/admin-only"

/**
 * `/imports` — importación desde Twenty (docs/IMPORTACION.md §4).
 *
 * Solo `admin`: el backend responde `403` a un `member` y `AdminOnly` evita
 * lanzar peticiones condenadas, además de explicar el motivo si se llega por un
 * enlace guardado. La misma guarda protege las cuatro rutas de la API, así que
 * la pantalla nunca enseña estados de una fuente que el usuario no puede usar.
 */
export default function ImportPage() {
  const { t } = useTranslation()

  return (
    <div className="space-y-6">
      <PageHeader title={t("imports:title")} description={t("imports:description")} />
      <AdminOnly>
        <TwentyImportPanel />
      </AdminOnly>
    </div>
  )
}

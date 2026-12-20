import { useTranslation } from "react-i18next"

import { PageHeader } from "@/components/page-header"
import { AdminOnly } from "@/features/users/admin-only"
import { UsersPanel } from "@/features/users/users-panel"

/**
 * `/settings/users` (API.md §Usuarios): la misma pantalla que la pestaña
 * «Usuarios» de `/settings`, con cabecera propia para que el enlace directo
 * tenga título y no dependa del shell. Solo `admin`.
 */
export default function UsersPage() {
  const { t } = useTranslation()

  return (
    <div className="space-y-6">
      <PageHeader title={t("users:title")} description={t("users:description")} />
      <AdminOnly>
        <UsersPanel />
      </AdminOnly>
    </div>
  )
}

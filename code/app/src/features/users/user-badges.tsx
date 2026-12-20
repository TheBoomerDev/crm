import { useTranslation } from "react-i18next"

import { Badge } from "@/components/ui/badge"
import type { AdminUser, UserRole } from "@/features/users/types"

/** Rol del usuario (`admin` | `member`) con el mismo significado que la API. */
export function RoleBadge({ role }: { role: UserRole }) {
  const { t } = useTranslation()

  return (
    <Badge variant={role === "admin" ? "default" : "secondary"}>
      {t(`users:role.${role}`)}
    </Badge>
  )
}

/** Activo/inactivo: desactivar es el borrado lógico del backend. */
export function StatusBadge({ active }: { active: boolean }) {
  const { t } = useTranslation()

  return (
    <Badge variant={active ? "secondary" : "outline"} className="gap-1.5">
      <span
        className={active ? "size-1.5 rounded-full bg-emerald-500" : "size-1.5 rounded-full bg-muted-foreground/50"}
        aria-hidden="true"
      />
      {active ? t("users:status.active") : t("users:status.inactive")}
    </Badge>
  )
}

/** `true` cuando la fila es la cuenta que está usando la pantalla. */
export function isCurrentUser(row: AdminUser, currentUserId: string | undefined) {
  return Boolean(currentUserId) && row.id === currentUserId
}

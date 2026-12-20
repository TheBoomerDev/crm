import { useTranslation } from "react-i18next"

import { Badge } from "@/components/ui/badge"
import {
  CONTACT_STATUS_TONE,
  type ContactStatus,
  type RoleInCompany,
} from "@/features/contacts/types"
import { cn } from "@/lib/utils"

const TONE_CLASS: Record<"positive" | "muted" | "danger", string> = {
  positive:
    "border-emerald-600/30 bg-emerald-500/10 text-emerald-700 dark:text-emerald-400",
  muted: "border-border bg-muted text-muted-foreground",
  danger: "border-red-600/30 bg-red-500/10 text-red-700 dark:text-red-400",
}

/**
 * Estado del contacto con color semántico (UI_UX §7): verde disponible, gris ya
 * no está en la empresa, rojo no contactar. El tono va también en `data-tone`
 * para que los tests comprueben el color sin leer clases.
 */
export function ContactStatusBadge({
  status,
  className,
}: {
  status: ContactStatus
  className?: string
}) {
  const { t } = useTranslation()
  const tone = CONTACT_STATUS_TONE[status]

  return (
    <Badge
      variant="outline"
      data-tone={tone}
      className={cn(TONE_CLASS[tone], className)}
    >
      {t(`contacts:status.${status}`)}
    </Badge>
  )
}

/** Papel en la compra; neutro a propósito para no competir con el estado. */
export function ContactRoleBadge({ role }: { role: RoleInCompany }) {
  const { t } = useTranslation()

  return <Badge variant="secondary">{t(`contacts:role.${role}`)}</Badge>
}

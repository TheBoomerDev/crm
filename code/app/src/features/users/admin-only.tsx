import { ShieldAlertIcon } from "lucide-react"
import type { ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { Link } from "react-router-dom"

import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"
import { useSession } from "@/features/auth/session"

/**
 * Puerta de las pantallas de administración (API.md §Usuarios: solo `admin`).
 *
 * El backend ya responde `403` a un `member`; esta guarda evita además que la
 * pantalla dispare peticiones que sabe que van a fallar y deja un 403 legible
 * con salida. El enlace del menú se oculta aparte (ver `settings-page`), así
 * que un no-admin no llega aquí por navegación normal.
 */
export function AdminOnly({ children }: { children: ReactNode }) {
  const { t } = useTranslation()
  const { status, user } = useSession()

  if (status === "loading") {
    return (
      <div role="status" aria-busy="true" aria-label={t("table.loading")} className="space-y-3">
        <Skeleton className="h-9 w-full" />
        <Skeleton className="h-40 w-full" />
      </div>
    )
  }

  if (user?.role !== "admin") {
    return (
      <section
        role="alert"
        className="flex flex-col items-center gap-3 rounded-lg border border-dashed px-6 py-12 text-center"
      >
        <span className="flex size-10 items-center justify-center rounded-full bg-destructive/10 text-destructive">
          <ShieldAlertIcon className="size-5" aria-hidden="true" />
        </span>
        <div className="space-y-1">
          <p className="text-sm font-medium">{t("users:forbidden.title")}</p>
          <p className="mx-auto max-w-sm text-sm text-muted-foreground">
            {t("users:forbidden.description")}
          </p>
        </div>
        <Button size="sm" variant="outline" asChild>
          <Link to="/settings">{t("users:forbidden.back")}</Link>
        </Button>
      </section>
    )
  }

  return <>{children}</>
}

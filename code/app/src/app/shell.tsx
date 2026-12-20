import * as React from "react"
import { useTranslation } from "react-i18next"
import { Outlet, useLocation } from "react-router-dom"

import { AppSidebar } from "@/components/app-sidebar"
import { AppTopbar } from "@/components/app-topbar"
import { RefreshBar } from "@/components/refresh-bar"
import { Toaster } from "@/components/ui/toaster"
import { Dialog, DialogContent, DialogTitle } from "@/components/ui/dialog"
import { cn } from "@/lib/utils"

/** Preferencia del menú lateral: se recuerda entre visitas, no es estado de servidor. */
const SIDEBAR_KEY = "crm:sidebar:collapsed"

function readCollapsedPreference(): boolean {
  try {
    return window.localStorage.getItem(SIDEBAR_KEY) === "1"
  } catch {
    // Modo privado o storage bloqueado: se arranca expandido.
    return false
  }
}

export function AppShell() {
  const { t } = useTranslation()
  const location = useLocation()
  const [mobileNavOpen, setMobileNavOpen] = React.useState(false)
  const [collapsed, setCollapsed] = React.useState(readCollapsedPreference)

  const toggleCollapsed = React.useCallback(() => {
    setCollapsed((previous) => {
      const next = !previous
      try {
        window.localStorage.setItem(SIDEBAR_KEY, next ? "1" : "0")
      } catch {
        // Sin storage la preferencia dura la sesión; no es motivo para romper.
      }
      return next
    })
  }, [])

  return (
    <div className="flex min-h-dvh bg-background">
      <a
        href="#main"
        className="sr-only focus:not-sr-only focus:absolute focus:top-2 focus:left-2 focus:z-50 focus:rounded-md focus:bg-background focus:px-3 focus:py-2 focus:text-sm focus:shadow-md"
      >
        {t("a11y.skipToContent")}
      </a>

      <RefreshBar />

      <aside
        className={cn(
          "hidden shrink-0 border-r transition-[width] duration-200 md:sticky md:top-0 md:block md:h-dvh",
          collapsed ? "w-16" : "w-60"
        )}
        data-collapsed={collapsed ? "true" : "false"}
      >
        <AppSidebar collapsed={collapsed} onToggleCollapse={toggleCollapsed} />
      </aside>

      <Dialog open={mobileNavOpen} onOpenChange={setMobileNavOpen}>
        <DialogContent
          className="top-0 left-0 h-dvh max-h-none w-64 max-w-64 translate-x-0 translate-y-0 gap-0 rounded-none border-r p-0"
          closeLabel={t("actions.close")}
        >
          <DialogTitle className="sr-only">{t("nav:workspace")}</DialogTitle>
          {/* En móvil no hay colapso: entra en un sheet de 256 px y siempre con texto. */}
          <AppSidebar onNavigate={() => setMobileNavOpen(false)} />
        </DialogContent>
      </Dialog>

      <div className="flex min-w-0 flex-1 flex-col">
        <div className="sticky top-0 z-20">
          <AppTopbar onOpenMenu={() => setMobileNavOpen(true)} />
        </div>
        <main id="main" className="flex-1">
          {/* Contenedor a ancho completo: el `max-w-6xl` anterior dejaba el
              pipeline y las fichas con dos franjas muertas a los lados en
              pantallas de 1440 px o más. El aire se lo dan los paddings.

              `key` por ruta + `animate-content-in`: al cambiar de pantalla el
              contenido entra con un fundido de 160 ms (sólo opacidad, sin
              desplazar). Es la forma barata de que la navegación no teleporte
              (docs/UI_UX §12). */}
          <div key={location.pathname} className="animate-content-in w-full px-4 py-6 md:px-8">
            <Outlet />
          </div>
        </main>
      </div>

      <Toaster />
    </div>
  )
}

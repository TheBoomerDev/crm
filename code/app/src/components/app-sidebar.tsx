import { NavLink } from "react-router-dom"
import { useTranslation } from "react-i18next"
import { PanelLeftCloseIcon, PanelLeftOpenIcon, TagIcon } from "lucide-react"

import { NAV_ITEMS, IMPORTS_ITEM, SETTINGS_ITEM, type NavItem } from "@/app/navigation"
import { Button } from "@/components/ui/button"
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip"
import { useSession } from "@/features/auth/session"
import { cn } from "@/lib/utils"

/**
 * Versión con la que se construyó este bundle, leída de
 * `<meta name="crm-version">` (la inyecta Vite; ver `vite.config.ts`).
 * Si la etiqueta falta o quedó sin sustituir, no se pinta nada.
 */
function useBuildVersion(): string | null {
  const raw = document.querySelector('meta[name="crm-version"]')?.getAttribute("content") ?? ""
  const clean = raw.trim()
  if (!clean || clean.includes("%")) return null
  return clean
}

/**
 * Una fila del menú. Colapsada, el texto desaparece de la vista pero **sigue
 * en el árbol de accesibilidad** (`sr-only`), así que un lector de pantalla y
 * el nombre accesible del enlace no dependen del tooltip. Además se envuelve en
 * un `Tooltip` para que el ratón lo recupere al pasar por encima.
 */
function NavRow({
  item,
  onNavigate,
  collapsed = false,
}: {
  item: NavItem
  onNavigate?: () => void
  collapsed?: boolean
}) {
  const { t } = useTranslation()
  const Icon = item.icon
  const label = t(item.labelKey, { ns: "nav" })

  const link = (
    <NavLink
      to={item.to}
      end={item.end}
      onClick={onNavigate}
      className={({ isActive }) =>
        cn(
          "flex h-10 items-center gap-2.5 rounded-md px-2.5 text-sm transition-colors",
          "text-muted-foreground hover:bg-accent hover:text-accent-foreground",
          "focus-visible:ring-2 focus-visible:ring-ring/50 focus-visible:outline-none",
          collapsed && "justify-center px-0",
          isActive && "bg-accent font-medium text-foreground"
        )
      }
    >
      <Icon className="size-4 shrink-0" aria-hidden="true" />
      <span className={cn("truncate", collapsed && "sr-only")}>{label}</span>
    </NavLink>
  )

  if (!collapsed) return link

  return (
    <Tooltip>
      <TooltipTrigger asChild>{link}</TooltipTrigger>
      <TooltipContent side="right">{label}</TooltipContent>
    </Tooltip>
  )
}

/**
 * Versión del sistema en el pie del menú: icono + dato, nunca una frase. Si la
 * etiqueta `<meta name="crm-version">` no llega, no se pinta.
 */
function VersionRow({ version, collapsed }: { version: string | null; collapsed: boolean }) {
  const { t } = useTranslation()
  if (!version) return null
  const label = t("nav:versionLabel", { version })
  const chip = (
    <span
      className={cn(
        "flex h-8 items-center gap-1.5 rounded-md px-2.5 text-[11px] text-muted-foreground tabular-nums",
        collapsed && "justify-center px-0"
      )}
      aria-label={label}
      title={label}
    >
      <TagIcon className="size-3.5 shrink-0" aria-hidden="true" />
      <span className={cn("truncate", collapsed && "sr-only")}>{version}</span>
    </span>
  )
  if (!collapsed) return chip
  return (
    <Tooltip>
      <TooltipTrigger asChild>{chip}</TooltipTrigger>
      <TooltipContent side="right">{label}</TooltipContent>
    </Tooltip>
  )
}

export function AppSidebar({
  onNavigate,
  collapsed = false,
  onToggleCollapse,
}: {
  onNavigate?: () => void
  /** Solo iconos, con el nombre en tooltip. En móvil siempre se pinta expandido. */
  collapsed?: boolean
  /** Si no llega, no se pinta el botón (el diálogo móvil no colapsa). */
  onToggleCollapse?: () => void
}) {
  const { t } = useTranslation()
  const { user } = useSession()
  const isAdmin = user?.role === "admin"
  const version = useBuildVersion()

  return (
    <div className="flex h-full flex-col">
      <div
        className={cn(
          "flex h-14 shrink-0 items-center gap-2 border-b",
          collapsed ? "justify-center px-2" : "px-4"
        )}
      >
        <span className="size-2 rounded-full bg-primary" aria-hidden="true" />
        <span className={cn("text-sm font-semibold tracking-tight", collapsed && "sr-only")}>
          {t("app.name")}
        </span>
      </div>

      <nav
        id="app-sidebar-nav"
        aria-label={t("a11y.primaryNavigation")}
        className="flex flex-1 flex-col gap-0.5 overflow-x-hidden overflow-y-auto p-2"
      >
        {NAV_ITEMS.map((item) => (
          <NavRow
            key={item.to}
            item={item}
            onNavigate={onNavigate}
            collapsed={collapsed}
          />
        ))}
      </nav>

      <div className="flex flex-col gap-0.5 border-t p-2">
        {/* Importación desde Twenty CRM: solo admin (API.md §Importación). El
            backend también responde 403 a un member; ocultar el enlace evita
            ofrecer una pantalla que no puede funcionar. */}
        {isAdmin ? (
          <NavRow item={IMPORTS_ITEM} onNavigate={onNavigate} collapsed={collapsed} />
        ) : null}
        <NavRow item={SETTINGS_ITEM} onNavigate={onNavigate} collapsed={collapsed} />
        <VersionRow version={version} collapsed={collapsed} />
        {onToggleCollapse ? (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            onClick={onToggleCollapse}
            aria-expanded={!collapsed}
            aria-controls="app-sidebar-nav"
            aria-label={t(collapsed ? "nav:expandSidebar" : "nav:collapseSidebar")}
            className={cn(
              "h-9 justify-start gap-2 px-2.5 text-xs font-normal text-muted-foreground",
              collapsed && "justify-center px-0"
            )}
          >
            {collapsed ? (
              <PanelLeftOpenIcon className="size-4 shrink-0" aria-hidden="true" />
            ) : (
              <PanelLeftCloseIcon className="size-4 shrink-0" aria-hidden="true" />
            )}
            <span className={cn("truncate", collapsed && "sr-only")}>
              {t(collapsed ? "nav:expandSidebar" : "nav:collapseSidebar")}
            </span>
          </Button>
        ) : null}
      </div>
    </div>
  )
}

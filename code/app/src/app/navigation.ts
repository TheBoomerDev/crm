import {
  BuildingIcon,
  CalendarDaysIcon,
  CircleCheckIcon,
  HistoryIcon,
  KanbanIcon,
  BadgePercentIcon,
  WalletCardsIcon,
  SettingsIcon,
  UsersIcon,
  type LucideIcon,
} from "lucide-react"

export type NavItem = {
  to: string
  labelKey: string
  icon: LucideIcon
  end?: boolean
}

export const NAV_ITEMS: NavItem[] = [
  // `end` solo en el panel: `/` no debe quedarse activo en el resto de rutas.
  { to: "/", labelKey: "dashboard", icon: CalendarDaysIcon, end: true },
  // El resto son prefijos: `/companies/:id` sigue marcando «Companies» y
  // `/settings/users` sigue marcando «Settings» (UI_UX §3, F3-06). Es el
  // comportamiento por defecto de `NavLink`; declararlo aquí evita que una
  // futura limpieza añada `end` y rompa la sección activa en las fichas.
  { to: "/next", labelKey: "next", icon: CircleCheckIcon },
  { to: "/companies", labelKey: "companies", icon: BuildingIcon },
  { to: "/contacts", labelKey: "contacts", icon: UsersIcon },
  { to: "/pipeline", labelKey: "pipeline", icon: KanbanIcon },
  { to: "/offers", labelKey: "offers", icon: BadgePercentIcon },
  { to: "/billing", labelKey: "billing", icon: WalletCardsIcon },
  { to: "/activities", labelKey: "activities", icon: CalendarDaysIcon },
]

export const SETTINGS_ITEM: NavItem = {
  to: "/settings",
  labelKey: "settings",
  icon: SettingsIcon,
}

/**
 * Importación desde Twenty (docs/IMPORTACION.md §4), **solo `admin`**.
 *
 * No vive en `NAV_ITEMS` porque `AppSidebar` pinta esa lista sin mirar el rol, y
 * esconderla a un `member` requiere editar `components/app-sidebar.tsx` (fuera
 * del alcance de la tarea de importación: otros cambios en vuelo lo tocan). Se
 * exporta aquí, ya tipada, para que la integración sea una condición:
 *
 *   const { user } = useSession()
 *   …
 *   {user?.role === "admin" ? <NavRow item={IMPORTS_ITEM} … /> : null}
 *
 * La clave lleva su namespace (`imports:nav`): i18next respeta el prefijo `ns:`
 * de la propia clave, así que `NavRow` no necesita cambios.
 */
export const IMPORTS_ITEM: NavItem = {
  to: "/imports",
  labelKey: "imports:nav",
  icon: HistoryIcon,
}

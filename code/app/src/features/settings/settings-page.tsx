import { useTranslation } from "react-i18next"
import { useSearchParams } from "react-router-dom"

import { PageHeader } from "@/components/page-header"
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs"
import { useSession } from "@/features/auth/session"
import { PreferencesTab } from "@/features/settings/preferences-tab"
import { ProfileTab } from "@/features/settings/profile-tab"
import { AdminOnly } from "@/features/users/admin-only"
import { UsersPanel } from "@/features/users/users-panel"

const TABS = ["profile", "preferences", "users"] as const

type TabValue = (typeof TABS)[number]

/** `?tab=` desconocido o ausente cae en «Perfil», la pestaña por defecto. */
function readTab(value: string | null): TabValue {
  return value === "preferences" || value === "users" ? value : "profile"
}

/**
 * `/settings`: una sola pantalla con pestañas reales en la URL
 * (`?tab=profile|preferences|users`), no estado local.
 *
 * «Perfil» es la cuenta del usuario actual —nombre, email, rol, idioma, tema y
 * contraseña— y sustituye a la antigua `/settings/profile` (que ahora redirige
 * aquí, ver `router.tsx`). «Usuarios» solo existe para `admin`: el disparador se
 * oculta a un `member` y, si llega por un enlace guardado, `AdminOnly` explica
 * el 403 sin lanzar peticiones condenadas.
 */
export default function SettingsPage() {
  const { t } = useTranslation()
  const { user } = useSession()
  const [searchParams, setSearchParams] = useSearchParams()

  const activeTab = readTab(searchParams.get("tab"))
  const isAdmin = user?.role === "admin"

  const changeTab = (value: string) => {
    const next = new URLSearchParams(searchParams)
    next.set("tab", readTab(value))
    setSearchParams(next, { replace: true })
  }

  return (
    <div className="space-y-6">
      <PageHeader title={t("settings:title")} description={t("settings:description")} />

      <Tabs value={activeTab} onValueChange={changeTab}>
        <TabsList className="w-full justify-start overflow-x-auto">
          <TabsTrigger value="profile">{t("settings:tabs.profile")}</TabsTrigger>
          <TabsTrigger value="preferences">{t("settings:tabs.preferences")}</TabsTrigger>
          {isAdmin ? <TabsTrigger value="users">{t("settings:tabs.users")}</TabsTrigger> : null}
        </TabsList>

        <TabsContent value="profile" className="mt-4">
          <ProfileTab />
        </TabsContent>

        <TabsContent value="preferences" className="mt-4">
          <PreferencesTab />
        </TabsContent>

        <TabsContent value="users" className="mt-4">
          <section className="space-y-4">
            <div className="space-y-1">
              <h2 className="text-sm font-medium">{t("settings:users.title")}</h2>
              <p className="max-w-xl text-sm text-muted-foreground">
                {t("settings:users.description")}
              </p>
            </div>
            <AdminOnly>
              <UsersPanel />
            </AdminOnly>
          </section>
        </TabsContent>
      </Tabs>
    </div>
  )
}

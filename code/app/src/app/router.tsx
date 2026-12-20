import { lazy, Suspense, type ReactNode } from "react"
import { Navigate, Route, Routes } from "react-router-dom"

import { AppShell } from "@/app/shell"
import { Skeleton } from "@/components/ui/skeleton"
import { GuestOnly, RequireSession } from "@/features/auth/require-session"
import { AuthProvider } from "@/features/auth/session"

const LoginPage = lazy(() => import("@/features/auth/login-page"))
const SignUpPage = lazy(() => import("@/features/auth/sign-up-page"))
const DashboardPage = lazy(() => import("@/features/dashboard/dashboard-page"))
const NextActionsPage = lazy(() => import("@/features/next-actions/next-actions-page"))
const CompaniesPage = lazy(() => import("@/features/companies/companies-page"))
/**
 * `company-detail.tsx` exports the page by name (it is also imported directly by
 * its own tests), so the lazy boundary adapts it to the default export that
 * `React.lazy` expects. The chunk stays the detail's own: the list does not
 * download the 360 view until `/companies/:id` is opened.
 */
const CompanyDetailPage = lazy(() =>
  import("@/features/companies/company-detail").then((module) => ({
    default: module.CompanyDetail,
  }))
)
const ContactsPage = lazy(() => import("@/features/contacts/contacts-page"))
/**
 * `contact-detail.tsx` exports both the page and a default (used by its tests
 * directly), so the lazy boundary relies on the default export.
 */
const ContactDetailPage = lazy(() => import("@/features/contacts/contact-detail"))
const PipelinePage = lazy(() => import("@/features/deals/pipeline-page"))
const OffersPage = lazy(() => import("@/features/offers/offers-page"))
const BillingPage = lazy(() => import("@/features/billing/billing-page"))
const ActivitiesPage = lazy(() => import("@/features/activities/activities-page"))
const SettingsPage = lazy(() => import("@/features/settings/settings-page"))
const UsersSettingsPage = lazy(() => import("@/features/users/users-page"))
/**
 * Importación desde Twenty (`/imports`, docs/IMPORTACION.md §4). La página se
 * descarga solo si se abre: un `member` que entre por un enlace guardado ve el
 * `403` de `AdminOnly` sin cargar el panel ni pedir `/api/imports/…`.
 */
const ImportsPage = lazy(() => import("@/features/imports/import-page"))
const NotFoundPage = lazy(() => import("@/features/not-found/not-found-page"))

function RouteFallback() {
  return (
    <div className="space-y-4" aria-hidden="true">
      <Skeleton className="h-6 w-48" />
      <Skeleton className="h-4 w-72" />
      <Skeleton className="h-40 w-full" />
    </div>
  )
}

function page(node: ReactNode) {
  return <Suspense fallback={<RouteFallback />}>{node}</Suspense>
}

/**
 * Routing table (docs/UI_UX §3).
 *
 * `AuthProvider` wraps the whole tree, including `/login`: both guards read the
 * same session, so an anonymous visitor lands on the login screen and a
 * signed-in one is sent back into the app. `?next=` keeps the location the 401
 * interrupted.
 */
export function AppRouter() {
  return (
    <AuthProvider>
      <Routes>
        <Route path="/login" element={<GuestOnly>{page(<LoginPage />)}</GuestOnly>} />
        <Route path="/sign-up" element={page(<SignUpPage />)} />

        <Route
          element={
            <RequireSession>
              <AppShell />
            </RequireSession>
          }
        >
          <Route index element={page(<DashboardPage />)} />
          <Route path="next" element={page(<NextActionsPage />)} />
          <Route path="companies" element={page(<CompaniesPage />)} />
          {/* Ficha 360 (`/companies/:id`, UI_UX §5). Se declara después del
              listado, que sigue en `/companies`. */}
          <Route path="companies/:id" element={page(<CompanyDetailPage />)} />
          <Route path="contacts" element={page(<ContactsPage />)} />
          {/* Ficha de contacto (`/contacts/:id`): la fila de la lista y la
              pestaña de contactos de la empresa ya navegan aquí. Se declara
              después del listado, que sigue en `/contacts`. */}
          <Route path="contacts/:id" element={page(<ContactDetailPage />)} />
          <Route path="pipeline" element={page(<PipelinePage />)} />
          <Route path="offers" element={page(<OffersPage />)} />
          <Route path="billing" element={page(<BillingPage />)} />
          <Route path="activities" element={page(<ActivitiesPage />)} />
          <Route path="settings" element={page(<SettingsPage />)} />
          {/* `/settings/users` (API.md §Usuarios): pantalla propia y solo
              admin. `AdminOnly` vive dentro de la página; un `member` ve el
              403 sin que el backend tenga que rechazar nada. */}
          <Route path="settings/users" element={page(<UsersSettingsPage />)} />
          {/* `/imports` (docs/IMPORTACION.md §4): pantalla propia y solo
              admin. `AdminOnly` vive dentro de la página; un `member` ve el
              403 sin que el backend tenga que rechazar nada. */}
          <Route path="imports" element={page(<ImportsPage />)} />
          {/* El perfil dejó de ser una pantalla aparte: ahora es la primera
              pestaña de `/settings`. Se conserva la URL antigua para que los
              enlaces guardados no caigan en el 404. */}
          <Route path="settings/profile" element={<Navigate to="/settings" replace />} />
          <Route path="*" element={page(<NotFoundPage />)} />
        </Route>
      </Routes>
    </AuthProvider>
  )
}

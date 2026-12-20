import type { ReactNode } from "react"
import { useTranslation } from "react-i18next"
import { Navigate, useLocation, useSearchParams } from "react-router-dom"

import { Skeleton } from "@/components/ui/skeleton"
import { useSession } from "@/features/auth/session"

/**
 * Only same-origin absolute paths are accepted as a post-login destination.
 * `//evil.test` and `https://evil.test` are rejected there, so `?next=` cannot
 * be turned into an open redirect.
 */
export function safeNextTarget(raw: string | null | undefined): string {
  if (!raw) return "/"
  if (!raw.startsWith("/") || raw.startsWith("//")) return "/"
  if (raw === "/login" || raw.startsWith("/login?") || raw.startsWith("/login/")) return "/"
  return raw
}

/**
 * Skeleton, not spinner (UI_UX §12): the shell's geometry is predictable and a
 * centred block reads as "loading the app", not as "something is wrong".
 */
export function SessionLoading() {
  const { t } = useTranslation()

  return (
    <div className="grid min-h-dvh place-items-center px-4" role="status" aria-live="polite">
      <span className="sr-only">{t("auth:session.loading")}</span>
      <div className="w-full max-w-sm space-y-3" aria-hidden="true">
        <Skeleton className="h-6 w-32" />
        <Skeleton className="h-9 w-full" />
        <Skeleton className="h-9 w-full" />
      </div>
    </div>
  )
}

/**
 * Guard of the authenticated area: no session → `/login` with the current
 * location in `next`. It is declarative, so a 401 from any request only changes
 * the session state; this redirect happens once, and `/login` does not fetch
 * anything that could 401 again.
 */
export function RequireSession({ children }: { children: ReactNode }) {
  const { status } = useSession()
  const location = useLocation()

  if (status === "loading") return <SessionLoading />
  if (status !== "authenticated") {
    const next = `${location.pathname}${location.search}`
    const target = next === "/" ? "/login" : `/login?next=${encodeURIComponent(next)}`
    return <Navigate to={target} replace />
  }

  return <>{children}</>
}

/** `/login` for an anonymous visitor; a signed-in one goes back to the app. */
export function GuestOnly({ children }: { children: ReactNode }) {
  const { status } = useSession()
  const [searchParams] = useSearchParams()

  if (status === "loading") return <SessionLoading />
  if (status === "authenticated") {
    return <Navigate to={safeNextTarget(searchParams.get("next"))} replace />
  }

  return <>{children}</>
}

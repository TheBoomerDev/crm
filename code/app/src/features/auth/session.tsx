import * as React from "react"
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query"
import { useTranslation } from "react-i18next"

import { fetchSession } from "@/features/auth/api"
import type { SessionUser } from "@/features/auth/types"
import { UNAUTHORIZED_EVENT } from "@/lib/api"
import { rememberLanguage, type Language } from "@/lib/i18n"
import { useTheme, type ThemePreference } from "@/lib/theme"

/**
 * Session state, cached in TanStack Query (UI_UX §2: server state belongs to the
 * query cache, not to a home-made store).
 *
 * The session itself is a pair of `httpOnly` cookies: the browser never sees a
 * token, so there is nothing to persist in `localStorage`. `GET /api/auth/me`
 * is the single source of truth and a `401` is the anonymous state, not an
 * error to show.
 */
export const sessionQueryKey = ["session"] as const

export type SessionStatus = "loading" | "authenticated" | "anonymous"

export type SessionValue = {
  status: SessionStatus
  user: SessionUser | null
  isAuthenticated: boolean
}

/**
 * Default is `anonymous`, not `loading`, so a component rendered outside the
 * provider (a lone test of the shell, a story) degrades to "no user" instead of
 * hanging on a skeleton forever. The router always mounts the provider.
 */
const ANONYMOUS: SessionValue = {
  status: "anonymous",
  user: null,
  isAuthenticated: false,
}

const SessionContext = React.createContext<SessionValue>(ANONYMOUS)

/**
 * Drops every cached value that belongs to the previous user. Called on login
 * and logout: a second person signing in on the same tab must never see the
 * first one's companies on the way to the dashboard.
 */
export function resetUserCache(queryClient: QueryClient) {
  queryClient.removeQueries({
    predicate: (query) => query.queryKey[0] !== sessionQueryKey[0],
  })
  queryClient.setQueryData(sessionQueryKey, null)
}

function isThemePreference(value: unknown): value is ThemePreference {
  return value === "system" || value === "light" || value === "dark"
}

function asLanguage(value: string | null | undefined): Language {
  return value?.toLowerCase().startsWith("es") ? "es" : "en"
}

/**
 * Reads `/api/auth/me` once and exposes `loading | authenticated | anonymous`.
 *
 * Global `401` handling lives here and only here: `lib/api.ts` dispatches one
 * event per unauthorized response and this listener turns it into "anonymous".
 * Navigation is left to `<RequireSession>`, so a burst of 401s collapses into
 * one redirect instead of a chain of them.
 */
export function AuthProvider({ children }: { children: React.ReactNode }) {
  const queryClient = useQueryClient()
  const { i18n } = useTranslation()
  const { setTheme } = useTheme()

  const session = useQuery<SessionUser | null>({
    queryKey: sessionQueryKey,
    queryFn: ({ signal }) => fetchSession(signal),
    retry: false,
    staleTime: 60_000,
    refetchOnWindowFocus: false,
  })

  React.useEffect(() => {
    const onUnauthorized = () => {
      // Only a session that currently has a user is cleared. A 401 while the
      // first `/me` is still resolving, or from a failed login attempt, must not
      // overwrite the state: the query settles to "anonymous" on its own, and
      // clearing here would race a login that just succeeded on a slow network.
      queryClient.setQueryData<SessionUser | null>(sessionQueryKey, (current) =>
        current ? null : current
      )
    }
    window.addEventListener(UNAUTHORIZED_EVENT, onUnauthorized)
    return () => window.removeEventListener(UNAUTHORIZED_EVENT, onUnauthorized)
  }, [queryClient])

  // The server copy wins over the browser copy once the user is known
  // (UI_UX §9: `users.locale` → `localStorage` → navigator; §8: `users.theme`).
  React.useEffect(() => {
    const user = session.data
    if (!user) return

    if (isThemePreference(user.theme)) setTheme(user.theme)

    const language = asLanguage(user.locale)
    if (i18n.resolvedLanguage !== language) void i18n.changeLanguage(language)
    rememberLanguage(language)
  }, [session.data, setTheme, i18n])

  const value = React.useMemo<SessionValue>(() => {
    const user = session.data ?? null
    const status: SessionStatus = session.isPending
      ? "loading"
      : user
        ? "authenticated"
        : "anonymous"

    return { status, user, isAuthenticated: status === "authenticated" }
  }, [session.data, session.isPending])

  return <SessionContext.Provider value={value}>{children}</SessionContext.Provider>
}

export function useSession(): SessionValue {
  return React.useContext(SessionContext)
}

import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import { AuthProvider } from "@/features/auth/session"
import type { SessionUser } from "@/features/auth/types"
import SettingsPage from "@/features/settings/settings-page"
import type { AdminUser } from "@/features/users/types"
import i18n from "@/lib/i18n"
import { ThemeProvider } from "@/lib/theme"

/**
 * `/settings` con pestañas reales en la URL y el perfil del usuario actual en
 * la primera. Se simula la red: `/api/auth/me`, `PATCH /api/auth/me` y la lista
 * de usuarios de la tercera pestaña.
 */

const CURRENT: SessionUser = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
  email: "admin@crm.local",
  name: "Admin",
  role: "admin",
  locale: "en",
  theme: "system",
  active: true,
  must_change_password: false,
  last_login_at: null,
  created_at: "2026-01-10T08:00:00Z",
  updated_at: "2026-11-20T09:30:00Z",
}

const ANA: AdminUser = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b11",
  email: "ana@crm.local",
  name: "Ana Pérez",
  role: "member",
  locale: "es",
  theme: "system",
  active: true,
  must_change_password: false,
  last_login_at: null,
  created_at: "2026-02-01T08:00:00Z",
  updated_at: "2026-11-20T09:30:00Z",
}

type Call = { url: URL; method: string; body?: unknown }

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

function mockApi(session: SessionUser = CURRENT) {
  const calls: Call[] = []

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost")
      const call: Call = {
        url,
        method: init?.method ?? "GET",
        body: init?.body ? (JSON.parse(String(init.body)) as unknown) : undefined,
      }
      calls.push(call)

      if (url.pathname === "/api/auth/me") {
        if (call.method === "PATCH") {
          return jsonResponse({ user: { ...session, ...(call.body as object) } })
        }
        return jsonResponse({ user: session })
      }
      if (url.pathname === "/api/users") {
        return jsonResponse({ items: [session, ANA], next_cursor: null, total: 2 })
      }
      return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    })
  )

  return calls
}

function LocationProbe() {
  const location = useLocation()
  return <output data-testid="location">{`${location.pathname}${location.search}`}</output>
}

function renderSettings(path = "/settings") {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <ThemeProvider>
        <MemoryRouter initialEntries={[path]}>
          <AuthProvider>
            <LocationProbe />
            <SettingsPage />
          </AuthProvider>
        </MemoryRouter>
      </ThemeProvider>
    </QueryClientProvider>
  )
}

afterEach(() => {
  vi.unstubAllGlobals()
})

const FIND = { timeout: 5000 }

describe("SettingsPage tabs", () => {
  it("opens on the current user's profile and saves their name", async () => {
    const calls = mockApi()
    const user = userEvent.setup()

    renderSettings()

    expect(
      await screen.findByRole("heading", { level: 2, name: i18n.t("settings:profile.title") }, FIND)
    ).toBeInTheDocument()

    // Es la cuenta de la sesión, no la empresa: el email llega del usuario.
    const nameInput = screen.getByLabelText(i18n.t("auth:profile.name"))
    expect(nameInput).toHaveValue(CURRENT.name)
    expect(screen.getByDisplayValue(CURRENT.email)).toBeDisabled()
    expect(screen.getByText(i18n.t("users:role.admin"))).toBeInTheDocument()

    await user.clear(nameInput)
    await user.type(nameInput, "Admin Renombrado")
    await user.click(screen.getByRole("button", { name: i18n.t("auth:profile.save") }))

    await waitFor(() => {
      const patch = calls.find(
        (call) => call.url.pathname === "/api/auth/me" && call.method === "PATCH"
      )
      expect(patch?.body).toEqual({ name: "Admin Renombrado" })
    })
  })

  it("keeps the active tab in the URL and mounts the users screen", async () => {
    const calls = mockApi()
    const user = userEvent.setup()

    renderSettings("/settings?tab=preferences")

    expect(
      await screen.findByRole("heading", { level: 2, name: i18n.t("settings:preferences.title") }, FIND)
    ).toBeInTheDocument()
    expect(screen.getByTestId("location")).toHaveTextContent("/settings?tab=preferences")

    await user.click(
      await screen.findByRole("tab", { name: i18n.t("settings:tabs.users") }, FIND)
    )

    await waitFor(() => {
      expect(screen.getByTestId("location")).toHaveTextContent("/settings?tab=users")
    })
    const usersTable = await screen.findByRole(
      "table",
      { name: i18n.t("users:title") },
      FIND
    )
    expect(within(usersTable).getByText(ANA.name)).toBeInTheDocument()
    expect(calls.some((call) => call.url.pathname === "/api/users")).toBe(true)

    await user.click(screen.getByRole("tab", { name: i18n.t("settings:tabs.profile") }))

    await waitFor(() => {
      expect(screen.getByTestId("location")).toHaveTextContent("/settings?tab=profile")
    })
  })

  it("hides the users tab from a member and explains the 403 on a saved link", async () => {
    const calls = mockApi({ ...CURRENT, role: "member" })

    renderSettings("/settings?tab=users")

    expect(
      await screen.findByText(i18n.t("users:forbidden.title"), {}, FIND)
    ).toBeInTheDocument()
    // El disparador no se ofrece y la pantalla no pide una lista que daría 403.
    expect(screen.queryByRole("tab", { name: i18n.t("settings:tabs.users") })).toBeNull()
    expect(calls.filter((call) => call.url.pathname === "/api/users")).toHaveLength(0)
  })
})

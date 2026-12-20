import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import ProfilePage from "@/features/auth/profile-page"
import { AuthProvider } from "@/features/auth/session"
import type { SessionUser } from "@/features/auth/types"
import i18n from "@/lib/i18n"
import { ThemeProvider } from "@/lib/theme"

const USER: SessionUser = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
  email: "admin@example.com",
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

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

type Handler = (url: URL, init: RequestInit | undefined) => Response

function mockApi(handler: Handler) {
  const calls: Array<{ url: URL; init: RequestInit | undefined }> = []

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost")
      calls.push({ url, init })
      return handler(url, init)
    })
  )

  return calls
}

function LocationProbe() {
  const location = useLocation()
  return <output data-testid="location">{`${location.pathname}${location.search}`}</output>
}

function renderProfile() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <ThemeProvider>
        <MemoryRouter initialEntries={["/settings/profile"]}>
          <AuthProvider>
            <LocationProbe />
            <ProfilePage />
          </AuthProvider>
        </MemoryRouter>
      </ThemeProvider>
    </QueryClientProvider>
  )
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("ProfilePage", () => {
  it("applies a language change to the visible copy and persists it", async () => {
    const calls = mockApi((url, init) => {
      if (url.pathname === "/api/auth/me" && init?.method === "PATCH") {
        const patch = JSON.parse(String(init.body)) as Partial<SessionUser>
        return jsonResponse({ user: { ...USER, ...patch } })
      }
      return jsonResponse({ user: USER })
    })

    renderProfile()

    expect(
      await screen.findByRole("heading", { name: i18n.t("auth:profile.title") })
    ).toBeInTheDocument()

    await userEvent.setup().click(screen.getByRole("button", { name: "Español" }))

    await waitFor(() => {
      expect(screen.getByRole("heading", { name: "Perfil" })).toBeInTheDocument()
    })
    // The rest of the screen follows the same switch, not just the heading.
    expect(screen.getByLabelText("Nombre")).toBeInTheDocument()

    const patchCall = calls.find(
      (call) => call.url.pathname === "/api/auth/me" && call.init?.method === "PATCH"
    )
    expect(patchCall).toBeDefined()
    expect(JSON.parse(String(patchCall?.init?.body))).toMatchObject({ locale: "es" })
  })

  it("refuses a new password under 12 characters or without a matching confirmation", async () => {
    const calls = mockApi(() => jsonResponse({ user: USER }))
    const user = userEvent.setup()

    renderProfile()

    await user.type(await screen.findByLabelText(i18n.t("auth:profile.currentPassword")), "old-password-12")
    await user.type(screen.getByLabelText(i18n.t("auth:profile.newPassword")), "short")
    await user.type(screen.getByLabelText(i18n.t("auth:profile.confirmPassword")), "different")
    await user.click(screen.getByRole("button", { name: i18n.t("auth:profile.changePassword") }))

    expect(await screen.findByText(i18n.t("auth:validation.newPasswordTooShort"))).toBeInTheDocument()
    expect(
      screen.getByText(i18n.t("auth:validation.confirmMismatch"))
    ).toBeInTheDocument()
    // Nothing was sent: the policy is enforced before the request, not after.
    expect(calls.filter((call) => call.url.pathname === "/api/auth/change-password")).toEqual([])
  })

  it("forces a new login after a password change", async () => {
    const calls = mockApi((url) => {
      if (url.pathname === "/api/auth/change-password") return jsonResponse({ user: USER })
      if (url.pathname === "/api/auth/logout") return new Response(null, { status: 204 })
      return jsonResponse({ user: USER })
    })
    const user = userEvent.setup()

    renderProfile()

    await user.type(await screen.findByLabelText(i18n.t("auth:profile.currentPassword")), "old-password-12")
    await user.type(screen.getByLabelText(i18n.t("auth:profile.newPassword")), "new-password-12x")
    await user.type(screen.getByLabelText(i18n.t("auth:profile.confirmPassword")), "new-password-12x")
    await user.click(screen.getByRole("button", { name: i18n.t("auth:profile.changePassword") }))

    // The password rotated server-side, so the tab must not keep the session it
    // had: it signs out and lands on /login with the reason.
    await waitFor(() => {
      expect(screen.getByTestId("location")).toHaveTextContent(/^\/login\?changed=1$/)
    })
    const paths = calls.map((call) => call.url.pathname)
    expect(paths).toContain("/api/auth/change-password")
    expect(paths).toContain("/api/auth/logout")
  })
})

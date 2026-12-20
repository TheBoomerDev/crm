import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import LoginPage from "@/features/auth/login-page"
import { AuthProvider } from "@/features/auth/session"
import type { SessionUser } from "@/features/auth/types"
import i18n from "@/lib/i18n"
import { ThemeProvider } from "@/lib/theme"

/**
 * The network is mocked, not the form: the page goes through the real `api.ts`,
 * the real session query and the real router, so what is asserted is the wiring
 * (`/api/auth/login`, `next`, error copy), not a fake hook.
 */

const EMAIL = "admin@example.com"
const PASSWORD_VALUE = "correct-horse-battery"

const USER: SessionUser = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
  email: EMAIL,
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

/** `AppError` shape of the Rust API. */
function apiError(status: number, code: string) {
  return { code, status, message: code }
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

function renderLogin(entry = "/login") {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <ThemeProvider>
        <MemoryRouter initialEntries={[entry]}>
          <AuthProvider>
            <LocationProbe />
            <LoginPage />
          </AuthProvider>
        </MemoryRouter>
      </ThemeProvider>
    </QueryClientProvider>
  )
}

async function fillAndSubmit() {
  const user = userEvent.setup()
  await user.type(screen.getByLabelText(i18n.t("auth:login.email")), EMAIL)
  await user.type(screen.getByLabelText(i18n.t("auth:login.password")), PASSWORD_VALUE)
  await user.click(screen.getByRole("button", { name: i18n.t("auth:login.submit") }))
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("LoginPage", () => {
  it("signs in and navigates to the route the guard preserved in next", async () => {
    const calls = mockApi((url) => {
      if (url.pathname === "/api/auth/me") return jsonResponse(apiError(401, "unauthenticated"), 401)
      if (url.pathname === "/api/auth/login") return jsonResponse({ user: USER })
      return jsonResponse(apiError(404, "not_found"), 404)
    })

    renderLogin("/login?next=%2Fcompanies")

    await fillAndSubmit()

    await waitFor(() => {
      expect(screen.getByTestId("location")).toHaveTextContent(/^\/companies$/)
    })

    const loginCall = calls.find((call) => call.url.pathname === "/api/auth/login")
    expect(loginCall).toBeDefined()
    expect(loginCall?.init?.method).toBe("POST")
    expect(JSON.parse(String(loginCall?.init?.body))).toEqual({
      email: EMAIL,
      password: PASSWORD_VALUE,
    })

    // The session is cookies: no token is persisted in the browser.
    const stored = Object.keys(window.localStorage)
    expect(stored.filter((key) => /token|session|auth/i.test(key))).toEqual([])
  })

  it("shows the generic credentials error and stays on the login screen", async () => {
    mockApi((url) => {
      if (url.pathname === "/api/auth/login") return jsonResponse(apiError(401, "unauthenticated"), 401)
      return jsonResponse(apiError(401, "unauthenticated"), 401)
    })

    renderLogin("/login?next=%2Fcompanies")

    await fillAndSubmit()

    const alert = await screen.findByRole("alert")
    expect(alert).toHaveTextContent(i18n.t("auth:errors.invalidCredentials"))
    // The API message is never surfaced: a different one per cause would leak
    // whether the email exists.
    expect(alert).not.toHaveTextContent("unauthenticated")
    expect(screen.getByTestId("location")).toHaveTextContent(/^\/login/)
  })

  it("explains the wait when the API rate limits the attempt", async () => {
    mockApi((url) => {
      if (url.pathname === "/api/auth/login") return jsonResponse(apiError(429, "rate_limited"), 429)
      return jsonResponse(apiError(401, "unauthenticated"), 401)
    })

    renderLogin()

    await fillAndSubmit()

    const alert = await screen.findByRole("alert")
    expect(alert).toHaveTextContent(i18n.t("auth:errors.rateLimited"))
  })
})

import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import { RequireSession, GuestOnly } from "@/features/auth/require-session"
import { AuthProvider } from "@/features/auth/session"
import type { SessionUser } from "@/features/auth/types"
import { api } from "@/lib/api"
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

function apiError(status: number, code: string) {
  return { code, status, message: code }
}

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

function mockApi(handler: (url: URL, init?: RequestInit) => Response) {
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost")
      return handler(url, init)
    })
  )
}

function LocationProbe() {
  const location = useLocation()
  return <output data-testid="location">{`${location.pathname}${location.search}`}</output>
}

/** A screen that 401s on purpose, to prove the global handler signs the user out. */
function PrivateScreen() {
  return (
    <div>
      <output data-testid="private">private</output>
      <button type="button" onClick={() => void api.get("/api/companies").catch(() => {})}>
        load
      </button>
    </div>
  )
}

function renderGuarded(entry: string) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <ThemeProvider>
        <MemoryRouter initialEntries={[entry]}>
          <AuthProvider>
            <LocationProbe />
            <Routes>
              <Route
                path="/login"
                element={
                  <GuestOnly>
                    <output data-testid="login-screen">login</output>
                  </GuestOnly>
                }
              />
              <Route
                path="/companies"
                element={
                  <RequireSession>
                    <PrivateScreen />
                  </RequireSession>
                }
              />
              <Route path="/" element={<output data-testid="home">home</output>} />
            </Routes>
          </AuthProvider>
        </MemoryRouter>
      </ThemeProvider>
    </QueryClientProvider>
  )
}

function nextParam() {
  const search = screen.getByTestId("location").textContent ?? ""
  const index = search.indexOf("?")
  return new URLSearchParams(index === -1 ? "" : search.slice(index + 1)).get("next")
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("route guard", () => {
  it("sends an anonymous visitor to /login and keeps the target in next", async () => {
    mockApi(() => jsonResponse(apiError(401, "unauthenticated"), 401))

    renderGuarded("/companies")

    await waitFor(() => {
      expect(screen.getByTestId("location")).toHaveTextContent(/^\/login\?next=/)
    })
    expect(nextParam()).toBe("/companies")
    expect(screen.getByTestId("login-screen")).toBeInTheDocument()
    expect(screen.queryByTestId("private")).toBeNull()
  })

  it("sends a signed-in visitor away from /login to the preserved route", async () => {
    mockApi(() => jsonResponse({ user: USER }))

    renderGuarded("/login?next=%2Fcompanies")

    await waitFor(() => {
      expect(screen.getByTestId("location")).toHaveTextContent(/^\/companies$/)
    })
    expect(screen.getByTestId("private")).toBeInTheDocument()
  })

  it("falls back to the dashboard for a signed-in visitor on plain /login", async () => {
    mockApi(() => jsonResponse({ user: USER }))

    renderGuarded("/login")

    await waitFor(() => {
      expect(screen.getByTestId("location")).toHaveTextContent(/^\/$/)
    })
    expect(screen.getByTestId("home")).toBeInTheDocument()
  })

  it("signs the user out once when a later request answers 401", async () => {
    mockApi((url) => {
      if (url.pathname === "/api/auth/me") return jsonResponse({ user: USER })
      return jsonResponse(apiError(401, "unauthenticated"), 401)
    })

    renderGuarded("/companies")

    await waitFor(() => {
      expect(screen.getByTestId("private")).toBeInTheDocument()
    })

    await userEvent.setup().click(screen.getByRole("button", { name: "load" }))

    await waitFor(() => {
      expect(screen.getByTestId("location")).toHaveTextContent(/^\/login\?next=/)
    })
    expect(nextParam()).toBe("/companies")
    expect(screen.queryByTestId("private")).toBeNull()
  })
})

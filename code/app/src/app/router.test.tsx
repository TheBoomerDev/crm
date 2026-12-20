import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen } from "@testing-library/react"
import { MemoryRouter } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import { AppRouter } from "@/app/router"
import type { SessionUser } from "@/features/auth/types"
// Import de calentamiento: el chunk de la ficha tarda segundos en transformarse
// la primera vez; importarlo aquí deja que el test mida la ruta, no el bundler.
import "@/features/contacts/contact-detail"
import type { ContactDetail } from "@/features/contacts/types"
import i18n from "@/lib/i18n"
import { ThemeProvider } from "@/lib/theme"

/**
 * La tabla de rutas de verdad: `MemoryRouter` + `fetch` simulado. Si
 * `/contacts/:id` no estuviera registrada, esta prueba caería en el 404 del
 * shell; así se verifica que la fila de la lista y la pestaña de la empresa
 * tienen una ficha real a la que navegar.
 */

const CONTACT_ID = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c01"
const COMPANY_ID = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10"
const FULL_NAME = "Marta Ruiz"
const COMPANY_NAME = "Acme Iberia"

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

const DETAIL: ContactDetail = {
  id: CONTACT_ID,
  first_name: "Marta",
  last_name: "Ruiz",
  full_name: FULL_NAME,
  email: "marta.ruiz@acme.es",
  company_id: COMPANY_ID,
  role_in_company: "decision_maker",
  is_primary: true,
  status: "active",
  tags: [],
  updated_at: "2026-11-20T09:30:00Z",
  created_at: "2026-01-10T08:00:00Z",
  deleted_at: null,
  emails_secondary: [],
  company: { id: COMPANY_ID, name: COMPANY_NAME, domain: "acme.es", relationship: "client" },
}

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

function mockApi() {
  const paths: string[] = []

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = new URL(String(input), "http://localhost")
      paths.push(url.pathname)

      if (url.pathname === "/api/auth/me") return jsonResponse({ user: USER })
      if (url.pathname === `/api/contacts/${CONTACT_ID}/timeline`) {
        return jsonResponse({ items: [], next_cursor: null, total: 0 })
      }
      if (url.pathname === `/api/contacts/${CONTACT_ID}`) return jsonResponse(DETAIL)
      return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    })
  )

  return paths
}

function renderAt(path: string) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })

  return render(
    <QueryClientProvider client={queryClient}>
      <ThemeProvider>
        <MemoryRouter initialEntries={[path]}>
          <AppRouter />
        </MemoryRouter>
      </ThemeProvider>
    </QueryClientProvider>
  )
}

const FIND_TIMEOUT = { timeout: 5000 }

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("AppRouter", () => {
  it("renders the contact detail at /contacts/:id", async () => {
    const paths = mockApi()

    renderAt(`/contacts/${CONTACT_ID}`)

    // El primer render carga el chunk lazy de la ficha; el timeout es holgado a
    // propósito para que el test mida la ruta y no la velocidad de compilación.
    expect(
      await screen.findByRole("heading", { level: 1, name: FULL_NAME }, FIND_TIMEOUT)
    ).toBeInTheDocument()

    expect(screen.getByRole("link", { name: COMPANY_NAME })).toHaveAttribute(
      "href",
      `/companies/${COMPANY_ID}`
    )
    expect(screen.getByRole("link", { name: i18n.t("contacts:detail.back") })).toHaveAttribute(
      "href",
      "/contacts"
    )
    expect(paths).toContain(`/api/contacts/${CONTACT_ID}`)
  })

  it("keeps the contact list on /contacts", async () => {
    mockApi()

    renderAt("/contacts")

    expect(
      await screen.findByRole(
        "heading",
        { level: 1, name: i18n.t("contacts:title") },
        FIND_TIMEOUT
      )
    ).toBeInTheDocument()
  })
})

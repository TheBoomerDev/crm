import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import { AuthProvider } from "@/features/auth/session"
import type { SessionUser } from "@/features/auth/types"
import type { AdminUser } from "@/features/users/types"
import UsersPage from "@/features/users/users-page"
import i18n from "@/lib/i18n"
import { ThemeProvider } from "@/lib/theme"

/**
 * La red se simula, no el negocio: la pantalla usa el `api.ts` real, las URLs
 * documentadas y el mismo sobre JSON de la API. Lo que se comprueba es el
 * cableado: lista, búsqueda en cliente, alta con contraseña temporal de un solo
 * uso, reset que se enseña una vez y el `422 rule_violation` del último admin.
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
  last_login_at: "2026-11-26T08:00:00Z",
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

const DIEGO: AdminUser = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b12",
  email: "diego@crm.local",
  name: "Diego Ferrán",
  role: "member",
  locale: "es",
  theme: "system",
  active: false,
  must_change_password: true,
  last_login_at: "2026-10-02T07:00:00Z",
  created_at: "2026-03-01T08:00:00Z",
  updated_at: "2026-10-02T07:00:00Z",
}

type Call = { url: URL; method: string; body?: unknown }
type Handler = (call: Call) => Response | null

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

function mockApi(handler?: Handler, rows: AdminUser[] = [CURRENT, ANA, DIEGO]) {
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

      const handled = handler?.(call)
      if (handled) return handled

      if (url.pathname === "/api/auth/me") return jsonResponse({ user: CURRENT })
      if (url.pathname === "/api/users" && call.method === "GET") {
        return jsonResponse({ items: rows, next_cursor: null, total: rows.length })
      }
      return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    })
  )

  return calls
}

function renderUsers() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <ThemeProvider>
        <MemoryRouter initialEntries={["/settings/users"]}>
          <AuthProvider>
            <UsersPage />
          </AuthProvider>
        </MemoryRouter>
      </ThemeProvider>
    </QueryClientProvider>
  )
}

/** La tabla de escritorio: la variante de tarjetas repite el mismo texto. */
function usersTable() {
  return screen.findByRole("table", { name: i18n.t("users:title") }, FIND)
}

afterEach(() => {
  vi.unstubAllGlobals()
})

const FIND = { timeout: 5000 }

describe("UsersPage", () => {
  it("lists users and filters them in the client", async () => {
    const calls = mockApi()
    const user = userEvent.setup()

    renderUsers()

    expect(await screen.findByRole("heading", { level: 1, name: "Users" }, FIND)).toBeInTheDocument()

    const grid = await usersTable()
    expect(within(grid).getByText(ANA.name)).toBeInTheDocument()
    expect(within(grid).getByText(DIEGO.name)).toBeInTheDocument()
    // Inactivo y último acceso nulo se explican, no se dejan en blanco.
    expect(within(grid).getByText(i18n.t("users:table.never"))).toBeInTheDocument()
    expect(within(grid).getByText(i18n.t("users:status.inactive"))).toBeInTheDocument()

    await user.type(screen.getByLabelText(i18n.t("users:search.label")), "diego")

    expect(within(grid).getByText(DIEGO.name)).toBeInTheDocument()
    expect(within(grid).queryByText(ANA.name)).toBeNull()
    // Filtrar es en cliente: no hay una segunda petición con `q`.
    const listCalls = calls.filter(
      (call) => call.url.pathname === "/api/users" && call.method === "GET"
    )
    expect(listCalls).toHaveLength(1)
    expect(listCalls[0].url.searchParams.get("q")).toBeNull()
  })

  it("paginates with the cursor returned by the API", async () => {
    mockApi((call) => {
      if (call.url.pathname !== "/api/users" || call.method !== "GET") return null
      if (call.url.searchParams.get("cursor") === "next-1") {
        return jsonResponse({ items: [DIEGO], next_cursor: null, total: 2 })
      }
      return jsonResponse({ items: [CURRENT], next_cursor: "next-1", total: 2 })
    })
    const user = userEvent.setup()

    renderUsers()

    const grid = await usersTable()
    expect(within(grid).getByText(CURRENT.name)).toBeInTheDocument()
    await user.click(screen.getByRole("button", { name: i18n.t("users:pagination.next") }))

    await waitFor(() => {
      const nextGrid = screen.getByRole("table", { name: i18n.t("users:title") })
      expect(within(nextGrid).getByText(DIEGO.name)).toBeInTheDocument()
    })
  })

  it("creates a user and shows the one-time temporary password", async () => {
    const TEMP = "A4jv9Qw2Lm7Rt1Yz8Pk3"
    const calls = mockApi((call) => {
      if (call.url.pathname === "/api/users" && call.method === "POST") {
        return jsonResponse(
          {
            user: {
              ...ANA,
              id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b99",
              email: "nuevo@crm.local",
              name: "Nuevo",
            },
            temporary_password: TEMP,
          },
          201
        )
      }
      return null
    })
    const user = userEvent.setup()

    renderUsers()

    await user.click(await screen.findByRole("button", { name: i18n.t("users:actions.new") }, FIND))

    const dialog = await screen.findByRole("dialog")
    await user.type(within(dialog).getByLabelText(i18n.t("users:form.nameLabel")), "Nuevo")
    await user.type(
      within(dialog).getByLabelText(i18n.t("users:form.emailLabel")),
      "Nuevo@CRM.local"
    )
    await user.click(within(dialog).getByRole("button", { name: i18n.t("users:form.submit") }))

    const post = calls.find((call) => call.method === "POST" && call.url.pathname === "/api/users")
    expect(post).toBeDefined()
    // El email viaja normalizado y sin contraseña: la genera el servidor.
    expect(post?.body).toEqual({ email: "nuevo@crm.local", name: "Nuevo", role: "member", kind: "human" })

    // La temporal se queda en pantalla (única entrega) con su botón de copiar.
    expect(await screen.findByText(TEMP, {}, FIND)).toBeInTheDocument()
    expect(screen.getByText(i18n.t("users:form.createdTitle"))).toBeInTheDocument()
    expect(screen.getByRole("button", { name: i18n.t("users:temporary.copy") })).toBeInTheDocument()
  })

  it("refuses to create a user without a name or an email", async () => {
    const calls = mockApi()
    const user = userEvent.setup()

    renderUsers()

    await user.click(await screen.findByRole("button", { name: i18n.t("users:actions.new") }, FIND))
    const dialog = await screen.findByRole("dialog")

    await user.click(within(dialog).getByRole("button", { name: i18n.t("users:form.submit") }))

    expect(
      await within(dialog).findByText(i18n.t("users:form.errors.nameRequired"))
    ).toBeInTheDocument()
    expect(within(dialog).getByText(i18n.t("users:form.errors.emailRequired"))).toBeInTheDocument()

    // Las reglas se aplican antes de la red: no hay POST que el backend tenga
    // que rechazar con un 400.
    expect(calls.filter((call) => call.method === "POST")).toHaveLength(0)
  })

  it("resets a password and does not keep showing it after closing", async () => {
    const TEMP = "Zx8Kp2Nm5Qr7Tv1Wb3Yc"
    const calls = mockApi((call) => {
      if (call.url.pathname === `/api/users/${ANA.id}/reset-password` && call.method === "POST") {
        return jsonResponse({ user: ANA, temporary_password: TEMP })
      }
      return null
    })
    const user = userEvent.setup()

    renderUsers()

    const grid = await usersTable()
    await user.click(
      within(grid).getByRole("button", {
        name: i18n.t("users:actions.reset", { name: ANA.name }),
      })
    )

    const dialog = await screen.findByRole("dialog")
    await user.click(within(dialog).getByRole("button", { name: i18n.t("users:reset.confirm") }))

    expect(await screen.findByText(TEMP, {}, FIND)).toBeInTheDocument()
    expect(screen.getByText(i18n.t("users:temporary.warning"))).toBeInTheDocument()

    const resetCall = calls.find((call) => call.url.pathname.endsWith("/reset-password"))
    expect(resetCall?.body).toEqual({})

    await user.click(screen.getByRole("button", { name: i18n.t("users:temporary.done") }))

    await waitFor(() => {
      expect(screen.queryByText(TEMP)).toBeNull()
    })
  })

  it("shows the API message when the last admin cannot be demoted (422)", async () => {
    const LAST_ADMIN = "no se puede degradar al último administrador activo"
    const LAST_ADMIN_USER: AdminUser = { ...ANA, role: "admin" }
    mockApi(
      (call) => {
        if (call.url.pathname === `/api/users/${ANA.id}` && call.method === "PATCH") {
          return jsonResponse({ code: "rule_violation", status: 422, message: LAST_ADMIN }, 422)
        }
        return null
      },
      [CURRENT, LAST_ADMIN_USER, DIEGO]
    )
    const user = userEvent.setup()

    renderUsers()

    const grid = await usersTable()
    await user.click(
      within(grid).getByRole("button", {
        name: i18n.t("users:actions.edit", { name: ANA.name }),
      })
    )

    const dialog = await screen.findByRole("dialog")
    await user.selectOptions(
      within(dialog).getByLabelText(i18n.t("users:form.roleLabel")),
      "member"
    )
    await user.click(
      within(dialog).getByRole("button", { name: i18n.t("users:form.saveChanges") })
    )

    expect(await screen.findByRole("alert", {}, FIND)).toHaveTextContent(LAST_ADMIN)
  })

  it("keeps a member out: no users request and a readable 403", async () => {
    const calls = mockApi((call) => {
      if (call.url.pathname === "/api/auth/me") {
        return jsonResponse({ user: { ...CURRENT, role: "member" } })
      }
      return null
    })

    renderUsers()

    expect(await screen.findByText(i18n.t("users:forbidden.title"), {}, FIND)).toBeInTheDocument()
    expect(calls.filter((call) => call.url.pathname === "/api/users")).toHaveLength(0)
  })
})

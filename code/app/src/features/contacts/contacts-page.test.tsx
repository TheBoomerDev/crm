import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import ContactsPage from "@/features/contacts/contacts-page"
import type { ContactSummary } from "@/features/contacts/types"
import i18n from "@/lib/i18n"

/**
 * La red se simula, no el negocio: la página usa el mismo `api.ts`, las mismas
 * URLs y el mismo sobre JSON que en producción, así que lo que se comprueba es
 * el cableado (filtros en la URL, parámetros del request, badges por estado).
 */

const COMPANY_ID = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10"
const COMPANY_NAME = "Acme Iberia"

const MARTA_NAME = "Marta Ruiz"
const DIEGO_NAME = "Diego Ferrán"
const LUCIA_NAME = "Lucía Pérez"

const FIXTURE: ContactSummary[] = [
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c01",
    first_name: "Marta",
    last_name: "Ruiz",
    full_name: MARTA_NAME,
    email: "marta.ruiz@acme.es",
    phone: "+34 600 111 222",
    job_title: "Head of Operations",
    company_id: COMPANY_ID,
    role_in_company: "decision_maker",
    is_primary: true,
    status: "active",
    tags: [],
    updated_at: "2026-11-20T09:30:00Z",
    created_at: "2026-01-10T08:00:00Z",
    deleted_at: null,
  },
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c02",
    first_name: "Diego",
    last_name: "Ferrán",
    full_name: DIEGO_NAME,
    email: "diego@nortec.com",
    job_title: "Buyer",
    is_primary: false,
    status: "do_not_contact",
    tags: [],
    updated_at: "2026-11-18T15:00:00Z",
    created_at: "2026-02-02T10:00:00Z",
    deleted_at: null,
  },
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c03",
    first_name: "Lucía",
    last_name: "Pérez",
    full_name: LUCIA_NAME,
    email: "lucia@viesgo.es",
    is_primary: false,
    status: "left",
    tags: [],
    updated_at: "2026-10-01T09:00:00Z",
    created_at: "2025-12-01T09:00:00Z",
    deleted_at: null,
  },
]

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

type Recorded = { url: URL; method: string }

function mockApi(handler?: (url: URL) => Response | null) {
  const calls: Recorded[] = []

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost")
      calls.push({ url, method: (init?.method ?? "GET").toUpperCase() })

      const custom = handler?.(url)
      if (custom) return custom

      if (url.pathname === "/api/contacts") {
        return jsonResponse({ items: FIXTURE, next_cursor: null, total: FIXTURE.length })
      }
      if (url.pathname === "/api/companies") {
        return jsonResponse({
          items: [{ id: COMPANY_ID, name: COMPANY_NAME, relationship: "client" }],
          next_cursor: null,
          total: 1,
        })
      }
      return jsonResponse({ code: "not_found", status: 404, message: "not found" }, 404)
    })
  )

  return calls
}

function LocationProbe() {
  const location = useLocation()
  return <output data-testid="location">{location.search}</output>
}

function renderPage(initialEntry = "/contacts") {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[initialEntry]}>
        <LocationProbe />
        <ContactsPage />
      </MemoryRouter>
    </QueryClientProvider>
  )
}

function table() {
  return screen.findByRole("table", { name: i18n.t("contacts:title") })
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("ContactsPage", () => {
  it("renders the three contacts with the right badge for each status", async () => {
    const calls = mockApi()

    renderPage()

    const grid = await table()
    expect(within(grid).getByText(MARTA_NAME)).toBeInTheDocument()
    expect(within(grid).getByText(DIEGO_NAME)).toBeInTheDocument()
    expect(within(grid).getByText(LUCIA_NAME)).toBeInTheDocument()

    const martaRow = within(grid).getByText(MARTA_NAME).closest("tr")
    const diegoRow = within(grid).getByText(DIEGO_NAME).closest("tr")
    const luciaRow = within(grid).getByText(LUCIA_NAME).closest("tr")
    expect(martaRow).not.toBeNull()
    expect(diegoRow).not.toBeNull()
    expect(luciaRow).not.toBeNull()

    const active = within(martaRow as HTMLElement).getByText(i18n.t("contacts:status.active"))
    expect(active).toHaveAttribute("data-tone", "positive")

    const doNotContact = within(diegoRow as HTMLElement).getByText(
      i18n.t("contacts:status.do_not_contact")
    )
    expect(doNotContact).toHaveAttribute("data-tone", "danger")

    const left = within(luciaRow as HTMLElement).getByText(i18n.t("contacts:status.left"))
    expect(left).toHaveAttribute("data-tone", "muted")

    // Sin `company_id` no hay enlace (ni etiqueta de «abrir empresa»): «Sin empresa».
    expect(within(diegoRow as HTMLElement).getByText(i18n.t("contacts:cards.noCompany"))).toBeInTheDocument()
    expect(
      within(diegoRow as HTMLElement).queryByRole("link", { name: i18n.t("contacts:company.open") })
    ).not.toBeInTheDocument()

    // `is_primary` se marca y la empresa enlaza con su ficha. El nombre sale del
    // directorio porque este fixture no trae `company_name` (respaldo).
    expect(within(martaRow as HTMLElement).getByText(i18n.t("contacts:badges.primary"))).toBeInTheDocument()
    const companyLink = await within(martaRow as HTMLElement).findByRole("link", {
      name: COMPANY_NAME,
    })
    expect(companyLink).toHaveAttribute("href", `/companies/${COMPANY_ID}`)
    expect(
      within(martaRow as HTMLElement).getByRole("link", { name: "marta.ruiz@acme.es" })
    ).toHaveAttribute("href", "mailto:marta.ruiz@acme.es")

    const listCall = calls.find((call) => call.url.pathname === "/api/contacts")
    expect(listCall?.method).toBe("GET")
    expect(listCall?.url.searchParams.get("limit")).toBe("50")
  })

  it("paints the company name from the contact row without asking for the directory", async () => {
    const calls = mockApi((url) =>
      url.pathname === "/api/contacts"
        ? jsonResponse({
            items: [{ ...FIXTURE[0], company_name: COMPANY_NAME, company_domain: "acme.es" }],
            next_cursor: null,
            total: 1,
          })
        : null
    )

    renderPage()

    const grid = await table()
    const martaRow = within(grid).getByText(MARTA_NAME).closest("tr") as HTMLElement

    // El nombre viene en la fila y sigue enlazando con la ficha de la empresa;
    // el dominio de la fila se usa como tooltip del enlace.
    const companyLink = within(martaRow).getByRole("link", { name: COMPANY_NAME })
    expect(companyLink).toHaveAttribute("href", `/companies/${COMPANY_ID}`)
    expect(companyLink).toHaveAttribute("title", "acme.es")

    // La tarjeta móvil pinta el mismo nombre (tabla + tarjeta = dos nodos).
    expect(screen.getAllByText(COMPANY_NAME)).toHaveLength(2)

    // Y no se resuelve por el directorio: la lista no pide `/api/companies`.
    expect(calls.filter((call) => call.url.pathname === "/api/companies")).toHaveLength(0)
    expect(screen.queryByRole("link", { name: i18n.t("contacts:company.open") })).not.toBeInTheDocument()
  })

  it("sorts contacts by a column and sends the order to the API", async () => {
    const user = userEvent.setup()
    const calls = mockApi()

    renderPage()
    const grid = await table()

    await user.click(
      within(grid).getByRole("button", {
        name: new RegExp(i18n.t("contacts:columns.name"), "i"),
      })
    )

    await waitFor(() => {
      expect(screen.getByTestId("location").textContent).toContain("sort=name")
    })
    await waitFor(() => {
      const listCalls = calls.filter((call) => call.url.pathname === "/api/contacts")
      expect(listCalls.at(-1)?.url.searchParams.get("sort")).toBe("name")
    })
  })

  it("keeps the status filter in the URL and in the request", async () => {
    const user = userEvent.setup()
    const calls = mockApi()

    renderPage()
    await table()

    await user.selectOptions(
      screen.getByLabelText(i18n.t("contacts:filters.status")),
      "do_not_contact"
    )

    await waitFor(() => {
      expect(screen.getByTestId("location").textContent).toContain("status=do_not_contact")
    })

    await waitFor(() => {
      const listCalls = calls.filter((call) => call.url.pathname === "/api/contacts")
      expect(listCalls.at(-1)?.url.searchParams.get("status")).toBe("do_not_contact")
    })

    // El chip dice qué está filtrando y se puede quitar.
    const chipLabel = i18n.t("contacts:filters.chip.status", {
      value: i18n.t("contacts:status.do_not_contact"),
    })
    expect(
      screen.getByRole("button", { name: i18n.t("contacts:filters.remove", { label: chipLabel }) })
    ).toBeInTheDocument()
  })

  it("debounces the search box before touching the URL", async () => {
    const user = userEvent.setup()
    const calls = mockApi()

    renderPage()
    await table()

    const search = screen.getByLabelText(i18n.t("contacts:searchPlaceholder"))
    await user.type(search, "marta")

    expect(screen.getByTestId("location").textContent).not.toContain("q=marta")

    await waitFor(
      () => {
        expect(screen.getByTestId("location").textContent).toContain("q=marta")
      },
      { timeout: 2000 }
    )

    await waitFor(() => {
      const listCalls = calls.filter((call) => call.url.pathname === "/api/contacts")
      expect(listCalls.at(-1)?.url.searchParams.get("q")).toBe("marta")
    })
  })

  it("shows the empty state with a CTA when there are no contacts", async () => {
    mockApi((url) =>
      url.pathname === "/api/contacts"
        ? jsonResponse({ items: [], next_cursor: null, total: 0 })
        : null
    )

    renderPage()

    expect(await screen.findByText(i18n.t("contacts:empty.title"))).toBeInTheDocument()
    expect(screen.getByText(i18n.t("contacts:empty.description"))).toBeInTheDocument()
  })

  it("reports an expired session without retrying the request", async () => {
    const calls = mockApi((url) =>
      url.pathname === "/api/contacts"
        ? jsonResponse({ code: "unauthenticated", status: 401, message: "expired" }, 401)
        : null
    )

    renderPage()

    expect(await screen.findByRole("alert")).toHaveTextContent(
      i18n.t("contacts:error.unauthorized")
    )
    expect(calls.filter((call) => call.url.pathname === "/api/contacts")).toHaveLength(1)
    expect(
      screen.queryByRole("button", { name: i18n.t("table.retry") })
    ).not.toBeInTheDocument()
  })
})

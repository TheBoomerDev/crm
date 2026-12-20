import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import { GlobalSearch } from "@/components/global-search"
import type { CompanySummary } from "@/features/companies/types"
import i18n from "@/lib/i18n"

/**
 * La red se mockea, no la lógica: la paleta llama a `fetch` con la misma URL
 * que producción (`/api/companies?q=…&limit=8`), así que lo que se prueba es el
 * cableado —debounce, mínimo de caracteres, resultados, teclado y navegación—
 * y no un hook falso.
 */

const ACME: CompanySummary = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
  name: "Acme Iberia",
  domain: "acme.es",
  relationship: "client",
  business_line_ids: [],
  tags: [],
  updated_at: "2026-11-20T09:30:00Z",
  created_at: "2026-01-10T08:00:00Z",
  deleted_at: null,
}

const NORTEC: CompanySummary = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b11",
  name: "Nortec",
  domain: "nortec.com",
  relationship: "prospect",
  business_line_ids: [],
  tags: [],
  updated_at: "2026-11-18T15:00:00Z",
  created_at: "2026-02-02T10:00:00Z",
  deleted_at: null,
}

/**
 * Segunda empresa que también empieza por «Acme»: es la única forma de que el
 * filtro local de `cmdk` deje dos filas visibles con la misma consulta.
 */
const ACME_NORTE: CompanySummary = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b12",
  name: "Acme Norte",
  domain: "acmenorte.es",
  relationship: "prospect",
  business_line_ids: [],
  tags: [],
  updated_at: "2026-11-17T15:00:00Z",
  created_at: "2026-03-02T10:00:00Z",
  deleted_at: null,
}

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

function mockApi(handler: (url: URL) => Response) {
  const calls: URL[] = []
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = new URL(String(input), "http://localhost")
      calls.push(url)
      return handler(url)
    })
  )
  return calls
}

function LocationProbe() {
  const location = useLocation()
  return <output data-testid="location">{`${location.pathname}${location.search}`}</output>
}

function renderSearch() {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })

  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={["/"]}>
        <LocationProbe />
        <GlobalSearch />
      </MemoryRouter>
    </QueryClientProvider>
  )
}

/**
 * `cmdk` monta el input con `role="combobox"` y un `aria-labelledby` que apunta
 * a su propia etiqueta sr-only, así que el rol es la forma estable de
 * encontrarlo (el nombre accesible lo resuelve `cmdk`, no el test).
 */
function searchInput() {
  return screen.queryByRole("combobox")
}

const wait = (ms: number) => new Promise((resolve) => window.setTimeout(resolve, ms))

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("GlobalSearch", () => {
  it("opens with ⌘K / Ctrl+K and focuses the input", async () => {
    mockApi(() => jsonResponse({ items: [], next_cursor: null, total: 0 }))
    const user = userEvent.setup()
    renderSearch()

    expect(searchInput()).toBeNull()

    await user.keyboard("{Control>}k{/Control}")

    const input = await screen.findByRole("combobox")
    await waitFor(() => expect(document.activeElement).toBe(input))
  })

  it("waits for two characters and 250 ms before asking the API", async () => {
    const calls = mockApi(() => jsonResponse({ items: [ACME], next_cursor: null, total: 1 }))
    const user = userEvent.setup()
    renderSearch()

    await user.click(screen.getByRole("button", { name: i18n.t("search.title") }))
    const input = await screen.findByRole("combobox")

    // Un solo carácter no llega a la API: el mínimo son dos.
    await user.type(input, "a")
    await wait(350)
    expect(calls).toHaveLength(0)
    expect(screen.getByText(i18n.t("search.minChars"))).toBeInTheDocument()

    await user.type(input, "c")
    await screen.findByText(ACME.name)

    expect(calls).toHaveLength(1)
    expect(calls[0].pathname).toBe("/api/companies")
    expect(calls[0].searchParams.get("q")).toBe("ac")
    expect(calls[0].searchParams.get("limit")).toBe("8")

    // Nombre, dominio y relación: la fila que pide la tarea.
    expect(screen.getByText(ACME.domain!)).toBeInTheDocument()
    expect(screen.getByText(i18n.t("companies:relationship.client"))).toBeInTheDocument()
  })

  it("opens the highlighted company with Enter and closes the palette", async () => {
    mockApi(() => jsonResponse({ items: [ACME, NORTEC], next_cursor: null, total: 2 }))
    const user = userEvent.setup()
    renderSearch()

    await user.click(screen.getByRole("button", { name: i18n.t("search.title") }))
    const input = await screen.findByRole("combobox")
    await user.type(input, "acme")
    await screen.findByText(ACME.name)

    await user.keyboard("{Enter}")

    expect(screen.getByTestId("location")).toHaveTextContent(`/companies/${ACME.id}`)
    await waitFor(() => expect(searchInput()).toBeNull())
  })

  it("moves the selection with the arrow keys before Enter", async () => {
    mockApi(() =>
      jsonResponse({ items: [ACME, ACME_NORTE], next_cursor: null, total: 2 })
    )
    const user = userEvent.setup()
    renderSearch()

    await user.click(screen.getByRole("button", { name: i18n.t("search.title") }))
    const input = await screen.findByRole("combobox")
    await user.type(input, "acme")
    await screen.findByText(ACME.name)
    expect(screen.getByText(ACME_NORTE.name)).toBeInTheDocument()

    // El primer resultado arranca seleccionado; bajar una vez selecciona el
    // segundo, y Enter abre ese, no el primero.
    await user.keyboard("{ArrowDown}{Enter}")

    expect(screen.getByTestId("location")).toHaveTextContent(`/companies/${ACME_NORTE.id}`)
  })

  it("closes with Escape", async () => {
    mockApi(() => jsonResponse({ items: [ACME], next_cursor: null, total: 1 }))
    const user = userEvent.setup()
    renderSearch()

    await user.click(screen.getByRole("button", { name: i18n.t("search.title") }))
    await screen.findByRole("combobox")

    await user.keyboard("{Escape}")

    await waitFor(() => expect(searchInput()).toBeNull())
  })

  it("shows an empty state when the API returns no rows", async () => {
    mockApi(() => jsonResponse({ items: [], next_cursor: null, total: 0 }))
    const user = userEvent.setup()
    renderSearch()

    await user.click(screen.getByRole("button", { name: i18n.t("search.title") }))
    const input = await screen.findByRole("combobox")
    await user.type(input, "zzz")

    expect(await screen.findByText(i18n.t("search.noResults", { query: "zzz" }))).toBeInTheDocument()
  })

  it("stays open and silent when the API fails", async () => {
    mockApi(() => jsonResponse({ code: "internal", status: 500, message: "boom" }, 500))
    const user = userEvent.setup()
    renderSearch()

    await user.click(screen.getByRole("button", { name: i18n.t("search.title") }))
    const input = await screen.findByRole("combobox")
    await user.type(input, "acme")

    // Sin banner de error y sin excepción: la paleta sigue viva.
    expect(await screen.findByText(i18n.t("search.noResults", { query: "acme" }))).toBeInTheDocument()
    expect(searchInput()).not.toBeNull()
  })
})

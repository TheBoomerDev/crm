import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import * as React from "react"
import { afterEach, describe, expect, it, vi } from "vitest"

import { CompanyPicker, type CompanyChoice } from "@/components/company-picker"
import type { CompanySummary } from "@/features/companies/types"
import i18n from "@/lib/i18n"

/**
 * La red se mockea, no el hook: el picker llama a la misma URL que producción
 * (`/api/companies?q=…&limit=8`), así que lo que se prueba es el cableado —
 * debounce, mínimo de caracteres, filas y confirmación antes de crear.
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

const CREATED: CompanySummary = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b20",
  name: "Zeta Nuevo",
  relationship: "prospect",
  business_line_ids: [],
  tags: [],
  updated_at: "2026-11-26T10:00:00Z",
  created_at: "2026-11-26T10:00:00Z",
  deleted_at: null,
}

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

type Call = { url: URL; method: string; body: string | null }

function mockApi(handler: (url: URL, method: string) => Response) {
  const calls: Call[] = []

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost")
      const method = (init?.method ?? "GET").toUpperCase()
      calls.push({ url, method, body: typeof init?.body === "string" ? init.body : null })
      return handler(url, method)
    })
  )

  return calls
}

function Harness({ allowCreate }: { allowCreate: boolean }) {
  const [value, setValue] = React.useState<CompanyChoice>(null)

  return (
    <div>
      <CompanyPicker
        id="company"
        label="Company"
        value={value}
        onChange={setValue}
        allowCreate={allowCreate}
      />
      <output data-testid="selection">{value ? `${value.id}|${value.name}` : "none"}</output>
    </div>
  )
}

function renderPicker(allowCreate = false) {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })

  return render(
    <QueryClientProvider client={queryClient}>
      <Harness allowCreate={allowCreate} />
    </QueryClientProvider>
  )
}

async function openPicker() {
  const user = userEvent.setup()
  await user.click(screen.getByRole("button", { name: "Company" }))
  const input = await screen.findByRole("combobox")
  return { user, input }
}

const wait = (ms: number) => new Promise((resolve) => window.setTimeout(resolve, ms))

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("CompanyPicker", () => {
  it("does not query with one character and lists name and domain with two", async () => {
    const calls = mockApi((url) =>
      url.pathname === "/api/companies"
        ? jsonResponse({ items: [ACME], next_cursor: null, total: 1 })
        : jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    )

    renderPicker()
    const { user, input } = await openPicker()

    // Un carácter no llega a la API: el mínimo son dos.
    await user.type(input, "a")
    await wait(350)
    expect(calls).toHaveLength(0)
    expect(screen.getByText(i18n.t("picker.minChars"))).toBeInTheDocument()

    await user.type(input, "c")
    expect(await screen.findByText(ACME.name)).toBeInTheDocument()
    expect(screen.getByText(ACME.domain!)).toBeInTheDocument()

    expect(calls).toHaveLength(1)
    expect(calls[0].url.pathname).toBe("/api/companies")
    expect(calls[0].url.searchParams.get("q")).toBe("ac")
    expect(calls[0].url.searchParams.get("limit")).toBe("8")

    await user.click(screen.getByText(ACME.name))
    expect(screen.getByTestId("selection")).toHaveTextContent(`${ACME.id}|${ACME.name}`)
  })

  it("stays usable when the search returns no rows", async () => {
    mockApi(() =>
      jsonResponse({ items: [], next_cursor: null, total: 0 })
    )

    renderPicker()
    const { user, input } = await openPicker()

    await user.type(input, "zz")

    expect(
      await screen.findByText(i18n.t("picker.noResults", { query: "zz" }))
    ).toBeInTheDocument()
    // Sin `allowCreate`, un vacío no ofrece crear nada.
    expect(screen.queryByText(i18n.t("picker.createCompany", { name: "zz" }))).toBeNull()
    expect(screen.getByRole("combobox")).toBeInTheDocument()
  })

  it("asks for confirmation before creating a company on the fly", async () => {
    const calls = mockApi((url, method) => {
      if (url.pathname !== "/api/companies") {
        return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
      }
      if (method === "POST") return jsonResponse(CREATED, 201)
      return jsonResponse({ items: [], next_cursor: null, total: 0 })
    })

    renderPicker(true)
    const { user, input } = await openPicker()

    await user.type(input, "Zeta Nuevo")

    const createRow = await screen.findByText(
      i18n.t("picker.createCompany", { name: "Zeta Nuevo" })
    )
    // Abrir la fila no crea nada todavía.
    expect(calls.some((call) => call.method === "POST")).toBe(false)

    await user.click(createRow)

    expect(
      await screen.findByText(i18n.t("picker.createTitle", { name: "Zeta Nuevo" }))
    ).toBeInTheDocument()
    expect(calls.some((call) => call.method === "POST")).toBe(false)

    await user.click(screen.getByRole("button", { name: i18n.t("picker.createConfirm") }))

    await waitFor(() => {
      expect(screen.getByTestId("selection")).toHaveTextContent(`${CREATED.id}|${CREATED.name}`)
    })

    const post = calls.find((call) => call.method === "POST")
    expect(post?.url.pathname).toBe("/api/companies")
    expect(JSON.parse(post?.body ?? "{}")).toMatchObject({ name: "Zeta Nuevo" })
  })
})

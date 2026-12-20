import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import * as React from "react"
import { afterEach, describe, expect, it, vi } from "vitest"

import { ContactPicker, type ContactChoice } from "@/components/contact-picker"
import type { ContactSummary } from "@/features/contacts/types"
import i18n from "@/lib/i18n"

/**
 * Mismo criterio que `CompanyPicker`: se mockea la red y se comprueba el
 * cableado. La fila del contacto solo trae `company_id`, así que el nombre de
 * la empresa tiene que salir del directorio cacheado — y se prueba que aparece.
 */

const COMPANY_ID = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10"
const COMPANY_NAME = "Acme Iberia"

const MARTA: ContactSummary = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c01",
  first_name: "Marta",
  last_name: "Ruiz",
  full_name: "Marta Ruiz",
  email: "marta.ruiz@acme.es",
  company_id: COMPANY_ID,
  is_primary: false,
  status: "active",
  tags: [],
  updated_at: "2026-11-20T09:30:00Z",
  created_at: "2026-01-10T08:00:00Z",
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

function Harness() {
  const [value, setValue] = React.useState<ContactChoice>(null)

  return (
    <div>
      <ContactPicker id="contact" label="Contact" value={value} onChange={setValue} />
      <output data-testid="selection">{value ? `${value.id}|${value.name}` : "none"}</output>
    </div>
  )
}

function renderPicker() {
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } })

  return render(
    <QueryClientProvider client={queryClient}>
      <Harness />
    </QueryClientProvider>
  )
}

const wait = (ms: number) => new Promise((resolve) => window.setTimeout(resolve, ms))

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("ContactPicker", () => {
  it("queries with two characters and shows name, company and email", async () => {
    const calls = mockApi((url) => {
      if (url.pathname === "/api/contacts") {
        return jsonResponse({ items: [MARTA], next_cursor: null, total: 1 })
      }
      if (url.pathname === "/api/companies") {
        return jsonResponse({
          items: [
            {
              id: COMPANY_ID,
              name: COMPANY_NAME,
              domain: "acme.es",
              relationship: "client",
            },
          ],
          next_cursor: null,
          total: 1,
        })
      }
      return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    })

    renderPicker()
    const user = userEvent.setup()

    await user.click(screen.getByRole("button", { name: "Contact" }))
    const input = await screen.findByRole("combobox")

    await user.type(input, "m")
    await wait(350)
    expect(calls.filter((url) => url.pathname === "/api/contacts")).toHaveLength(0)
    expect(screen.getByText(i18n.t("picker.minChars"))).toBeInTheDocument()

    await user.type(input, "a")

    expect(await screen.findByText(MARTA.full_name)).toBeInTheDocument()
    expect(await screen.findByText(MARTA.email!)).toBeInTheDocument()
    expect(await screen.findByText(COMPANY_NAME)).toBeInTheDocument()

    const search = calls.find((url) => url.pathname === "/api/contacts")
    expect(search?.searchParams.get("q")).toBe("ma")
    expect(search?.searchParams.get("limit")).toBe("8")

    await user.click(screen.getByText(MARTA.full_name))
    expect(screen.getByTestId("selection")).toHaveTextContent(`${MARTA.id}|${MARTA.full_name}`)
  })

  it("shows an empty state instead of breaking when the API returns no rows", async () => {
    mockApi((url) =>
      url.pathname === "/api/companies"
        ? jsonResponse({ items: [], next_cursor: null, total: 0 })
        : jsonResponse({ items: [], next_cursor: null, total: 0 })
    )

    renderPicker()
    const user = userEvent.setup()

    await user.click(screen.getByRole("button", { name: "Contact" }))
    const input = await screen.findByRole("combobox")
    await user.type(input, "zz")

    expect(
      await screen.findByText(i18n.t("picker.noResults", { query: "zz" }))
    ).toBeInTheDocument()
    expect(screen.getByRole("combobox")).toBeInTheDocument()
  })
})

import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import CompaniesPage from "@/features/companies/companies-page"
import type { CompanySummary } from "@/features/companies/types"
import i18n from "@/lib/i18n"

/**
 * The network is mocked, not the business: the page talks to `fetch` exactly as
 * in production (same `api.ts`, same URLs, same JSON envelope), so the
 * assertions cover the wiring — filters in the URL, request parameters, empty
 * and error states — and not a fake hook.
 */

const ACME_NAME = "Acme Iberia"
const ACME_DOMAIN = "acme.es"
const NORTEC_NAME = "Nortec"

const Q_PARAM = "q"
const LIMIT_PARAM = "limit"
const CURSOR_PARAM = "cursor"
const RELATIONSHIP_PARAM = "relationship"

const FIXTURE: CompanySummary[] = [
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10",
    name: ACME_NAME,
    domain: ACME_DOMAIN,
    relationship: "client",
    business_line_ids: [],
    tags: ["inbound"],
    updated_at: "2026-11-20T09:30:00Z",
    created_at: "2026-01-10T08:00:00Z",
    deleted_at: null,
  },
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b11",
    name: NORTEC_NAME,
    domain: "nortec.com",
    relationship: "prospect",
    business_line_ids: [],
    tags: [],
    updated_at: "2026-11-18T15:00:00Z",
    created_at: "2026-02-02T10:00:00Z",
    deleted_at: null,
  },
]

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

function searchParam(url: URL | undefined, name: string) {
  return url ? url.searchParams.get(name) : null
}

function LocationProbe() {
  const location = useLocation()
  return <output data-testid="location">{location.search}</output>
}

function renderPage(initialEntry = "/companies") {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[initialEntry]}>
        <LocationProbe />
        <CompaniesPage />
      </MemoryRouter>
    </QueryClientProvider>
  )
}

function tableName() {
  return i18n.t("companies:title")
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("CompaniesPage", () => {
  it("renders the rows served by GET /api/companies", async () => {
    const calls = mockApi(() =>
      jsonResponse({ items: FIXTURE, next_cursor: null, total: FIXTURE.length })
    )

    renderPage()

    const table = await screen.findByRole("table", { name: tableName() })
    expect(within(table).getByText(ACME_NAME)).toBeInTheDocument()
    expect(within(table).getByText(ACME_DOMAIN)).toBeInTheDocument()
    expect(within(table).getByText(NORTEC_NAME)).toBeInTheDocument()

    expect(calls).toHaveLength(1)
    expect(calls[0].pathname).toBe("/api/companies")
    expect(searchParam(calls[0], LIMIT_PARAM)).toBe("50")
    expect(searchParam(calls[0], CURSOR_PARAM)).toBeNull()
  })

  it("keeps the relationship filter in the URL and in the request", async () => {
    const user = userEvent.setup()
    const calls = mockApi(() =>
      jsonResponse({ items: FIXTURE, next_cursor: null, total: FIXTURE.length })
    )

    renderPage()
    await screen.findByRole("table", { name: tableName() })

    const clientLabel = i18n.t("companies:relationship.client")
    await user.click(screen.getByRole("button", { name: clientLabel }))

    await waitFor(() => {
      expect(screen.getByTestId("location").textContent).toContain(
        `${RELATIONSHIP_PARAM}=client`
      )
    })

    // The chip shows the active filter and can remove it.
    const chipLabel = i18n.t("companies:filters.chip.relationship", { value: clientLabel })
    expect(
      screen.getByRole("button", { name: i18n.t("companies:filters.remove", { label: chipLabel }) })
    ).toBeInTheDocument()

    await waitFor(() => {
      expect(searchParam(calls.at(-1), RELATIONSHIP_PARAM)).toBe("client")
    })
  })

  it("shows the empty state with a CTA when there are no companies", async () => {
    mockApi(() => jsonResponse({ items: [], next_cursor: null, total: 0 }))

    renderPage()

    expect(await screen.findByText(i18n.t("companies:empty.title"))).toBeInTheDocument()
    expect(screen.getByText(i18n.t("companies:empty.description"))).toBeInTheDocument()
    expect(
      screen.getAllByRole("button", { name: i18n.t("companies:empty.action") }).length
    ).toBeGreaterThan(0)
  })

  it("debounces the search box before touching the URL", async () => {
    const user = userEvent.setup()
    const calls = mockApi(() =>
      jsonResponse({ items: FIXTURE, next_cursor: null, total: FIXTURE.length })
    )

    renderPage()
    await screen.findByRole("table", { name: tableName() })

    const search = screen.getByLabelText(i18n.t("companies:searchPlaceholder"))
    await user.type(search, "acme")

    expect(screen.getByTestId("location").textContent).not.toContain(`${Q_PARAM}=acme`)

    await waitFor(
      () => {
        expect(screen.getByTestId("location").textContent).toContain(`${Q_PARAM}=acme`)
      },
      { timeout: 2000 }
    )

    await waitFor(() => {
      expect(searchParam(calls.at(-1), Q_PARAM)).toBe("acme")
    })
  })

  it("shows the selection bar when a row is checked", async () => {
    const user = userEvent.setup()
    mockApi(() => jsonResponse({ items: FIXTURE, next_cursor: null, total: FIXTURE.length }))

    renderPage()
    const table = await screen.findByRole("table", { name: tableName() })

    const rowCheckbox = within(table).getAllByLabelText(i18n.t("table.selectRow"))[0]
    await user.click(rowCheckbox)

    expect(
      screen.getByText(i18n.t("companies:selection.count", { count: 1 }))
    ).toBeInTheDocument()

    await user.click(screen.getByRole("button", { name: i18n.t("companies:selection.clear") }))
    expect(
      screen.queryByText(i18n.t("companies:selection.count", { count: 1 }))
    ).not.toBeInTheDocument()
  })

  it("reports an expired session without retrying the request", async () => {
    const calls = mockApi(() =>
      jsonResponse({ error: "unauthenticated", code: "unauthenticated" }, 401)
    )

    renderPage()

    expect(await screen.findByRole("alert")).toHaveTextContent(
      i18n.t("companies:error.unauthorized")
    )
    expect(calls).toHaveLength(1)
    expect(
      screen.queryByRole("button", { name: i18n.t("table.retry") })
    ).not.toBeInTheDocument()
  })
})

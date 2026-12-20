import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import { CompanyDetail } from "@/features/companies/company-detail"
import type {
  CompanyContact,
  CompanyDetail as CompanyDetailData,
} from "@/features/companies/detail-types"
import i18n from "@/lib/i18n"

/**
 * Network-level mock: the page uses the same `api.ts`, URLs and envelopes as in
 * production, so these tests cover the wiring (endpoints, query params, tabs,
 * the real timeline and its cursor, confirmation before archiving) instead of
 * a fake hook.
 */

const COMPANY_ID = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10"
const COMPANY_NAME = "Acme Iberia"
const COMPANY_DOMAIN = "acme.es"
const OWNER_ID = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b99"

const CONTACTS: CompanyContact[] = [
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c01",
    first_name: "Marta",
    last_name: "Ruiz",
    full_name: "Marta Ruiz",
    email: "marta.ruiz@acme.es",
    job_title: "Head of Operations",
    is_primary: true,
    status: "active",
  },
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c02",
    first_name: "Diego",
    last_name: "Ferrán",
    full_name: "Diego Ferrán",
    email: "diego@acme.es",
    job_title: "Buyer",
    status: "active",
  },
]

const DETAIL: CompanyDetailData = {
  id: COMPANY_ID,
  name: COMPANY_NAME,
  domain: COMPANY_DOMAIN,
  industry: "Logistics",
  size: "51-200",
  legal_name: "Acme Iberia SL",
  website: "https://acme.es",
  city: "Valencia",
  country: "ES",
  address: "Calle Mayor 12",
  postal_code: "46001",
  phone: "+34961000000",
  source: "referral",
  relationship: "client",
  owner_id: OWNER_ID,
  business_line_ids: [],
  tags: ["inbound", "madrid"],
  notes: "Renovación en 2027: revisar el volumen antes de la propuesta.",
  created_at: "2026-01-10T08:00:00Z",
  updated_at: "2026-11-20T09:30:00Z",
  deleted_at: null,
  counts: { contacts: 2, deals: 3, open_deals: 2, open_tasks: 0 },
  next_action: null,
}

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

type Recorded = { url: URL; method: string; body?: string }

type Handlers = {
  detail?: (method: string) => Response
  contacts?: () => Response
  timeline?: (url: URL) => Response
  list?: () => Response
  merge?: () => Response
}

function mockApi(handlers: Handlers = {}) {
  const calls: Recorded[] = []

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost")
      const method = (init?.method ?? "GET").toUpperCase()
      calls.push({ url, method, body: typeof init?.body === "string" ? init.body : undefined })

      if (url.pathname === `/api/companies/${COMPANY_ID}`) {
        return handlers.detail?.(method) ?? jsonResponse(DETAIL)
      }
      if (url.pathname === `/api/companies/${COMPANY_ID}/timeline`) {
        return (
          handlers.timeline?.(url) ??
          jsonResponse({ items: [], next_cursor: null, total: 0 })
        )
      }
      if (url.pathname === "/api/companies") {
        return (
          handlers.list?.() ?? jsonResponse({ items: [], next_cursor: null, total: 0 })
        )
      }
      if (url.pathname === "/api/companies/merge") {
        return handlers.merge?.() ?? jsonResponse({ error: "boom", code: "internal" }, 500)
      }
      if (url.pathname === "/api/contacts") {
        return (
          handlers.contacts?.() ??
          jsonResponse({ items: CONTACTS, next_cursor: null, total: CONTACTS.length })
        )
      }
      return jsonResponse({ error: "not found", code: "not_found" }, 404)
    })
  )

  return calls
}


/** ISO local de `days` días atrás a la hora indicada: la agrupación es local. */
function atDaysAgo(days: number, hour: number) {
  const date = new Date()
  date.setDate(date.getDate() - days)
  date.setHours(hour, 0, 0, 0)
  return date.toISOString()
}

type TimelineRow = {
  id: string
  kind: string
  type: string
  title: string
  summary: string | null
  at: string
  status: string
  priority: string
  company: { id: string; name: string } | null
  contacts: Array<{ id: string; full_name: string }>
}

const TIMELINE_TODAY: TimelineRow[] = [
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4d01",
    kind: "task",
    type: "email",
    title: "Enviar propuesta revisada",
    summary: "Revisar el precio antes de mandarla",
    at: atDaysAgo(0, 10),
    status: "open",
    priority: "high",
    company: { id: COMPANY_ID, name: COMPANY_NAME },
    contacts: [{ id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c01", full_name: "Marta Ruiz" }],
  },
  {
    id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4d02",
    kind: "interaction",
    type: "call",
    title: "Llamada con Marta",
    summary: null,
    at: atDaysAgo(0, 9),
    status: "done",
    priority: "normal",
    company: { id: COMPANY_ID, name: COMPANY_NAME },
    contacts: [{ id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c01", full_name: "Marta Ruiz" }],
  },
]

const TIMELINE_YESTERDAY: TimelineRow = {
  id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4d03",
  kind: "interaction",
  type: "meeting",
  title: "Reunión de seguimiento",
  summary: "Repaso del trimestre",
  at: atDaysAgo(1, 12),
  status: "done",
  priority: "normal",
  company: { id: COMPANY_ID, name: COMPANY_NAME },
  contacts: [{ id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c02", full_name: "Diego Ferrán" }],
}

function renderDetail(id = COMPANY_ID, tab?: string) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  })

  const entry = `/companies/${id}${tab ? `?tab=${tab}` : ""}`

  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[entry]}>
        <Routes>
          <Route
            path="/companies/:id"
            element={
              <>
                <LocationProbe />
                <CompanyDetail />
              </>
            }
          />
          <Route path="/companies" element={<p>companies list</p>} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>
  )
}

/** La pestaña activa vive en la URL: se comprueba leyendo la ubicación real. */
function LocationProbe() {
  const location = useLocation()
  return <p data-testid="location">{`${location.pathname}${location.search}`}</p>
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("CompanyDetail", () => {
  it("renders the header and the real counters from GET /api/companies/:id", async () => {
    const calls = mockApi()

    renderDetail()

    expect(
      await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })
    ).toBeInTheDocument()

    const domainLink = screen.getByRole("link", { name: COMPANY_DOMAIN })
    expect(domainLink).toHaveAttribute("href", `https://${COMPANY_DOMAIN}`)
    expect(domainLink).toHaveAttribute("target", "_blank")

    expect(
      screen.getByText(i18n.t("companies:relationship.client"))
    ).toBeInTheDocument()
    expect(screen.getByText("inbound")).toBeInTheDocument()
    expect(screen.getByText("madrid")).toBeInTheDocument()
    expect(screen.getByText("Acme Iberia SL")).toBeInTheDocument()
    expect(screen.getByText("https://acme.es")).toBeInTheDocument()
    expect(screen.getByText(OWNER_ID)).toBeInTheDocument()

    // ISO dates are formatted for the active language, not printed raw.
    expect(
      screen.getByText(i18n.t("companies:detail.meta.updated", { date: "20 Nov 2026" }))
    ).toBeInTheDocument()

    const counts = screen.getByTestId("company-counts")
    expect(
      within(counts).getByText(i18n.t("companies:detail.counts.contacts")).parentElement
    ).toHaveTextContent("2")
    expect(
      within(counts).getByText(i18n.t("companies:detail.counts.deals")).parentElement
    ).toHaveTextContent("3")
    expect(
      within(counts).getByText(i18n.t("companies:detail.counts.openDeals")).parentElement
    ).toHaveTextContent("2")
    expect(
      within(counts).getByText(i18n.t("companies:detail.counts.openTasks")).parentElement
    ).toHaveTextContent("0")

    const detailCall = calls.find((call) => call.url.pathname === `/api/companies/${COMPANY_ID}`)
    expect(detailCall?.method).toBe("GET")
  })

  it("shows the next-action block with no follow-up and a working CTA", async () => {
    const user = userEvent.setup()
    mockApi()

    renderDetail()

    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })

    expect(screen.getByText(i18n.t("companies:detail.nextAction.none"))).toBeInTheDocument()
    expect(
      screen.getByText(i18n.t("companies:detail.nextAction.noneDescription"))
    ).toBeInTheDocument()

    const cta = screen.getByRole("button", { name: i18n.t("companies:detail.nextAction.create") })
    expect(cta).toBeEnabled()

    await user.click(cta)

    // El diálogo real se abre con la empresa ya puesta: nada de botones muertos.
    expect(
      await screen.findByRole("heading", { name: i18n.t("activities:dialog.createTitle") })
    ).toBeInTheDocument()
    await user.click(screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.context") }))
    expect(screen.getAllByText(COMPANY_NAME).length).toBeGreaterThanOrEqual(2)
  })

  it("lists the company contacts in the contacts tab", async () => {
    const calls = mockApi()

    renderDetail(COMPANY_ID, "contacts")

    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })

    const list = await screen.findByRole("list", {
      name: i18n.t("companies:detail.contacts.listLabel"),
    })
    expect(within(list).getAllByRole("listitem")).toHaveLength(2)
    expect(within(list).getByText("Marta Ruiz")).toBeInTheDocument()
    expect(within(list).getByText("Head of Operations")).toBeInTheDocument()
    expect(within(list).getByRole("link", { name: "marta.ruiz@acme.es" })).toHaveAttribute(
      "href",
      "mailto:marta.ruiz@acme.es"
    )
    expect(within(list).getByText("Diego Ferrán")).toBeInTheDocument()
    expect(within(list).getByText("Buyer")).toBeInTheDocument()

    const contactsCall = calls.find((call) => call.url.pathname === "/api/contacts")
    expect(contactsCall?.url.searchParams.get("company_id")).toBe(COMPANY_ID)
  })

  it("opens contact creation from the contacts tab with the company preselected", async () => {
    const user = userEvent.setup()
    mockApi()

    renderDetail(COMPANY_ID, "contacts")
    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })
    await user.click(
      screen.getByRole("button", { name: i18n.t("companies:detail.contacts.create") })
    )

    expect(
      await screen.findByRole("heading", { name: i18n.t("contacts:form.title") })
    ).toBeInTheDocument()
    expect(screen.getByLabelText(i18n.t("contacts:form.companyLabel"))).toHaveTextContent(
      COMPANY_NAME
    )
  })

  it("opens activity creation from the activities tab with the company preselected", async () => {
    const user = userEvent.setup()
    mockApi()

    renderDetail(COMPANY_ID, "activities")
    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })
    await user.click(
      screen.getByRole("button", { name: i18n.t("companies:detail.activities.create") })
    )

    expect(
      await screen.findByRole("heading", { name: i18n.t("activities:dialog.createTitle") })
    ).toBeInTheDocument()
    await user.click(
      screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.context") })
    )
    expect(screen.getByLabelText(i18n.t("activities:dialog.companyLabel"))).toHaveTextContent(
      COMPANY_NAME
    )
  })

  it("switches tabs through the URL and keeps the tab after a reload", async () => {
    const user = userEvent.setup()
    mockApi()

    const view = renderDetail()

    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })
    expect(screen.getByTestId("location")).toHaveTextContent(`/companies/${COMPANY_ID}`)

    await user.click(
      screen.getByRole("tab", { name: new RegExp(i18n.t("companies:detail.tabs.contacts")) })
    )

    expect(screen.getByTestId("location")).toHaveTextContent(
      `/companies/${COMPANY_ID}?tab=contacts`
    )
    expect(
      await screen.findByRole("list", { name: i18n.t("companies:detail.contacts.listLabel") })
    ).toBeInTheDocument()

    // «Recargar» con la pestaña en la URL pinta la misma pestaña sin clics.
    view.unmount()
    renderDetail(COMPANY_ID, "contacts")
    expect(
      await screen.findByRole("list", { name: i18n.t("companies:detail.contacts.listLabel") })
    ).toBeInTheDocument()
    expect(screen.getByTestId("location")).toHaveTextContent(
      `/companies/${COMPANY_ID}?tab=contacts`
    )
  })

  it("shows an honest empty recent history and jumps to the full one", async () => {
    const user = userEvent.setup()
    mockApi()

    renderDetail()

    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })

    expect(
      await screen.findByText(i18n.t("companies:detail.recent.emptyTitle"))
    ).toBeInTheDocument()

    await user.click(
      screen.getByRole("button", { name: i18n.t("companies:detail.recent.openAll") })
    )

    expect(screen.getByTestId("location")).toHaveTextContent(
      `/companies/${COMPANY_ID}?tab=activities`
    )
    expect(await screen.findByText(i18n.t("common:timeline.empty"))).toBeInTheDocument()
    expect(
      screen.queryByRole("button", { name: i18n.t("common:timeline.loadMore") })
    ).not.toBeInTheDocument()
  })

  it("shows an honest opportunities tab with a way to the pipeline", async () => {
    const user = userEvent.setup()
    mockApi()

    renderDetail()

    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })

    await user.click(screen.getByRole("tab", { name: new RegExp(i18n.t("companies:detail.tabs.deals")) }))

    expect(
      screen.getByText(i18n.t("companies:detail.deals.emptyTitle"))
    ).toBeInTheDocument()
    expect(
      screen.getByRole("link", { name: i18n.t("companies:detail.deals.openPipeline") })
    ).toHaveAttribute("href", "/pipeline")
    expect(
      screen.getByText(i18n.t("companies:detail.pending.note"))
    ).toBeInTheDocument()
  })

  it("renders the company notes when the API sends them", async () => {
    const user = userEvent.setup()
    mockApi()

    renderDetail()

    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })

    await user.click(screen.getByRole("tab", { name: i18n.t("companies:detail.tabs.notes") }))

    expect(
      screen.getByText("Renovación en 2027: revisar el volumen antes de la propuesta.")
    ).toBeInTheDocument()
  })

  it("groups the real timeline by day and asks for the next page with the cursor", async () => {
    const user = userEvent.setup()
    const calls = mockApi({
      timeline: (url) => {
        if (url.searchParams.get("cursor") === "page-2") {
          return jsonResponse({
            items: [TIMELINE_YESTERDAY],
            next_cursor: null,
            total: 3,
          })
        }
        return jsonResponse({
          items: TIMELINE_TODAY,
          next_cursor: "page-2",
          total: 3,
        })
      },
    })

    renderDetail(COMPANY_ID, "activities")

    // Dos actividades de hoy: una acción abierta y una interacción hecha.
    expect(await screen.findByText("Enviar propuesta revisada")).toBeInTheDocument()
    expect(screen.getByText("Llamada con Marta")).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { level: 3, name: i18n.t("common:timeline.today") })
    ).toBeInTheDocument()
    expect(screen.getByText(i18n.t("activities:status.open"))).toBeInTheDocument()
    expect(screen.getAllByText(i18n.t("activities:status.done")).length).toBeGreaterThan(0)
    expect(
      screen.getByRole("img", { name: i18n.t("activities:types.email") })
    ).toBeInTheDocument()
    // Cada fila enlaza a su contacto y a su empresa; la pestaña Contactos
    // añade el enlace del mismo contacto con el mismo destino.
    const contactLinks = screen.getAllByRole("link", { name: "Marta Ruiz" })
    expect(contactLinks.length).toBeGreaterThanOrEqual(2)
    for (const link of contactLinks) {
      expect(link).toHaveAttribute("href", "/contacts/0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c01")
    }
    const companyLinks = screen.getAllByRole("link", { name: COMPANY_NAME })
    expect(companyLinks.length).toBeGreaterThanOrEqual(2)
    for (const link of companyLinks) {
      expect(link).toHaveAttribute("href", `/companies/${COMPANY_ID}`)
    }

    // «Ver más» pide el siguiente cursor y añade el día de ayer.
    await user.click(screen.getByRole("button", { name: i18n.t("common:timeline.loadMore") }))

    expect(await screen.findByText("Reunión de seguimiento")).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { level: 3, name: i18n.t("common:timeline.yesterday") })
    ).toBeInTheDocument()
    expect(screen.getAllByRole("heading", { level: 3 })).toHaveLength(2)

    const secondPage = calls.find(
      (call) => call.url.pathname === `/api/companies/${COMPANY_ID}/timeline` &&
        call.url.searchParams.get("cursor") === "page-2"
    )
    expect(secondPage).toBeDefined()
    expect(
      screen.queryByRole("button", { name: i18n.t("common:timeline.loadMore") })
    ).not.toBeInTheDocument()
  })

  it("asks for confirmation before archiving and then sends the DELETE", async () => {
    const user = userEvent.setup()
    let archived = false

    const calls = mockApi({
      detail: (method) => {
        if (method === "DELETE") {
          archived = true
          return jsonResponse({ ...DETAIL, deleted_at: "2026-11-26T12:00:00Z" })
        }
        return jsonResponse(
          archived ? { ...DETAIL, deleted_at: "2026-11-26T12:00:00Z" } : DETAIL
        )
      },
    })

    renderDetail()
    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })

    await user.click(
      screen.getByRole("button", { name: i18n.t("companies:detail.actions.more") })
    )
    await user.click(
      await screen.findByRole("menuitem", { name: i18n.t("companies:detail.actions.archive") })
    )

    // The dialog names the company and nothing has been deleted yet.
    expect(
      await screen.findByText(
        i18n.t("companies:detail.archive.title", { name: COMPANY_NAME })
      )
    ).toBeInTheDocument()
    expect(calls.some((call) => call.method === "DELETE")).toBe(false)

    await user.click(
      screen.getByRole("button", { name: i18n.t("companies:detail.archive.confirm") })
    )

    await waitFor(() => {
      expect(calls.some((call) => call.method === "DELETE")).toBe(true)
    })
    expect(
      await screen.findByText(i18n.t("companies:detail.meta.archivedBadge"))
    ).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: i18n.t("companies:detail.actions.restore") })
    ).toBeInTheDocument()
  })

  it("opens the create dialog in edit mode with the company values", async () => {
    const user = userEvent.setup()
    mockApi()

    renderDetail()
    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })

    await user.click(
      screen.getByRole("button", { name: i18n.t("companies:detail.actions.edit") })
    )

    expect(
      await screen.findByRole("heading", { name: i18n.t("companies:form.editTitle") })
    ).toBeInTheDocument()
    expect(screen.getByLabelText(i18n.t("companies:form.nameLabel"))).toHaveValue(COMPANY_NAME)
    expect(screen.getByRole("textbox", { name: /domain/i })).toHaveValue(COMPANY_DOMAIN)
    expect(screen.getByLabelText(i18n.t("companies:form.fields.industry"))).toHaveValue("Logistics")
    expect(screen.getByLabelText(i18n.t("companies:form.fields.size"))).toHaveValue("51-200")
    expect(screen.getByLabelText(i18n.t("companies:form.fields.city"))).toHaveValue("Valencia")
    expect(screen.getByLabelText(i18n.t("companies:form.fields.address"))).toHaveValue("Calle Mayor 12")
    expect(screen.getByLabelText(i18n.t("companies:form.fields.country"))).toHaveValue("ES")
    expect(screen.getByLabelText(i18n.t("companies:form.fields.source"))).toHaveValue("referral")
    expect(screen.getByRole("textbox", { name: i18n.t("companies:form.fields.notes") })).toHaveValue(DETAIL.notes)
  })

  it("patches edited company details and clears optional fields with null", async () => {
    const user = userEvent.setup()
    const calls = mockApi()

    renderDetail()
    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })
    await user.click(screen.getByRole("button", { name: i18n.t("companies:detail.actions.edit") }))
    await screen.findByRole("heading", { name: i18n.t("companies:form.editTitle") })

    await user.clear(screen.getByLabelText(i18n.t("companies:form.fields.industry")))
    await user.type(screen.getByLabelText(i18n.t("companies:form.fields.industry")), "Renewable energy")
    await user.clear(screen.getByLabelText(i18n.t("companies:form.fields.city")))
    await user.click(screen.getByRole("button", { name: i18n.t("companies:form.saveChanges") }))

    await waitFor(() => {
      expect(calls.some((call) => call.method === "PATCH")).toBe(true)
    })
    const patch = calls.find((call) => call.method === "PATCH")
    expect(JSON.parse(patch?.body ?? "{}")).toMatchObject({
      industry: "Renewable energy",
      city: null,
    })
  })


  it("merges after resolving the loser by domain and an explicit confirmation", async () => {
    const user = userEvent.setup()
    const loserId = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b11"

    const calls = mockApi({
      list: () =>
        jsonResponse({
          items: [
            {
              id: loserId,
              name: "Nortec",
              domain: "nortec.com",
              relationship: "prospect",
              business_line_ids: [],
              tags: [],
              updated_at: "2026-11-18T15:00:00Z",
              created_at: "2026-02-02T10:00:00Z",
              deleted_at: null,
            },
          ],
          next_cursor: null,
          total: 1,
        }),
      merge: () =>
        jsonResponse({
          winner_id: COMPANY_ID,
          loser_id: loserId,
          moved: { contacts: 2, activities: 0, deals: 1 },
          already_merged: false,
          winner: DETAIL,
        }),
    })

    renderDetail()
    await screen.findByRole("heading", { level: 1, name: COMPANY_NAME })

    await user.click(
      screen.getByRole("button", { name: i18n.t("companies:detail.actions.more") })
    )
    await user.click(
      await screen.findByRole("menuitem", { name: i18n.t("companies:detail.actions.merge") })
    )

    const submit = screen.getByRole("button", { name: i18n.t("companies:detail.merge.submit") })
    await user.type(
      screen.getByLabelText(i18n.t("companies:detail.merge.loserLabel")),
      "nortec.com"
    )
    expect(submit).toBeDisabled()
    expect(calls.some((call) => call.url.pathname === "/api/companies/merge")).toBe(false)

    await user.click(
      screen.getByLabelText(i18n.t("companies:detail.merge.confirmLabel"))
    )
    expect(submit).toBeEnabled()
    await user.click(submit)

    await waitFor(() => {
      expect(calls.some((call) => call.url.pathname === "/api/companies/merge")).toBe(true)
    })

    const mergeCall = calls.find((call) => call.url.pathname === "/api/companies/merge")
    expect(mergeCall?.method).toBe("POST")
    expect(JSON.parse(mergeCall?.body ?? "{}")).toEqual({
      loser_id: loserId,
      keep_notes: true,
      winner_id: COMPANY_ID,
    })
  })

  it("renders the not-found state with a way back when the API answers 404", async () => {
    mockApi({
      detail: () => jsonResponse({ error: "not_found", code: "not_found" }, 404),
    })

    renderDetail()

    expect(
      await screen.findByRole("heading", {
        level: 1,
        name: i18n.t("companies:detail.notFound.title"),
      })
    ).toBeInTheDocument()

    const back = screen.getByRole("link", { name: i18n.t("companies:detail.notFound.action") })
    expect(back).toHaveAttribute("href", "/companies")
    expect(
      screen.getByText(i18n.t("companies:detail.notFound.code"))
    ).toBeInTheDocument()
  })

  it("offers a retry when the API fails for a reason other than 404", async () => {
    mockApi({
      detail: () => jsonResponse({ error: "boom", code: "internal" }, 500),
    })

    renderDetail()

    expect(
      await screen.findByText(i18n.t("companies:detail.error.title"))
    ).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: i18n.t("companies:detail.error.retry") })
    ).toBeInTheDocument()
  })
})

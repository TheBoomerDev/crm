import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, Route, Routes } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import { ContactDetail } from "@/features/contacts/contact-detail"
import type { ContactDetail as ContactDetailData } from "@/features/contacts/types"
import i18n from "@/lib/i18n"

/**
 * Mock a nivel de red: la ficha usa el mismo `api.ts` que en producción, así
 * que el test cubre endpoints, empresa enlazada, canales y el aviso honesto de
 * una timeline `pending`, no un hook falso.
 */

const CONTACT_ID = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4c01"
const COMPANY_ID = "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b10"
const FULL_NAME = "Marta Ruiz"
const JOB_TITLE = "Head of Operations"
const COMPANY_NAME = "Acme Iberia"
const EMAIL = "marta.ruiz@acme.es"
const PHONE = "+34 600 111 222"
const LINKEDIN = "in/marta-ruiz"

const DETAIL: ContactDetailData = {
  id: CONTACT_ID,
  first_name: "Marta",
  last_name: "Ruiz",
  full_name: FULL_NAME,
  email: EMAIL,
  phone: PHONE,
  job_title: JOB_TITLE,
  company_id: COMPANY_ID,
  role_in_company: "decision_maker",
  is_primary: true,
  status: "active",
  owner_id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4b99",
  tags: ["operaciones"],
  updated_at: "2026-11-20T09:30:00Z",
  created_at: "2026-01-10T08:00:00Z",
  deleted_at: null,
  emails_secondary: ["marta@personal.example"],
  linkedin: LINKEDIN,
  notes: "Pide descuento por volumen.",
  source: "manual",
  locale: "es",
  external_ids: { hubspot: "hs-123" },
  company: {
    id: COMPANY_ID,
    name: COMPANY_NAME,
    domain: "acme.es",
    relationship: "client",
    city: "Valencia",
  },
}

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

type Recorded = { url: URL; method: string; body?: string }
type Handlers = {
  detail?: (method: string, body?: string) => Response
  timeline?: () => Response
}

function mockApi(handlers: Handlers = {}) {
  const calls: Recorded[] = []

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost")
      const method = (init?.method ?? "GET").toUpperCase()
      const body = typeof init?.body === "string" ? init.body : undefined
      calls.push({ url, method, body })

      if (url.pathname === `/api/contacts/${CONTACT_ID}/timeline`) {
        return (
          handlers.timeline?.() ??
          jsonResponse({ items: [], next_cursor: null, total: 0 })
        )
      }
      if (url.pathname === `/api/contacts/${CONTACT_ID}`) {
        return handlers.detail?.(method, body) ?? jsonResponse(DETAIL)
      }
      return jsonResponse({ code: "not_found", status: 404, message: "not found" }, 404)
    })
  )

  return calls
}

function renderDetail(id = CONTACT_ID, tab?: string) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  })

  const entry = `/contacts/${id}${tab ? `?tab=${tab}` : ""}`

  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[entry]}>
        <Routes>
          <Route path="/contacts/:id" element={<ContactDetail />} />
          <Route path="/contacts" element={<p>contacts list</p>} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>
  )
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("ContactDetail", () => {
  it("renders the header and the summary fields the API sends", async () => {
    const calls = mockApi()

    renderDetail()

    expect(
      await screen.findByRole("heading", { level: 1, name: FULL_NAME })
    ).toBeInTheDocument()

    // El cargo se ve en la cabecera y en el resumen: los dos vienen del API.
    expect(screen.getAllByText(JOB_TITLE).length).toBeGreaterThanOrEqual(1)
    // El estado aparece en el badge de la cabecera y en el resumen; el badge
    // lleva el tono semántico.
    const statusBadge = screen
      .getAllByText(i18n.t("contacts:status.active"))
      .find((element) => element.getAttribute("data-tone") === "positive")
    expect(statusBadge).toBeDefined()
    expect(screen.getByText(i18n.t("contacts:role.decision_maker"))).toBeInTheDocument()
    expect(screen.getByText(i18n.t("contacts:badges.primary"))).toBeInTheDocument()

    // Resumen: cargo, empresa, propietario, estado y etiquetas, tal cual.
    const facts = screen.getByTestId("contact-facts")
    expect(within(facts).getByText(i18n.t("contacts:detail.summary.jobTitle"))).toBeInTheDocument()
    expect(within(facts).getByText("operaciones")).toBeInTheDocument()
    expect(within(facts).getByText(DETAIL.owner_id as string)).toBeInTheDocument()

    const companyLinks = screen.getAllByRole("link", { name: COMPANY_NAME })
    expect(companyLinks.length).toBeGreaterThanOrEqual(1)
    for (const link of companyLinks) {
      expect(link).toHaveAttribute("href", `/companies/${COMPANY_ID}`)
    }
    expect(screen.getByText("acme.es")).toBeInTheDocument()

    expect(calls.some((call) => call.url.pathname === `/api/contacts/${CONTACT_ID}`)).toBe(true)
  })

  it("renders every channel the API returns in the channels tab", async () => {
    mockApi()

    renderDetail(CONTACT_ID, "channels")

    await screen.findByRole("heading", { level: 1, name: FULL_NAME })

    expect(screen.getByRole("link", { name: EMAIL })).toHaveAttribute("href", `mailto:${EMAIL}`)
    expect(screen.getByRole("link", { name: "marta@personal.example" })).toHaveAttribute(
      "href",
      "mailto:marta@personal.example"
    )
    expect(screen.getByRole("link", { name: PHONE })).toHaveAttribute(
      "href",
      "tel:+34600111222"
    )
    expect(screen.getByRole("link", { name: LINKEDIN })).toHaveAttribute(
      "href",
      "https://www.linkedin.com/in/marta-ruiz"
    )
  })

  it("adds channels from the channels tab and saves them on the contact", async () => {
    const user = userEvent.setup()
    const calls = mockApi({
      detail: (method, body) =>
        method === "PATCH"
          ? jsonResponse({ ...DETAIL, ...JSON.parse(body ?? "{}") })
          : jsonResponse(DETAIL),
    })

    renderDetail(CONTACT_ID, "channels")
    await screen.findByRole("heading", { level: 1, name: FULL_NAME })
    await user.click(screen.getByRole("button", { name: i18n.t("contacts:detail.channels.add") }))

    expect(await screen.findByRole("heading", { name: i18n.t("contacts:form.editTitle") })).toBeVisible()
    const mobile = screen.getByRole("textbox", { name: /Mobile/ })
    const secondaryEmails = screen.getByRole("textbox", { name: /Other emails/ })
    expect(mobile).toHaveValue("")
    expect(secondaryEmails).toHaveValue("marta@personal.example")

    await user.type(mobile, "+34 611 222 333")
    await user.type(secondaryEmails, ", marta.work@example.com")
    await user.click(screen.getByRole("button", { name: i18n.t("contacts:form.saveChanges") }))

    await waitFor(() => expect(calls.some((call) => call.method === "PATCH")).toBe(true))
    const patch = calls.find((call) => call.method === "PATCH")
    expect(JSON.parse(patch?.body ?? "{}")).toMatchObject({
      mobile: "+34 611 222 333",
      emails_secondary: ["marta@personal.example", "marta.work@example.com"],
    })
  })

  it("opens activity creation with this contact and company preselected", async () => {
    const user = userEvent.setup()
    mockApi()

    renderDetail(CONTACT_ID, "activity")
    await screen.findByRole("heading", { level: 1, name: FULL_NAME })
    await user.click(screen.getByRole("button", { name: i18n.t("contacts:detail.timeline.add") }))

    expect(await screen.findByRole("heading", { name: i18n.t("activities:dialog.createTitle") })).toBeVisible()
    await user.click(screen.getByRole("tab", { name: i18n.t("activities:dialog.tabs.context") }))
    expect(
      screen.getByRole("button", { name: i18n.t("activities:dialog.contactLabel") })
    ).toHaveTextContent(FULL_NAME)
    expect(
      screen.getByRole("button", { name: i18n.t("activities:dialog.companyLabel") })
    ).toHaveTextContent(COMPANY_NAME)
  })

  it("appends a note without replacing the existing notes", async () => {
    const user = userEvent.setup()
    const calls = mockApi({
      detail: (method, body) =>
        method === "PATCH"
          ? jsonResponse({ ...DETAIL, ...JSON.parse(body ?? "{}") })
          : jsonResponse(DETAIL),
    })

    renderDetail(CONTACT_ID, "notes")
    await screen.findByRole("heading", { level: 1, name: FULL_NAME })
    await user.click(screen.getByRole("button", { name: i18n.t("contacts:detail.notes.add") }))
    await user.type(screen.getByLabelText(i18n.t("contacts:detail.notes.noteLabel")), "Seguimiento el viernes")
    await user.click(screen.getByRole("button", { name: i18n.t("contacts:detail.notes.save") }))

    await waitFor(() => expect(calls.some((call) => call.method === "PATCH")).toBe(true))
    const patch = calls.find((call) => call.method === "PATCH")
    expect(JSON.parse(patch?.body ?? "{}")).toMatchObject({
      notes: "Pide descuento por volumen.\n\nSeguimiento el viernes",
    })
  })

  it("renders the notes and metadata that the API returns", async () => {
    const user = userEvent.setup()
    mockApi()

    renderDetail()

    await screen.findByRole("heading", { level: 1, name: FULL_NAME })

    await user.click(screen.getByRole("tab", { name: i18n.t("contacts:detail.tabs.notes") }))

    expect(screen.getByText("Pide descuento por volumen.")).toBeInTheDocument()
    const meta = screen.getByTestId("contact-meta")
    expect(within(meta).getByText("manual")).toBeInTheDocument()
    expect(within(meta).getByText("es")).toBeInTheDocument()
    expect(within(meta).getByText("hs-123")).toBeInTheDocument()
  })

  it("paints an honest empty timeline when the contact has no activity", async () => {
    mockApi()

    renderDetail(CONTACT_ID, "activity")

    await screen.findByRole("heading", { level: 1, name: FULL_NAME })

    expect(
      await screen.findByText(i18n.t("common:timeline.empty"))
    ).toBeInTheDocument()
  })

  it("renders the contact activities grouped by day with their status", async () => {
    const today = new Date()
    today.setHours(10, 0, 0, 0)

    mockApi({
      timeline: () =>
        jsonResponse({
          items: [
            {
              id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4e01",
              kind: "interaction",
              type: "call",
              title: "Llamada con Marta",
              summary: "Pide el catálogo nuevo",
              at: today.toISOString(),
              status: "done",
              priority: "normal",
              company: { id: COMPANY_ID, name: COMPANY_NAME },
              contacts: [{ id: CONTACT_ID, full_name: FULL_NAME }],
            },
            {
              id: "0193f2a1-7c3e-7c9a-9b21-0d5f8e2a4e02",
              kind: "task",
              type: "email",
              title: "Enviar propuesta",
              summary: null,
              at: new Date(today.getTime() - 3_600_000).toISOString(),
              status: "cancelled",
              priority: "low",
              company: null,
              contacts: [],
            },
          ],
          next_cursor: null,
          total: 2,
        }),
    })

    renderDetail(CONTACT_ID, "activity")

    expect(await screen.findByText("Llamada con Marta")).toBeInTheDocument()
    expect(screen.getByText("Enviar propuesta")).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { level: 3, name: i18n.t("common:timeline.today") })
    ).toBeInTheDocument()
    expect(screen.getByText(i18n.t("activities:status.done"))).toBeInTheDocument()
    expect(screen.getByText(i18n.t("activities:status.cancelled"))).toBeInTheDocument()
    expect(screen.getByRole("link", { name: FULL_NAME })).toHaveAttribute(
      "href",
      `/contacts/${CONTACT_ID}`
    )
    // La empresa aparece también en el bloque lateral: todos los enlaces
    // apuntan a su ficha.
    const companyLinks = screen.getAllByRole("link", { name: COMPANY_NAME })
    expect(companyLinks.length).toBeGreaterThan(0)
    for (const link of companyLinks) {
      expect(link).toHaveAttribute("href", `/companies/${COMPANY_ID}`)
    }
  })

  it("archives only after confirmation and then offers restore", async () => {
    const user = userEvent.setup()
    let archived = false

    const calls = mockApi({
      detail: (method) => {
        if (method === "DELETE") {
          archived = true
          return jsonResponse({ ...DETAIL, deleted_at: "2026-11-26T12:00:00Z" })
        }
        return jsonResponse(archived ? { ...DETAIL, deleted_at: "2026-11-26T12:00:00Z" } : DETAIL)
      },
    })

    renderDetail()
    await screen.findByRole("heading", { level: 1, name: FULL_NAME })

    await user.click(screen.getByRole("button", { name: i18n.t("contacts:detail.actions.more") }))
    await user.click(
      await screen.findByRole("menuitem", { name: i18n.t("contacts:detail.actions.archive") })
    )

    expect(
      await screen.findByText(i18n.t("contacts:detail.archive.title", { name: FULL_NAME }))
    ).toBeInTheDocument()
    expect(calls.some((call) => call.method === "DELETE")).toBe(false)

    await user.click(
      screen.getByRole("button", { name: i18n.t("contacts:detail.archive.confirm") })
    )

    await waitFor(() => {
      expect(calls.some((call) => call.method === "DELETE")).toBe(true)
    })

    expect(
      await screen.findByText(i18n.t("contacts:badges.archived"))
    ).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: i18n.t("contacts:detail.actions.restore") })
    ).toBeInTheDocument()
  })

  it("shows the not-found state with a way back when the API answers 404", async () => {
    mockApi({
      detail: () => jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404),
    })

    renderDetail()

    expect(
      await screen.findByRole("heading", {
        level: 1,
        name: i18n.t("contacts:detail.notFound.title"),
      })
    ).toBeInTheDocument()

    expect(
      screen.getByRole("link", { name: i18n.t("contacts:detail.notFound.action") })
    ).toHaveAttribute("href", "/contacts")
  })

  /**
   * Regresión del crash real: el backend omite `emails_secondary` cuando está
   * vacío (`skip_serializing_if`), así que la clave no viaja. Con un fixture
   * que siempre la incluye el test no lo veía: el `undefined.length` solo
   * aparecía con datos de verdad, y la ficha se quedaba en blanco.
   */
  it("renders when the API omits the empty optional lists", async () => {
    const { emails_secondary: _omitted, ...withoutSecondary } = DETAIL
    mockApi({ detail: () => jsonResponse(withoutSecondary) })

    renderDetail()

    expect(
      await screen.findByRole("heading", { level: 1, name: FULL_NAME })
    ).toBeInTheDocument()
    expect(screen.getByTestId("contact-facts")).toBeInTheDocument()

    // La sección de emails secundarios no se pinta, pero la ficha sigue entera.
    expect(
      screen.queryByText(i18n.t("contacts:detail.channels.secondaryEmail"))
    ).not.toBeInTheDocument()

    // El canal principal sí: cambiar a «Canales» no revienta por la lista ausente.
    await userEvent.click(screen.getByRole("tab", { name: i18n.t("contacts:detail.tabs.channels") }))
    expect(await screen.findByText(EMAIL)).toBeInTheDocument()
  })
})

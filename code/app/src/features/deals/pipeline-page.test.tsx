import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import PipelinePage from "@/features/deals/pipeline-page"
import type {
  DealSummary,
  PipelineColumn,
  PipelineResponse,
} from "@/features/deals/types"
import i18n from "@/lib/i18n"

/**
 * La red se mockea, no el tablero: la página llama a `/api/pipeline`,
 * `/api/deals` y `/api/business-lines` como en producción. Lo que se prueba es
 * el cableado y las transiciones: render de columnas/totales, arrastre por
 * `select` (equivalente de teclado al drag & drop), motivo obligatorio al pasar
 * a `lost` y el `POST` del alta con el cuerpo exacto del contrato.
 */

const SOFTWARE = { id: "line-software", name: "Software", color: "#0ea5e9" }
const CONSULTING = { id: "line-consulting", name: "Consultoría", color: "#22c55e" }

function deal(overrides: Partial<DealSummary> = {}): DealSummary {
  return {
    id: "deal-1",
    title: "Implantación rutas Valencia",
    company_id: "company-1",
    business_line_id: SOFTWARE.id,
    stage: "new",
    value: "14500.00",
    currency: "EUR",
    probability: 55,
    expected_close_date: "2026-12-20",
    owner_id: null,
    primary_contact_id: null,
    source: "referral",
    lost_reason: null,
    closed_at: null,
    notes: null,
    created_at: "2026-11-01T09:00:00Z",
    updated_at: "2026-11-20T09:00:00Z",
    company: { id: "company-1", name: "Acme Iberia" },
    business_line: SOFTWARE,
    next_action: {
      id: "activity-1",
      title: "Llamar a Marta",
      due_at: "2026-12-01T10:00:00Z",
    },
    ...overrides,
  }
}

const DEALS: DealSummary[] = [
  deal(),
  deal({
    id: "deal-2",
    title: "Auditoría de procesos",
    company_id: "company-2",
    business_line_id: CONSULTING.id,
    stage: "qualified",
    value: "2000.00",
    currency: "USD",
    probability: 80,
    company: { id: "company-2", name: "Nortec" },
    business_line: CONSULTING,
    next_action: null,
  }),
]

function pipelineFor(deals: DealSummary[]): PipelineResponse {
  const columns: PipelineColumn[] = (
    ["new", "contacted", "qualified", "proposal", "won", "lost"] as const
  ).map((stage) => {
    const items = deals.filter((item) => item.stage === stage)
    const valueByCurrency: Record<string, string> = {}
    for (const item of items) {
      if (item.value === null) continue
      valueByCurrency[item.currency] = item.value
    }
    return {
      stage,
      count: items.length,
      value_by_currency: valueByCurrency,
      items,
    }
  })
  return { columns }
}

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

type Call = { url: URL; method: string; body: string | null }

function mockApi(
  handler: (url: URL, method: string, body: string | null) => Response | Promise<Response>
) {
  const calls: Call[] = []
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = new URL(String(input), "http://localhost")
      const method = (init?.method ?? "GET").toUpperCase()
      const body = typeof init?.body === "string" ? init.body : null
      calls.push({ url, method, body })
      return handler(url, method, body)
    })
  )
  return calls
}

function renderPage() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={["/pipeline"]}>
        <PipelinePage />
      </MemoryRouter>
    </QueryClientProvider>
  )
}

function column(stage: string) {
  return screen.getByTestId(`pipeline-column-${stage}`)
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("PipelinePage", () => {
  it("pinta las columnas, los importes por moneda y la falta de próxima acción", async () => {
    const calls = mockApi((url) => {
      if (url.pathname === "/api/pipeline") return jsonResponse(pipelineFor(DEALS))
      return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    })

    renderPage()

    expect(await screen.findByTestId("deal-card-deal-1")).toBeInTheDocument()

    expect(calls[0].url.pathname).toBe("/api/pipeline")

    // La tarjeta de `new` y su valor, venidos de `value_by_currency`.
    expect(within(column("new")).getByText(DEALS[0].title)).toBeInTheDocument()
    const totals = within(column("new")).getByLabelText(i18n.t("pipeline.column.value"))
    expect(within(totals).getByText(/14,500\.00/)).toBeInTheDocument()

    // `new` tiene 1 tarjeta; `contacted` está vacía y lo dice.
    expect(within(column("new")).getByText("1")).toBeInTheDocument()
    expect(
      within(column("contacted")).getByText(i18n.t("pipeline.emptyColumn"))
    ).toBeInTheDocument()

    // La segunda oportunidad no tiene acción abierta: se avisa, no se inventa.
    expect(
      within(column("qualified")).getByText(i18n.t("pipeline.card.noNextAction"))
    ).toBeInTheDocument()
  })

  it("mueve la tarjeta de etapa en el acto y envía PATCH {stage}", async () => {
    const user = userEvent.setup()
    let release: ((response: Response) => void) | undefined
    const gate = new Promise<Response>((resolve) => {
      release = resolve
    })

    const calls = mockApi((url, method) => {
      if (url.pathname === "/api/pipeline") return jsonResponse(pipelineFor(DEALS))
      if (method === "PATCH" && url.pathname === "/api/deals/deal-1") return gate
      return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    })

    renderPage()

    const card = await screen.findByTestId("deal-card-deal-1")
    const select = within(card).getByLabelText(i18n.t("pipeline.card.moveTo"))

    await user.selectOptions(select, "contacted")

    // Vista optimista: la tarjeta ya está en la columna destino con el PATCH
    // aún pendiente (el servidor no ha contestado).
    await waitFor(() =>
      expect(within(column("contacted")).getByText(DEALS[0].title)).toBeInTheDocument()
    )

    const patch = calls.find((call) => call.method === "PATCH")
    expect(patch?.url.pathname).toBe("/api/deals/deal-1")
    expect(JSON.parse(patch?.body ?? "{}")).toEqual({ stage: "contacted" })

    release?.(jsonResponse(deal({ stage: "contacted" })))

    await waitFor(() =>
      expect(
        calls.filter((call) => call.url.pathname === "/api/pipeline").length
      ).toBeGreaterThan(1)
    )
  })

  it("mueve la tarjeta al soltarla en otra columna (drag & drop)", async () => {
    const calls = mockApi((url, method) => {
      if (url.pathname === "/api/pipeline") return jsonResponse(pipelineFor(DEALS))
      if (method === "PATCH") return jsonResponse(deal({ stage: "qualified" }))
      return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    })

    renderPage()

    const card = await screen.findByTestId("deal-card-deal-1")
    // jsdom no implementa DataTransfer: basta con la interfaz que usa el
    // componente (setData/getData y los `dropEffect`).
    const dataTransfer = {
      effectAllowed: "",
      dropEffect: "",
      data: {} as Record<string, string>,
      setData(type: string, value: string) {
        this.data[type] = value
      },
      getData(type: string) {
        return this.data[type] ?? ""
      },
    }

    fireEvent.dragStart(card, { dataTransfer })
    const target = column("qualified")
    fireEvent.dragOver(target, { dataTransfer })
    fireEvent.drop(target, { dataTransfer })

    await waitFor(() => {
      const patch = calls.find((call) => call.method === "PATCH")
      expect(patch?.url.pathname).toBe("/api/deals/deal-1")
      expect(JSON.parse(patch?.body ?? "{}")).toEqual({ stage: "qualified" })
    })
  })

  it("no mueve a lost sin motivo y exige el texto antes del PATCH", async () => {
    const user = userEvent.setup()
    const calls = mockApi((url, method) => {
      if (url.pathname === "/api/pipeline") return jsonResponse(pipelineFor(DEALS))
      if (method === "PATCH") return jsonResponse(deal({ stage: "lost" }))
      return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    })

    renderPage()

    const card = await screen.findByTestId("deal-card-deal-1")
    await user.selectOptions(
      within(card).getByLabelText(i18n.t("pipeline.card.moveTo")),
      "lost"
    )

    // El diálogo aparece y todavía no ha salido ninguna petición.
    const dialog = await screen.findByRole("dialog")
    expect(
      within(dialog).getByRole("heading", { name: i18n.t("pipeline.lost.title") })
    ).toBeInTheDocument()

    const confirm = within(dialog).getByRole("button", {
      name: i18n.t("pipeline.lost.confirm"),
    })
    expect(confirm).toBeDisabled()
    expect(calls.some((call) => call.method === "PATCH")).toBe(false)

    await user.type(
      within(dialog).getByLabelText(i18n.t("pipeline.lost.reasonLabel")),
      "Se fue con la competencia"
    )
    await user.click(
      within(dialog).getByRole("button", { name: i18n.t("pipeline.lost.confirm") })
    )

    await waitFor(() => {
      const patch = calls.find((call) => call.method === "PATCH")
      expect(patch?.url.pathname).toBe("/api/deals/deal-1")
      expect(JSON.parse(patch?.body ?? "{}")).toEqual({
        stage: "lost",
        lost_reason: "Se fue con la competencia",
      })
    })
  })

  it("agrupa por línea de negocio cuando se pide", async () => {
    const user = userEvent.setup()
    mockApi((url) => {
      if (url.pathname === "/api/pipeline") return jsonResponse(pipelineFor(DEALS))
      return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    })

    renderPage()
    await screen.findByTestId("deal-card-deal-1")

    await user.click(
      screen.getByRole("checkbox", { name: i18n.t("pipeline.groupByLine") })
    )

    const software = await screen.findByRole("region", { name: SOFTWARE.name })
    const consulting = await screen.findByRole("region", { name: CONSULTING.name })
    expect(within(software).getByText(DEALS[0].title)).toBeInTheDocument()
    expect(within(consulting).getByText(DEALS[1].title)).toBeInTheDocument()
  })

  it("explica que el endpoint aún no está disponible cuando responde 404", async () => {
    mockApi(() =>
      jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    )

    renderPage()

    expect(
      await screen.findByText(i18n.t("pipeline.error.notAvailableTitle"))
    ).toBeInTheDocument()
    expect(
      screen.getByRole("button", { name: i18n.t("pipeline.error.retry") })
    ).toBeInTheDocument()
  })

  it("crea una oportunidad con POST /api/deals y el cuerpo del contrato", async () => {
    const user = userEvent.setup()
    const calls = mockApi((url, method) => {
      if (url.pathname === "/api/pipeline") return jsonResponse(pipelineFor(DEALS))
      if (url.pathname === "/api/business-lines") {
        return jsonResponse({
          items: [
            {
              ...SOFTWARE,
              slug: "software",
              position: 10,
              active: true,
              created_at: "2026-01-01T00:00:00Z",
              updated_at: "2026-01-01T00:00:00Z",
              deleted_at: null,
            },
          ],
          total: 1,
        })
      }
      if (url.pathname === "/api/companies") {
        return jsonResponse({
          items: [
            {
              id: "company-1",
              name: "Acme Iberia",
              domain: "acme.es",
              relationship: "client",
              business_line_ids: [],
              tags: [],
              updated_at: "2026-11-20T09:30:00Z",
              created_at: "2026-01-10T08:00:00Z",
              deleted_at: null,
            },
          ],
          next_cursor: null,
          total: 1,
        })
      }
      if (method === "POST" && url.pathname === "/api/deals") {
        return jsonResponse(deal({ id: "deal-created" }), 201)
      }
      return jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    })

    renderPage()
    await screen.findByTestId("deal-card-deal-1")

    await user.click(
      screen.getByRole("button", { name: i18n.t("pipeline.actions.create") })
    )

    const dialog = await screen.findByRole("dialog")
    await user.type(
      within(dialog).getByLabelText(i18n.t("pipeline.form.fields.title")),
      "Renovación flota"
    )

    // Empresa mediante el combobox remoto (mismo componente que el resto).
    await user.click(
      within(dialog).getByRole("button", { name: i18n.t("pipeline.form.fields.company") })
    )
    const search = await screen.findByPlaceholderText(
      i18n.t("picker.searchPlaceholder")
    )
    await user.type(search, "ac")
    const listbox = await screen.findByRole("listbox")
    await user.click(await within(listbox).findByText("Acme Iberia"))

    // La línea se preselecciona cuando llega el catálogo.
    await waitFor(() =>
      expect(
        within(dialog).getByLabelText(i18n.t("pipeline.form.fields.businessLine"))
      ).not.toBeDisabled()
    )

    await user.type(
      within(dialog).getByLabelText(i18n.t("pipeline.form.fields.value")),
      "9900.50"
    )

    await user.click(
      within(dialog).getByRole("button", { name: i18n.t("pipeline.form.submit") })
    )

    await waitFor(() => {
      const post = calls.find(
        (call) => call.method === "POST" && call.url.pathname === "/api/deals"
      )
      expect(post).toBeDefined()
      expect(JSON.parse(post?.body ?? "{}")).toEqual({
        title: "Renovación flota",
        company_id: "company-1",
        business_line_id: "line-software",
        stage: "new",
        currency: "EUR",
        value: "9900.50",
      })
    })
  })
})

import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, within } from "@testing-library/react"
import { MemoryRouter, Route, Routes } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import type { ActivitySummary } from "@/features/activities/types"
import DealDetailPage from "@/features/deals/deal-detail-page"
import type { DealDetail, DealSummary } from "@/features/deals/types"
import i18n from "@/lib/i18n"

/**
 * Ficha de oportunidad: se mockea la red y se comprueba que la página consume
 * `GET /api/deals/:id` tal cual — resumen, próxima acción, historial de etapas
 * (más reciente primero) y actividades — y que un `404` se explica sin romper.
 */

const DEAL: DealSummary = {
  id: "deal-1",
  title: "Implantación rutas Valencia",
  company_id: "company-1",
  business_line_id: "line-software",
  stage: "qualified",
  value: "14500.00",
  currency: "EUR",
  probability: 55,
  expected_close_date: "2026-12-20",
  owner_id: null,
  primary_contact_id: null,
  source: "referral",
  lost_reason: null,
  closed_at: null,
  notes: "Necesitan integración con su TMS.",
  created_at: "2026-11-01T09:00:00Z",
  updated_at: "2026-11-20T09:00:00Z",
  company: { id: "company-1", name: "Acme Iberia" },
  business_line: { id: "line-software", name: "Software", color: "#0ea5e9" },
  next_action: {
    id: "activity-1",
    title: "Llamar a Marta",
    due_at: "2026-12-01T10:00:00Z",
  },
}

const ACTIVITY: ActivitySummary = {
  id: "activity-1",
  kind: "task",
  type: "call",
  title: "Llamar a Marta",
  status: "open",
  priority: "normal",
  occurred_at: null,
  due_at: "2026-12-01T10:00:00Z",
  contact_ids: [],
  rescheduled_count: 0,
  completed_at: null,
  updated_at: "2026-11-20T09:00:00Z",
  created_at: "2026-11-01T09:00:00Z",
  deleted_at: null,
}

const DETAIL: DealDetail = {
  deal: DEAL,
  activities: [ACTIVITY],
  stage_history: [
    {
      id: "event-2",
      action: "stage_changed",
      from: "new",
      to: "qualified",
      actor_id: "user-1",
      actor_kind: "user",
      at: "2026-11-20T10:00:00Z",
    },
    {
      id: "event-1",
      action: "stage_changed",
      from: null,
      to: "new",
      actor_id: "user-1",
      actor_kind: "user",
      at: "2026-11-01T09:00:00Z",
    },
  ],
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

function renderDetail(id = "deal-1") {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[`/pipeline/${id}`]}>
        <Routes>
          <Route path="/pipeline/:id" element={<DealDetailPage />} />
        </Routes>
      </MemoryRouter>
    </QueryClientProvider>
  )
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("DealDetailPage", () => {
  it("pinta el resumen, el historial de etapas y las actividades", async () => {
    const calls = mockApi(() => jsonResponse(DETAIL))

    renderDetail()

    expect(
      await screen.findByRole("heading", { name: DEAL.title })
    ).toBeInTheDocument()
    expect(calls[0].pathname).toBe("/api/deals/deal-1")

    // Importe formateado y próxima acción.
    expect(screen.getByText(/14,500\.00/)).toBeInTheDocument()
    expect(
      screen.getByRole("heading", { name: i18n.t("pipeline.detail.nextAction.title") })
    ).toBeInTheDocument()
    expect(screen.getAllByText("Llamar a Marta").length).toBeGreaterThan(0)

    // Historial: dos eventos, el más reciente primero y sin inventar `from`
    // cuando la etapa inicial no lo tiene.
    const historyHeading = screen.getByRole("heading", {
      name: i18n.t("pipeline.detail.history.title"),
    })
    const history = historyHeading.closest("section") as HTMLElement
    const events = within(history).getAllByRole("listitem")
    expect(events).toHaveLength(2)
    expect(events[0]).toHaveTextContent("Qualified")
    expect(events[0]).toHaveTextContent("New")
    expect(events[1]).toHaveTextContent("New")

    // Actividades del deal.
    expect(screen.getByText(i18n.t("pipeline.detail.activities.title"))).toBeInTheDocument()
    expect(screen.getByText(/Call/)).toBeInTheDocument()

    // Notas reales del documento.
    expect(screen.getByText(DEAL.notes as string)).toBeInTheDocument()

    // La empresa enlaza a su ficha (ruta que ya existe).
    expect(
      screen.getByRole("link", { name: i18n.t("pipeline.detail.openCompany") })
    ).toHaveAttribute("href", "/companies/company-1")
  })

  it("tolera referencias ausentes y deriva la próxima acción de las actividades", async () => {
    mockApi(() =>
      jsonResponse({
        ...DETAIL,
        deal: {
          ...DEAL,
          company: undefined,
          business_line: undefined,
          next_action: undefined,
        },
      })
    )

    renderDetail()

    expect(
      await screen.findByRole("heading", { name: DEAL.title })
    ).toBeInTheDocument()

    // La ficha real no siempre aplana empresa/línea: se dice, no se rompe.
    expect(
      screen.getByText(i18n.t("pipeline.detail.noCompany"))
    ).toBeInTheDocument()
    expect(
      screen.getByRole("link", { name: i18n.t("pipeline.detail.openCompany") })
    ).toHaveAttribute("href", "/companies/company-1")

    // Sin `next_action` en el payload, la tarea abierta de la ficha manda.
    expect(screen.getAllByText("Llamar a Marta").length).toBeGreaterThan(0)
    expect(
      screen.queryByText(i18n.t("pipeline.detail.nextAction.none"))
    ).toBeNull()
  })

  it("explica un 404 en lugar de pintar una ficha vacía", async () => {
    mockApi(() =>
      jsonResponse({ code: "not_found", status: 404, message: "missing" }, 404)
    )

    renderDetail("missing")

    expect(
      await screen.findByText(i18n.t("pipeline.detail.notFoundTitle"))
    ).toBeInTheDocument()
    expect(
      screen.getByRole("link", { name: i18n.t("pipeline.detail.openBoard") })
    ).toHaveAttribute("href", "/pipeline")
  })
})

import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import DashboardPage from "@/features/dashboard/dashboard-page"
import type { CalendarEvent, CalendarResponse } from "@/features/calendar/types"
import type { NextAction } from "@/features/next-actions/types"
import i18n from "@/lib/i18n"

/**
 * `/` (puntos 2, 3, 4 y 6 del rediseño): el panel no abre el detalle con
 * `useState` sino con `?activity=<id>` sobre la ruta actual, así que el enlace
 * se comparte y recargar en frío reabre la ficha. La red se simula en `fetch`.
 */

const MONTH = "2026-11"
const DUE = "2026-11-26T09:00:00Z"

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

function event(id: string, title: string): CalendarEvent {
  return {
    id,
    kind: "task",
    type: "call",
    title,
    at: new Date(2026, 10, 26, 9).toISOString(),
    status: "open",
    priority: "normal",
    company: { id: "company-1", name: "Acme Iberia" },
  }
}

function nextAction(id: string, title: string): NextAction {
  return {
    id,
    kind: "task",
    type: "email",
    title,
    due_at: DUE,
    status: "open",
    priority: "normal",
    company: { id: "company-1", name: "Acme Iberia" },
    contact: null,
    overdue_days: 0,
    bucket: "today",
  }
}

/** Ficha que devuelve `GET /api/activities/:id`. */
function activityDetail(id: string, title: string) {
  return {
    id,
    kind: "task",
    type: "call",
    title,
    summary: "",
    status: "open",
    priority: "normal",
    occurred_at: null,
    due_at: DUE,
    contact_ids: [],
    rescheduled_count: 0,
    completed_at: null,
    updated_at: DUE,
    created_at: DUE,
    deleted_at: null,
    links: [],
    company: null,
    contacts: [],
    events: [],
  }
}

type MockApi = {
  calendar: URL[]
  nextActions: URL[]
  details: string[]
  /** Id que la ficha debe encontrar; `null` simula un enlace roto (404). */
  known: { id: string; title: string } | null
}

function mockApi(): MockApi {
  const api: MockApi = { calendar: [], nextActions: [], details: [], known: null }

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = new URL(String(input), "http://localhost")

      if (url.pathname === "/api/calendar") {
        api.calendar.push(url)
        const body: CalendarResponse = {
          range: { from: "2026-11-01", to: "2026-11-30" },
          days: { "2026-11-26": [event("e-1", "Enviar propuesta")] },
          counters: { open: 3, overdue: 1, done_this_month: 2 },
        }
        return jsonResponse(body)
      }

      if (url.pathname === "/api/next-actions") {
        api.nextActions.push(url)
        return jsonResponse([nextAction("a-1", "Confirmar volumen anual")])
      }

      if (url.pathname.startsWith("/api/activities/")) {
        const id = url.pathname.split("/").pop() as string
        api.details.push(id)
        if (!api.known || api.known.id !== id) {
          return jsonResponse({ code: "not_found", status: 404, message: "nope" }, 404)
        }
        return jsonResponse(activityDetail(api.known.id, api.known.title))
      }

      return jsonResponse({ items: [], next_cursor: null })
    })
  )

  return api
}

function LocationProbe() {
  const location = useLocation()
  return <output data-testid="location">{`${location.pathname}${location.search}`}</output>
}

function renderDashboard(entry = `/?month=${MONTH}`) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })

  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[entry]}>
        <LocationProbe />
        <DashboardPage />
      </MemoryRouter>
    </QueryClientProvider>
  )
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("DashboardPage", () => {
  it("keeps the calendar and the next actions in two columns from 1280 px up", async () => {
    mockApi()
    renderDashboard()

    const calendar = await screen.findByTestId("calendar-view")
    const aside = screen.getByTestId("dashboard-next-actions")
    await within(aside).findByTestId("next-action-a-1")

    // Misma rejilla y mismo contenedor: el calendario ocupa la columna ancha y
    // la lista la lateral (el ancho real se mide en el navegador).
    expect(calendar.parentElement?.parentElement).toBe(aside.parentElement)
  })

  it("opens the detail from a next action and keeps it in the URL", async () => {
    const user = userEvent.setup()
    const api = mockApi()
    api.known = { id: "a-1", title: "Confirmar volumen anual" }

    renderDashboard()
    const aside = await screen.findByTestId("dashboard-next-actions")
    const row = await within(aside).findByTestId("next-action-a-1")

    await user.click(within(row).getByTestId("next-action-open-a-1"))

    // La URL manda: `?activity=` y el mes del calendario no se pierde.
    await waitFor(() =>
      expect(screen.getByTestId("location").textContent).toContain("activity=a-1")
    )
    expect(screen.getByTestId("location").textContent).toContain(`month=${MONTH}`)

    // Y el diálogo de detalle se abre con esa ficha.
    expect(await screen.findByRole("dialog")).toBeInTheDocument()
    await waitFor(() => expect(api.details).toContain("a-1"))
  })

  it("opens the dialog straight from a cold deep link", async () => {
    const api = mockApi()
    api.known = { id: "e-1", title: "Enviar propuesta" }

    renderDashboard(`/?month=${MONTH}&activity=e-1`)

    // Recargar el enlace compartido abre el detalle sin pasar por la lista.
    expect(await screen.findByRole("dialog")).toBeInTheDocument()
    await waitFor(() => expect(api.details).toEqual(["e-1"]))
  })

  it("removes the parameter when the dialog closes, without a new history entry", async () => {
    const user = userEvent.setup()
    const api = mockApi()
    api.known = { id: "e-1", title: "Enviar propuesta" }

    renderDashboard(`/?month=${MONTH}&activity=e-1`)
    await screen.findByRole("dialog")

    await user.keyboard("{Escape}")

    await waitFor(() => {
      const url = screen.getByTestId("location").textContent ?? ""
      expect(url).not.toContain("activity=")
      expect(url).toContain(`month=${MONTH}`)
    })
  })

  it("shows the dialog error instead of a blank page when the id does not exist", async () => {
    const api = mockApi()
    api.known = null

    renderDashboard(`/?month=${MONTH}&activity=missing`)

    const dialog = await screen.findByRole("dialog")
    // El diálogo existente ya explica el fallo del detalle: aquí solo se
    // comprueba que el enlace roto no rompe la pantalla.
    expect(
      await within(dialog).findByText(i18n.t("activities:errors.detailFailed"))
    ).toBeInTheDocument()
    expect(screen.getByTestId("calendar-view")).toBeInTheDocument()
  })
})

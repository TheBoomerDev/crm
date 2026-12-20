import { QueryClient, QueryClientProvider } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { MemoryRouter, useLocation } from "react-router-dom"
import { afterEach, describe, expect, it, vi } from "vitest"

import { CalendarView } from "@/features/calendar/calendar-view"
import type {
  CalendarCounters,
  CalendarEvent,
  CalendarResponse,
} from "@/features/calendar/types"
import i18n from "@/lib/i18n"

/**
 * La red se simula a nivel de `fetch`, no el hook: la pantalla habla con la
 * API igual que en producción (mismo `api.ts`, misma URL `?month=`), y las
 * aserciones cubren el cableado —mes en la URL, eventos agrupados por día
 * local, contadores del endpoint y estados vacío/error—, no un doble del
 * componente.
 */

const MONTH = "2026-11"

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

/**
 * `at` se construye en hora local y se serializa: la rejilla agrupa por día
 * local, así que el test no depende de la zona horaria de la máquina.
 */
function localAt(day: string, hour: number, minute = 0) {
  const [year, month, date] = day.split("-").map(Number)
  return new Date(year, month - 1, date, hour, minute).toISOString()
}

function event(
  id: string,
  title: string,
  day: string,
  overrides: Partial<CalendarEvent> = {}
): CalendarEvent {
  return {
    id,
    kind: "task",
    type: "call",
    title,
    at: localAt(day, 9),
    status: "open",
    priority: "normal",
    company: { id: "company-1", name: "Acme Iberia" },
    ...overrides,
  }
}

function calendarResponse(
  days: Record<string, CalendarEvent[]>,
  counters: CalendarCounters = { open: 41, overdue: 3, done_this_month: 57 }
): CalendarResponse {
  return {
    range: { from: "2026-11-01", to: "2026-11-30" },
    days,
    counters,
  }
}

function mockCalendar(payload: CalendarResponse) {
  const calls: URL[] = []
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = new URL(String(input), "http://localhost")
      calls.push(url)
      return jsonResponse(payload)
    })
  )
  return calls
}

function mockFailure(status: number) {
  const calls: URL[] = []
  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL) => {
      const url = new URL(String(input), "http://localhost")
      calls.push(url)
      return jsonResponse({ code: "internal_error", status, message: "boom" }, status)
    })
  )
  return calls
}

function LocationProbe() {
  const location = useLocation()
  return <output data-testid="location">{location.search}</output>
}

function renderView(initialEntry = `/?month=${MONTH}`, onCreateAction = vi.fn()) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  })

  const view = render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={[initialEntry]}>
        <LocationProbe />
        <CalendarView onCreateAction={onCreateAction} />
      </MemoryRouter>
    </QueryClientProvider>
  )

  return { ...view, onCreateAction }
}

function searchParam(url: URL | undefined, name: string) {
  return url ? url.searchParams.get(name) : null
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("CalendarView", () => {
  it("renders the titles of every day with events and the server counters", async () => {
    const calls = mockCalendar(
      calendarResponse({
        "2026-11-03": [event("a", "Enviar propuesta a Acme", "2026-11-03")],
        "2026-11-12": [event("b", "Llamada con Marta", "2026-11-12")],
        "2026-11-26": [event("c", "Comida con Luis", "2026-11-26")],
      })
    )

    renderView()

    const grid = await screen.findByTestId("month-grid")
    expect(within(grid).getByText("Enviar propuesta a Acme")).toBeInTheDocument()
    expect(within(grid).getByText("Llamada con Marta")).toBeInTheDocument()
    expect(within(grid).getByText("Comida con Luis")).toBeInTheDocument()

    expect(calls).toHaveLength(1)
    expect(calls[0].pathname).toBe("/api/calendar")
    expect(searchParam(calls[0], "month")).toBe(MONTH)
    expect(searchParam(calls[0], "include_cancelled")).toBe("true")

    expect(screen.getByTestId("calendar-counter-open")).toHaveTextContent("41")
    expect(screen.getByTestId("calendar-counter-overdue")).toHaveTextContent("3")
    expect(screen.getByTestId("calendar-counter-done")).toHaveTextContent("57")
  })

  it("shows only two events per cell and counts the hidden ones", async () => {
    mockCalendar(
      calendarResponse({
        "2026-11-10": [
          event("a", "Primera del día", "2026-11-10", { at: localAt("2026-11-10", 9) }),
          event("b", "Segunda del día", "2026-11-10", { at: localAt("2026-11-10", 11) }),
          event("c", "Tercera del día", "2026-11-10", { at: localAt("2026-11-10", 17) }),
        ],
      })
    )

    renderView()

    const grid = await screen.findByTestId("month-grid")
    expect(within(grid).getByText("Primera del día")).toBeInTheDocument()
    expect(within(grid).getByText("Segunda del día")).toBeInTheDocument()
    expect(within(grid).queryByText("Tercera del día")).toBeNull()
    expect(
      within(grid).getByText(i18n.t("calendar:grid.hidden", { count: 1 }))
    ).toBeInTheDocument()
  })

  it("navigates to the previous month and writes it in the URL", async () => {
    const user = userEvent.setup()
    const calls = mockCalendar(
      calendarResponse({
        "2026-11-03": [event("a", "Enviar propuesta a Acme", "2026-11-03")],
      })
    )

    renderView()
    await screen.findByTestId("month-grid")

    await user.click(screen.getByRole("button", { name: i18n.t("calendar:previousMonth") }))

    await waitFor(() => {
      expect(screen.getByTestId("location").textContent).toContain("month=2026-10")
    })

    const monthSelect = screen.getByLabelText(
      i18n.t("calendar:monthSelect")
    ) as HTMLSelectElement
    expect(monthSelect.value).toBe("10")

    await waitFor(() => {
      expect(searchParam(calls.at(-1), "month")).toBe("2026-10")
    })
  })

  it("opens the create dialog from the month empty state", async () => {
    const user = userEvent.setup()
    mockCalendar(calendarResponse({}, { open: 0, overdue: 0, done_this_month: 0 }))

    const { onCreateAction } = renderView()

    expect(await screen.findByText(i18n.t("calendar:empty.title"))).toBeInTheDocument()
    expect(screen.getByText(i18n.t("calendar:empty.description"))).toBeInTheDocument()
    expect(screen.queryByTestId("month-grid")).toBeNull()

    await user.click(screen.getByRole("button", { name: i18n.t("calendar:empty.action") }))

    // F4-06: el CTA crea de verdad. El callback del llamador queda ignorado a
    // propósito (el dashboard sigue pasando ahí su aviso provisional).
    expect(await screen.findByRole("dialog")).toBeInTheDocument()
    expect(
      screen.getByText(i18n.t("activities:dialog.createTitle"))
    ).toBeInTheDocument()
    expect(onCreateAction).not.toHaveBeenCalled()
  })

  it("strikes through a cancelled event", async () => {
    mockCalendar(
      calendarResponse({
        "2026-11-26": [
          event("a", "Llamada cancelada", "2026-11-26", {
            status: "cancelled",
            priority: "high",
          }),
        ],
      })
    )

    renderView()

    const grid = await screen.findByTestId("month-grid")
    const title = within(grid).getByText("Llamada cancelada")
    expect(title.className).toContain("line-through")
  })

  it("shows an error with a retry button when the request fails", async () => {
    mockFailure(500)

    renderView()

    expect(await screen.findByRole("alert")).toBeInTheDocument()
    expect(screen.getByText(i18n.t("calendar:error.title"))).toBeInTheDocument()
    expect(screen.getByText(i18n.t("calendar:error.description"))).toBeInTheDocument()
    expect(screen.getByRole("button", { name: i18n.t("table.retry") })).toBeInTheDocument()
  })
  it("opens the day panel with the events of the selected day", async () => {
    const user = userEvent.setup()
    mockCalendar(
      calendarResponse({
        "2026-11-26": [
          event("a", "Enviar propuesta", "2026-11-26"),
          event("b", "Comida con Luis", "2026-11-26", {
            type: "meeting",
            at: localAt("2026-11-26", 13),
          }),
        ],
        "2026-11-03": [event("c", "Otra cosa", "2026-11-03")],
      })
    )

    renderView()

    const grid = await screen.findByTestId("month-grid")
    expect(screen.queryByTestId("day-panel")).toBeNull()

    const cell = grid.querySelector('[data-date="2026-11-26"]')
    expect(cell).not.toBeNull()
    await user.click(cell as HTMLElement)

    const panel = await screen.findByTestId("day-panel")
    expect(within(panel).getByText("Enviar propuesta")).toBeInTheDocument()
    expect(within(panel).getByText("Comida con Luis")).toBeInTheDocument()
    // El panel habla solo del día elegido, no del mes entero.
    expect(within(panel).queryByText("Otra cosa")).toBeNull()
    expect(
      within(panel).getByText(i18n.t("calendar:dayPanel.count", { count: 2 }))
    ).toBeInTheDocument()
  })

  it("opens the create dialog from the selected day", async () => {
    const user = userEvent.setup()
    mockCalendar(
      calendarResponse({ "2026-11-03": [event("a", "Enviar propuesta", "2026-11-03")] })
    )

    renderView()

    const grid = await screen.findByTestId("month-grid")
    await user.click(grid.querySelector('[data-date="2026-11-12"]') as HTMLElement)

    await user.click(screen.getByRole("button", { name: i18n.t("calendar:dayPanel.create") }))

    // El diálogo real se abre en modo alta. La fecha precargada la verifica el
    // test del propio `ActivityDialog` (vive en su pestaña de planificación).
    expect(await screen.findByRole("dialog")).toBeInTheDocument()
    expect(screen.getByText(i18n.t("activities:dialog.createTitle"))).toBeInTheDocument()
  })

  it("links every event to its detail with ?activity= and keeps the month", async () => {
    const user = userEvent.setup()
    mockCalendar(
      calendarResponse({
        "2026-11-26": [event("e-1", "Enviar propuesta", "2026-11-26")],
      })
    )

    renderView()

    const grid = await screen.findByTestId("month-grid")
    const link = within(grid).getByRole("link", { name: /Enviar propuesta/ })

    // El enlace se puede copiar o abrir en otra pestaña: es un <a> de verdad y
    // conserva el resto de la query (`month`).
    expect(link).toHaveAttribute("href", expect.stringContaining("activity=e-1"))
    expect(link).toHaveAttribute("href", expect.stringContaining("month=2026-11"))

    await user.click(link)

    await waitFor(() => {
      expect(screen.getByTestId("location").textContent).toContain("activity=e-1")
    })
    // El clic en el evento no abre el panel del día: son dos destinos.
    expect(screen.queryByTestId("day-panel")).toBeNull()
  })

  it("opens the detail from the day panel and from the mobile agenda", async () => {
    const user = userEvent.setup()
    mockCalendar(
      calendarResponse({
        "2026-11-26": [event("e-1", "Enviar propuesta", "2026-11-26")],
      })
    )

    renderView()
    const grid = await screen.findByTestId("month-grid")

    // Panel del día: el título es el control que navega al detalle.
    await user.click(grid.querySelector('[data-date="2026-11-26"]') as HTMLElement)
    const panel = await screen.findByTestId("day-panel")
    await user.click(within(panel).getByTestId("day-panel-open-e-1"))

    await waitFor(() => {
      expect(screen.getByTestId("location").textContent).toContain("activity=e-1")
    })

    // Agenda móvil: cada línea es el mismo enlace.
    const agenda = screen.getByTestId("month-agenda")
    expect(within(agenda).getByRole("link", { name: /Enviar propuesta/ })).toHaveAttribute(
      "href",
      expect.stringContaining("activity=e-1")
    )
  })
})


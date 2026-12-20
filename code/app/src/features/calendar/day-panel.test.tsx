import { QueryClient, QueryClientProvider, useQuery } from "@tanstack/react-query"
import { render, screen, waitFor, within } from "@testing-library/react"
import userEvent from "@testing-library/user-event"
import { afterEach, describe, expect, it, vi } from "vitest"

import type { CalendarEventWithTime } from "@/features/calendar/dates"
import { DayPanel } from "@/features/calendar/day-panel"
import type { CalendarEvent } from "@/features/calendar/types"
import i18n from "@/lib/i18n"

/**
 * El panel del día se prueba con la misma red simulada que la app real: nada de
 * dobles del hook, porque lo que puede romperse es el cableado (URL, cuerpo,
 * invalidación). Las dos acciones que importan:
 *
 * - completar llama a `POST /:id/complete` y **refresca el calendario** (la
 *   acción deja de estar pendiente, así que la rejilla tiene que volver a
 *   pedirse; se comprueba con una query activa que cuenta peticiones);
 * - cancelar sin motivo no envía nada: el botón que escribe está deshabilitado
 *   y el motivo es obligatorio en el backend.
 */

const NOW = new Date(2026, 10, 26, 18, 0)

function jsonResponse(body: unknown, status = 200) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "content-type": "application/json" },
  })
}

function event(
  id: string,
  title: string,
  hour: number,
  overrides: Partial<CalendarEvent> = {}
): CalendarEventWithTime {
  const at = new Date(2026, 10, 26, hour, 0)
  return {
    at,
    event: {
      id,
      kind: "task",
      type: "email",
      title,
      at: at.toISOString(),
      status: "open",
      priority: "normal",
      company: { id: "company-1", name: "Acme Iberia" },
      ...overrides,
    },
  }
}

function summary(id: string, status: string) {
  return {
    id,
    kind: "task",
    type: "email",
    title: "Enviar propuesta",
    status,
    priority: "normal",
    contact_ids: [],
    rescheduled_count: 0,
    occurred_at: null,
    due_at: new Date(2026, 10, 26, 9, 0).toISOString(),
    completed_at: status === "done" ? "2026-11-26T10:00:00Z" : null,
    deleted_at: null,
    created_at: "2026-11-20T09:00:00Z",
    updated_at: "2026-11-26T10:00:00Z",
  }
}

function mockApi() {
  const calls: Array<{ url: string; method: string; body?: string }> = []

  vi.stubGlobal(
    "fetch",
    vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input)
      calls.push({ url, method: init?.method ?? "GET", body: init?.body as string | undefined })

      if (url.startsWith("/api/calendar")) {
        return jsonResponse({
          range: { from: "2026-11-01", to: "2026-11-30" },
          days: {},
          counters: { open: 2, overdue: 0, done_this_month: 0 },
        })
      }
      if (url.endsWith("/complete")) {
        return jsonResponse({ activity: summary("activity-1", "done"), next: null })
      }
      if (url.endsWith("/cancel")) {
        return jsonResponse(summary("activity-2", "cancelled"))
      }
      if (url.endsWith("/reschedule")) {
        return jsonResponse(summary("activity-2", "open"))
      }
      return jsonResponse({ code: "not_found", status: 404, message: "no" }, 404)
    })
  )

  return calls
}

/** Query activa con la clave que invalida la mutación: cuenta los refrescos. */
function CalendarProbe() {
  useQuery({
    queryKey: ["calendar", "2026-11"],
    queryFn: async () => {
      const response = await fetch("/api/calendar?month=2026-11")
      return (await response.json()) as unknown
    },
  })
  return null
}

function renderPanel(events: CalendarEventWithTime[]) {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false }, mutations: { retry: false } },
  })

  render(
    <QueryClientProvider client={queryClient}>
      <CalendarProbe />
      <DayPanel
        date={new Date(2026, 10, 26)}
        events={events}
        language="en"
        now={NOW}
        onClose={vi.fn()}
        onCreate={vi.fn()}
        onEdit={vi.fn()}
      />
    </QueryClientProvider>
  )
}

function calendarCalls(calls: Array<{ url: string }>) {
  return calls.filter((call) => call.url.startsWith("/api/calendar")).length
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe("DayPanel", () => {
  it("lists the events of the day with their time, company and status", async () => {
    const calls = mockApi()
    renderPanel([
      event("activity-1", "Enviar propuesta", 9),
      event("activity-2", "Comida con Luis", 13, { type: "meeting" }),
    ])

    const rows = await screen.findAllByTestId("day-panel-event")
    expect(rows).toHaveLength(2)

    expect(within(rows[0]).getByText("Enviar propuesta")).toBeInTheDocument()
    expect(within(rows[1]).getByText("Comida con Luis")).toBeInTheDocument()
    expect(within(rows[0]).getByText(/Acme Iberia/)).toBeInTheDocument()
    expect(within(rows[0]).getByText("09:00")).toBeInTheDocument()
    expect(within(rows[0]).getByText(i18n.t("calendar:event.status.open"))).toBeInTheDocument()

    // Solo se pidió el calendario de la query activa, nada de actividades.
    expect(calls.every((call) => call.url.startsWith("/api/calendar"))).toBe(true)
  })

  it("completes one event with /complete and refreshes the calendar", async () => {
    const user = userEvent.setup()
    const calls = mockApi()
    renderPanel([
      event("activity-1", "Enviar propuesta", 9),
      event("activity-2", "Comida con Luis", 13, { type: "meeting" }),
    ])

    await waitFor(() => expect(calendarCalls(calls)).toBeGreaterThanOrEqual(1))

    const rows = await screen.findAllByTestId("day-panel-event")
    const first = rows[0]

    await user.click(
      within(first).getByRole("button", {
        name: i18n.t("calendar:dayPanel.actions.complete"),
      })
    )
    await user.click(
      within(first).getByRole("button", {
        name: i18n.t("calendar:dayPanel.actions.confirmComplete"),
      })
    )

    await waitFor(() => {
      expect(
        calls.some((call) => call.url === "/api/activities/activity-1/complete")
      ).toBe(true)
    })

    const complete = calls.find((call) => call.url === "/api/activities/activity-1/complete")
    expect(complete?.method).toBe("POST")
    expect(JSON.parse(String(complete?.body))).toEqual({})

    // La invalidación vuelve a pedir el mes visible: sin eso, la rejilla
    // seguiría enseñando como pendiente algo ya completado.
    await waitFor(() => expect(calendarCalls(calls)).toBeGreaterThanOrEqual(2))
  })

  it("does not cancel without a reason, and sends it when written", async () => {
    const user = userEvent.setup()
    const calls = mockApi()
    renderPanel([event("activity-2", "Comida con Luis", 13, { type: "meeting" })])

    const row = (await screen.findAllByTestId("day-panel-event"))[0]

    await user.click(
      within(row).getByRole("button", { name: i18n.t("calendar:dayPanel.actions.cancel") })
    )

    const confirm = within(row).getByRole("button", {
      name: i18n.t("calendar:dayPanel.actions.cancelConfirm"),
    })
    expect(confirm).toBeDisabled()

    await user.click(confirm)
    expect(calls.some((call) => call.url.endsWith("/cancel"))).toBe(false)

    await user.type(
      within(row).getByLabelText(i18n.t("calendar:dayPanel.reasonLabel")),
      "Ya no lo necesitan"
    )
    expect(confirm).toBeEnabled()

    await user.click(confirm)

    await waitFor(() => {
      expect(
        calls.some((call) => call.url === "/api/activities/activity-2/cancel")
      ).toBe(true)
    })

    const cancel = calls.find((call) => call.url === "/api/activities/activity-2/cancel")
    expect(JSON.parse(String(cancel?.body))).toEqual({ reason: "Ya no lo necesitan" })
  })
})
